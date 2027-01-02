//! Semantic patching commands and `GraphView` projection for `matrix-engine`.
//!
//! Every patching gesture (port-to-port drop, splice, flush docking, `Ctrl`-unplug reroute,
//! wire-only vs marquee deletion, middle-node auto-bridge, progressive Script split/collapse,
//! Save-as-node, Category locks/moves/copies, Undo/Redo) executes deterministically here in Rust.
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::kdl_nodes::{
    render_saved_bundle, STARTER_KDL_TEMPLATE, STARTER_README_MD, STARTER_RUN_SH,
};
use crate::nodes::{
    canonical_node_type, copy_node_to_category, create_custom_category, delete_broken_bundle,
    delete_custom_category, delete_user_node, import_node_folder, materialize_node_bundle,
    move_node_to_category, port_display_label, rename_custom_category, reset_factory_node,
    toggle_category_lock, write_user_node_bundle, NodeRegistry,
};
use crate::preview::{
    build_run_result_from_files, compute_step_order, evaluate_live_preview, overlay_debug_scopes,
    record_interactive_debug_step, run_full_graph_in_matrix, run_single_debug_node,
    synthesize_debug_run_result, DebugStepOutcome,
};
use crate::protocol::*;
use crate::quoting::{count_glob_matches, sanitize_slug, split_extra_flags};
use crate::session::{
    delete_session, load_session, lock_session, save_session, sessions_dir, write_scratch_script,
    DebugSessionState, SessionData, SubGridFrame, MAX_SUBGRID_DEPTH,
};
use crate::shfmt::{parse_bash_to_graph, script_can_split, split_script_one_level};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn scratch_stem(sess: &SessionData) -> String {
    let base = sess.title.trim_end_matches(".sh");
    let sid = sanitize_slug(&sess.session_id, "s");
    let short_sid = if sid.len() > 12 { &sid[..12] } else { &sid };
    format!("{base}-{short_sid}")
}

fn round_even_clamp(n: i32, min_v: i32, max_v: i32) -> i32 {
    let clamped = n.clamp(min_v, max_v);
    let rounded = if clamped % 2 == 0 { clamped } else { clamped + 1 };
    rounded.clamp(min_v, max_v)
}

pub fn dispatch_command(session_id: &str, cmd: MatrixCommand) -> Result<GraphView, String> {
    let _lock = lock_session(session_id)?;
    match cmd {
        MatrixCommand::OpenSession {
            session_id: sid,
            mode,
            cwd,
            cmd,
            file,
            spool_path,
            edited_stage,
            start_collapsed,
            resume,
            block_id,
            stage,
            exit_code,
            total_lines,
        } => {
            let reg = NodeRegistry::load(Some(&cwd));
            if resume {
                if let Ok(mut existing) = load_session(&sid) {
                    let same_origin = existing.mode == mode
                        && existing.cwd == cwd
                        && existing.file == file
                        && (!matches!(mode, SessionMode::Block | SessionMode::Scratch)
                            || existing.origin_cmd == cmd);
                    if same_origin {
                        if let Some(sp) = spool_path {
                            existing.spool_path = Some(sp);
                        }
                        let bash = fold_full_bash(&existing, &reg);
                        if !bash.trim().is_empty() {
                            existing.scratch =
                                write_scratch_script(&scratch_stem(&existing), &bash).ok();
                        }
                        let _ = save_session(&existing);
                        return Ok(build_view(&existing, &reg, Vec::new()));
                    }
                }
            }
            let origin_cmd = cmd.clone();
            let (title, raw_bash) = if let Some(ref f) = file {
                let text = std::fs::read_to_string(f)
                    .map_err(|e| format!("failed to read {f}: {e}"))?;
                let name = std::path::Path::new(f)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("script.sh")
                    .to_string();
                (name, text)
            } else {
                let t = match mode {
                    SessionMode::Block => "block".to_string(),
                    SessionMode::Container => format!("container-{}", block_id.unwrap_or(0)),
                    SessionMode::Scratch => "scratch.sh".to_string(),
                    SessionMode::File => "script.sh".to_string(),
                };
                (t, cmd.unwrap_or_default())
            };

            let mut problems = Vec::new();
            let mut graph = if mode == SessionMode::Container {
                let mut g = GraphState::new();
                g.dirty_topology = true;
                let mut cfields = reg.default_fields("container");
                if let Some(bid) = block_id {
                    cfields.insert("block_id".into(), Value::Number(bid.into()));
                }
                cfields.insert("cmd".into(), Value::String(raw_bash.clone()));
                cfields.insert("cwd".into(), Value::String(cwd.clone()));
                cfields.insert("stage".into(), Value::Number((stage as u64).into()));
                if let Some(rc) = exit_code {
                    cfields.insert("exit_code".into(), Value::Number(rc.into()));
                }
                if let Some(tl) = total_lines {
                    cfields.insert("total_lines".into(), Value::Number((tl as u64).into()));
                }
                if let Some(ref sp) = spool_path {
                    cfields.insert("spool_path".into(), Value::String(sp.clone()));
                }
                let cid = g.alloc_node_id();
                g.nodes.push(GraphNode {
                    id: cid,
                    node_type: "container".into(),
                    gx: 2,
                    gy: 4,
                    gw: Some(20),
                    gh: Some(10),
                    fields: cfields,
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                let oid = g.alloc_node_id();
                g.nodes.push(GraphNode {
                    id: oid,
                    node_type: "out".into(),
                    gx: 38,
                    gy: 4,
                    gw: None,
                    gh: None,
                    fields: reg.default_fields("out"),
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                let wid = g.alloc_wire_id();
                g.wires.push(GraphWire {
                    id: wid,
                    from_node: cid,
                    from_port: "out".into(),
                    to_node: oid,
                    to_port: "stdout".into(),
                    kind: PortKind::Stream,
                    role: WireRole::Pipe,
                });
                g
            } else if raw_bash.trim().is_empty() {
                let mut g = GraphState::new();
                if mode == SessionMode::Scratch
                    && reg.get("in").is_some()
                    && reg.get("out").is_some()
                {
                    let sid_n = g.alloc_node_id();
                    g.nodes.push(GraphNode {
                        id: sid_n,
                        node_type: "in".into(),
                        gx: 2,
                        gy: 4,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields("in"),
                        span: None,
                        bypassed: false,
                        ..Default::default()
                    });
                    let oid_n = g.alloc_node_id();
                    g.nodes.push(GraphNode {
                        id: oid_n,
                        node_type: "out".into(),
                        gx: 42,
                        gy: 4,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields("out"),
                        span: None,
                        bypassed: false,
                        ..Default::default()
                    });
                }
                g
            } else {
                match parse_bash_to_graph(&raw_bash, &reg, start_collapsed) {
                    Ok(g) => g,
                    Err(e) => {
                        problems.push(Diagnostic {
                            severity: "error".into(),
                            message: e,
                            node_id: None,
                            help: Some("Opened verbatim inside a Script node".into()),
                        });
                        let mut g = GraphState::new();
                        g.original_source = Some(raw_bash.clone());
                        let mut fields = reg.default_fields("script");
                        fields.insert("code".into(), Value::String(raw_bash.clone()));
                        let nid = g.alloc_node_id();
                        g.nodes.push(GraphNode {
                            id: nid,
                            node_type: "script".into(),
                            gx: 2,
                            gy: 2,
                            gw: None,
                            gh: None,
                            fields,
                            span: Some((0, raw_bash.len())),
                            bypassed: false,
                            ..Default::default()
                        });
                        g
                    }
                }
            };

            let pinned_node_id = if mode == SessionMode::Container {
                graph
                    .nodes
                    .iter()
                    .find(|n| n.node_type == "container")
                    .map(|n| n.id)
            } else if spool_path.is_some() {
                graph
                    .nodes
                    .iter()
                    .rev()
                    .find(|n| !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap"))
                    .map(|n| n.id)
            } else {
                None
            };

            // On terminal Block or pre-filled Prompt open, place `IN` on the left and wire the
            // tail cleanly into `OUT` on the right (keeping Law 1 `dirty_topology = false` verbatim!).
            if matches!(mode, SessionMode::Block | SessionMode::Scratch) && !graph.nodes.is_empty()
            {
                if reg.get("in").is_some() && !graph.nodes.iter().any(|n| n.node_type == "in") {
                    let min_gx = graph.nodes.iter().map(|n| n.gx).min().unwrap_or(2);
                    let first_gy = graph
                        .nodes
                        .iter()
                        .min_by_key(|n| (n.gx, n.gy, n.id))
                        .map(|n| n.gy)
                        .unwrap_or(4);
                    let shift_x = (22 - min_gx).max(0);
                    if shift_x > 0 {
                        for n in &mut graph.nodes {
                            n.gx = (n.gx + shift_x).clamp(-10000, 10000);
                        }
                    }
                    let in_gx = (min_gx + shift_x - 20).clamp(-10000, 10000);
                    let sid_n = graph.alloc_node_id();
                    graph.nodes.push(GraphNode {
                        id: sid_n,
                        node_type: "in".into(),
                        gx: in_gx,
                        gy: first_gy,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields("in"),
                        span: None,
                        bypassed: false,
                        ..Default::default()
                    });
                }
                if reg.get("out").is_some() && !graph.nodes.iter().any(|n| n.node_type == "out") {
                    let tail = graph
                        .nodes
                        .iter()
                        .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap"))
                        .filter(|n| {
                            !graph
                                .wires
                                .iter()
                                .any(|w| w.from_node == n.id && w.role == WireRole::Pipe)
                        })
                        .max_by_key(|n| (n.gx, n.id))
                        .cloned();
                    if let Some(tn) = tail {
                        let has_out_port = reg
                            .get(&tn.node_type)
                            .map(|r| r.spec.ports.outputs.iter().any(|p| p.id == "out"))
                            .unwrap_or(false);
                        if has_out_port {
                            let (tw, _) = node_grid_size(&tn, &reg);
                            let oid = graph.alloc_node_id();
                            graph.nodes.push(GraphNode {
                                id: oid,
                                node_type: "out".into(),
                                gx: (tn.gx + tw + 4).clamp(-10000, 10000),
                                gy: tn.gy,
                                gw: None,
                                gh: None,
                                fields: reg.default_fields("out"),
                                span: None,
                                bypassed: false,
                                ..Default::default()
                            });
                            let wid = graph.alloc_wire_id();
                            graph.wires.push(GraphWire {
                                id: wid,
                                from_node: tn.id,
                                from_port: "out".into(),
                                to_node: oid,
                                to_port: "stdout".into(),
                                kind: PortKind::Stream,
                                role: WireRole::Pipe,
                            });
                        }
                    }
                }
            }

            let mut sess = SessionData {
                session_id: sid.clone(),
                mode,
                title,
                orig_cwd: cwd.clone(),
                cwd,
                origin_cmd,
                file,
                spool_path,
                edited_stage,
                pinned_node_id,
                rev: 1,
                data_rev: 1,
                graph,
                undo: Vec::new(),
                redo: Vec::new(),
                scratch: None,
                last_run: None,
                subgrid_stack: Vec::new(),
                debug: None,
            };
            let bash = fold_full_bash(&sess, &reg);
            if !bash.trim().is_empty() {
                sess.scratch = write_scratch_script(&scratch_stem(&sess), &bash).ok();
            }
            save_session(&sess)?;
            Ok(build_view(&sess, &reg, problems))
        }
        MatrixCommand::CloseSession => {
            if let Ok(sess) = load_session(session_id) {
                let reg = NodeRegistry::load(Some(&sess.cwd));
                let view = build_view(&sess, &reg, Vec::new());
                delete_session(session_id);
                Ok(view)
            } else {
                Err(format!("session '{session_id}' not found"))
            }
        }
        MatrixCommand::MaterializeNodeBundle {
            node_type,
            kdl_source,
            run_sh,
            readme_md,
        } => {
            let sess = load_session(session_id)?;
            let paths = materialize_node_bundle(
                &node_type,
                Some(&sess.cwd),
                kdl_source.as_deref(),
                run_sh.as_deref(),
                readme_md.as_deref(),
            )?;
            let reg = NodeRegistry::load(Some(&sess.cwd));
            let mut view = build_view(&sess, &reg, Vec::new());
            view.materialized_bundle = Some(paths);
            Ok(view)
        }
        other => {
            let mut sess = load_session(session_id)?;
            let mut reg = NodeRegistry::load(Some(&sess.cwd));
            let mut problems = Vec::new();
            let layout_only = matches!(
                &other,
                MatrixCommand::GetView
                    | MatrixCommand::MoveNode { .. }
                    | MatrixCommand::MoveNodes { .. }
                    | MatrixCommand::ResizeNode { .. }
                    | MatrixCommand::ToggleBreakpoint { .. }
                    | MatrixCommand::DebugStep
                    | MatrixCommand::DebugContinue
                    | MatrixCommand::DebugReset
                    | MatrixCommand::RecordDebugStepResult { .. }
                    | MatrixCommand::RecordRunResult { .. }
            );
            let preserve_debug = layout_only
                || matches!(
                    &other,
                    MatrixCommand::WriteScratch { .. }
                        | MatrixCommand::CreateCategory { .. }
                        | MatrixCommand::RenameCategory { .. }
                        | MatrixCommand::DeleteCategory { .. }
                        | MatrixCommand::ToggleCategoryLock { .. }
                );
            if !preserve_debug {
                sess.clear_debug();
            }
            apply_in_memory(&mut sess, &mut reg, other, &mut problems)?;
            sess.rev += 1;
            if !layout_only {
                sess.data_rev = sess.data_rev.saturating_add(1);
                let bash = fold_full_bash(&sess, &reg);
                if !bash.trim().is_empty() {
                    sess.scratch = write_scratch_script(&scratch_stem(&sess), &bash).ok();
                }
            }
            save_session(&sess)?;
            Ok(build_view(&sess, &reg, problems))
        }
    }
}

pub fn apply_in_memory(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::GetView => {}

        MatrixCommand::DropNodeOnCanvas { node_type, gx, gy } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Only one IN node is allowed per canvas — every node inherits its cwd/env automatically.".into(),
                    node_id: None,
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            let nid = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: nid,
                node_type: canon.clone(),
                gx: gx.clamp(-10000, 10000),
                gy: gy.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });
            resolve_collisions(&mut sess.graph, &[nid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DropTerminalBlock {
            block_id,
            cmd,
            cwd,
            spool_path,
            gx,
            gy,
        } => {
            sess.push_undo();
            let nid = sess.graph.alloc_node_id();
            let mut fields = reg.default_fields("block");
            let trimmed = cmd.trim().to_string();
            fields.insert("code".into(), Value::String(trimmed));
            fields.insert("label".into(), Value::String(format!("Block #{block_id}")));
            fields.insert("block_id".into(), Value::Number(block_id.into()));
            fields.insert("block_cwd".into(), Value::String(cwd));
            let has_sp = spool_path.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
            if let Some(sp) = spool_path {
                if !sp.is_empty() {
                    fields.insert("spool_path".into(), Value::String(sp));
                }
            }
            fields.insert(
                "source_mode".into(),
                Value::String(if has_sp { "pinned" } else { "live" }.into()),
            );
            fields.insert("scope_mode".into(), Value::String("subshell".into()));
            fields.insert("wrap_cwd".into(), Value::Bool(false));
            sess.graph.nodes.push(GraphNode {
                id: nid,
                node_type: "block".into(),
                gx: gx.clamp(-10000, 10000),
                gy: gy.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields,
                span: None,
                bypassed: false,
                ..Default::default()
            });
            resolve_collisions(&mut sess.graph, &[nid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DropNodeOnPort {
            node_type,
            target_node,
            target_port,
            target_side,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Only one IN node is allowed per canvas.".into(),
                    node_id: None,
                    help: None,
                });
                return Ok(());
            }
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            sess.push_undo();

            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, _bh) = node_type_default_size(&canon, reg);
            let (gx, gy) = match (drop_gx, drop_gy) {
                (Some(x), Some(y)) => (x.clamp(-10000, 10000), y.clamp(-10000, 10000)),
                _ => {
                    let (ax, ay) = match target_side {
                        PortSide::Out => (target.gx + tw + 2, target.gy),
                        PortSide::In => (target.gx - bw - 2, target.gy),
                    };
                    (ax.clamp(-10000, 10000), ay.clamp(-10000, 10000))
                }
            };

            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: canon.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });

            let target_kind = match target_side {
                PortSide::Out => node_out_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
                PortSide::In => node_in_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
            };
            let new_in = best_compatible_in_port(&canon, target_kind, &target_port, reg)
                .or_else(|| default_in_port(&canon, reg));
            let new_out = best_compatible_out_port(&canon, target_kind, &target_port, reg)
                .or_else(|| default_out_port(&canon, reg));

            match target_side {
                PortSide::Out => {
                    if let (Some(ni), Some(no)) = (new_in.clone(), new_out.clone()) {
                        let existing: Vec<usize> = sess
                            .graph
                            .wires
                            .iter()
                            .enumerate()
                            .filter(|(_, w)| w.from_node == target_node && w.from_port == target_port)
                            .map(|(i, _)| i)
                            .collect();
                        for idx in existing {
                            sess.graph.wires[idx].from_node = new_id;
                            sess.graph.wires[idx].from_port = no.clone();
                        }
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &target_port,
                            new_id,
                            &ni,
                            reg,
                            problems,
                        );
                    } else if let Some(ni) = new_in {
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &target_port,
                            new_id,
                            &ni,
                            reg,
                            problems,
                        );
                    }
                }
                PortSide::In => {
                    if let (Some(ni), Some(no)) = (new_in, new_out.clone()) {
                        let existing: Vec<usize> = sess
                            .graph
                            .wires
                            .iter()
                            .enumerate()
                            .filter(|(_, w)| w.to_node == target_node && w.to_port == target_port)
                            .map(|(i, _)| i)
                            .collect();
                        for idx in existing {
                            sess.graph.wires[idx].to_node = new_id;
                            sess.graph.wires[idx].to_port = ni.clone();
                        }
                        add_wire_checked(
                            &mut sess.graph,
                            new_id,
                            &no,
                            target_node,
                            &target_port,
                            reg,
                            problems,
                        );
                    } else if let Some(no) = new_out {
                        sess.graph.wires.retain(|w| !(w.to_node == target_node && w.to_port == target_port));
                        add_wire_checked(
                            &mut sess.graph,
                            new_id,
                            &no,
                            target_node,
                            &target_port,
                            reg,
                            problems,
                        );
                    }
                }
            }
            resolve_collisions(&mut sess.graph, &[new_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNode { node_id, gx, gy } => {
            let cx = gx.clamp(-10000, 10000);
            let cy = gy.clamp(-10000, 10000);
            if let Some(n) = sess.graph.node(node_id) {
                if n.node_type == "container" {
                    return Ok(());
                }
                if n.gx != cx || n.gy != cy {
                    sess.push_undo();
                    if let Some(n2) = sess.graph.node_mut(node_id) {
                        n2.gx = cx;
                        n2.gy = cy;
                    }
                    resolve_collisions(&mut sess.graph, &[node_id], reg);
                }
            }
        }

        MatrixCommand::MoveNodes { moves } => {
            if moves.is_empty() {
                return Ok(());
            }
            let movable: Vec<(u32, i32, i32)> = moves
                .into_iter()
                .filter(|(nid, _, _)| {
                    sess.graph
                        .node(*nid)
                        .map(|n| n.node_type != "container")
                        .unwrap_or(false)
                })
                .collect();
            if movable.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let mut moved_ids = Vec::new();
            for (nid, gx, gy) in movable {
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = gx.clamp(-10000, 10000);
                    n.gy = gy.clamp(-10000, 10000);
                    moved_ids.push(nid);
                }
            }
            if !moved_ids.is_empty() {
                resolve_collisions(&mut sess.graph, &moved_ids, reg);
            }
        }

        MatrixCommand::ResizeNode { node_id, gw, gh } => {
            let cw = round_even_clamp(gw, 14, 48);
            let ch = round_even_clamp(gh, 8, 42);
            if let Some(n) = sess.graph.node(node_id) {
                if n.node_type == "container" {
                    return Ok(());
                }
                let (cur_w, cur_h) = node_grid_size(n, reg);
                if cur_w != cw || cur_h != ch {
                    sess.push_undo();
                    if let Some(n2) = sess.graph.node_mut(node_id) {
                        n2.gw = Some(cw);
                        n2.gh = Some(ch);
                    }
                    resolve_collisions(&mut sess.graph, &[node_id], reg);
                }
            }
        }

        MatrixCommand::InsertNodeOnWire {
            node_type,
            wire_id,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            let Some(wire) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            let ni = default_in_port(&canon, reg)
                .ok_or_else(|| format!("'{canon}' has no input port to splice onto a wire"))?;
            let no = default_out_port(&canon, reg)
                .ok_or_else(|| format!("'{canon}' has no output port to splice onto a wire"))?;

            let from_pos = sess
                .graph
                .node(wire.from_node)
                .map(|n| (n.gx, n.gy))
                .unwrap_or((2, 2));
            let to_pos = sess
                .graph
                .node(wire.to_node)
                .map(|n| (n.gx, n.gy))
                .unwrap_or((24, 2));
            let gx = drop_gx
                .unwrap_or((from_pos.0 + to_pos.0) / 2)
                .clamp(-10000, 10000);
            let gy = drop_gy
                .unwrap_or((from_pos.1 + to_pos.1) / 2)
                .clamp(-10000, 10000);

            sess.push_undo();
            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: canon.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });
            sess.graph.wires.retain(|w| w.id != wire_id);
            add_wire_checked(
                &mut sess.graph,
                wire.from_node,
                &wire.from_port,
                new_id,
                &ni,
                reg,
                problems,
            );
            add_wire_checked(
                &mut sess.graph,
                new_id,
                &no,
                wire.to_node,
                &wire.to_port,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[new_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNodeOntoWire {
            node_id,
            wire_id,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(wire) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            if wire.from_node == node_id || wire.to_node == node_id {
                return Ok(());
            }
            let ntype = sess
                .graph
                .node(node_id)
                .map(|n| n.node_type.clone())
                .ok_or("node not found")?;
            if ntype == "container" {
                return Ok(());
            }
            let Some(ni) = default_in_port(&ntype, reg) else {
                return Ok(());
            };
            let Some(no) = default_out_port(&ntype, reg) else {
                return Ok(());
            };
            sess.push_undo();
            bridge_and_detach_node(&mut sess.graph, node_id);
            if let Some(n) = sess.graph.node_mut(node_id) {
                if let (Some(x), Some(y)) = (drop_gx, drop_gy) {
                    n.gx = x.clamp(-10000, 10000);
                    n.gy = y.clamp(-10000, 10000);
                }
            }
            sess.graph.wires.retain(|w| w.id != wire_id);
            add_wire_checked(
                &mut sess.graph,
                wire.from_node,
                &wire.from_port,
                node_id,
                &ni,
                reg,
                problems,
            );
            add_wire_checked(
                &mut sess.graph,
                node_id,
                &no,
                wire.to_node,
                &wire.to_port,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[node_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DockModule {
            node_id,
            node_type,
            target_node,
            side,
            auto_wire,
        } => {
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            let is_left = side.eq_ignore_ascii_case("left");
            if is_left && target.node_type == "container" {
                return Ok(());
            }

            let (b_type, existing_id, existing_has_wires) = if let Some(nid) = node_id {
                if nid == target_node {
                    return Ok(());
                }
                let nt = sess
                    .graph
                    .node(nid)
                    .map(|n| n.node_type.clone())
                    .ok_or_else(|| format!("node {nid} not found"))?;
                if nt == "container" {
                    return Ok(());
                }
                let wired = sess
                    .graph
                    .wires
                    .iter()
                    .any(|w| w.from_node == nid || w.to_node == nid);
                (nt, Some(nid), wired)
            } else if let Some(nt) = node_type {
                let Some(item) = reg.get(&nt) else {
                    return Err(format!("unknown node type '{nt}'"));
                };
                let canon = item.spec.id.clone();
                if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: "Only one IN node is allowed per canvas.".into(),
                        node_id: None,
                        help: None,
                    });
                    return Ok(());
                }
                (canon, None, false)
            } else {
                return Err("dock_module requires node_id or node_type".into());
            };

            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, _bh) = if let Some(nid) = existing_id {
                sess.graph
                    .node(nid)
                    .map(|n| node_grid_size(n, reg))
                    .unwrap_or_else(|| node_type_default_size(&b_type, reg))
            } else {
                node_type_default_size(&b_type, reg)
            };

            sess.push_undo();

            // Place flush on left (`target.gx - bw`) or right (`target.gx + tw`),
            // keeping `target` anchored unless left-docking overlaps an upstream node.
            let (b_gx, b_gy) = if is_left {
                let left_x = (target.gx - bw).clamp(-10000, 10000);
                // If left_x is clear of other nodes, keep `target` anchored in place; otherwise
                // slide `target` right so `b` occupies `target.gx` cleanly.
                let left_blocked = sess.graph.nodes.iter().any(|other| {
                    if other.id == target_node || Some(other.id) == existing_id {
                        return false;
                    }
                    let (ow, oh) = node_grid_size(other, reg);
                    let (_bw2, bh) = node_type_default_size(&b_type, reg);
                    left_x < other.gx + ow
                        && left_x + bw > other.gx
                        && target.gy < other.gy + oh
                        && target.gy + bh > other.gy
                });
                if left_blocked {
                    (target.gx.clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
                } else {
                    (left_x, target.gy.clamp(-10000, 10000))
                }
            } else {
                ((target.gx + tw).clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
            };

            let pushed_target = is_left && b_gx == target.gx;

            let b_id = if let Some(nid) = existing_id {
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = b_gx;
                    n.gy = b_gy;
                }
                nid
            } else {
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: b_type.clone(),
                    gx: b_gx,
                    gy: b_gy,
                    gw: None,
                    gh: None,
                    fields: reg.default_fields(&b_type),
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                nid
            };

            if pushed_target {
                if let Some(t) = sess.graph.node_mut(target_node) {
                    t.gx = (b_gx + bw).clamp(-10000, 10000);
                    t.gy = b_gy;
                }
                resolve_collisions_rightward(&mut sess.graph, &[b_id, target_node], reg);
            } else if is_left {
                resolve_collisions(&mut sess.graph, &[b_id, target_node], reg);
            } else {
                resolve_collisions_rightward(&mut sess.graph, &[target_node, b_id], reg);
            }

            // Smart flush auto-wire:
            // - Unwired `b` splices into an existing wire on `target` when applicable.
            // - Even if `b` ALREADY has wires on its OTHER side (e.g., `cat -> grep` docked left
            //   of `OUT`), auto-wire its open facing side (`grep.out -> OUT.stdout`)!
            let facing_already_wired = if is_left {
                sess.graph.wires.iter().any(|w| w.from_node == b_id)
            } else {
                sess.graph.wires.iter().any(|w| w.to_node == b_id)
            };

            if auto_wire && !facing_already_wired {
                let mut wired = false;
                if !existing_has_wires {
                    if is_left {
                        if let Some((wid, src_node, src_port, b_in, b_out, dst_port)) =
                            find_left_splice_wire(
                                &sess.graph,
                                b_id,
                                &b_type,
                                target_node,
                                &target.node_type,
                                reg,
                            )
                        {
                            sess.graph.wires.retain(|w| w.id != wid);
                            add_wire_checked(
                                &mut sess.graph,
                                src_node,
                                &src_port,
                                b_id,
                                &b_in,
                                reg,
                                problems,
                            );
                            add_wire_checked(
                                &mut sess.graph,
                                b_id,
                                &b_out,
                                target_node,
                                &dst_port,
                                reg,
                                problems,
                            );
                            wired = true;
                        }
                    } else if let Some((wid, src_port, dst_node, dst_port, b_in, b_out)) =
                        find_right_splice_wire(&sess.graph, target_node, b_id, &b_type, reg)
                    {
                        sess.graph.wires.retain(|w| w.id != wid);
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &src_port,
                            b_id,
                            &b_in,
                            reg,
                            problems,
                        );
                        add_wire_checked(
                            &mut sess.graph,
                            b_id,
                            &b_out,
                            dst_node,
                            &dst_port,
                            reg,
                            problems,
                        );
                        wired = true;
                    }
                }
                if !wired {
                    let (left_id, left_type, right_id, right_type) = if is_left {
                        (b_id, b_type.as_str(), target_node, target.node_type.as_str())
                    } else {
                        (target_node, target.node_type.as_str(), b_id, b_type.as_str())
                    };
                    for (out_port, in_port) in find_auto_wire_pairs(
                        &sess.graph,
                        left_id,
                        left_type,
                        right_id,
                        right_type,
                        reg,
                    ) {
                        add_wire_checked(
                            &mut sess.graph,
                            left_id,
                            &out_port,
                            right_id,
                            &in_port,
                            reg,
                            problems,
                        );
                    }
                }
            }

            sess.graph.dirty_topology = true;
        }

        MatrixCommand::ReplaceNode {
            node_id,
            node_type,
            target_node,
        } => {
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            if matches!(target.node_type.as_str(), "in" | "out" | "container") {
                return Ok(());
            }

            let (rep_id, rep_type) = if let Some(nid) = node_id {
                if nid == target_node {
                    return Ok(());
                }
                let src = sess
                    .graph
                    .node(nid)
                    .cloned()
                    .ok_or_else(|| format!("node {nid} not found"))?;
                if matches!(src.node_type.as_str(), "in" | "out" | "container") {
                    return Ok(());
                }
                sess.push_undo();
                bridge_and_detach_node(&mut sess.graph, nid);
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = target.gx;
                    n.gy = target.gy;
                }
                (nid, src.node_type)
            } else if let Some(nt) = node_type {
                let Some(item) = reg.get(&nt) else {
                    return Err(format!("unknown node type '{nt}'"));
                };
                let canon = item.spec.id.clone();
                if matches!(canon.as_str(), "in" | "out" | "container") {
                    return Ok(());
                }
                sess.push_undo();
                let mut fields = reg.default_fields(&canon);
                // Preserve matching user-configured fields with compatible JSON types (e.g. `paths` cat -> bat)
                for c in &item.spec.ui.controls {
                    if let Some(old_val) = target.fields.get(&c.field) {
                        if let Some(def_val) = fields.get(&c.field) {
                            let same_kind = (old_val.is_string() && def_val.is_string())
                                || (old_val.is_boolean() && def_val.is_boolean())
                                || (old_val.is_number() && def_val.is_number());
                            if same_kind {
                                fields.insert(c.field.clone(), old_val.clone());
                            }
                        }
                    }
                }
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: canon.clone(),
                    gx: target.gx,
                    gy: target.gy,
                    gw: None,
                    gh: None,
                    fields,
                    span: None,
                    bypassed: target.bypassed,
                    ..Default::default()
                });
                (nid, canon)
            } else {
                return Err("replace_node requires node_id or node_type".into());
            };

            let incoming: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == target_node && w.from_node != rep_id)
                .cloned()
                .collect();
            let outgoing: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.from_node == target_node && w.to_node != rep_id)
                .cloned()
                .collect();

            sess.graph.nodes.retain(|n| n.id != target_node);
            sess.graph
                .wires
                .retain(|w| w.from_node != target_node && w.to_node != target_node);

            if sess.graph.gate_node_id == Some(target_node) {
                sess.graph.gate_node_id = Some(rep_id);
            }
            if sess.pinned_node_id == Some(target_node) {
                sess.pinned_node_id = Some(rep_id);
            }
            if let Some(pos) = sess.graph.breakpoints.iter().position(|&id| id == target_node) {
                sess.graph.breakpoints[pos] = rep_id;
                sess.graph.breakpoints.sort_unstable();
                sess.graph.breakpoints.dedup();
            }

            let rep_ins = node_in_ports(&rep_type, reg);
            let rep_outs = node_out_ports(&rep_type, reg);
            let mut used_in: HashSet<String> = HashSet::new();
            for iw in incoming {
                let chosen = rep_ins
                    .iter()
                    .find(|(id, k)| id == &iw.to_port && !used_in.contains(id) && auto_wire_compatible(iw.kind, *k))
                    .or_else(|| {
                        rep_ins
                            .iter()
                            .filter(|(id, k)| !used_in.contains(id) && auto_wire_compatible(iw.kind, *k))
                            .max_by_key(|(id, k)| port_pair_priority(iw.kind, *k, &iw.from_port, id))
                    })
                    .map(|(id, _)| id.clone());
                if let Some(in_port) = chosen {
                    used_in.insert(in_port.clone());
                    add_wire_checked(
                        &mut sess.graph,
                        iw.from_node,
                        &iw.from_port,
                        rep_id,
                        &in_port,
                        reg,
                        problems,
                    );
                }
            }
            for ow in outgoing {
                let dst_kind = sess
                    .graph
                    .node(ow.to_node)
                    .and_then(|dn| {
                        node_in_ports(&dn.node_type, reg)
                            .into_iter()
                            .find(|(id, _)| id == &ow.to_port)
                            .map(|(_, k)| k)
                    })
                    .unwrap_or(ow.kind);
                let chosen = rep_outs
                    .iter()
                    .find(|(id, k)| id == &ow.from_port && auto_wire_compatible(*k, dst_kind))
                    .or_else(|| {
                        rep_outs
                            .iter()
                            .filter(|(_, k)| auto_wire_compatible(*k, dst_kind))
                            .max_by_key(|(id, k)| port_pair_priority(*k, dst_kind, id, &ow.to_port))
                    })
                    .map(|(id, _)| id.clone());
                if let Some(out_port) = chosen {
                    add_wire_checked(
                        &mut sess.graph,
                        rep_id,
                        &out_port,
                        ow.to_node,
                        &ow.to_port,
                        reg,
                        problems,
                    );
                }
            }
            resolve_collisions(&mut sess.graph, &[rep_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DuplicateSelection { node_ids } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.iter().copied().collect();
            let origs: Vec<GraphNode> = sess
                .graph
                .nodes
                .iter()
                .filter(|n| nset.contains(&n.id) && !matches!(n.node_type.as_str(), "in" | "container"))
                .cloned()
                .collect();
            if origs.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let mut id_map = HashMap::new();
            let mut new_ids = Vec::new();
            for n in &origs {
                let nid = sess.graph.alloc_node_id();
                id_map.insert(n.id, nid);
                new_ids.push(nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: n.node_type.clone(),
                    gx: (n.gx + 4).clamp(-10000, 10000),
                    gy: (n.gy + 12).clamp(-10000, 10000),
                    gw: n.gw,
                    gh: n.gh,
                    fields: n.fields.clone(),
                    span: None,
                    bypassed: n.bypassed,
                    ..Default::default()
                });
            }
            let internal_wires: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| nset.contains(&w.from_node) && nset.contains(&w.to_node))
                .cloned()
                .collect();
            for w in internal_wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&w.from_node), id_map.get(&w.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: f,
                        from_port: w.from_port,
                        to_node: t,
                        to_port: w.to_port,
                        kind: w.kind,
                        role: w.role,
                    });
                }
            }
            resolve_collisions(&mut sess.graph, &new_ids, reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNodeOntoPort {
            node_id,
            target_node,
            target_port,
            target_side,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            if node_id == target_node {
                return Ok(());
            }
            let ntype = sess
                .graph
                .node(node_id)
                .map(|n| n.node_type.clone())
                .ok_or("node not found")?;
            if ntype == "container" {
                return Ok(());
            }
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or("target not found")?;
            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, _bh) = sess
                .graph
                .node(node_id)
                .map(|n| node_grid_size(n, reg))
                .unwrap_or_else(|| node_type_default_size(&ntype, reg));
            sess.push_undo();
            bridge_and_detach_node(&mut sess.graph, node_id);
            if let Some(n) = sess.graph.node_mut(node_id) {
                match (drop_gx, drop_gy) {
                    (Some(x), Some(y)) => {
                        n.gx = x.clamp(-10000, 10000);
                        n.gy = y.clamp(-10000, 10000);
                    }
                    _ => {
                        n.gx = match target_side {
                            PortSide::Out => (target.gx + tw + 2).clamp(-10000, 10000),
                            PortSide::In => (target.gx - bw - 2).clamp(-10000, 10000),
                        };
                        n.gy = target.gy;
                    }
                }
            }
            let target_kind = match target_side {
                PortSide::Out => node_out_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
                PortSide::In => node_in_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
            };
            let ni = best_compatible_in_port(&ntype, target_kind, &target_port, reg)
                .or_else(|| default_in_port(&ntype, reg));
            let no = best_compatible_out_port(&ntype, target_kind, &target_port, reg)
                .or_else(|| default_out_port(&ntype, reg));
            match target_side {
                PortSide::Out => {
                    if let (Some(ni), Some(no)) = (ni.clone(), no) {
                        for w in &mut sess.graph.wires {
                            if w.from_node == target_node && w.from_port == target_port {
                                w.from_node = node_id;
                                w.from_port = no.clone();
                            }
                        }
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &target_port,
                            node_id,
                            &ni,
                            reg,
                            problems,
                        );
                    } else if let Some(ni) = ni {
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &target_port,
                            node_id,
                            &ni,
                            reg,
                            problems,
                        );
                    }
                }
                PortSide::In => {
                    if let (Some(ni), Some(no)) = (ni, no.clone()) {
                        for w in &mut sess.graph.wires {
                            if w.to_node == target_node && w.to_port == target_port {
                                w.to_node = node_id;
                                w.to_port = ni.clone();
                            }
                        }
                        add_wire_checked(
                            &mut sess.graph,
                            node_id,
                            &no,
                            target_node,
                            &target_port,
                            reg,
                            problems,
                        );
                    } else if let Some(no) = no {
                        sess.graph.wires.retain(|w| !(w.to_node == target_node && w.to_port == target_port));
                        add_wire_checked(
                            &mut sess.graph,
                            node_id,
                            &no,
                            target_node,
                            &target_port,
                            reg,
                            problems,
                        );
                    }
                }
            }
            resolve_collisions(&mut sess.graph, &[node_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::Connect {
            from_node,
            from_port,
            to_node,
            to_port,
        } => {
            if sess.graph.would_cycle(from_node, to_node) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: "Cannot connect a cycle — pipelines must flow forward.".into(),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            sess.graph
                .wires
                .retain(|w| !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(
                &mut sess.graph,
                from_node,
                &from_port,
                to_node,
                &to_port,
                reg,
                problems,
            );
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveWire {
            wire_id,
            to_node,
            to_port,
        } => {
            let Some(orig) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            let mut probe = sess.graph.clone();
            probe.wires.retain(|w| w.id != wire_id);
            if probe.would_cycle(orig.from_node, to_node) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: "Replugging here would create a cycle".into(),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            sess.graph
                .wires
                .retain(|w| w.id != wire_id && !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(
                &mut sess.graph,
                orig.from_node,
                &orig.from_port,
                to_node,
                &to_port,
                reg,
                problems,
            );
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DisconnectWire { wire_id } => {
            if sess.graph.wires.iter().any(|w| w.id == wire_id) {
                sess.push_undo();
                sess.graph.wires.retain(|w| w.id != wire_id);
                sess.graph.dirty_topology = true;
            }
        }

        MatrixCommand::DeleteSelection { node_ids, wire_ids } => {
            let node_ids: Vec<u32> = node_ids
                .into_iter()
                .filter(|nid| {
                    sess.graph
                        .node(*nid)
                        .map(|n| n.node_type != "container")
                        .unwrap_or(false)
                })
                .collect();
            if node_ids.is_empty() && wire_ids.is_empty() {
                return Ok(());
            }
            sess.push_undo();

            if node_ids.is_empty() {
                let wset: HashSet<u32> = wire_ids.into_iter().collect();
                sess.graph.wires.retain(|w| !wset.contains(&w.id));
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            if node_ids.len() == 1 && wire_ids.is_empty() {
                let nid = node_ids[0];
                bridge_and_detach_node(&mut sess.graph, nid);
                sess.graph.nodes.retain(|n| n.id != nid);
                if sess.graph.gate_node_id == Some(nid) {
                    sess.graph.gate_node_id = None;
                }
                if sess.pinned_node_id == Some(nid) {
                    sess.pinned_node_id = None;
                }
                sess.graph.breakpoints.retain(|&id| id != nid);
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            let nset: HashSet<u32> = node_ids.into_iter().collect();
            let wset: HashSet<u32> = wire_ids.into_iter().collect();
            sess.graph.nodes.retain(|n| !nset.contains(&n.id));
            sess.graph.wires.retain(|w| {
                !wset.contains(&w.id)
                    && !nset.contains(&w.from_node)
                    && !nset.contains(&w.to_node)
            });
            sess.graph.breakpoints.retain(|id| !nset.contains(id));
            if let Some(gid) = sess.graph.gate_node_id {
                if nset.contains(&gid) {
                    sess.graph.gate_node_id = None;
                }
            }
            if let Some(pid) = sess.pinned_node_id {
                if nset.contains(&pid) {
                    sess.pinned_node_id = None;
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetField {
            node_id,
            field,
            value,
        } => {
            if sess.graph.node(node_id).is_none() {
                return Err(format!("node {node_id} not found"));
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                n.fields.insert(field, value);
                if !sess.graph.dirty_nodes.contains(&node_id) {
                    sess.graph.dirty_nodes.push(node_id);
                }
            }
        }

        MatrixCommand::SetFields { node_id, fields } => {
            if sess.graph.node(node_id).is_none() {
                return Err(format!("node {node_id} not found"));
            }
            if fields.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                for (k, v) in fields {
                    n.fields.insert(k, v);
                }
                if !sess.graph.dirty_nodes.contains(&node_id) {
                    sess.graph.dirty_nodes.push(node_id);
                }
            }
        }

        MatrixCommand::ToggleBypass { node_id } => {
            if sess.graph.node(node_id).is_none() {
                return Err(format!("node {node_id} not found"));
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                if !matches!(n.node_type.as_str(), "tap" | "in" | "container") {
                    n.bypassed = !n.bypassed;
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetBypass { node_ids, bypassed } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.into_iter().collect();
            let any_change = sess.graph.nodes.iter().any(|n| {
                nset.contains(&n.id)
                    && !matches!(n.node_type.as_str(), "tap" | "in" | "container")
                    && n.bypassed != bypassed
            });
            if !any_change {
                return Ok(());
            }
            sess.push_undo();
            for n in &mut sess.graph.nodes {
                if nset.contains(&n.id)
                    && !matches!(n.node_type.as_str(), "tap" | "in" | "container")
                {
                    n.bypassed = bypassed;
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetGate { node_id } => {
            let next = match node_id {
                Some(nid) if sess.graph.gate_node_id == Some(nid) => None,
                Some(nid)
                    if sess
                        .graph
                        .node(nid)
                        .map(|n| !matches!(n.node_type.as_str(), "in" | "container"))
                        .unwrap_or(false) =>
                {
                    Some(nid)
                }
                _ => None,
            };
            if sess.graph.gate_node_id != next {
                sess.push_undo();
                sess.graph.gate_node_id = next;
            }
        }

        MatrixCommand::RunInMatrix { force } => {
            let active_set = sess
                .graph
                .gate_node_id
                .map(|gid| sess.graph.ancestors_of(gid));
            let mut risky: Vec<String> = Vec::new();
            for n in &sess.graph.nodes {
                if n.bypassed {
                    continue;
                }
                if let Some(ref set) = active_set {
                    if !set.contains(&n.id) {
                        continue;
                    }
                }
                if let Some(r) = reg.get(&n.node_type) {
                    let is_pure_script = (n.node_type == "script" || n.node_type == "block")
                        && n.fields
                            .get("pure_override")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                    if !is_pure_script
                        && matches!(r.spec.effect, NodeEffect::Changes | NodeEffect::Interactive)
                    {
                        risky.push(r.spec.name.clone());
                    }
                }
            }
            if !risky.is_empty() && !force {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!(
                        "Writes disk ({}) — click 'Confirm Run' to execute in Matrix.",
                        risky.join(", ")
                    ),
                    node_id: None,
                    help: Some("Safety check for mutating nodes".into()),
                });
                return Ok(());
            }
            let bash = if let Some(gid) = sess.graph.gate_node_id {
                sess.graph.emit_bash_up_to(gid, reg)
            } else {
                fold_full_bash(sess, reg)
            };
            let has_out_sink = sess.graph.nodes.iter().any(|n| n.node_type == "out");
            let stdin_spool = if sess.mode == SessionMode::Container {
                sess.spool_path.as_deref()
            } else {
                None
            };
            let res = run_full_graph_in_matrix(
                &bash,
                &sess.cwd,
                sess.last_run.as_ref(),
                sess.rev + 1,
                sess.data_rev + 1,
                has_out_sink,
                stdin_spool,
            );
            sess.last_run = Some(res);
        }

        MatrixCommand::SplitScript { node_id } => {
            let Some(n) = sess.graph.node(node_id).cloned() else {
                return Err(format!("node {node_id} not found"));
            };
            let code = if n.node_type == "script" || n.node_type == "block" {
                n.fields
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else if n.node_type == "command" {
                n.fields
                    .get("raw")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                return Err("only Script / Command / Block nodes can be split".into());
            };
            let block_spool = if n.node_type == "block" {
                n.fields
                    .get("spool_path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            } else {
                None
            };
            let sub = split_script_one_level(&code, reg, n.gx, n.gy)?;
            if sub.nodes.is_empty() {
                return Err("nothing to split".into());
            }
            sess.push_undo();
            let incoming: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == node_id)
                .cloned()
                .collect();
            let outgoing: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.from_node == node_id)
                .cloned()
                .collect();
            sess.graph.nodes.retain(|x| x.id != node_id);
            sess.graph
                .wires
                .retain(|w| w.from_node != node_id && w.to_node != node_id);

            let mut id_map = HashMap::new();
            let mut first_new = None;
            let mut last_new = None;
            for sn in sub.nodes {
                let old = sn.id;
                let nid = sess.graph.alloc_node_id();
                if first_new.is_none() {
                    first_new = Some(nid);
                }
                last_new = Some(nid);
                id_map.insert(old, nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: sn.node_type,
                    gx: sn.gx,
                    gy: sn.gy,
                    gw: sn.gw,
                    gh: sn.gh,
                    fields: sn.fields,
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
            }
            for sw in sub.wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&sw.from_node), id_map.get(&sw.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: f,
                        from_port: sw.from_port,
                        to_node: t,
                        to_port: sw.to_port,
                        kind: sw.kind,
                        role: sw.role,
                    });
                }
            }
            if let Some(first_id) = first_new {
                for iw in incoming {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        to_node: first_id,
                        ..iw
                    });
                }
            }
            if let Some(last_id) = last_new {
                for ow in outgoing {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: last_id,
                        ..ow
                    });
                }
                if sess.pinned_node_id == Some(node_id) {
                    sess.pinned_node_id = Some(last_id);
                } else if sess.spool_path.is_none() {
                    if let Some(sp) = block_spool {
                        sess.spool_path = Some(sp);
                        sess.pinned_node_id = Some(last_id);
                    }
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::CollapseToScript { node_ids } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.iter().copied().collect();
            let mut sub = GraphState::new();
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            for n in &sess.graph.nodes {
                if nset.contains(&n.id) && n.node_type != "container" {
                    min_x = min_x.min(n.gx);
                    min_y = min_y.min(n.gy);
                    sub.nodes.push(n.clone());
                }
            }
            if sub.nodes.is_empty() {
                return Ok(());
            }
            let sub_ids: HashSet<u32> = sub.nodes.iter().map(|n| n.id).collect();
            for w in &sess.graph.wires {
                if sub_ids.contains(&w.from_node) && sub_ids.contains(&w.to_node) {
                    sub.wires.push(w.clone());
                }
            }
            sub.dirty_topology = true;
            let combined_bash = sub.emit_bash(reg);

            sess.push_undo();
            let ext_in: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| !sub_ids.contains(&w.from_node) && sub_ids.contains(&w.to_node))
                .cloned()
                .collect();
            let ext_out: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| sub_ids.contains(&w.from_node) && !sub_ids.contains(&w.to_node))
                .cloned()
                .collect();

            sess.graph.nodes.retain(|n| !sub_ids.contains(&n.id));
            sess.graph
                .wires
                .retain(|w| !sub_ids.contains(&w.from_node) && !sub_ids.contains(&w.to_node));

            let sid = sess.graph.alloc_node_id();
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), Value::String(combined_bash));
            sess.graph.nodes.push(GraphNode {
                id: sid,
                node_type: "script".into(),
                gx: min_x.clamp(-10000, 10000),
                gy: min_y.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields,
                span: None,
                bypassed: false,
                ..Default::default()
            });
            for iw in ext_in {
                let wid = sess.graph.alloc_wire_id();
                sess.graph.wires.push(GraphWire {
                    id: wid,
                    to_node: sid,
                    to_port: "in".into(),
                    ..iw
                });
            }
            for ow in ext_out {
                let wid = sess.graph.alloc_wire_id();
                sess.graph.wires.push(GraphWire {
                    id: wid,
                    from_node: sid,
                    from_port: "out".into(),
                    ..ow
                });
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::ParseBashLine { text, commit } => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            let (append_pipe, snippet) = if let Some(rest) = trimmed.strip_prefix('|') {
                (true, rest.trim())
            } else {
                (false, trimmed)
            };
            let parsed = match parse_bash_to_graph(snippet, reg, false) {
                Ok(g) => g,
                Err(e) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: e,
                        node_id: None,
                        help: Some("Fix bash syntax or finish typing the command".into()),
                    });
                    return Ok(());
                }
            };
            if !commit || parsed.nodes.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let tail = sess
                .graph
                .nodes
                .iter()
                .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap"))
                .max_by_key(|n| (n.gx, n.id))
                .cloned();
            let (base_x, base_y) = if append_pipe {
                tail.as_ref().map(|t| (t.gx + 20, t.gy)).unwrap_or((2, 2))
            } else {
                let max_y = sess
                    .graph
                    .nodes
                    .iter()
                    .map(|n| n.gy)
                    .max()
                    .map(|y| y + 12)
                    .unwrap_or(2);
                (2, max_y)
            };

            let mut id_map = HashMap::new();
            let mut first_new = None;
            let mut added_ids = Vec::new();
            for pn in parsed.nodes {
                let old = pn.id;
                let nid = sess.graph.alloc_node_id();
                if first_new.is_none() {
                    first_new = Some(nid);
                }
                id_map.insert(old, nid);
                added_ids.push(nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: pn.node_type,
                    gx: pn.gx - 2 + base_x,
                    gy: pn.gy - 2 + base_y,
                    gw: pn.gw,
                    gh: pn.gh,
                    fields: pn.fields,
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
            }
            for pw in parsed.wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&pw.from_node), id_map.get(&pw.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: f,
                        from_port: pw.from_port,
                        to_node: t,
                        to_port: pw.to_port,
                        kind: pw.kind,
                        role: pw.role,
                    });
                }
            }
            if append_pipe {
                if let (Some(t), Some(first_id)) = (tail, first_new) {
                    add_wire_checked(&mut sess.graph, t.id, "out", first_id, "in", reg, problems);
                }
            }
            resolve_collisions(&mut sess.graph, &added_ids, reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SaveAsNode {
            node_ids,
            script_node_id,
            name,
            family,
            project_only,
        } => {
            let slug = sanitize_slug(&name, "custom-node");
            let fam = family.unwrap_or_else(crate::nodes::default_unlocked_category);
            let (bash_body, effect_str) = if let Some(sid) = script_node_id {
                let n = sess.graph.node(sid).ok_or("script node not found")?;
                let code = n
                    .fields
                    .get("code")
                    .or_else(|| n.fields.get("raw"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let is_pure = n
                    .fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                (code, if is_pure { "pure" } else { "unknown" })
            } else {
                let nset: HashSet<u32> = node_ids.iter().copied().collect();
                let mut sub = GraphState::new();
                let mut all_pure = true;
                for n in &sess.graph.nodes {
                    if nset.contains(&n.id) {
                        if reg.get(&n.node_type).map(|r| r.spec.effect) != Some(NodeEffect::Pure) {
                            all_pure = false;
                        }
                        sub.nodes.push(n.clone());
                    }
                }
                for w in &sess.graph.wires {
                    if nset.contains(&w.from_node) && nset.contains(&w.to_node) {
                        sub.wires.push(w.clone());
                    }
                }
                sub.dirty_topology = true;
                (
                    sub.emit_bash(reg),
                    if all_pure && !sub.nodes.is_empty() {
                        "pure"
                    } else {
                        "unknown"
                    },
                )
            };
            if bash_body.trim().is_empty() {
                return Err("cannot save empty bash as a node".into());
            }
            let (raw_kdl, raw_sh, raw_md) =
                render_saved_bundle(&slug, &name, &fam, effect_str, &bash_body);
            write_user_node_bundle(
                &raw_kdl,
                &raw_sh,
                Some(&raw_md),
                Some(&sess.cwd),
                project_only,
            )?;
            *reg = NodeRegistry::load(Some(&sess.cwd));
        }

        MatrixCommand::SaveNodeBundle {
            node_type,
            kdl_source,
            run_sh,
            readme_md,
            project_only,
        } => {
            let canon_target = canonical_node_type(&node_type);
            let err_node_id = sess
                .graph
                .nodes
                .iter()
                .find(|n| n.node_type == canon_target)
                .map(|n| n.id);
            let existing_readme = if readme_md.is_none() {
                reg.get(canon_target)
                    .filter(|r| r.has_custom_readme)
                    .map(|r| r.readme_md.clone())
            } else {
                None
            };
            let effective_readme = readme_md.as_deref().or(existing_readme.as_deref());
            match write_user_node_bundle(
                &kdl_source,
                &run_sh,
                effective_readme,
                Some(&sess.cwd),
                project_only,
            ) {
                Ok((spec, _dir)) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    let defs = reg.default_fields(&spec.id);
                    for n in &mut sess.graph.nodes {
                        if n.node_type == spec.id {
                            for (k, v) in &defs {
                                n.fields.entry(k.clone()).or_insert_with(|| v.clone());
                            }
                        }
                    }
                    sess.graph.dirty_topology = true;
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: err_node_id,
                        help: Some(
                            "Fix the node.kdl or run.sh syntax and save again — previous valid card kept intact".into(),
                        ),
                    });
                }
            }
        }

        MatrixCommand::ReloadNodeBundles => {
            *reg = NodeRegistry::load(Some(&sess.cwd));
            reg.validate_and_refresh_bundles();
            for n in &mut sess.graph.nodes {
                let defs = reg.default_fields(&n.node_type);
                for (k, v) in defs {
                    n.fields.entry(k).or_insert(v);
                }
            }
        }

        MatrixCommand::ImportNodeFolder {
            folder_path,
            gx,
            gy,
        } => match import_node_folder(&folder_path, Some(&sess.cwd)) {
            Ok((spec, _dir)) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
                sess.push_undo();
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: spec.id.clone(),
                    gx: gx.clamp(-10000, 10000),
                    gy: gy.clamp(-10000, 10000),
                    gw: None,
                    gh: None,
                    fields: reg.default_fields(&spec.id),
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                resolve_collisions(&mut sess.graph, &[nid], reg);
                sess.graph.dirty_topology = true;
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Drop a folder containing both node.kdl and run.sh".into()),
                });
            }
        },

        MatrixCommand::MoveNodeToCategory {
            node_type,
            target_category,
        } => match move_node_to_category(&node_type, &target_category, Some(&sess.cwd), reg) {
            Ok(_id) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Right-click a category to lock or unlock it".into()),
                });
            }
        },

        MatrixCommand::CopyNodeToCategory {
            node_id,
            target_category,
        } => {
            let Some(src_node) = sess.graph.node(node_id).cloned() else {
                return Err(format!("node {node_id} not found"));
            };
            if matches!(src_node.node_type.as_str(), "container" | "block" | "script" | "command") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Use 'Save as Node' for raw script/block nodes".into(),
                    node_id: Some(node_id),
                    help: None,
                });
                return Ok(());
            }
            match copy_node_to_category(
                &src_node.node_type,
                &target_category,
                Some(&sess.cwd),
                reg,
            ) {
                Ok(_) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: msg,
                        node_id: Some(node_id),
                        help: Some("Drop onto an unlocked category to save a copy".into()),
                    });
                }
            }
        }

        MatrixCommand::ResetFactoryNode { node_type } => {
            match reset_factory_node(&node_type, Some(&sess.cwd)) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only built-in nodes support Reset to Default".into()),
                    });
                }
            }
        }

        MatrixCommand::DeleteUserNode { node_type } => {
            match delete_user_node(&node_type, Some(&sess.cwd), reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only custom nodes in unlocked categories can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::DeleteBrokenBundle { folder } => {
            match delete_broken_bundle(&folder, reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only broken folders inside ~/.config/matrix/nodes/ can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::CreateCategory { name } => {
            if let Err(msg) = create_custom_category(&name) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Choose a unique non-reserved category name".into()),
                });
            }
        }

        MatrixCommand::RenameCategory { id, name } => {
            if let Err(msg) = rename_custom_category(&id, &name) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Only custom categories can be renamed".into()),
                });
            }
        }

        MatrixCommand::DeleteCategory { id, delete_nodes } => {
            match delete_custom_category(&id, delete_nodes, Some(&sess.cwd), reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only custom categories can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::ToggleCategoryLock { id, locked } => {
            if let Err(msg) = toggle_category_lock(&id, locked) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: None,
                });
            }
        }

        MatrixCommand::SwapMatchedNode { node_id, target_type } => {
            let target_canon = canonical_node_type(&target_type).to_string();
            if reg.get(&target_canon).is_none() {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Unknown target node type '{target_type}'"),
                    node_id: Some(node_id),
                    help: None,
                });
            } else if let Some(idx) = sess.graph.nodes.iter().position(|n| n.id == node_id) {
                let raw_cmd = sess.graph.nodes[idx]
                    .raw_cmd
                    .clone()
                    .unwrap_or_else(|| {
                        let cur = &sess.graph.nodes[idx];
                        reg.render_bash(&cur.node_type, &cur.fields, &HashMap::new())
                    });
                let new_fields = crate::shfmt::reparse_single_command_as(&raw_cmd, &target_canon, &reg)
                    .unwrap_or_else(|| reg.default_fields(&target_canon));
                sess.push_undo();
                {
                    let n = &mut sess.graph.nodes[idx];
                    n.node_type = target_canon.clone();
                    n.fields = new_fields;
                    n.gw = None;
                    n.gh = None;
                    if n.raw_cmd.is_none() {
                        n.raw_cmd = Some(raw_cmd);
                    }
                    // Preserve `alt_matches` so user can keep toggling between tied candidates + script!
                    if !n.alt_matches.contains(&target_canon) && target_canon != "script" {
                        n.alt_matches.push(target_canon.clone());
                    }
                }
                // Keep all incoming/outgoing wires whose port IDs exist on the swapped node
                if let Some(target_reg) = reg.get(&target_canon) {
                    let valid_in: HashSet<String> = target_reg
                        .spec
                        .ports
                        .inputs
                        .iter()
                        .map(|p| p.id.clone())
                        .chain(
                            target_reg
                                .spec
                                .ui
                                .controls
                                .iter()
                                .filter(|c| c.port)
                                .map(|c| format!("arg:{}", c.field)),
                        )
                        .collect();
                    let valid_out: HashSet<String> = target_reg
                        .spec
                        .ports
                        .outputs
                        .iter()
                        .map(|p| p.id.clone())
                        .collect();
                    sess.graph.wires.retain(|w| {
                        if w.to_node == node_id && !valid_in.contains(&w.to_port) {
                            return false;
                        }
                        if w.from_node == node_id && !valid_out.contains(&w.from_port) {
                            return false;
                        }
                        true
                    });
                }
                sess.graph.dirty_topology = true;
                sess.rev += 1;
                sess.data_rev += 1;
            }
        }

        MatrixCommand::SetSessionCwd { cwd: raw_cwd } => {
            if sess.orig_cwd.is_empty() {
                sess.orig_cwd = sess.cwd.clone();
            }
            let trimmed = raw_cwd.trim();
            let resolved = if trimmed.is_empty() {
                sess.orig_cwd.clone()
            } else {
                let expanded = if trimmed == "~" {
                    std::env::var("HOME").unwrap_or_else(|_| trimmed.to_string())
                } else if let Some(rest) = trimmed.strip_prefix("~/") {
                    if let Ok(home) = std::env::var("HOME") {
                        format!("{home}/{rest}")
                    } else {
                        trimmed.to_string()
                    }
                } else if trimmed.starts_with('/') {
                    trimmed.to_string()
                } else {
                    std::path::Path::new(&sess.cwd)
                        .join(trimmed)
                        .to_string_lossy()
                        .to_string()
                };
                match std::fs::canonicalize(&expanded) {
                    Ok(p) => p.to_string_lossy().to_string(),
                    Err(_) => expanded,
                }
            };
            let p_raw = std::path::Path::new(&resolved);
            let final_dir = if p_raw.is_file() {
                p_raw
                    .parent()
                    .map(|pp| pp.to_string_lossy().to_string())
                    .unwrap_or_else(|| resolved.clone())
            } else {
                resolved.clone()
            };
            let p = std::path::Path::new(&final_dir);
            if !p.is_dir() {
                let in_id = sess.graph.nodes.iter().find(|n| n.node_type == "in").map(|n| n.id);
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Directory not found: {resolved}"),
                    node_id: in_id,
                    help: Some("Enter an existing folder path or drop a folder from the Files sidebar".into()),
                });
            } else if final_dir != sess.cwd {
                sess.cwd = final_dir;
                sess.rev += 1;
                sess.data_rev += 1;
            }
        }

        MatrixCommand::ToggleBreakpoint { node_id } => {
            let Some(n) = sess.graph.node(node_id) else {
                return Err(format!("node {node_id} not found"));
            };
            if matches!(n.node_type.as_str(), "in" | "out" | "tap" | "container") {
                return Ok(());
            }
            if let Some(pos) = sess.graph.breakpoints.iter().position(|&id| id == node_id) {
                sess.graph.breakpoints.remove(pos);
            } else {
                sess.graph.breakpoints.push(node_id);
                sess.graph.breakpoints.sort_unstable();
                sess.graph.breakpoints.dedup();
            }
        }

        MatrixCommand::DebugReset => {
            sess.clear_debug();
        }

        MatrixCommand::DebugStep => {
            let restart = sess
                .debug
                .as_ref()
                .map(|d| !d.active || d.order.is_empty() || d.completed.len() >= d.order.len())
                .unwrap_or(true);
            if restart {
                sess.clear_debug();
                let order = compute_step_order(&sess.graph, reg);
                if order.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: "Nothing to step — add or wire a node into OUT first.".into(),
                        node_id: None,
                        help: None,
                    });
                    return Ok(());
                }
                sess.debug = Some(DebugSessionState {
                    active: true,
                    order,
                    completed: HashMap::new(),
                    paused_at_breakpoint: false,
                    paused_node_id: None,
                    pending_interactive: None,
                });
            }
            let ctx_vars = sess.active_context_vars();
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.clone())
            } else {
                (None, None)
            };
            let next_id = sess
                .debug
                .as_ref()
                .and_then(|d| d.order.iter().copied().find(|id| !d.completed.contains_key(id)));
            let Some(nid) = next_id else {
                return Ok(());
            };
            let completed_snap = sess
                .debug
                .as_ref()
                .map(|d| d.completed.clone())
                .unwrap_or_default();
            let outcome = run_single_debug_node(
                &sess.session_id,
                nid,
                &sess.graph,
                reg,
                &sess.cwd,
                &completed_snap,
                pin_id,
                sp_path.as_deref(),
                &ctx_vars,
            )?;
            let mut all_done = false;
            if let Some(dbg) = sess.debug.as_mut() {
                dbg.paused_at_breakpoint = false;
                match outcome {
                    DebugStepOutcome::Completed(rec) => {
                        dbg.pending_interactive = None;
                        dbg.completed.insert(nid, rec);
                        let upcoming = dbg
                            .order
                            .iter()
                            .copied()
                            .find(|id| !dbg.completed.contains_key(id));
                        dbg.paused_node_id = upcoming;
                        if let Some(up_id) = upcoming {
                            if sess.graph.breakpoints.contains(&up_id) {
                                dbg.paused_at_breakpoint = true;
                            }
                        } else {
                            all_done = true;
                        }
                    }
                    DebugStepOutcome::NeedsInteractive(spec) => {
                        dbg.paused_node_id = Some(nid);
                        dbg.pending_interactive = Some(spec);
                    }
                }
            }
            if all_done {
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
                    sess.last_run = Some(synthesize_debug_run_result(
                        dbg,
                        &sess.graph,
                        &bash,
                        sess.last_run.as_ref(),
                        sess.rev + 1,
                        sess.data_rev,
                        pin_id,
                        sp_path.as_deref(),
                    ));
                }
            }
        }

        MatrixCommand::DebugContinue => {
            let restart = sess
                .debug
                .as_ref()
                .map(|d| !d.active || d.order.is_empty() || d.completed.len() >= d.order.len())
                .unwrap_or(true);
            let mut resumed_bp_id: Option<u32> = None;
            if restart {
                sess.clear_debug();
                let order = compute_step_order(&sess.graph, reg);
                if order.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: "Nothing to run — add or wire a node into OUT first.".into(),
                        node_id: None,
                        help: None,
                    });
                    return Ok(());
                }
                sess.debug = Some(DebugSessionState {
                    active: true,
                    order,
                    completed: HashMap::new(),
                    paused_at_breakpoint: false,
                    paused_node_id: None,
                    pending_interactive: None,
                });
            } else if let Some(ref dbg) = sess.debug {
                if dbg.paused_at_breakpoint {
                    resumed_bp_id = dbg.paused_node_id;
                }
            }

            let ctx_vars = sess.active_context_vars();
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.clone())
            } else {
                (None, None)
            };

            let max_steps = sess
                .debug
                .as_ref()
                .map(|d| d.order.len())
                .unwrap_or(0)
                .min(128);
            let mut all_done = false;
            for _ in 0..=max_steps {
                let next_id = sess
                    .debug
                    .as_ref()
                    .and_then(|d| d.order.iter().copied().find(|id| !d.completed.contains_key(id)));
                let Some(nid) = next_id else {
                    all_done = true;
                    break;
                };
                // Pause RIGHT BEFORE an active breakpoint (unless we were already paused on it and just resumed!).
                if sess.graph.breakpoints.contains(&nid) && resumed_bp_id != Some(nid) {
                    if let Some(dbg) = sess.debug.as_mut() {
                        dbg.paused_at_breakpoint = true;
                        dbg.paused_node_id = Some(nid);
                        dbg.pending_interactive = None;
                    }
                    break;
                }
                // Consume the single-resume allowance once we step past `resumed_bp_id`.
                if resumed_bp_id == Some(nid) {
                    resumed_bp_id = None;
                }
                let completed_snap = sess
                    .debug
                    .as_ref()
                    .map(|d| d.completed.clone())
                    .unwrap_or_default();
                let outcome = run_single_debug_node(
                    &sess.session_id,
                    nid,
                    &sess.graph,
                    reg,
                    &sess.cwd,
                    &completed_snap,
                    pin_id,
                    sp_path.as_deref(),
                    &ctx_vars,
                )?;
                match outcome {
                    DebugStepOutcome::Completed(rec) => {
                        if let Some(dbg) = sess.debug.as_mut() {
                            dbg.paused_at_breakpoint = false;
                            dbg.pending_interactive = None;
                            dbg.completed.insert(nid, rec);
                            dbg.paused_node_id = dbg
                                .order
                                .iter()
                                .copied()
                                .find(|id| !dbg.completed.contains_key(id));
                        }
                    }
                    DebugStepOutcome::NeedsInteractive(spec) => {
                        if let Some(dbg) = sess.debug.as_mut() {
                            dbg.paused_at_breakpoint = false;
                            dbg.paused_node_id = Some(nid);
                            dbg.pending_interactive = Some(spec);
                        }
                        break;
                    }
                }
            }
            if all_done {
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
                    sess.last_run = Some(synthesize_debug_run_result(
                        dbg,
                        &sess.graph,
                        &bash,
                        sess.last_run.as_ref(),
                        sess.rev + 1,
                        sess.data_rev,
                        pin_id,
                        sp_path.as_deref(),
                    ));
                }
            }
        }

        MatrixCommand::RecordDebugStepResult {
            node_id,
            stdout_file,
            stderr_file,
            exit_code,
            duration_ms,
        } => {
            if sess.debug.is_none() {
                let order = compute_step_order(&sess.graph, reg);
                sess.debug = Some(DebugSessionState {
                    active: true,
                    order,
                    completed: HashMap::new(),
                    paused_at_breakpoint: false,
                    paused_node_id: None,
                    pending_interactive: None,
                });
            }
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.clone())
            } else {
                (None, None)
            };
            // Clean up any temporary `.in` file prepared for this interactive step.
            if let Some(ref dbg) = sess.debug {
                if let Some(ref pi) = dbg.pending_interactive {
                    if let Some(ref f) = pi.stdin_file {
                        let p = std::path::PathBuf::from(f);
                        if p.starts_with(sessions_dir()) {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                }
            }
            let completed_snap = sess
                .debug
                .as_ref()
                .map(|d| d.completed.clone())
                .unwrap_or_default();
            let rec = record_interactive_debug_step(
                &sess.session_id,
                node_id,
                &sess.graph,
                reg,
                &completed_snap,
                pin_id,
                sp_path.as_deref(),
                &stdout_file,
                &stderr_file,
                exit_code,
                duration_ms,
            );
            let mut all_done = false;
            if let Some(dbg) = sess.debug.as_mut() {
                dbg.active = true;
                dbg.pending_interactive = None;
                dbg.paused_at_breakpoint = false;
                dbg.completed.insert(node_id, rec);
                let upcoming = dbg
                    .order
                    .iter()
                    .copied()
                    .find(|id| !dbg.completed.contains_key(id));
                dbg.paused_node_id = upcoming;
                if let Some(up_id) = upcoming {
                    if sess.graph.breakpoints.contains(&up_id) {
                        dbg.paused_at_breakpoint = true;
                    }
                } else {
                    all_done = true;
                }
            }
            if all_done {
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
                    sess.last_run = Some(synthesize_debug_run_result(
                        dbg,
                        &sess.graph,
                        &bash,
                        sess.last_run.as_ref(),
                        sess.rev + 1,
                        sess.data_rev,
                        pin_id,
                        sp_path.as_deref(),
                    ));
                }
            }
        }

        MatrixCommand::RecordRunResult {
            cmd,
            stdout_file,
            stderr_file,
            exit_code,
            duration_ms,
        } => {
            let res = build_run_result_from_files(
                &cmd,
                &stdout_file,
                &stderr_file,
                exit_code,
                duration_ms,
                sess.last_run.as_ref(),
                sess.rev + 1,
                sess.data_rev,
            );
            sess.last_run = Some(res);
        }

        MatrixCommand::Undo => {
            if let Some(prev) = sess.undo.pop() {
                sess.redo.push(sess.graph.clone());
                sess.graph = prev;
            }
        }

        MatrixCommand::Redo => {
            if let Some(next) = sess.redo.pop() {
                sess.undo.push(sess.graph.clone());
                sess.graph = next;
            }
        }

        MatrixCommand::DiveSubGrid { node_id, .. } => {
            if sess.subgrid_stack.len() >= MAX_SUBGRID_DEPTH {
                return Err(format!(
                    "max Sub-Grid nesting depth ({MAX_SUBGRID_DEPTH}) reached"
                ));
            }
            let node = sess
                .graph
                .node(node_id)
                .cloned()
                .ok_or_else(|| format!("node {node_id} not found"))?;
            if !can_dive_node_type(&node.node_type) {
                return Err(format!(
                    "node '{}' cannot be opened as a Sub-Grid",
                    node.node_type
                ));
            }

            let body_text = node
                .fields
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let inner_graph = parse_subgrid_lane_body(body_text, reg, problems);
            let label = subgrid_label(&node);

            let parent_graph = std::mem::replace(&mut sess.graph, inner_graph);
            let parent_undo = std::mem::take(&mut sess.undo);
            let parent_redo = std::mem::take(&mut sess.redo);
            sess.subgrid_stack.push(SubGridFrame {
                parent_graph,
                parent_undo,
                parent_redo,
                parent_node_id: node_id,
                parent_node_type: node.node_type,
                label,
                lane: "code".to_string(),
                extra_vars: Vec::new(),
                pre_edit_parent: None,
            });
        }

        MatrixCommand::ExitSubGrid { to_depth } => {
            if sess.subgrid_stack.is_empty() {
                return Ok(());
            }
            let target = to_depth
                .unwrap_or_else(|| sess.subgrid_stack.len().saturating_sub(1))
                .min(sess.subgrid_stack.len());
            while sess.subgrid_stack.len() > target {
                let Some(mut frame) = sess.subgrid_stack.pop() else {
                    break;
                };
                let had_lane_edit = frame.pre_edit_parent.is_some();
                let before_parent = frame
                    .pre_edit_parent
                    .take()
                    .unwrap_or_else(|| frame.parent_graph.clone());
                let changed = fold_into_parent(
                    &mut frame.parent_graph,
                    frame.parent_node_id,
                    &sess.graph,
                    reg,
                );
                sess.graph = frame.parent_graph;
                sess.undo = frame.parent_undo;
                sess.redo = frame.parent_redo;
                if changed || had_lane_edit {
                    sess.undo.push(before_parent);
                    if sess.undo.len() > crate::session::MAX_UNDO {
                        let excess = sess.undo.len() - crate::session::MAX_UNDO;
                        sess.undo.drain(0..excess);
                    }
                    sess.redo.clear();
                }
            }
        }

        MatrixCommand::WriteScratch { name } => {
            let bash = fold_full_bash(sess, reg);
            let hint = match name {
                Some(ref n) if !n.trim().is_empty() => n.clone(),
                _ => scratch_stem(sess),
            };
            sess.scratch = Some(write_scratch_script(&hint, &bash)?);
        }

        MatrixCommand::OpenSession { .. }
        | MatrixCommand::CloseSession
        | MatrixCommand::MaterializeNodeBundle { .. } => {}
    }
    Ok(())
}

fn node_type_default_size(node_type: &str, reg: &NodeRegistry) -> (i32, i32) {
    if let Some(r) = reg.get(node_type) {
        return crate::nodes::compute_default_grid_size(&r.spec);
    }
    match canonical_node_type(node_type) {
        "tap" => (22, 12),
        "script" | "block" => (18, 10),
        _ => (16, 8),
    }
}

fn node_grid_size(node: &GraphNode, reg: &NodeRegistry) -> (i32, i32) {
    let (def_w, def_h) = node_type_default_size(&node.node_type, reg);
    (
        round_even_clamp(node.gw.unwrap_or(def_w), 14, 48),
        round_even_clamp(node.gh.unwrap_or(def_h), 8, 42),
    )
}

/// Zero-padding auto-push overlap prevention:
/// - Allows flush 4-side placement (`pad = 0`)
/// - Protects locked `"container"` nodes as immovable anchors
/// - Uses deterministic spatial `(gx, gy, id)` order (never arbitrary node IDs)
/// - Shallow vertical skim (`ov_y <= 2 && ov_x >= 3`) pushes vertically to preserve horizontal chains
fn resolve_collisions(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let mut anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
    for n in &graph.nodes {
        if n.node_type == "container" {
            anchors.insert(n.id);
        }
    }
    for _iter in 0..48 {
        let mut pushed_any = false;
        let len = graph.nodes.len();
        for i in 0..len {
            let (aid, ax, ay, aw, ah) = {
                let a = &graph.nodes[i];
                let (w, h) = node_grid_size(a, reg);
                (a.id, a.gx, a.gy, w, h)
            };
            for j in 0..len {
                if i == j {
                    continue;
                }
                let (bid, bx, by, bw, bh) = {
                    let b = &graph.nodes[j];
                    let (w, h) = node_grid_size(b, reg);
                    (b.id, b.gx, b.gy, w, h)
                };
                if anchors.contains(&bid) {
                    continue;
                }
                if !anchors.contains(&aid) && (ax, ay, aid) > (bx, by, bid) {
                    continue;
                }
                let overlap_x = ax < bx + bw && ax + aw > bx;
                let overlap_y = ay < by + bh && ay + ah > by;
                if overlap_x && overlap_y {
                    let ov_x = (ax + aw).min(bx + bw) - ax.max(bx);
                    let ov_y = (ay + ah).min(by + bh) - ay.max(by);
                    let push_right = (ax + aw) - bx;
                    let push_left = (bx + bw) - ax;
                    let push_down = (ay + ah) - by;
                    let push_up = (by + bh) - ay;
                    if ov_y <= 2 && ov_x >= 3 {
                        if push_down <= push_up {
                            graph.nodes[j].gy = (ay + ah).clamp(-10000, 10000);
                        } else {
                            graph.nodes[j].gy = (ay - bh).clamp(-10000, 10000);
                        }
                    } else {
                        let min_x = push_right.min(push_left);
                        let min_y = push_down.min(push_up);
                        if min_x <= min_y + 4 {
                            if push_right <= push_left {
                                graph.nodes[j].gx = (ax + aw).clamp(-10000, 10000);
                            } else {
                                graph.nodes[j].gx = (ax - bw).clamp(-10000, 10000);
                            }
                        } else if push_down <= push_up {
                            graph.nodes[j].gy = (ay + ah).clamp(-10000, 10000);
                        } else {
                            graph.nodes[j].gy = (ay - bh).clamp(-10000, 10000);
                        }
                    }
                    pushed_any = true;
                }
            }
        }
        if !pushed_any {
            break;
        }
    }
}

/// 1D rightward collision solver for flush horizontal docking:
/// keeps anchored modules + locked `container` fixed and slides colliding downstream neighbors right.
fn resolve_collisions_rightward(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let mut anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
    for n in &graph.nodes {
        if n.node_type == "container" {
            anchors.insert(n.id);
        }
    }
    for _iter in 0..48 {
        let mut pushed_any = false;
        let len = graph.nodes.len();
        for i in 0..len {
            let (aid, ax, ay, aw, ah) = {
                let a = &graph.nodes[i];
                let (w, h) = node_grid_size(a, reg);
                (a.id, a.gx, a.gy, w, h)
            };
            for j in 0..len {
                if i == j {
                    continue;
                }
                let (bid, bx, by, bw, bh) = {
                    let b = &graph.nodes[j];
                    let (w, h) = node_grid_size(b, reg);
                    (b.id, b.gx, b.gy, w, h)
                };
                if anchors.contains(&bid) {
                    continue;
                }
                if !anchors.contains(&aid) && (ax, ay, aid) > (bx, by, bid) {
                    continue;
                }
                let overlap_x = ax < bx + bw && ax + aw > bx;
                let overlap_y = ay < by + bh && ay + ah > by;
                if overlap_x && overlap_y {
                    let next_x = (ax + aw).clamp(-10000, 10000);
                    if graph.nodes[j].gx != next_x {
                        graph.nodes[j].gx = next_x;
                        pushed_any = true;
                    }
                }
            }
        }
        if !pushed_any {
            break;
        }
    }
}

/// Auto-wire compatibility on flush drop (NEVER auto-wires `stderr -> stream` or `stream -> stderr`!).
fn auto_wire_compatible(out_kind: PortKind, in_kind: PortKind) -> bool {
    if matches!(out_kind, PortKind::Stderr) && !matches!(in_kind, PortKind::Stderr | PortKind::Any)
    {
        return false;
    }
    if matches!(in_kind, PortKind::Stderr) && !matches!(out_kind, PortKind::Stderr | PortKind::Any)
    {
        return false;
    }
    port_kinds_compatible(out_kind, in_kind)
}

fn port_kinds_compatible(out_kind: PortKind, in_kind: PortKind) -> bool {
    if matches!(out_kind, PortKind::Any) || matches!(in_kind, PortKind::Any) {
        return true;
    }
    if out_kind == in_kind {
        return true;
    }
    matches!(
        (out_kind, in_kind),
        (PortKind::Stream, PortKind::Value | PortKind::List | PortKind::Stderr)
            | (PortKind::Value, PortKind::Stream)
            | (PortKind::Status, PortKind::Trigger)
            | (PortKind::Stderr, PortKind::Stream)
    )
}

fn port_pair_priority(out_kind: PortKind, in_kind: PortKind, out_id: &str, in_id: &str) -> i32 {
    let base = match (out_kind, in_kind) {
        (PortKind::Stream, PortKind::Stream)
        | (PortKind::Stream, PortKind::Any)
        | (PortKind::Any, PortKind::Stream) => 100,
        (PortKind::Value, PortKind::Value)
        | (PortKind::List, PortKind::List)
        | (PortKind::Value, PortKind::Any)
        | (PortKind::List, PortKind::Any) => 85,
        (PortKind::Stream, PortKind::Value | PortKind::List)
        | (PortKind::Value, PortKind::Stream) => 70,
        (PortKind::Status, PortKind::Status | PortKind::Trigger | PortKind::Any)
        | (PortKind::Trigger, PortKind::Trigger | PortKind::Any) => 55,
        (PortKind::Stderr, PortKind::Stderr | PortKind::Any) => 40,
        (PortKind::Stderr, PortKind::Stream) | (PortKind::Stream, PortKind::Stderr) => 25,
        _ => 20,
    };
    let primary_bonus =
        if out_id == "out" { 4 } else { 0 } + if in_id == "in" || in_id == "stdout" { 4 } else { 0 };
    base + primary_bonus
}

fn node_out_ports(node_type: &str, reg: &NodeRegistry) -> Vec<(String, PortKind)> {
    let Some(r) = reg.get(node_type) else {
        return Vec::new();
    };
    r.spec
        .ports
        .outputs
        .iter()
        .map(|p| (p.id.clone(), p.kind))
        .collect()
}

fn node_in_ports(node_type: &str, reg: &NodeRegistry) -> Vec<(String, PortKind)> {
    let Some(r) = reg.get(node_type) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PortKind)> = r
        .spec
        .ports
        .inputs
        .iter()
        .map(|p| (p.id.clone(), p.kind))
        .collect();
    for c in &r.spec.ui.controls {
        if c.port {
            out.push((format!("arg:{}", c.field), PortKind::Value));
        }
    }
    out
}

fn best_compatible_in_port(
    node_type: &str,
    src_kind: PortKind,
    src_port: &str,
    reg: &NodeRegistry,
) -> Option<String> {
    node_in_ports(node_type, reg)
        .into_iter()
        .filter(|(_, k)| auto_wire_compatible(src_kind, *k))
        .max_by_key(|(id, k)| port_pair_priority(src_kind, *k, src_port, id))
        .map(|(id, _)| id)
}

fn best_compatible_out_port(
    node_type: &str,
    dst_kind: PortKind,
    dst_port: &str,
    reg: &NodeRegistry,
) -> Option<String> {
    node_out_ports(node_type, reg)
        .into_iter()
        .filter(|(_, k)| auto_wire_compatible(*k, dst_kind))
        .max_by_key(|(id, k)| port_pair_priority(*k, dst_kind, id, dst_port))
        .map(|(id, _)| id)
}

/// Parallel row-aligned multi-port auto-wire for flush docking:
/// - Pass 1: pair open compatible facing `(out, in)` ports sharing the same vertical row
///   (never cross-wiring `stderr <-> stream`).
/// - Pass 2: if Pass 1 finds 0 pairs, pick at most 1 best compatible pair.
fn find_auto_wire_pairs(
    graph: &GraphState,
    left_id: u32,
    left_type: &str,
    right_id: u32,
    right_type: &str,
    reg: &NodeRegistry,
) -> Vec<(String, String)> {
    if left_id == right_id || graph.would_cycle(left_id, right_id) {
        return Vec::new();
    }
    let outs = node_out_ports(left_type, reg);
    let ins = node_in_ports(right_type, reg);
    if outs.is_empty() || ins.is_empty() {
        return Vec::new();
    }

    let mut aligned: Vec<(String, String)> = Vec::new();
    let mut used_in: HashSet<usize> = HashSet::new();
    let out_cnt = outs.len() as f32;
    let in_cnt = ins.len() as f32;
    for (oi, (oid, ok)) in outs.iter().enumerate() {
        let oy = (oi as f32 + 0.5) / out_cnt;
        let mut best_in: Option<(i32, usize)> = None;
        for (ii, (iid, ik)) in ins.iter().enumerate() {
            if used_in.contains(&ii) {
                continue;
            }
            if !auto_wire_compatible(*ok, *ik) {
                continue;
            }
            if graph
                .wires
                .iter()
                .any(|w| w.to_node == right_id && w.to_port == *iid)
            {
                continue;
            }
            let iy = (ii as f32 + 0.5) / in_cnt;
            if (oy - iy).abs() <= 0.14 {
                let exact_bonus = if ok == ik { 50 } else { 0 };
                let score = port_pair_priority(*ok, *ik, oid, iid) + exact_bonus;
                if best_in.map(|b| score > b.0).unwrap_or(true) {
                    best_in = Some((score, ii));
                }
            }
        }
        if let Some((_, ii)) = best_in {
            used_in.insert(ii);
            aligned.push((oid.clone(), ins[ii].0.clone()));
        }
    }
    if !aligned.is_empty() {
        return aligned;
    }

    let mut best: Option<(i32, String, String)> = None;
    for (oid, ok) in &outs {
        for (iid, ik) in &ins {
            if !auto_wire_compatible(*ok, *ik) {
                continue;
            }
            if graph
                .wires
                .iter()
                .any(|w| w.to_node == right_id && w.to_port == *iid)
            {
                continue;
            }
            let exact_bonus = if ok == ik { 40 } else { 0 };
            let score = port_pair_priority(*ok, *ik, oid, iid) + exact_bonus;
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, oid.clone(), iid.clone()));
            }
        }
    }
    best.into_iter().map(|(_, o, i)| (o, i)).collect()
}

fn find_left_splice_wire(
    graph: &GraphState,
    b_id: u32,
    b_type: &str,
    target_id: u32,
    target_type: &str,
    reg: &NodeRegistry,
) -> Option<(u32, u32, String, String, String, String)> {
    let b_ins = node_in_ports(b_type, reg);
    let b_outs = node_out_ports(b_type, reg);
    let target_ins = node_in_ports(target_type, reg);
    if b_ins.is_empty() || b_outs.is_empty() {
        return None;
    }
    let mut best: Option<(i32, u32, u32, String, String, String, String)> = None;
    for w in &graph.wires {
        if w.to_node != target_id || w.from_node == b_id {
            continue;
        }
        let target_in_kind = target_ins
            .iter()
            .find(|(id, _)| id == &w.to_port)
            .map(|(_, k)| *k)
            .unwrap_or(w.kind);
        let Some((in_score, b_in_id)) = b_ins
            .iter()
            .filter(|(_, bk)| auto_wire_compatible(w.kind, *bk))
            .map(|(bid, bk)| {
                (
                    port_pair_priority(w.kind, *bk, &w.from_port, bid),
                    bid.clone(),
                )
            })
            .max_by_key(|(s, _)| *s)
        else {
            continue;
        };
        let Some((out_score, b_out_id)) = b_outs
            .iter()
            .filter(|(_, bk)| auto_wire_compatible(*bk, target_in_kind))
            .map(|(bid, bk)| {
                (
                    port_pair_priority(*bk, target_in_kind, bid, &w.to_port),
                    bid.clone(),
                )
            })
            .max_by_key(|(s, _)| *s)
        else {
            continue;
        };
        if graph.would_cycle(w.from_node, b_id) || graph.would_cycle(b_id, target_id) {
            continue;
        }
        let total = in_score + out_score;
        if best.as_ref().map(|x| total > x.0).unwrap_or(true) {
            best = Some((
                total,
                w.id,
                w.from_node,
                w.from_port.clone(),
                b_in_id,
                b_out_id,
                w.to_port.clone(),
            ));
        }
    }
    best.map(|(_, wid, src, sp, bi, bo, dp)| (wid, src, sp, bi, bo, dp))
}

fn find_right_splice_wire(
    graph: &GraphState,
    target_id: u32,
    b_id: u32,
    b_type: &str,
    reg: &NodeRegistry,
) -> Option<(u32, String, u32, String, String, String)> {
    let b_ins = node_in_ports(b_type, reg);
    let b_outs = node_out_ports(b_type, reg);
    if b_ins.is_empty() || b_outs.is_empty() {
        return None;
    }
    let out_wires: Vec<&GraphWire> = graph
        .wires
        .iter()
        .filter(|w| w.from_node == target_id && w.to_node != b_id)
        .collect();
    if out_wires.len() != 1 {
        return None;
    }
    let w = out_wires[0];
    let dst_type = graph.node(w.to_node)?.node_type.as_str();
    let dst_ins = node_in_ports(dst_type, reg);
    let dst_in_kind = dst_ins
        .iter()
        .find(|(id, _)| id == &w.to_port)
        .map(|(_, k)| *k)
        .unwrap_or(w.kind);
    let b_in_id = b_ins
        .iter()
        .filter(|(_, bk)| auto_wire_compatible(w.kind, *bk))
        .max_by_key(|(bid, bk)| port_pair_priority(w.kind, *bk, &w.from_port, bid))
        .map(|(bid, _)| bid.clone())?;
    let b_out_id = b_outs
        .iter()
        .filter(|(_, bk)| auto_wire_compatible(*bk, dst_in_kind))
        .max_by_key(|(bid, bk)| port_pair_priority(*bk, dst_in_kind, bid, &w.to_port))
        .map(|(bid, _)| bid.clone())?;
    if graph.would_cycle(target_id, b_id) || graph.would_cycle(b_id, w.to_node) {
        return None;
    }
    Some((
        w.id,
        w.from_port.clone(),
        w.to_node,
        w.to_port.clone(),
        b_in_id,
        b_out_id,
    ))
}

fn default_in_port(node_type: &str, reg: &NodeRegistry) -> Option<String> {
    let r = reg.get(node_type)?;
    r.spec
        .ports
        .inputs
        .first()
        .map(|p| p.id.clone())
        .or_else(|| {
            r.spec
                .ui
                .controls
                .iter()
                .find(|c| c.port)
                .map(|c| format!("arg:{}", c.field))
        })
}

fn default_out_port(node_type: &str, reg: &NodeRegistry) -> Option<String> {
    let r = reg.get(node_type)?;
    r.spec.ports.outputs.first().map(|p| p.id.clone())
}

fn add_wire_checked(
    graph: &mut GraphState,
    from_node: u32,
    from_port: &str,
    to_node: u32,
    to_port: &str,
    reg: &NodeRegistry,
    problems: &mut Vec<Diagnostic>,
) {
    if graph.would_cycle(from_node, to_node) {
        problems.push(Diagnostic {
            severity: "error".into(),
            message: "Cycle refused".into(),
            node_id: Some(to_node),
            help: None,
        });
        return;
    }
    let (kind, role) = infer_wire_role(graph, from_node, from_port, to_node, to_port, reg);
    let wid = graph.alloc_wire_id();
    graph.wires.push(GraphWire {
        id: wid,
        from_node,
        from_port: from_port.to_string(),
        to_node,
        to_port: to_port.to_string(),
        kind,
        role,
    });
}

fn infer_wire_role(
    graph: &GraphState,
    from_node: u32,
    from_port: &str,
    to_node: u32,
    to_port: &str,
    reg: &NodeRegistry,
) -> (PortKind, WireRole) {
    if from_port == "stderr" {
        return (PortKind::Stderr, WireRole::Stderr);
    }
    if let Some(fn_node) = graph.node(from_node) {
        if fn_node.node_type == "in" {
            if from_port == "args" {
                return (PortKind::Value, WireRole::Capture);
            }
            if from_port == "trigger" {
                return (PortKind::Trigger, WireRole::TriggerOk);
            }
        }
    }
    if let Some(tn) = graph.node(to_node) {
        if tn.node_type == "out" {
            if to_port == "exit" {
                return (PortKind::Status, WireRole::TriggerOk);
            }
            return (PortKind::Stream, WireRole::Pipe);
        }
        // Universal Tap adapts wire kind/role to whatever source port plugs into it!
        if tn.node_type == "tap" {
            if from_port == "status" {
                return (PortKind::Status, WireRole::TriggerOk);
            }
            if let Some(fn_node) = graph.node(from_node) {
                if let Some(r) = reg.get(&fn_node.node_type) {
                    if let Some(p) = r.spec.ports.outputs.iter().find(|p| p.id == from_port) {
                        return match p.kind {
                            PortKind::Value => (PortKind::Value, WireRole::Capture),
                            PortKind::List => (PortKind::List, WireRole::List),
                            PortKind::Status | PortKind::Trigger => {
                                (PortKind::Status, WireRole::TriggerOk)
                            }
                            PortKind::Stderr => (PortKind::Stderr, WireRole::Stderr),
                            _ => (PortKind::Stream, WireRole::Pipe),
                        };
                    }
                }
            }
            return (PortKind::Stream, WireRole::Pipe);
        }
        match reg.input_port_mode(&tn.node_type, to_port) {
            PortMode::Arg | PortMode::Int => return (PortKind::Value, WireRole::Capture),
            PortMode::EachLine => return (PortKind::List, WireRole::List),
            PortMode::Trigger => return (PortKind::Status, WireRole::TriggerOk),
            PortMode::Stdin => {}
        }
    }
    if from_port == "status" || to_port == "trigger" {
        return (PortKind::Status, WireRole::TriggerOk);
    }
    if to_port.starts_with("arg:") {
        return (PortKind::Value, WireRole::Capture);
    }
    (PortKind::Stream, WireRole::Pipe)
}

fn bridge_and_detach_node(graph: &mut GraphState, nid: u32) {
    let in_stream = graph
        .wires
        .iter()
        .find(|w| w.to_node == nid && w.role == WireRole::Pipe)
        .cloned();
    let out_streams: Vec<GraphWire> = graph
        .wires
        .iter()
        .filter(|w| w.from_node == nid && w.role == WireRole::Pipe)
        .cloned()
        .collect();
    graph
        .wires
        .retain(|w| w.from_node != nid && w.to_node != nid);
    if let Some(iw) = in_stream {
        for ow in out_streams {
            if !graph.would_cycle(iw.from_node, ow.to_node) {
                let wid = graph.alloc_wire_id();
                graph.wires.push(GraphWire {
                    id: wid,
                    from_node: iw.from_node,
                    from_port: iw.from_port.clone(),
                    to_node: ow.to_node,
                    to_port: ow.to_port,
                    kind: PortKind::Stream,
                    role: WireRole::Pipe,
                });
            }
        }
    }
}

pub fn build_view(
    sess: &SessionData,
    reg: &NodeRegistry,
    mut problems: Vec<Diagnostic>,
) -> GraphView {
    // Surface registry load/validation problems (duplicate node IDs, broken node.kdl / run.sh)!
    for lp in &reg.load_problems {
        problems.push(lp.clone());
    }

    let bash = fold_full_bash(sess, reg);
    let ctx_vars = sess.active_context_vars();
    let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
        (sess.pinned_node_id, sess.spool_path.as_deref())
    } else {
        (None, None)
    };
    let (mut scopes, mut effects, _data_out) =
        evaluate_live_preview(&sess.graph, reg, &sess.cwd, pin_id, sp_path, &ctx_vars);
    if let Some(ref dbg) = sess.debug {
        overlay_debug_scopes(dbg, &sess.graph, &mut scopes, pin_id, sp_path);
    }
    if sess
        .last_run
        .as_ref()
        .map(|r| {
            if r.data_rev > 0 {
                r.data_rev == sess.data_rev
            } else {
                r.rev == sess.rev
            }
        })
        .unwrap_or(false)
    {
        for ef in &mut effects {
            ef.executed = true;
        }
    }

    // Per-node diagnostics: all verbose error/warning copy lives in `problems` (shown in Inspector),
    // while each `NodeView` only carries clean `has_error` / `has_warning` visual hint flags!
    let mut defined_ctx_vars: HashSet<String> = HashSet::new();
    for (ck, _) in &ctx_vars {
        defined_ctx_vars.insert(ck.trim_start_matches('$').to_string());
    }

    let mut bin_cache: HashMap<String, bool> = HashMap::new();
    for n in &sess.graph.nodes {
        let item = reg.get(&n.node_type);
        let spec = item.map(|r| &r.spec);
        let scope = scopes.get(&n.id);

        if let Some(raw) = n.fields.get("extra_flags").and_then(|v| v.as_str()) {
            if let Err(msg) = split_extra_flags(raw) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Extra flags: {msg}"),
                    node_id: Some(n.id),
                    help: Some("Use balanced quotes and omit shell separators like ; | >".into()),
                });
            }
        }

        if let Some(sp) = spec {
            let missing = crate::nodes::find_missing_bins_cached(&sp.requires, &mut bin_cache);
            if !missing.is_empty() {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Missing required CLI tool(s): {}", missing.join(", ")),
                    node_id: Some(n.id),
                    help: Some("Install the tool or update `requires` in node.kdl".into()),
                });
            }

            // Pre-flight `required=#true` control checks (quiet warning instead of running incomplete command!)
            if !n.bypassed {
                for c in &sp.ui.controls {
                    if !c.required {
                        continue;
                    }
                    let arg_port = format!("arg:{}", c.field);
                    let wired = sess
                        .graph
                        .wires
                        .iter()
                        .any(|w| w.to_node == n.id && w.to_port == arg_port);
                    if wired {
                        continue;
                    }
                    let is_empty = match n.fields.get(&c.field) {
                        None | Some(Value::Null) => true,
                        Some(Value::String(s)) => s.trim().is_empty(),
                        _ => false,
                    };
                    if is_empty {
                        problems.push(Diagnostic {
                            severity: "warn".into(),
                            message: format!("Waiting for required input: {}", c.label),
                            node_id: Some(n.id),
                            help: Some(format!("Fill in '{}' or wire its input port", c.label)),
                        });
                    }
                }
            }
        }

        // Detached OUT warning (moves verbose "Wire a stream here" copy into Inspector!)
        if n.node_type == "out" {
            let has_in = sess.graph.wires.iter().any(|w| w.to_node == n.id);
            if !has_in {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "No stream wired to OUT — connect a node to stdout or stderr to emit Bash.".into(),
                    node_id: Some(n.id),
                    help: Some("Drag an output port into OUT, or dock a node flush on its left edge.".into()),
                });
            }
        }

        // Ambiguous `read` match warning (non-blocking — offers 1-click swap in Inspector!)
        if n.alt_matches.len() >= 2 {
            problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!(
                    "Matched {} nodes ({}) — pick the one you want below",
                    n.alt_matches.len(),
                    n.alt_matches.join(", ")
                ),
                node_id: Some(n.id),
                help: Some("Use the 1-click switcher in the Inspector to swap without losing arguments or wires".into()),
            });
        }

        // Data-driven runtime stderr / exit diagnostics (reads `exit ... failed=#false` from node.kdl!)
        if let Some(sc) = scope {
            let exit_failed = sc
                .exit_code
                .map(|c| spec.map(|sp| sp.is_exit_failed(c)).unwrap_or(c != 0))
                .unwrap_or(false);
            if !sc.stderr_head.is_empty() {
                let first_err = sc.stderr_head[0].trim();
                let sev = if exit_failed { "error" } else { "warn" };
                problems.push(Diagnostic {
                    severity: sev.into(),
                    message: if first_err.is_empty() {
                        format!("Command wrote {} line(s) to stderr", sc.stderr_head.len())
                    } else {
                        first_err.to_string()
                    },
                    node_id: Some(n.id),
                    help: sc.exit_code.map(|c| {
                        let meaning = spec
                            .map(|sp| sp.exit_meaning(c))
                            .unwrap_or_else(|| format!("exit {c}"));
                        format!("Exit {c}: {meaning} (see Live Output / stderr below)")
                    }),
                });
            } else if let Some(code) = sc.exit_code {
                if exit_failed && n.node_type != "out" {
                    let meaning = spec
                        .map(|sp| sp.exit_meaning(code))
                        .unwrap_or_else(|| format!("Exited with status {code}"));
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: format!("Exit {code} — {meaning}"),
                        node_id: Some(n.id),
                        help: Some("Check the node's arguments, file paths, or run.sh".into()),
                    });
                }
            }
        }
    }

    let mut mutating_nodes = Vec::new();
    let mut touched_files = Vec::new();
    let routed_set = sess.graph.active_routed_nodes(reg);
    let mut has_interactive = false;
    let mut has_breakpoints = false;

    let dbg_opt = sess.debug.as_ref().filter(|d| d.active);
    let dbg_next_id = dbg_opt.and_then(|d| {
        d.paused_node_id
            .or_else(|| d.order.iter().copied().find(|id| !d.completed.contains_key(id)))
    });
    let dbg_waiting_pty_id = dbg_opt
        .and_then(|d| d.pending_interactive.as_ref())
        .map(|p| p.node_id);

    let mut nodes: Vec<NodeView> = sess
        .graph
        .nodes
        .iter()
        .map(|n| {
            let item = reg.get(&n.node_type);
            let spec = item.map(|r| &r.spec);
            let effect = spec.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
            let name = spec
                .map(|s| s.name.clone())
                .unwrap_or_else(|| n.node_type.clone());
            let summary = spec.map(|s| s.summary.clone()).unwrap_or_default();
            let family = spec
                .map(|s| s.family.clone())
                .unwrap_or_else(|| "shell".into());

            if !n.bypassed && matches!(effect, NodeEffect::Changes) {
                mutating_nodes.push(name.clone());
                if let Some(f) = n.fields.get("file").and_then(|v| v.as_str()) {
                    if !f.is_empty() {
                        touched_files.push(f.to_string());
                    }
                }
            }

            let mut ports_in = Vec::new();
            if let Some(sp) = spec {
                for p in &sp.ports.inputs {
                    let conn = sess
                        .graph
                        .wires
                        .iter()
                        .any(|w| w.to_node == n.id && w.to_port == p.id);
                    ports_in.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::In,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        field: None,
                    });
                }
                for c in &sp.ui.controls {
                    if c.port {
                        let pid = format!("arg:{}", c.field);
                        let conn = sess
                            .graph
                            .wires
                            .iter()
                            .any(|w| w.to_node == n.id && w.to_port == pid);
                        ports_in.push(PortView {
                            id: pid,
                            side: PortSide::In,
                            kind: PortKind::Value,
                            label: c.label.clone(),
                            help: c.help.clone(),
                            connected: conn,
                            field: Some(c.field.clone()),
                        });
                    }
                }
            }

            let mut ports_out = Vec::new();
            if let Some(sp) = spec {
                for p in &sp.ports.outputs {
                    let conn = sess
                        .graph
                        .wires
                        .iter()
                        .any(|w| w.from_node == n.id && w.from_port == p.id);
                    ports_out.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::Out,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        field: None,
                    });
                }
            }
            if !ports_out.iter().any(|p| p.id == "stderr")
                && sess
                    .graph
                    .wires
                    .iter()
                    .any(|w| w.from_node == n.id && w.from_port == "stderr")
            {
                ports_out.push(PortView {
                    id: "stderr".into(),
                    side: PortSide::Out,
                    kind: PortKind::Stderr,
                    label: "stderr".into(),
                    help: "standard error stream (2>)".into(),
                    connected: true,
                    field: None,
                });
            }

            let controls: Vec<ControlView> = spec
                .map(|sp| {
                    sp.ui
                        .controls
                        .iter()
                        .map(|c| {
                            let pid = format!("arg:{}", c.field);
                            let wired = sess
                                .graph
                                .wires
                                .iter()
                                .any(|w| w.to_node == n.id && w.to_port == pid);
                            let val = n.fields.get(&c.field).cloned().unwrap_or(Value::Null);
                            ControlView {
                                field: c.field.clone(),
                                label: c.label.clone(),
                                widget: c.widget.clone(),
                                value: val,
                                min: c.min,
                                max: c.max,
                                step: c.step,
                                options: c.options.clone(),
                                option_labels: c.option_labels.clone(),
                                has_port: c.port,
                                wired,
                                required: c.required,
                                secret: c.secret,
                                visible_when: c.visible_when.clone(),
                                help: c.help.clone(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();

            let scope = scopes.get(&n.id);
            let can_split = if n.node_type == "script" || n.node_type == "block" {
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("");
                script_can_split(code, reg)
            } else if n.node_type == "command" {
                let raw = n.fields.get("raw").and_then(|v| v.as_str()).unwrap_or("");
                script_can_split(raw, reg)
            } else {
                false
            };

            let (name, summary) = if n.node_type == "block" {
                let lbl = n
                    .fields
                    .get("label")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Block")
                    .to_string();
                let raw_cmd = n
                    .fields
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let first_ln = raw_cmd.lines().next().unwrap_or("Sub-Grid").to_string();
                (lbl, first_ln)
            } else if n.node_type == "container" {
                let bid = n.fields.get("block_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let st = n.fields.get("stage").and_then(|v| v.as_u64()).unwrap_or(0);
                let lbl = if st > 0 {
                    format!("#{bid} · stage {st}")
                } else if bid > 0 {
                    format!("Container #{bid}")
                } else {
                    "Container".to_string()
                };
                let raw_cmd = n
                    .fields
                    .get("cmd")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let first_ln = raw_cmd.lines().next().unwrap_or("terminal output").to_string();
                (lbl, first_ln)
            } else {
                (name, summary)
            };

            let block_cwd = if n.node_type == "block" {
                n.fields
                    .get("block_cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            };
            let has_spool = if n.node_type == "block" {
                n.fields
                    .get("spool_path")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
            } else {
                sess.pinned_node_id == Some(n.id) && sess.spool_path.is_some()
            };
            let source_mode = if n.node_type == "block" {
                Some(
                    n.fields
                        .get("source_mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or(if has_spool { "pinned" } else { "live" })
                        .to_string(),
                )
            } else {
                None
            };
            let scope_mode = if n.node_type == "block" {
                Some(
                    n.fields
                        .get("scope_mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or("subshell")
                        .to_string(),
                )
            } else {
                None
            };
            let wrap_cwd = if n.node_type == "block" {
                n.fields
                    .get("wrap_cwd")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            } else {
                false
            };

            let badge = compute_badge(n, spec, scope, &sess.cwd, can_split);
            let pin_label = if n.node_type == "block" {
                if source_mode.as_deref() == Some("pinned") && has_spool {
                    let ln = scope.map(|s| s.out_lines).unwrap_or(0);
                    Some(format!("pinned · {ln} lines"))
                } else {
                    None
                }
            } else if sess.pinned_node_id == Some(n.id) && sess.spool_path.is_some() {
                let ln = scope.map(|s| s.out_lines).unwrap_or(0);
                Some(if sess.edited_stage {
                    format!("edited stage · {ln} lines")
                } else {
                    format!("pinned · {ln} lines")
                })
            } else {
                None
            };

            let (gw, gh) = node_grid_size(n, reg);
            let layout = spec.map(|sp| sp.ui.layout.clone()).unwrap_or_default();
            let resizable =
                spec.map(|sp| sp.ui.resizable).unwrap_or(false) || n.node_type == "tap";
            let is_pure_override = (n.node_type == "script" || n.node_type == "block")
                && n.fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let ran_fresh = sess
                .last_run
                .as_ref()
                .map(|r| {
                    if r.data_rev > 0 {
                        r.data_rev == sess.data_rev
                    } else {
                        r.rev == sess.rev
                    }
                })
                .unwrap_or(false)
                || dbg_opt.map(|d| d.completed.contains_key(&n.id)).unwrap_or(false);
            let is_routed_active = routed_set
                .as_ref()
                .map(|r| r.contains(&n.id))
                .unwrap_or(true);
            if !n.bypassed && is_routed_active && effect == NodeEffect::Interactive {
                has_interactive = true;
            }
            let has_bp = sess.graph.breakpoints.contains(&n.id);
            if !n.bypassed && is_routed_active && has_bp {
                has_breakpoints = true;
            }
            let debug_state = dbg_opt.and_then(|d| {
                if dbg_waiting_pty_id == Some(n.id) {
                    Some("waiting_pty".to_string())
                } else if d.completed.contains_key(&n.id) {
                    Some("done".to_string())
                } else if dbg_next_id == Some(n.id) {
                    Some(if d.paused_at_breakpoint { "paused_bp" } else { "next" }.to_string())
                } else {
                    None
                }
            });
            let needs_trigger = !n.bypassed
                && !ran_fresh
                && !has_spool
                && match effect {
                    NodeEffect::Changes | NodeEffect::Interactive => true,
                    NodeEffect::Unknown => {
                        !is_pure_override
                            && scope
                                .map(|sc| sc.exit_code.is_none() && sc.out_lines == 0)
                                .unwrap_or(true)
                    }
                    _ => false,
                };
            let unrouted = routed_set
                .as_ref()
                .map(|r| {
                    !r.contains(&n.id)
                        && !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap")
                })
                .unwrap_or(false);

            let mut preview_wired_args: HashMap<String, String> = HashMap::new();
            for cw in sess
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == n.id && w.role == WireRole::Capture)
            {
                let field = cw
                    .to_port
                    .strip_prefix("arg:")
                    .unwrap_or(&cw.to_port)
                    .to_string();
                let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
                let src = sess.graph.node(cw.from_node);
                let src_cmd = src
                    .map(|s| reg.render_bash(&s.node_type, &s.fields, &HashMap::new()))
                    .unwrap_or_else(|| "…".into());
                let expr = match mode {
                    PortMode::Int => format!("\"$(( $({src_cmd}) ))\""),
                    _ => format!("\"$({src_cmd})\""),
                };
                preview_wired_args.insert(field, expr);
            }
            let node_bash = reg.render_bash(&n.node_type, &n.fields, &preview_wired_args);

            // Undefined `$VAR` diagnostics (Inspector only — no floating Pre-Cord pills on cards!)
            if !matches!(n.node_type.as_str(), "tap" | "in" | "out" | "container") {
                let mut node_def = defined_ctx_vars.clone();
                if let Some(sp) = spec {
                    for c in &sp.ui.controls {
                        node_def.insert(c.field.clone());
                    }
                }
                let undef_vars = extract_undefined_vars(&node_bash, &node_def);
                if !undef_vars.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: format!(
                            "References undefined variable(s): {}",
                            undef_vars.join(", ")
                        ),
                        node_id: Some(n.id),
                        help: Some(
                            "Declare matching control(s) in node.kdl or export them in the environment"
                                .into(),
                        ),
                    });
                }
            }

            let supports_extra_flags = reg.supports_extra_flags(&n.node_type);
            let extra_flags = n
                .fields
                .get("extra_flags")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let can_dive = can_dive_node_type(&n.node_type);
            let missing_bins = spec
                .map(|sp| crate::nodes::find_missing_bins_cached(&sp.requires, &mut bin_cache))
                .unwrap_or_default();
            let src_text = item.map(|r| r.source.clone()).unwrap_or_default();
            let locked_cat = crate::nodes::is_category_locked(&family);
            NodeView {
                id: n.id,
                node_type: n.node_type.clone(),
                name,
                summary,
                family,
                effect,
                gx: n.gx,
                gy: n.gy,
                gw,
                gh,
                bash: node_bash,
                ports_in,
                ports_out,
                controls,
                layout,
                resizable,
                needs_trigger,
                unrouted,
                badge,
                pin_label,
                can_split,
                can_dive,
                bypassed: n.bypassed,
                gated: sess.graph.gate_node_id == Some(n.id),
                breakpoint: has_bp,
                debug_state,
                locked: n.node_type == "container",
                has_error: false,
                has_warning: false,
                block_cwd,
                source_mode,
                scope_mode,
                wrap_cwd,
                has_spool,
                supports_extra_flags,
                extra_flags,
                missing_bins,
                alt_matches: n.alt_matches.clone(),
                raw_cmd: n.raw_cmd.clone(),
                is_user_node: item.map(|r| r.is_user).unwrap_or(false),
                can_delete: item
                    .map(|r| r.bundle_dir.is_some() && !r.has_factory_default && !locked_cat)
                    .unwrap_or(false),
                has_factory_default: item.map(|r| r.has_factory_default).unwrap_or(false),
                is_factory_override: item.map(|r| r.is_factory_override).unwrap_or(false),
                kdl_source: src_text,
                run_sh: item.map(|r| r.run_sh.clone()).unwrap_or_default(),
                readme_md: item.map(|r| r.readme_md.clone()).unwrap_or_default(),
                bundle_dir: item
                    .and_then(|r| r.bundle_dir.as_ref())
                    .map(|p| p.to_string_lossy().to_string()),
            }
        })
        .collect();

    // Populate clean `has_error` / `has_warning` hint booleans on each NodeView from `problems`.
    for nv in &mut nodes {
        for d in &problems {
            if d.node_id == Some(nv.id) {
                if d.severity == "error" {
                    nv.has_error = true;
                } else {
                    nv.has_warning = true;
                }
            }
        }
    }

    let node_needs_trigger: HashMap<u32, bool> =
        nodes.iter().map(|n| (n.id, n.needs_trigger)).collect();
    let wires: Vec<WireView> = sess
        .graph
        .wires
        .iter()
        .map(|w| {
            let from_sc = scopes.get(&w.from_node);
            let to_sc = scopes.get(&w.to_node);
            let gated = to_sc.map(|s| s.lifecycle == "gated").unwrap_or(false)
                || from_sc.map(|s| s.lifecycle == "gated").unwrap_or(false);
            let needs_run = !gated
                && (node_needs_trigger.get(&w.from_node).copied().unwrap_or(false)
                    || node_needs_trigger.get(&w.to_node).copied().unwrap_or(false));
            let active = !gated
                && from_sc
                    .map(|sc| match w.role {
                        WireRole::Pipe | WireRole::List => sc.out_lines > 0,
                        WireRole::TriggerOk => sc.exit_code == Some(0),
                        WireRole::TriggerFail => sc.exit_code.map(|c| c != 0).unwrap_or(false),
                        WireRole::Stderr | WireRole::StderrMerge => !sc.stderr_head.is_empty(),
                        WireRole::Capture => !sc.out_head.is_empty(),
                    })
                    .unwrap_or(false);
            let ran_empty =
                !gated && !active && !needs_run && from_sc.and_then(|sc| sc.exit_code).is_some();
            let state = if gated {
                "gated".to_string()
            } else if active {
                "active".to_string()
            } else if needs_run {
                "needs_run".to_string()
            } else if ran_empty {
                "empty".to_string()
            } else {
                "idle".to_string()
            };

            let (shape, peek_header, peek_lines) = build_wire_peek(w, from_sc, &state);
            let to_is_tap = sess
                .graph
                .node(w.to_node)
                .map(|n| n.node_type == "tap")
                .unwrap_or(false);
            let to_mode = sess
                .graph
                .node(w.to_node)
                .map(|tn| reg.input_port_mode(&tn.node_type, &w.to_port));
            let adapter_label = if to_is_tap {
                None
            } else if w.role == WireRole::Capture && to_mode == Some(PortMode::Int) {
                Some("$((…))".into())
            } else if w.role == WireRole::Capture {
                Some("$(…)".into())
            } else if w.role == WireRole::Stderr && w.to_port == "in" {
                Some("2>&1".into())
            } else if w.role == WireRole::List {
                Some("lines".into())
            } else {
                None
            };
            WireView {
                id: w.id,
                from_node: w.from_node,
                from_port: w.from_port.clone(),
                to_node: w.to_node,
                to_port: w.to_port.clone(),
                kind: w.kind,
                role: w.role,
                active,
                gated,
                state,
                shape,
                peek_header,
                peek_lines,
                adapter_label,
            }
        })
        .collect();

    let guard_rail = if !mutating_nodes.is_empty() {
        Some(GuardRailSummary {
            mutating_nodes,
            files: touched_files,
        })
    } else {
        None
    };

    let subgrid = sess.subgrid_stack.last().map(|top| {
        let mut breadcrumbs = vec![SubGridCrumb {
            depth: 0,
            label: "Root".into(),
            lane: None,
        }];
        for (idx, fr) in sess.subgrid_stack.iter().enumerate() {
            breadcrumbs.push(SubGridCrumb {
                depth: idx + 1,
                label: fr.label.clone(),
                lane: None,
            });
        }
        SubGridView {
            depth: sess.subgrid_stack.len(),
            node_id: top.parent_node_id,
            node_type: top.parent_node_type.clone(),
            label: top.label.clone(),
            lane: top.lane.clone(),
            breadcrumbs,
        }
    });

    GraphView {
        rev: sess.rev,
        data_rev: sess.data_rev,
        session_id: sess.session_id.clone(),
        mode: sess.mode,
        title: sess.title.clone(),
        cwd: sess.cwd.clone(),
        orig_cwd: if sess.orig_cwd.is_empty() { sess.cwd.clone() } else { sess.orig_cwd.clone() },
        bash,
        palette: reg.to_palette_views(),
        nodes,
        wires,
        snap_rules: SnapRules {
            forbidden_pairs: sess.graph.forbidden_pairs(),
        },
        scopes,
        problems,
        broken_bundles: reg.broken_bundles.clone(),
        effects,
        guard_rail,
        scratch: sess.scratch.clone(),
        last_run: sess.last_run.clone(),
        gate_node_id: sess.graph.gate_node_id,
        has_interactive,
        has_breakpoints,
        debug: dbg_opt.map(|d| DebugView {
            active: d.active,
            done_count: d.completed.len(),
            total_count: d.order.len(),
            next_node_id: dbg_next_id,
            paused_at_breakpoint: d.paused_at_breakpoint,
            pending_interactive: d.pending_interactive.clone(),
        }),
        subgrid,
        starter_kdl: STARTER_KDL_TEMPLATE.to_string(),
        starter_run_sh: STARTER_RUN_SH.to_string(),
        starter_readme_md: STARTER_README_MD.to_string(),
        materialized_bundle: None,
        can_undo: !sess.undo.is_empty(),
        can_redo: !sess.redo.is_empty(),
    }
}

/// Lightweight bounded stream data-shape sniffer (JSON, JSONL, CSV, TSV, Paths, Lines).
pub fn sniff_stream_shape(lines: &[String]) -> Option<String> {
    let non_empty: Vec<&str> = lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(8)
        .collect();
    if non_empty.is_empty() {
        return None;
    }
    let first = non_empty[0];
    if (first.starts_with('{') && first.ends_with('}'))
        || (first.starts_with('[') && first.ends_with(']'))
    {
        if non_empty.len() >= 2
            && non_empty
                .iter()
                .all(|l| l.starts_with('{') && l.ends_with('}'))
        {
            return Some("JSONL".into());
        }
        return Some("JSON".into());
    }
    if first.starts_with('{') || first.starts_with('[') {
        return Some("JSON".into());
    }
    if non_empty.len() >= 2 {
        let tabs = first.matches('\t').count();
        if tabs >= 1 && non_empty.iter().all(|l| l.matches('\t').count() == tabs) {
            return Some(format!("TSV[{} cols]", tabs + 1));
        }
        let commas = first.matches(',').count();
        if commas >= 1 && non_empty.iter().all(|l| l.matches(',').count() == commas) {
            return Some(format!("CSV[{} cols]", commas + 1));
        }
    }
    let path_hits = non_empty
        .iter()
        .filter(|l| {
            !l.contains(' ')
                && (l.contains('/')
                    || l.ends_with(".log")
                    || l.ends_with(".rs")
                    || l.ends_with(".js")
                    || l.ends_with(".kdl")
                    || l.ends_with(".sh")
                    || l.ends_with(".json")
                    || l.ends_with(".txt"))
        })
        .count();
    if path_hits * 2 >= non_empty.len() && path_hits >= 1 {
        return Some("Paths".into());
    }
    Some("Lines".into())
}

fn fmt_wire_bytes(b: usize) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

fn build_wire_peek(
    w: &GraphWire,
    from_sc: Option<&NodeScope>,
    state: &str,
) -> (Option<String>, String, Vec<String>) {
    if state == "gated" {
        return (None, "Gated · branch not taken".into(), Vec::new());
    }
    if state == "needs_run" {
        return (None, "Needs Run to execute".into(), Vec::new());
    }
    let Some(sc) = from_sc else {
        return (None, "Idle · no data yet".into(), Vec::new());
    };
    match w.role {
        WireRole::TriggerOk | WireRole::TriggerFail => {
            let code = sc.exit_code;
            let hdr = match code {
                Some(0) => format!(
                    "exit 0 ✓{}",
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                ),
                Some(c) => format!(
                    "exit {c} ✕{}",
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                ),
                None => "waiting for exit status".into(),
            };
            let mut lines = Vec::new();
            if !sc.status_text.is_empty() {
                lines.push(sc.status_text.clone());
            }
            (Some("Status".into()), hdr, lines)
        }
        WireRole::Stderr | WireRole::StderrMerge => {
            let lines: Vec<String> = sc.stderr_head.iter().take(8).cloned().collect();
            let hdr = if lines.is_empty() {
                "0 stderr lines".into()
            } else {
                format!("{} stderr line(s)", sc.stderr_head.len())
            };
            (Some("Stderr".into()), hdr, lines)
        }
        WireRole::Capture => {
            let lines: Vec<String> = sc.out_head.iter().take(6).cloned().collect();
            let hdr = if lines.is_empty() {
                "empty value".into()
            } else {
                format!("value · {}", fmt_wire_bytes(sc.out_bytes))
            };
            (Some("Value".into()), hdr, lines)
        }
        WireRole::Pipe | WireRole::List => {
            let lines: Vec<String> = sc.out_head.iter().take(8).cloned().collect();
            let shape = sniff_stream_shape(&lines);
            let hdr = if sc.out_lines == 0 {
                format!(
                    "0 lines · 0 B{}",
                    sc.exit_code.map(|c| format!(" · exit {c}")).unwrap_or_default()
                )
            } else {
                format!(
                    "{} ln · {}{}",
                    sc.out_lines,
                    fmt_wire_bytes(sc.out_bytes),
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                )
            };
            (shape, hdr, lines)
        }
    }
}

fn can_dive_node_type(node_type: &str) -> bool {
    matches!(node_type, "block" | "script")
}

fn subgrid_label(n: &GraphNode) -> String {
    if n.node_type == "block" {
        n.fields
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Block")
            .to_string()
    } else {
        "script".to_string()
    }
}

fn parse_subgrid_lane_body(
    body_text: &str,
    reg: &NodeRegistry,
    problems: &mut Vec<Diagnostic>,
) -> GraphState {
    let trimmed = body_text.trim();
    if trimmed.is_empty() || trimmed == ":" {
        return GraphState::new();
    }
    match parse_bash_to_graph(trimmed, reg, false) {
        Ok(g) => g,
        Err(e) => {
            problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!("Sub-Grid body opened verbatim: {e}"),
                node_id: None,
                help: None,
            });
            let mut g = GraphState::new();
            g.original_source = Some(trimmed.to_string());
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), Value::String(trimmed.to_string()));
            let nid = g.alloc_node_id();
            g.nodes.push(GraphNode {
                id: nid,
                node_type: "script".into(),
                gx: 2,
                gy: 2,
                gw: None,
                gh: None,
                fields,
                span: Some((0, trimmed.len())),
                bypassed: false,
                ..Default::default()
            });
            g
        }
    }
}

fn fold_into_parent(
    parent_graph: &mut GraphState,
    parent_node_id: u32,
    inner_graph: &GraphState,
    reg: &NodeRegistry,
) -> bool {
    let new_body = if inner_graph.nodes.is_empty() {
        String::new()
    } else {
        inner_graph.emit_bash(reg)
    };
    let mut changed = false;
    if let Some(n) = parent_graph.node_mut(parent_node_id) {
        let old_val = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("");
        if old_val.trim() != new_body.trim() {
            n.fields.insert("code".to_string(), Value::String(new_body));
            changed = true;
        }
    }
    if changed && !parent_graph.dirty_nodes.contains(&parent_node_id) {
        parent_graph.dirty_nodes.push(parent_node_id);
    }
    changed
}

/// Non-destructively fold any active Sub-Grid stack back to the complete root Bash script.
pub fn fold_full_bash(sess: &SessionData, reg: &NodeRegistry) -> String {
    let raw = if sess.subgrid_stack.is_empty() {
        sess.graph.emit_bash(reg)
    } else {
        let mut cur = sess.graph.clone();
        for frame in sess.subgrid_stack.iter().rev() {
            let mut parent = frame.parent_graph.clone();
            fold_into_parent(&mut parent, frame.parent_node_id, &cur, reg);
            cur = parent;
        }
        cur.emit_bash(reg)
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return raw;
    }
    let orig = if sess.orig_cwd.is_empty() { &sess.cwd } else { &sess.orig_cwd };
    if sess.cwd != *orig && !sess.cwd.trim().is_empty() {
        let qcwd = crate::quoting::quote_arg(&sess.cwd);
        if trimmed.contains('\n') {
            format!("(\n  cd {qcwd} || exit 1\n  {}\n)", trimmed.replace('\n', "\n  "))
        } else {
            format!("(cd {qcwd} && {trimmed})")
        }
    } else {
        raw
    }
}

/// Extract up to 4 undefined `$VAR` / `${VAR}` / `$1` references for Inspector diagnostics.
/// Skips `#` Bash comments outside quotes so commented docs in `run.sh` never warn falsely.
fn extract_undefined_vars(bash: &str, defined: &HashSet<String>) -> Vec<String> {
    let bytes = bash.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut in_sgl = false;
    let mut in_dbl = false;
    let mut at_token_start = true;
    while i < bytes.len() && out.len() < 4 {
        if in_sgl {
            if bytes[i] == b'\'' {
                in_sgl = false;
            }
            at_token_start = false;
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            at_token_start = false;
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_dbl = !in_dbl;
            at_token_start = false;
            i += 1;
            continue;
        }
        if !in_dbl && bytes[i] == b'\'' {
            in_sgl = true;
            at_token_start = false;
            i += 1;
            continue;
        }
        if !in_dbl && at_token_start && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            at_token_start = true;
            continue;
        }
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'(' {
                at_token_start = true;
                i += 2;
                continue;
            }
            let (raw_name, end_idx) = if next == b'{' {
                let mut j = i + 2;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                if j > i + 2
                    && j < bytes.len()
                    && matches!(bytes[j], b'}' | b':' | b'-' | b'^' | b',' | b'#' | b'%')
                {
                    (&bash[i + 2..j], j + 1)
                } else {
                    ("", i + 2)
                }
            } else if next.is_ascii_digit() && next != b'0' {
                (&bash[i + 1..i + 2], i + 2)
            } else if next.is_ascii_alphabetic() || next == b'_' {
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                (&bash[i + 1..j], j)
            } else {
                ("", i + 1)
            };
            i = end_idx;
            at_token_start = false;
            if raw_name.is_empty() || defined.contains(raw_name) {
                continue;
            }
            if matches!(
                raw_name,
                "HOME" | "USER" | "PATH" | "SHELL" | "TERM" | "IFS" | "PWD" | "f" | "line"
            ) || raw_name.starts_with("_m")
                || raw_name.starts_with("_v")
            {
                continue;
            }
            let stub = format!("${raw_name}");
            if !out.contains(&stub) {
                out.push(stub);
            }
        } else {
            let b = bytes[i];
            at_token_start = !in_dbl
                && matches!(
                    b,
                    b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')'
                );
            i += 1;
        }
    }
    out
}

fn compute_badge(
    n: &GraphNode,
    spec: Option<&crate::nodes::NodeFileSpec>,
    scope: Option<&NodeScope>,
    cwd: &str,
    can_split: bool,
) -> Option<String> {
    if n.node_type == "script" {
        let is_pure = n
            .fields
            .get("pure_override")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        return Some(match (can_split, is_pure) {
            (true, true) => "splittable · pure".into(),
            (true, false) => "splittable · raw bash".into(),
            (false, true) => "raw bash · pure".into(),
            (false, false) => "raw bash".into(),
        });
    }
    let tpl = spec?.ui.badge.as_deref()?;
    if tpl == "{glob_count}" {
        let pat = n
            .fields
            .get("paths")
            .or_else(|| n.fields.get("pattern"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return count_glob_matches(pat, cwd).map(|c| {
            if c == 1 {
                "1 file".into()
            } else {
                format!("{c} files")
            }
        });
    }
    if tpl.contains("{lines}") {
        let sc = scope?;
        let mut s = tpl.replace("{lines}", &sc.out_lines.to_string());
        s = s.replace("{in_lines}", &sc.in_lines.to_string());
        return Some(s);
    }
    Some(tpl.to_string())
}
