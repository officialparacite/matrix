//! Semantic Bitwig-Grid patching commands and `GraphView` projection.
//!
//! Every patching gesture (port-to-port drop, splice, `Ctrl`-unplug reroute,
//! wire-only vs marquee deletion, middle-node auto-bridge, progressive Script
//! split/collapse, Save-as-node, Undo/Redo) executes deterministically here in Rust.
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::kdl_nodes::{
    render_saved_bundle, synthesize_default_layout, STARTER_KDL_TEMPLATE, STARTER_README_MD,
    STARTER_RUN_SH,
};
use crate::nodes::{
    create_custom_category, delete_custom_category, delete_user_node, import_node_folder,
    materialize_node_bundle, port_display_label, rename_custom_category, reset_factory_node,
    toml_to_json_pub, write_user_node_bundle, write_user_node_config, NodeRegistry,
};
use crate::preview::{compute_for_each_items, evaluate_live_preview, run_full_graph_in_matrix};
use crate::protocol::*;
use crate::quoting::{count_glob_matches, sanitize_slug, split_extra_flags};
use crate::session::{
    delete_session, load_session, lock_session, save_session, write_scratch_script, SessionData,
    SubGridFrame, MAX_SUBGRID_DEPTH,
};
use crate::shfmt::{parse_bash_to_graph, script_can_split, split_script_one_level};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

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
                        && (!matches!(mode, SessionMode::Block | SessionMode::Scratch) || existing.origin_cmd == cmd);
                    if same_origin {
                        if let Some(sp) = spool_path {
                            existing.spool_path = Some(sp);
                        }
                        let bash = fold_full_bash(&existing, &reg);
                        if !bash.trim().is_empty() {
                            existing.scratch = write_scratch_script(&existing.title, &bash).ok();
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
                if mode == SessionMode::Scratch && reg.get("start").is_some() && reg.get("out").is_some() {
                    let sid_n = g.alloc_node_id();
                    g.nodes.push(GraphNode {
                        id: sid_n,
                        node_type: "start".into(),
                        gx: 2,
                        gy: 4,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields("start"),
                        span: None,
                        bypassed: false,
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
                            gx: 1,
                            gy: 1,
                            gw: None,
                            gh: None,
                            fields,
                            span: Some((0, raw_bash.len())),
                            bypassed: false,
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
                // Pin onto the tail real command node BEFORE attaching the visual Out sink!
                graph
                    .nodes
                    .iter()
                    .rev()
                    .find(|n| !matches!(n.node_type.as_str(), "start" | "container" | "out" | "probe"))
                    .map(|n| n.id)
            } else {
                None
            };

            // On terminal Block or pre-filled Prompt open, place `IN` (inherited cwd/env) on the left
            // AND wire the tail cleanly into `OUT` on the right (keeping Law 1 `dirty_topology = false` verbatim!).
            if matches!(mode, SessionMode::Block | SessionMode::Scratch) && !graph.nodes.is_empty() {
                if reg.get("start").is_some() && !graph.nodes.iter().any(|n| n.node_type == "start") {
                    let min_gx = graph.nodes.iter().map(|n| n.gx).min().unwrap_or(2);
                    let first_gy = graph
                        .nodes
                        .iter()
                        .min_by_key(|n| (n.gx, n.gy, n.id))
                        .map(|n| n.gy)
                        .unwrap_or(4);
                    // Shift parsed nodes right so `IN` sits neatly at gx = 2 with a 4-cell gap!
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
                        node_type: "start".into(),
                        gx: in_gx,
                        gy: first_gy,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields("start"),
                        span: None,
                        bypassed: false,
                    });
                }
                if reg.get("out").is_some() && !graph.nodes.iter().any(|n| n.node_type == "out") {
                    let tail = graph
                        .nodes
                        .iter()
                        .filter(|n| !matches!(n.node_type.as_str(), "start" | "out" | "probe"))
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
            };
            let bash = fold_full_bash(&sess, &reg);
            if !bash.trim().is_empty() {
                sess.scratch = write_scratch_script(&sess.title, &bash).ok();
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
            );
            apply_in_memory(&mut sess, &mut reg, other, &mut problems)?;
            sess.rev += 1;
            if !layout_only {
                sess.data_rev = sess.data_rev.saturating_add(1);
            }
            let bash = fold_full_bash(&sess, &reg);
            if !bash.trim().is_empty() {
                sess.scratch = write_scratch_script(&sess.title, &bash).ok();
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
        MatrixCommand::GetView | MatrixCommand::RunPreview => {}

        MatrixCommand::DropNodeOnCanvas { node_type, gx, gy } => {
            if reg.get(&node_type).is_none() {
                return Err(format!("unknown node type '{node_type}'"));
            }
            if node_type == "start" && sess.graph.nodes.iter().any(|n| n.node_type == "start") {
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
                node_type: node_type.clone(),
                gx: gx.clamp(-10000, 10000),
                gy: gy.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields: reg.default_fields(&node_type),
                span: None,
                bypassed: false,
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
            fields.insert("code".into(), Value::String(trimmed.clone()));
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
            if reg.get(&node_type).is_none() {
                return Err(format!("unknown node type '{node_type}'"));
            }
            if node_type == "start" && sess.graph.nodes.iter().any(|n| n.node_type == "start") {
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

            // Honor explicit grid-snapped drop coordinates anywhere in 4-quadrant infinite canvas!
            let (gx, gy) = match (drop_gx, drop_gy) {
                (Some(x), Some(y)) => (x.clamp(-10000, 10000), y.clamp(-10000, 10000)),
                _ => {
                    let (ax, ay) = match target_side {
                        PortSide::Out => (target.gx + 20, target.gy),
                        PortSide::In => (target.gx - 20, target.gy),
                    };
                    if target_side == PortSide::Out {
                        for n in &mut sess.graph.nodes {
                            if (n.gy - ay).abs() <= 4 && n.gx >= ax {
                                n.gx += 20;
                            }
                        }
                    }
                    (ax.clamp(-10000, 10000), ay.clamp(-10000, 10000))
                }
            };

            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: node_type.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&node_type),
                span: None,
                bypassed: false,
            });

            let new_in = default_in_port(&node_type, reg);
            let new_out = default_out_port(&node_type, reg);

            match target_side {
                PortSide::Out => {
                    // Bitwig gesture: dropping onto a connected out port splices ALL outgoing
                    // stream cables through the new module if it has both in & out!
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
                        add_wire_checked(&mut sess.graph, target_node, &target_port, new_id, &ni, reg, problems);
                    } else if let Some(ni) = new_in {
                        add_wire_checked(&mut sess.graph, target_node, &target_port, new_id, &ni, reg, problems);
                    }
                }
                PortSide::In => {
                    // Bitwig gesture: dropping onto a connected in port splices that incoming cable through!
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
                        add_wire_checked(&mut sess.graph, new_id, &no, target_node, &target_port, reg, problems);
                    } else if let Some(no) = new_out {
                        add_wire_checked(&mut sess.graph, new_id, &no, target_node, &target_port, reg, problems);
                    }
                }
            }
            resolve_collisions(&mut sess.graph, &[new_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNode { node_id, gx, gy } => {
            let cx = gx.clamp(-10000, 10000);
            let cy = gy.clamp(-10000, 10000);
            if let Some(n) = sess.graph.node_mut(node_id) {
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
            sess.push_undo();
            let mut moved_ids = Vec::new();
            for (nid, gx, gy) in moves {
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
            let cw = gw.clamp(16, 64);
            let ch = gh.clamp(10, 42);
            if let Some(n) = sess.graph.node(node_id) {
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
            if reg.get(&node_type).is_none() {
                return Err(format!("unknown node type '{node_type}'"));
            }
            let Some(wire) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            let ni = default_in_port(&node_type, reg)
                .ok_or_else(|| format!("'{node_type}' has no input port to splice onto a wire"))?;
            let no = default_out_port(&node_type, reg)
                .ok_or_else(|| format!("'{node_type}' has no output port to splice onto a wire"))?;

            let from_pos = sess.graph.node(wire.from_node).map(|n| (n.gx, n.gy)).unwrap_or((2, 2));
            let to_pos = sess.graph.node(wire.to_node).map(|n| (n.gx, n.gy)).unwrap_or((24, 2));
            let gx = drop_gx.unwrap_or((from_pos.0 + to_pos.0) / 2).clamp(-10000, 10000);
            let gy = drop_gy.unwrap_or((from_pos.1 + to_pos.1) / 2).clamp(-10000, 10000);

            sess.push_undo();
            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: node_type.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&node_type),
                span: None,
                bypassed: false,
            });
            // Split wire `from -> to` into `from -> new -> to`
            sess.graph.wires.retain(|w| w.id != wire_id);
            add_wire_checked(&mut sess.graph, wire.from_node, &wire.from_port, new_id, &ni, reg, problems);
            add_wire_checked(&mut sess.graph, new_id, &no, wire.to_node, &wire.to_port, reg, problems);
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
            add_wire_checked(&mut sess.graph, wire.from_node, &wire.from_port, node_id, &ni, reg, problems);
            add_wire_checked(&mut sess.graph, node_id, &no, wire.to_node, &wire.to_port, reg, problems);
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

            let (b_type, existing_id, existing_has_wires) = if let Some(nid) = node_id {
                if nid == target_node {
                    return Ok(());
                }
                let nt = sess
                    .graph
                    .node(nid)
                    .map(|n| n.node_type.clone())
                    .ok_or_else(|| format!("node {nid} not found"))?;
                let wired = sess
                    .graph
                    .wires
                    .iter()
                    .any(|w| w.from_node == nid || w.to_node == nid);
                (nt, Some(nid), wired)
            } else if let Some(nt) = node_type {
                if reg.get(&nt).is_none() {
                    return Err(format!("unknown node type '{nt}'"));
                }
                if nt == "start" && sess.graph.nodes.iter().any(|n| n.node_type == "start") {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: "Only one IN node is allowed per canvas.".into(),
                        node_id: None,
                        help: None,
                    });
                    return Ok(());
                }
                (nt, None, false)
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

            let (b_gx, b_gy) = if is_left {
                (target.gx.clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
            } else {
                ((target.gx + tw).clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
            };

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
                });
                nid
            };

            if is_left {
                if let Some(t) = sess.graph.node_mut(target_node) {
                    t.gx = (b_gx + bw).clamp(-10000, 10000);
                    t.gy = b_gy;
                }
                resolve_collisions_rightward(&mut sess.graph, &[b_id, target_node], reg);
            } else {
                resolve_collisions_rightward(&mut sess.graph, &[target_node, b_id], reg);
            }

            if auto_wire && !existing_has_wires {
                let mut wired = false;
                if is_left {
                    if let Some((wid, src_node, src_port, b_in, b_out, dst_port)) =
                        find_left_splice_wire(&sess.graph, b_id, &b_type, target_node, &target.node_type, reg)
                    {
                        sess.graph.wires.retain(|w| w.id != wid);
                        add_wire_checked(&mut sess.graph, src_node, &src_port, b_id, &b_in, reg, problems);
                        add_wire_checked(&mut sess.graph, b_id, &b_out, target_node, &dst_port, reg, problems);
                        wired = true;
                    }
                } else if let Some((wid, src_port, dst_node, dst_port, b_in, b_out)) =
                    find_right_splice_wire(&sess.graph, target_node, b_id, &b_type, reg)
                {
                    sess.graph.wires.retain(|w| w.id != wid);
                    add_wire_checked(&mut sess.graph, target_node, &src_port, b_id, &b_in, reg, problems);
                    add_wire_checked(&mut sess.graph, b_id, &b_out, dst_node, &dst_port, reg, problems);
                    wired = true;
                }
                if !wired {
                    let (left_id, left_type, right_id, right_type) = if is_left {
                        (b_id, b_type.as_str(), target_node, target.node_type.as_str())
                    } else {
                        (target_node, target.node_type.as_str(), b_id, b_type.as_str())
                    };
                    for (out_port, in_port) in
                        find_auto_wire_pairs(&sess.graph, left_id, left_type, right_id, right_type, reg)
                    {
                        add_wire_checked(&mut sess.graph, left_id, &out_port, right_id, &in_port, reg, problems);
                    }
                }
            }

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
                .filter(|n| nset.contains(&n.id) && n.node_type != "start")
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
            let target = sess.graph.node(target_node).cloned().ok_or("target not found")?;
            sess.push_undo();
            // Detach old wires & heal old bridge first
            bridge_and_detach_node(&mut sess.graph, node_id);
            if let Some(n) = sess.graph.node_mut(node_id) {
                match (drop_gx, drop_gy) {
                    (Some(x), Some(y)) => {
                        n.gx = x.clamp(-10000, 10000);
                        n.gy = y.clamp(-10000, 10000);
                    }
                    _ => {
                        n.gx = match target_side {
                            PortSide::Out => (target.gx + 20).clamp(-10000, 10000),
                            PortSide::In => (target.gx - 20).clamp(-10000, 10000),
                        };
                        n.gy = target.gy;
                    }
                }
            }
            let ni = default_in_port(&ntype, reg);
            let no = default_out_port(&ntype, reg);
            match target_side {
                PortSide::Out => {
                    if let (Some(ni), Some(no)) = (ni, no) {
                        for w in &mut sess.graph.wires {
                            if w.from_node == target_node && w.from_port == target_port {
                                w.from_node = node_id;
                                w.from_port = no.clone();
                            }
                        }
                        add_wire_checked(&mut sess.graph, target_node, &target_port, node_id, &ni, reg, problems);
                    }
                }
                PortSide::In => {
                    if let (Some(ni), Some(no)) = (ni, no) {
                        for w in &mut sess.graph.wires {
                            if w.to_node == target_node && w.to_port == target_port {
                                w.to_node = node_id;
                                w.to_port = ni.clone();
                            }
                        }
                        add_wire_checked(&mut sess.graph, node_id, &no, target_node, &target_port, reg, problems);
                    }
                }
            }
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
                    message: "Cannot close an instant cycle — use a Flow (For each / Repeat) node for feedback".into(),
                    node_id: Some(to_node),
                    help: Some("Drop a For each node to loop round-by-round".into()),
                });
                return Ok(());
            }
            sess.push_undo();
            // Bitwig rule: an input port takes 1 wire (replace any existing wire on `to_node:to_port`)
            sess.graph
                .wires
                .retain(|w| !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(&mut sess.graph, from_node, &from_port, to_node, &to_port, reg, problems);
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
            // Check cycle against graph WITHOUT the wire being moved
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
            sess.graph.wires.retain(|w| w.id != wire_id && !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(&mut sess.graph, orig.from_node, &orig.from_port, to_node, &to_port, reg, problems);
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
            // Locked `container` anchor nodes can never be deleted (their wires can still be freely disconnected/rerouted!)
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

            // 1. Wire-only delete: removes ONLY the selected wires, leaves all nodes intact!
            if node_ids.is_empty() {
                let wset: HashSet<u32> = wire_ids.into_iter().collect();
                sess.graph.wires.retain(|w| !wset.contains(&w.id));
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            // 2. Single middle-node delete: auto-bridge incoming -> outgoing stream cord (Bitwig ref_15!)
            if node_ids.len() == 1 && wire_ids.is_empty() {
                let nid = node_ids[0];
                bridge_and_detach_node(&mut sess.graph, nid);
                sess.graph.nodes.retain(|n| n.id != nid);
                if sess.graph.solo_node_id == Some(nid) {
                    sess.graph.solo_node_id = None;
                }
                if sess.pinned_node_id == Some(nid) {
                    sess.pinned_node_id = None;
                }
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            // 3. Multi-selection / marquee (nodes + wires): remove selected nodes AND all touched/selected wires!
            let nset: HashSet<u32> = node_ids.into_iter().collect();
            let wset: HashSet<u32> = wire_ids.into_iter().collect();
            sess.graph.nodes.retain(|n| !nset.contains(&n.id));
            sess.graph
                .wires
                .retain(|w| !wset.contains(&w.id) && !nset.contains(&w.from_node) && !nset.contains(&w.to_node));
            if let Some(sid) = sess.graph.solo_node_id {
                if nset.contains(&sid) {
                    sess.graph.solo_node_id = None;
                }
            }
            if let Some(pid) = sess.pinned_node_id {
                if nset.contains(&pid) {
                    sess.pinned_node_id = None;
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetField { node_id, field, value } => {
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
                if !matches!(n.node_type.as_str(), "probe" | "start" | "container") {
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
            let any_change = sess
                .graph
                .nodes
                .iter()
                .any(|n| nset.contains(&n.id) && !matches!(n.node_type.as_str(), "probe" | "start" | "container") && n.bypassed != bypassed);
            if !any_change {
                return Ok(());
            }
            sess.push_undo();
            for n in &mut sess.graph.nodes {
                if nset.contains(&n.id) && !matches!(n.node_type.as_str(), "probe" | "start" | "container") {
                    n.bypassed = bypassed;
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetSolo { node_id } => {
            let next = match node_id {
                Some(nid) if sess.graph.solo_node_id == Some(nid) => None,
                Some(nid)
                    if sess
                        .graph
                        .node(nid)
                        .map(|n| !matches!(n.node_type.as_str(), "start" | "container"))
                        .unwrap_or(false) =>
                {
                    Some(nid)
                }
                _ => None,
            };
            if sess.graph.solo_node_id != next {
                sess.push_undo();
                sess.graph.solo_node_id = next;
            }
        }

        MatrixCommand::PromotePreCord { node_id, var_name } => {
            let Some(target) = sess.graph.node(node_id).cloned() else {
                return Err(format!("node {node_id} not found"));
            };
            let clean = var_name
                .trim()
                .trim_start_matches('$')
                .trim_start_matches('{')
                .trim_end_matches('}')
                .to_string();
            if clean.is_empty() {
                return Ok(());
            }
            let ident = if clean.chars().all(|c| c.is_ascii_digit()) {
                format!("ARG{clean}")
            } else {
                clean
            };
            sess.push_undo();
            let nid = sess.graph.alloc_node_id();
            let mut fields = reg.default_fields("set-var");
            fields.insert("name".into(), Value::String(ident.clone()));
            fields.insert(
                "value".into(),
                Value::String(if var_name.starts_with('$') && var_name[1..].chars().all(|c| c.is_ascii_digit()) {
                    format!("\"{var_name}\"")
                } else {
                    String::new()
                }),
            );
            fields.insert("exported".into(), Value::Bool(false));
            sess.graph.nodes.push(GraphNode {
                id: nid,
                node_type: "set-var".into(),
                gx: (target.gx - 18).clamp(-10000, 10000),
                gy: target.gy,
                gw: None,
                gh: None,
                fields,
                span: None,
                bypassed: false,
            });
            resolve_collisions(&mut sess.graph, &[nid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::RunInMatrix { force } => {
            let active_set = sess.graph.solo_node_id.map(|sid| sess.graph.ancestors_of(sid));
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
                        && n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false);
                    if !is_pure_script && matches!(r.spec.effect, NodeEffect::Changes | NodeEffect::Interactive) {
                        risky.push(r.spec.name.clone());
                    }
                }
            }
            if !risky.is_empty() && !force {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Writes disk ({}) — click 'Confirm Run' (or press ^R again) to run in Matrix.", risky.join(", ")),
                    node_id: None,
                    help: Some("Safety check for mutating nodes".into()),
                });
                return Ok(());
            }
            let bash = if let Some(sid) = sess.graph.solo_node_id {
                sess.graph.emit_bash_up_to(sid, reg)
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
                n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("").to_string()
            } else if n.node_type == "command" {
                n.fields.get("raw").and_then(|v| v.as_str()).unwrap_or("").to_string()
            } else {
                return Err("only Script / Command / Block nodes can be split".into());
            };
            let block_spool = if n.node_type == "block" {
                n.fields.get("spool_path").and_then(|v| v.as_str()).map(|s| s.to_string())
            } else {
                None
            };
            let sub = split_script_one_level(&code, reg, n.gx, n.gy)?;
            if sub.nodes.is_empty() {
                return Err("nothing to split".into());
            }
            sess.push_undo();
            let incoming: Vec<GraphWire> = sess.graph.wires.iter().filter(|w| w.to_node == node_id).cloned().collect();
            let outgoing: Vec<GraphWire> = sess.graph.wires.iter().filter(|w| w.from_node == node_id).cloned().collect();
            sess.graph.nodes.retain(|x| x.id != node_id);
            sess.graph.wires.retain(|w| w.from_node != node_id && w.to_node != node_id);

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
            // Re-attach external incoming/outgoing cables to the split boundary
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
            // Build temporary subgraph of selected nodes to emit their combined bash cleanly
            let mut sub = GraphState::new();
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            for n in &sess.graph.nodes {
                if nset.contains(&n.id) {
                    min_x = min_x.min(n.gx);
                    min_y = min_y.min(n.gy);
                    sub.nodes.push(n.clone());
                }
            }
            if sub.nodes.is_empty() {
                return Ok(());
            }
            for w in &sess.graph.wires {
                if nset.contains(&w.from_node) && nset.contains(&w.to_node) {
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
                .filter(|w| !nset.contains(&w.from_node) && nset.contains(&w.to_node))
                .cloned()
                .collect();
            let ext_out: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| nset.contains(&w.from_node) && !nset.contains(&w.to_node))
                .cloned()
                .collect();

            sess.graph.nodes.retain(|n| !nset.contains(&n.id));
            sess.graph
                .wires
                .retain(|w| !nset.contains(&w.from_node) && !nset.contains(&w.to_node));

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
            // Handle leading `|` (append pipeline to the rightmost tail node!)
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
            // Find rightmost node to append after
            let tail = sess
                .graph
                .nodes
                .iter()
                .max_by_key(|n| (n.gx, n.id))
                .cloned();
            let (base_x, base_y) = if append_pipe {
                tail.as_ref().map(|t| (t.gx + 20, t.gy)).unwrap_or((2, 2))
            } else {
                let max_y = sess.graph.nodes.iter().map(|n| n.gy).max().map(|y| y + 12).unwrap_or(2);
                (2, max_y)
            };

            let mut id_map = HashMap::new();
            let mut first_new = None;
            for pn in parsed.nodes {
                let old = pn.id;
                let nid = sess.graph.alloc_node_id();
                if first_new.is_none() {
                    first_new = Some(nid);
                }
                id_map.insert(old, nid);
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
            let fam = family.unwrap_or_else(|| "yours".into());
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
                let is_pure = n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false);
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
                (sub.emit_bash(reg), if all_pure && !sub.nodes.is_empty() { "pure" } else { "unknown" })
            };
            if bash_body.trim().is_empty() {
                return Err("cannot save empty bash as a node".into());
            }
            let (raw_kdl, raw_sh, raw_md) = render_saved_bundle(&slug, &name, &fam, effect_str, &bash_body);
            write_user_node_bundle(&raw_kdl, &raw_sh, Some(&raw_md), Some(&sess.cwd), project_only)?;
            *reg = NodeRegistry::load(Some(&sess.cwd));
        }

        MatrixCommand::SaveNodeConfig {
            node_type,
            source: raw_cfg,
            project_only,
        } => {
            let existing_sh = reg.get(&node_type).map(|r| r.run_sh.clone());
            let save_res = if !crate::nodes::looks_like_toml(&raw_cfg)
                && !raw_cfg.contains("bash ")
                && !raw_cfg.contains("bash{")
            {
                let sh = existing_sh.unwrap_or_else(|| STARTER_RUN_SH.to_string());
                write_user_node_bundle(&raw_cfg, &sh, None, Some(&sess.cwd), project_only)
            } else {
                write_user_node_config(&raw_cfg, Some(&sess.cwd), project_only)
            };
            match save_res {
                Ok((_spec, _path)) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Fix the KDL or bash syntax and save again".into()),
                    });
                }
            }
        }

        MatrixCommand::SaveNodeBundle {
            node_type,
            kdl_source,
            run_sh,
            readme_md,
            project_only,
        } => {
            let err_node_id = sess
                .graph
                .nodes
                .iter()
                .find(|n| n.node_type == node_type)
                .map(|n| n.id);
            let existing_readme = if readme_md.is_none() {
                reg.get(&node_type)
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
                    // Backfill any newly added control defaults on live canvas instances while
                    // preserving every existing field value and every wired edge (matched by port id!).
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
                        help: Some("Fix the node.kdl or run.sh syntax and save again — previous valid card kept intact".into()),
                    });
                }
            }
        }

        MatrixCommand::ReloadNodeBundles => {
            *reg = NodeRegistry::load(Some(&sess.cwd));
            for n in &mut sess.graph.nodes {
                let defs = reg.default_fields(&n.node_type);
                for (k, v) in defs {
                    n.fields.entry(k).or_insert(v);
                }
            }
        }

        MatrixCommand::ImportNodeFolder { folder_path, gx, gy } => {
            match import_node_folder(&folder_path, Some(&sess.cwd)) {
                Ok((spec, _dir)) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    sess.push_undo();
                    let nid = sess.graph.alloc_node_id();
                    sess.graph.nodes.push(GraphNode {
                        id: nid,
                        node_type: spec.id.clone(),
                        gx,
                        gy,
                        gw: None,
                        gh: None,
                        fields: reg.default_fields(&spec.id),
                        span: None,
                        bypassed: false,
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
            }
        }

        MatrixCommand::DuplicateFactoryNode { node_type } => {
            let item = reg
                .get(&node_type)
                .ok_or_else(|| format!("node '{node_type}' not found"))?;
            let new_id = format!("{}-custom", sanitize_slug(&item.spec.id, "node"));
            let new_name = format!("{} (custom)", item.spec.name);
            let dup_kdl = item
                .source
                .replace(&format!("node \"{}\"", item.spec.id), &format!("node \"{new_id}\""))
                .replace(&format!("name=\"{}\"", item.spec.name), &format!("name=\"{new_name}\""))
                .replace(&format!("family=\"{}\"", item.spec.family), "family=\"yours\"");
            let dup_sh = item.run_sh.clone();
            let dup_md = item.readme_md.clone();
            write_user_node_bundle(&dup_kdl, &dup_sh, Some(&dup_md), Some(&sess.cwd), false)?;
            *reg = NodeRegistry::load(Some(&sess.cwd));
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
                        help: Some("Only built-in factory nodes support Factory Reset".into()),
                    });
                }
            }
        }

        MatrixCommand::DeleteUserNode { node_type } => {
            match delete_user_node(&node_type, Some(&sess.cwd)) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only custom user/project .toml nodes on disk can be deleted".into()),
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

        MatrixCommand::DiveSubGrid { node_id, lane } => {
            if sess.subgrid_stack.len() >= MAX_SUBGRID_DEPTH {
                return Err(format!("max Sub-Grid nesting depth ({MAX_SUBGRID_DEPTH}) reached"));
            }
            let node = sess
                .graph
                .node(node_id)
                .cloned()
                .ok_or_else(|| format!("node {node_id} not found"))?;
            if !can_dive_node_type(&node.node_type) {
                return Err(format!("node '{}' cannot be opened as a Sub-Grid", node.node_type));
            }

            let parent_ctx = sess.active_context_vars();
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.as_deref())
            } else {
                (None, None)
            };
            let (_scopes, _effects, parent_taken_lanes, parent_data_out) =
                evaluate_live_preview(&sess.graph, reg, &sess.cwd, pin_id, sp_path, &parent_ctx);

            // Inherit evaluated parent `set-var` variables into the Sub-Grid context!
            let mut extra_vars: Vec<(String, String)> = Vec::new();
            for pn in &sess.graph.nodes {
                if pn.node_type == "set-var" && !pn.bypassed {
                    if let Some(vn) = pn.fields.get("name").and_then(|v| v.as_str()).map(|s| s.trim()) {
                        if !vn.is_empty() {
                            let val = parent_data_out
                                .get(&pn.id)
                                .map(|b| String::from_utf8_lossy(b).trim_end_matches(&['\r', '\n'][..]).to_string())
                                .unwrap_or_else(|| {
                                    pn.fields
                                        .get("value")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string()
                                });
                            extra_vars.push((vn.to_string(), val));
                        }
                    }
                }
            }

            let (available_lanes, active_lane, iter_var, iter_items, taken_lane) =
                match node.node_type.as_str() {
                    "if-cond" => {
                        let tl = parent_taken_lanes.get(&node_id).cloned();
                        let chosen = match lane.as_deref() {
                            Some("else") => "else",
                            Some("then") => "then",
                            _ => "then",
                        };
                        (
                            vec!["then".to_string(), "else".to_string()],
                            chosen.to_string(),
                            None,
                            Vec::new(),
                            tl,
                        )
                    }
                    "for-each" => {
                        let var = node
                            .fields
                            .get("var")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("f")
                            .to_string();
                        let items = if let Some(iw) = sess
                            .graph
                            .wires
                            .iter()
                            .find(|w| w.to_node == node_id && matches!(w.role, WireRole::List | WireRole::Capture))
                        {
                            parent_data_out
                                .get(&iw.from_node)
                                .map(|b| {
                                    String::from_utf8_lossy(b)
                                        .lines()
                                        .take(64)
                                        .map(|s| s.to_string())
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default()
                        } else {
                            let pat = node
                                .fields
                                .get("pattern")
                                .and_then(|v| v.as_str())
                                .unwrap_or("*.log");
                            compute_for_each_items(pat, &sess.cwd)
                        };
                        (vec!["body".to_string()], "body".to_string(), Some(var), items, None)
                    }
                    "while-lines" => {
                        let var = node
                            .fields
                            .get("var")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("line")
                            .to_string();
                        let items = sess
                            .graph
                            .wires
                            .iter()
                            .find(|w| w.to_node == node_id && w.role == WireRole::Pipe)
                            .and_then(|iw| parent_data_out.get(&iw.from_node))
                            .map(|b| {
                                String::from_utf8_lossy(b)
                                    .lines()
                                    .take(64)
                                    .map(|s| s.to_string())
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        (vec!["body".to_string()], "body".to_string(), Some(var), items, None)
                    }
                    "func-def" => {
                        let s1 = node
                            .fields
                            .get("sample_arg1")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if !s1.is_empty() {
                            extra_vars.push(("$1".to_string(), s1));
                        }
                        (vec!["body".to_string()], "body".to_string(), None, Vec::new(), None)
                    }
                    _ => (vec!["code".to_string()], "code".to_string(), None, Vec::new(), None),
                };

            let field_name = lane_field_name(&node.node_type, &active_lane);
            let body_text = node
                .fields
                .get(field_name)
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
                lane: active_lane,
                available_lanes,
                iter_var,
                iter_index: 0,
                iter_items,
                taken_lane,
                extra_vars,
                pre_edit_parent: None,
            });
        }

        MatrixCommand::SwitchSubGridLane { lane } => {
            let Some(frame) = sess.subgrid_stack.last_mut() else {
                return Err("not inside a Sub-Grid".into());
            };
            if !frame.available_lanes.contains(&lane) {
                return Err(format!("lane '{lane}' not available in this Sub-Grid"));
            }
            if frame.lane == lane {
                return Ok(());
            }
            let snap = if frame.pre_edit_parent.is_none() {
                Some(frame.parent_graph.clone())
            } else {
                None
            };
            let changed = fold_into_parent(
                &mut frame.parent_graph,
                frame.parent_node_id,
                &frame.parent_node_type,
                &frame.lane,
                &sess.graph,
                reg,
            );
            if changed && frame.pre_edit_parent.is_none() {
                frame.pre_edit_parent = snap;
            }
            frame.lane = lane;
            let field_name = lane_field_name(&frame.parent_node_type, &frame.lane);
            let next_body = frame
                .parent_graph
                .node(frame.parent_node_id)
                .and_then(|n| n.fields.get(field_name))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            sess.graph = parse_subgrid_lane_body(&next_body, reg, problems);
            sess.undo.clear();
            sess.redo.clear();
        }

        MatrixCommand::SetSubGridIter { index } => {
            if let Some(frame) = sess.subgrid_stack.last_mut() {
                if !frame.iter_items.is_empty() {
                    frame.iter_index = index.min(frame.iter_items.len() - 1);
                }
            }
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
                    &frame.parent_node_type,
                    &frame.lane,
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
            let hint = name.as_deref().unwrap_or(&sess.title);
            sess.scratch = Some(write_scratch_script(hint, &bash)?);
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
    if node_type == "probe" {
        (22, 13)
    } else if matches!(node_type, "script" | "awk" | "jq") {
        (18, 10)
    } else {
        (16, 9)
    }
}

fn node_grid_size(node: &GraphNode, reg: &NodeRegistry) -> (i32, i32) {
    let (def_w, def_h) = node_type_default_size(&node.node_type, reg);
    (
        node.gw.unwrap_or(def_w).clamp(14, 64),
        node.gh.unwrap_or(def_h).clamp(8, 42),
    )
}

/// Bitwig-style zero-padding auto-push overlap prevention:
/// - Allows tight / flush side-by-side placement (`pad = 0`)
/// - Shallow vertical skim (`ov_y <= 2 && ov_x >= 3`) pushes vertically instead of scattering horizontal chains!
/// - Otherwise shifts along the minimum directional escape axis.
fn resolve_collisions(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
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
                if anchors.contains(&bid) && !anchors.contains(&aid) {
                    continue;
                }
                if anchors.contains(&aid) && anchors.contains(&bid) {
                    continue;
                }
                if !anchors.contains(&aid) && !anchors.contains(&bid) && aid > bid {
                    continue;
                }
                // Strict interior overlap only (pad = 0): flush / abutted nodes NEVER push!
                let overlap_x = ax < bx + bw && ax + aw > bx;
                let overlap_y = ay < by + bh && ay + ah > by;
                if overlap_x && overlap_y {
                    let ov_x = (ax + aw).min(bx + bw) - ax.max(bx);
                    let ov_y = (ay + ah).min(by + bh) - ay.max(by);
                    let push_right = (ax + aw) - bx;
                    let push_left = (bx + bw) - ax;
                    let push_down = (ay + ah) - by;
                    let push_up = (by + bh) - ay;
                    // Shallow vertical skim tie-breaker: skimming top/bottom edge pushes vertically, preserving horizontal chains!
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

/// 1D breadth-first rightward collision solver for Bitwig module-on-module docking:
/// keeps anchored modules locked flush against each other and slides colliding downstream
/// neighbors cleanly rightward without altering their rows.
fn resolve_collisions_rightward(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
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
                if !anchors.contains(&aid) && aid > bid {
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

/// Compatibility rule for AUTO-WIRING on drop (hard safety guard: NEVER auto-wire `stderr` -> `stream`!).
fn auto_wire_compatible(out_kind: PortKind, in_kind: PortKind) -> bool {
    if matches!(out_kind, PortKind::Stderr) && !matches!(in_kind, PortKind::Stderr | PortKind::Any) {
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
        (PortKind::Stream, PortKind::Value | PortKind::List)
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
        (PortKind::Stderr, PortKind::Stream) => 25,
        _ => 20,
    };
    let primary_bonus = if out_id == "out" { 4 } else { 0 } + if in_id == "in" { 4 } else { 0 };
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

/// Parallel Row-Aligned Multi-Port Auto-Wire (Bitwig Grid + Unix safety):
///  - Pass 1: pair ALL open compatible facing `(out, in)` ports sharing the same vertical row
///    (never auto-wiring `stderr -> stream` on drop!).
///  - Pass 2: if Pass 1 yields 0 matches, pick at most 1 best compatible pair (preferring exact `PortKind`).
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

    // Pass 1: row-aligned facing ports (comparing normalized vertical center `(idx + 0.5) / count`)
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
            if graph.wires.iter().any(|w| w.to_node == right_id && w.to_port == *iid) {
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

    // Pass 2: fallback to at most 1 best compatible pair (preferring exact PortKind, blocking `stderr -> stream`)
    let mut best: Option<(i32, String, String)> = None;
    for (oid, ok) in &outs {
        for (iid, ik) in &ins {
            if !auto_wire_compatible(*ok, *ik) {
                continue;
            }
            if graph.wires.iter().any(|w| w.to_node == right_id && w.to_port == *iid) {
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
            .map(|(bid, bk)| (port_pair_priority(w.kind, *bk, &w.from_port, bid), bid.clone()))
            .max_by_key(|(s, _)| *s)
        else {
            continue;
        };
        let Some((out_score, b_out_id)) = b_outs
            .iter()
            .filter(|(_, bk)| auto_wire_compatible(*bk, target_in_kind))
            .map(|(bid, bk)| (port_pair_priority(*bk, target_in_kind, bid, &w.to_port), bid.clone()))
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
    // Only auto-splice on right-drop when the target has a single unambiguous downstream wire!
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
    Some((w.id, w.from_port.clone(), w.to_node, w.to_port.clone(), b_in_id, b_out_id))
}

fn default_in_port(node_type: &str, reg: &NodeRegistry) -> Option<String> {
    let r = reg.get(node_type)?;
    r.spec
        .ports
        .inputs
        .first()
        .map(|p| p.id.clone())
        .or_else(|| r.spec.ui.controls.iter().find(|c| c.port).map(|c| format!("arg:{}", c.field)))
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
        if fn_node.node_type == "start" {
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
        if tn.node_type == "and-then" {
            return (PortKind::Status, WireRole::TriggerOk);
        }
        if tn.node_type == "or-else" {
            return (PortKind::Status, WireRole::TriggerFail);
        }
        // Universal Scope (`probe`) adapts wire kind/role to whatever source port plugs into it!
        if tn.node_type == "probe" {
            if from_port == "status" {
                return (PortKind::Status, WireRole::TriggerOk);
            }
            if let Some(fn_node) = graph.node(from_node) {
                if fn_node.node_type == "set-var" {
                    return (PortKind::Value, WireRole::Capture);
                }
                if let Some(r) = reg.get(&fn_node.node_type) {
                    if let Some(p) = r.spec.ports.outputs.iter().find(|p| p.id == from_port) {
                        return match p.kind {
                            PortKind::Value => (PortKind::Value, WireRole::Capture),
                            PortKind::List => (PortKind::List, WireRole::List),
                            PortKind::Status | PortKind::Trigger => (PortKind::Status, WireRole::TriggerOk),
                            PortKind::Stderr => (PortKind::Stderr, WireRole::Stderr),
                            _ => (PortKind::Stream, WireRole::Pipe),
                        };
                    }
                }
            }
            return (PortKind::Stream, WireRole::Pipe);
        }
    }
    if let Some(tn) = graph.node(to_node) {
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
    graph.wires.retain(|w| w.from_node != nid && w.to_node != nid);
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

pub fn build_view(sess: &SessionData, reg: &NodeRegistry, mut problems: Vec<Diagnostic>) -> GraphView {
    let bash = fold_full_bash(sess, reg);
    let ctx_vars = sess.active_context_vars();
    let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
        (sess.pinned_node_id, sess.spool_path.as_deref())
    } else {
        (None, None)
    };
    let (scopes, mut effects, taken_lanes, _data_out) = evaluate_live_preview(
        &sess.graph,
        reg,
        &sess.cwd,
        pin_id,
        sp_path,
        &ctx_vars,
    );
    if sess
        .last_run
        .as_ref()
        .map(|r| if r.data_rev > 0 { r.data_rev == sess.data_rev } else { r.rev == sess.rev })
        .unwrap_or(false)
    {
        for ef in &mut effects {
            ef.executed = true;
        }
    }
    for n in &sess.graph.nodes {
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
    }

    let mut mutating_nodes = Vec::new();
    let mut touched_files = Vec::new();
    let routed_set = sess.graph.active_routed_nodes(reg);

    let nodes: Vec<NodeView> = sess
        .graph
        .nodes
        .iter()
        .map(|n| {
            let item = reg.get(&n.node_type);
            let spec = item.map(|r| &r.spec);
            let effect = spec.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
            let name = spec.map(|s| s.name.clone()).unwrap_or_else(|| n.node_type.clone());
            let summary = spec.map(|s| s.summary.clone()).unwrap_or_default();
            let family = spec.map(|s| s.family.clone()).unwrap_or_else(|| "shell".into());
            let is_frame = spec.map(|s| s.ui.frame).unwrap_or(false);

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
                    let conn = sess.graph.wires.iter().any(|w| w.to_node == n.id && w.to_port == p.id);
                    ports_in.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::In,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        visible_default: true,
                        field: None,
                    });
                }
                for c in &sp.ui.controls {
                    if c.port {
                        let pid = format!("arg:{}", c.field);
                        let conn = sess.graph.wires.iter().any(|w| w.to_node == n.id && w.to_port == pid);
                        ports_in.push(PortView {
                            id: pid,
                            side: PortSide::In,
                            kind: PortKind::Value,
                            label: c.label.clone(),
                            help: c.help.clone(),
                            connected: conn,
                            visible_default: true,
                            field: Some(c.field.clone()),
                        });
                    }
                }
            }

            let mut ports_out = Vec::new();
            if let Some(sp) = spec {
                for p in &sp.ports.outputs {
                    let conn = sess.graph.wires.iter().any(|w| w.from_node == n.id && w.from_port == p.id);
                    ports_out.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::Out,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        visible_default: true,
                        field: None,
                    });
                }
            }
            if sess.graph.wires.iter().any(|w| w.from_node == n.id && w.from_port == "stderr") {
                ports_out.push(PortView {
                    id: "stderr".into(),
                    side: PortSide::Out,
                    kind: PortKind::Stderr,
                    label: "stderr".into(),
                    help: "standard error stream (2>)".into(),
                    connected: true,
                    visible_default: true,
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
                            let wired = sess.graph.wires.iter().any(|w| w.to_node == n.id && w.to_port == pid);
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
                                has_port: c.port,
                                wired,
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
                let raw_cmd = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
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
                let raw_cmd = n.fields.get("cmd").and_then(|v| v.as_str()).unwrap_or("").trim();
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
                n.fields.get("wrap_cwd").and_then(|v| v.as_bool()).unwrap_or(false)
            } else {
                false
            };

            let badge = compute_badge(n, spec, scope, &sess.cwd, can_split);
            let hero_value = if spec.and_then(|s| s.ui.display.as_deref()) == Some("big_num") {
                if n.bypassed {
                    Some("—".to_string())
                } else {
                    scope
                        .and_then(|sc| sc.out_head.first())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or_else(|| Some("—".to_string()))
                }
            } else {
                None
            };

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
            let layout = spec
                .map(|sp| {
                    if !sp.ui.layout.is_empty() {
                        sp.ui.layout.clone()
                    } else {
                        synthesize_default_layout(sp)
                    }
                })
                .unwrap_or_default();
            let resizable = spec.map(|sp| sp.ui.resizable).unwrap_or(false) || n.node_type == "probe";
            let is_pure_override = (n.node_type == "script" || n.node_type == "block")
                && n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false);
            let ran_fresh = sess
                .last_run
                .as_ref()
                .map(|r| if r.data_rev > 0 { r.data_rev == sess.data_rev } else { r.rev == sess.rev })
                .unwrap_or(false);
            let needs_trigger = !n.bypassed
                && !ran_fresh
                && !has_spool
                && match effect {
                    NodeEffect::Changes | NodeEffect::Interactive => true,
                    NodeEffect::Unknown => {
                        !is_pure_override
                            && scope.map(|sc| sc.exit_code.is_none() && sc.out_lines == 0).unwrap_or(true)
                    }
                    _ => false,
                };
            let unrouted = routed_set
                .as_ref()
                .map(|r| !r.contains(&n.id) && !matches!(n.node_type.as_str(), "start" | "container" | "out" | "probe"))
                .unwrap_or(false);

            let mut preview_wired_args: HashMap<String, String> = HashMap::new();
            let is_arith = reg.is_arithmetic_node(&n.node_type);
            for cw in sess.graph.wires.iter().filter(|w| w.to_node == n.id && w.role == WireRole::Capture) {
                let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
                let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
                let src = sess.graph.node(cw.from_node);
                let expr = if src.map(|s| s.node_type == "set-var").unwrap_or(false) {
                    let vn = src
                        .and_then(|s| s.fields.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("VAR");
                    match (mode, is_arith) {
                        (PortMode::Int, true) => format!("${{{vn}:-0}}"),
                        (PortMode::Int, false) => format!("\"$(( ${{{vn}:-0}} ))\""),
                        _ => format!("\"${vn}\""),
                    }
                } else {
                    let src_cmd = src
                        .map(|s| reg.render_bash(&s.node_type, &s.fields, &HashMap::new()))
                        .unwrap_or_else(|| "…".into());
                    match (mode, is_arith) {
                        (PortMode::Int, true) => format!("$({src_cmd})"),
                        (PortMode::Int, false) => format!("\"$(( $({src_cmd}) ))\""),
                        _ => format!("\"$({src_cmd})\""),
                    }
                };
                preview_wired_args.insert(field, expr);
            }
            let node_bash = reg.render_bash(&n.node_type, &n.fields, &preview_wired_args);
            let mut defined_vars: HashSet<String> = sess
                .graph
                .nodes
                .iter()
                .filter(|x| x.node_type == "set-var")
                .filter_map(|x| x.fields.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .collect();
            for (ck, _) in &ctx_vars {
                defined_vars.insert(ck.trim_start_matches('$').to_string());
            }
            for frame in &sess.subgrid_stack {
                if let Some(ref iv) = frame.iter_var {
                    defined_vars.insert(iv.clone());
                }
                if frame.parent_node_type == "func-def" {
                    defined_vars.insert("1".into());
                    defined_vars.insert("2".into());
                }
            }
            let pre_cords = if n.node_type == "probe" {
                Vec::new()
            } else if n.node_type == "set-var" {
                let self_name = n.fields.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let mut def = defined_vars.clone();
                if !self_name.is_empty() {
                    def.insert(self_name.to_string());
                }
                let val_str = n.fields.get("value").and_then(|v| v.as_str()).unwrap_or("");
                if n.fields.get("literal").and_then(|v| v.as_bool()).unwrap_or(false) {
                    Vec::new()
                } else {
                    extract_pre_cords(val_str, &def)
                }
            } else {
                let mut node_def = defined_vars.clone();
                if matches!(n.node_type.as_str(), "for-each" | "while-lines") {
                    if let Some(lv) = n.fields.get("var").and_then(|v| v.as_str()).map(|s| s.trim()) {
                        if !lv.is_empty() {
                            node_def.insert(lv.to_string());
                        }
                    }
                } else if n.node_type == "func-def" {
                    for d in ["1", "2", "3", "4", "5", "6", "7", "8", "9"] {
                        node_def.insert(d.to_string());
                    }
                }
                if let Some(sp) = spec {
                    for c in &sp.ui.controls {
                        node_def.insert(c.field.clone());
                    }
                }
                extract_pre_cords(&node_bash, &node_def)
            };
            let supports_extra_flags = reg.supports_extra_flags(&n.node_type);
            let extra_flags = n
                .fields
                .get("extra_flags")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let recipes: Vec<RecipeView> = spec
                .map(|sp| {
                    sp.ui
                        .recipes
                        .iter()
                        .map(|rc| RecipeView {
                            label: rc.label.clone(),
                            fields: rc
                                .fields
                                .iter()
                                .map(|(k, v)| (k.clone(), toml_to_json_pub(v)))
                                .collect(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mock_pick = n
                .fields
                .get("mock_pick")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let can_dive = can_dive_node_type(&n.node_type);
            let taken_lane = taken_lanes.get(&n.id).cloned();
            let iter_count = if n.node_type == "for-each" {
                let pat = n.fields.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
                compute_for_each_items(pat, &sess.cwd).len()
            } else if n.node_type == "while-lines" {
                scope.map(|sc| sc.in_lines).unwrap_or(0)
            } else {
                0
            };
            let missing_bins = spec
                .map(|sp| crate::nodes::find_missing_bins(&sp.requires))
                .unwrap_or_default();
            let src_text = item.map(|r| r.source.clone()).unwrap_or_default();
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
                hero_value,
                pin_label,
                is_frame,
                can_split,
                can_dive,
                taken_lane,
                iter_count,
                bypassed: n.bypassed,
                soloed: sess.graph.solo_node_id == Some(n.id),
                locked: n.node_type == "container",
                pre_cords,
                block_cwd,
                source_mode,
                scope_mode,
                wrap_cwd,
                has_spool,
                supports_extra_flags,
                extra_flags,
                recipes,
                missing_bins,
                mock_pick,
                is_user_node: item.map(|r| r.is_user).unwrap_or(false),
                can_delete: item.map(|r| r.base_dir.is_some() && !r.has_factory_default).unwrap_or(false),
                has_factory_default: item.map(|r| r.has_factory_default).unwrap_or(false),
                is_factory_override: item.map(|r| r.is_factory_override).unwrap_or(false),
                kdl_source: src_text.clone(),
                run_sh: item.map(|r| r.run_sh.clone()).unwrap_or_default(),
                readme_md: item.map(|r| r.readme_md.clone()).unwrap_or_default(),
                bundle_dir: item
                    .and_then(|r| r.bundle_dir.as_ref())
                    .map(|p| p.to_string_lossy().to_string()),
                toml_source: src_text,
            }
        })
        .collect();

    let node_needs_trigger: HashMap<u32, bool> = nodes.iter().map(|n| (n.id, n.needs_trigger)).collect();
    let wires: Vec<WireView> = sess
        .graph
        .wires
        .iter()
        .map(|w| {
            let split_fanout = w.role == WireRole::Pipe && sess.graph.out_stream_degree(w.from_node, &w.from_port) >= 2;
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
            let ran_empty = !gated
                && !active
                && !needs_run
                && from_sc.and_then(|sc| sc.exit_code).is_some();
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

            // Hide static line-count badges on idle wires (hovering shows full live peek tooltip!)
            let badge: Option<String> = None;

            let from_is_var = sess.graph.node(w.from_node).map(|n| n.node_type == "set-var").unwrap_or(false);
            let to_is_probe = sess.graph.node(w.to_node).map(|n| n.node_type == "probe").unwrap_or(false);
            let to_mode = sess.graph.node(w.to_node).map(|tn| reg.input_port_mode(&tn.node_type, &w.to_port));
            let adapter_label = if to_is_probe {
                None
            } else if w.role == WireRole::Capture && to_mode == Some(PortMode::Int) {
                Some(if from_is_var { "$((VAR))".into() } else { "$((…))".into() })
            } else if w.role == WireRole::Capture && !from_is_var {
                Some("$(…)".into())
            } else if w.role == WireRole::Capture && from_is_var {
                Some("$VAR".into())
            } else if w.role == WireRole::Pipe && from_is_var {
                Some("printf".into())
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
                split_fanout,
                badge,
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
                lane: if fr.available_lanes.len() > 1 {
                    Some(fr.lane.clone())
                } else {
                    None
                },
            });
        }
        SubGridView {
            depth: sess.subgrid_stack.len(),
            node_id: top.parent_node_id,
            node_type: top.parent_node_type.clone(),
            label: top.label.clone(),
            lane: top.lane.clone(),
            available_lanes: top.available_lanes.clone(),
            taken_lane: top.taken_lane.clone(),
            iter_var: top.iter_var.clone(),
            iter_index: top.iter_index,
            iter_items: top.iter_items.clone(),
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
        bash,
        palette: reg.to_palette_views(),
        nodes,
        wires,
        snap_rules: SnapRules {
            forbidden_pairs: sess.graph.forbidden_pairs(),
        },
        scopes,
        problems,
        effects,
        guard_rail,
        scratch: sess.scratch.clone(),
        last_run: sess.last_run.clone(),
        solo_node_id: sess.graph.solo_node_id,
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
        if non_empty.len() >= 2 && non_empty.iter().all(|l| l.starts_with('{') && l.ends_with('}')) {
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
        return (None, "⚡ Needs ^R to run".into(), Vec::new());
    }
    let Some(sc) = from_sc else {
        return (None, "Idle · no data yet".into(), Vec::new());
    };
    match w.role {
        WireRole::TriggerOk | WireRole::TriggerFail => {
            let code = sc.exit_code;
            let hdr = match code {
                Some(0) => format!("exit 0 ✓{}", sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()),
                Some(c) => format!("exit {c} ✕{}", sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()),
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
    matches!(
        node_type,
        "if-cond" | "for-each" | "while-lines" | "func-def" | "block" | "script"
    )
}

fn lane_field_name(node_type: &str, lane: &str) -> &'static str {
    match (node_type, lane) {
        ("if-cond", "else") => "else_body",
        ("if-cond", _) => "then_body",
        ("for-each" | "while-lines" | "func-def", _) => "body",
        _ => "code",
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let clean = s.replace('\n', " ");
    let t = clean.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        let mut out: String = t.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn subgrid_label(n: &GraphNode) -> String {
    match n.node_type.as_str() {
        "if-cond" => {
            let cond = n.fields.get("cond").and_then(|v| v.as_str()).unwrap_or("[ ... ]");
            format!("if {}", truncate_str(cond, 22))
        }
        "for-each" => {
            let var = n.fields.get("var").and_then(|v| v.as_str()).unwrap_or("f");
            let pat = n.fields.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
            format!("for {var} in {}", truncate_str(pat, 18))
        }
        "while-lines" => {
            let var = n.fields.get("var").and_then(|v| v.as_str()).unwrap_or("line");
            format!("while read {var}")
        }
        "func-def" => {
            let name = n.fields.get("name").and_then(|v| v.as_str()).unwrap_or("fn");
            format!("{name}()")
        }
        "block" => n
            .fields
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Block")
            .to_string(),
        _ => "script".to_string(),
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
            });
            g
        }
    }
}

fn fold_into_parent(
    parent_graph: &mut GraphState,
    parent_node_id: u32,
    parent_node_type: &str,
    lane: &str,
    inner_graph: &GraphState,
    reg: &NodeRegistry,
) -> bool {
    let new_body = if inner_graph.nodes.is_empty() {
        String::new()
    } else {
        inner_graph.emit_bash(reg)
    };
    let field = lane_field_name(parent_node_type, lane);
    let mut changed = false;
    if let Some(n) = parent_graph.node_mut(parent_node_id) {
        let old_val = n.fields.get(field).and_then(|v| v.as_str()).unwrap_or("");
        if old_val.trim() != new_body.trim() {
            n.fields.insert(field.to_string(), Value::String(new_body));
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
    if sess.subgrid_stack.is_empty() {
        return sess.graph.emit_bash(reg);
    }
    let mut cur = sess.graph.clone();
    for frame in sess.subgrid_stack.iter().rev() {
        let mut parent = frame.parent_graph.clone();
        fold_into_parent(
            &mut parent,
            frame.parent_node_id,
            &frame.parent_node_type,
            &frame.lane,
            &cur,
            reg,
        );
        cur = parent;
    }
    cur.emit_bash(reg)
}

/// Extract up to 3 unwired `$VAR` / `${VAR}` / `$1` references for Bitwig-style Pre-Cord stubs.
/// Skips `#` Bash comments (outside quotes, at token boundaries) so commented documentation
/// like `# $pattern` in `run.sh` never generates phantom Pre-Cord pills.
fn extract_pre_cords(bash: &str, defined: &HashSet<String>) -> Vec<String> {
    let bytes = bash.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut in_sgl = false;
    let mut in_dbl = false;
    let mut at_token_start = true;
    while i < bytes.len() && out.len() < 3 {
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
                if j > i + 2 && j < bytes.len() && (bytes[j] == b'}' || bytes[j] == b':' || bytes[j] == b'-') {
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
                "HOME" | "USER" | "PATH" | "SHELL" | "TERM" | "IFS" | "f" | "line"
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
                && matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')');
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
        let is_pure = n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false);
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
