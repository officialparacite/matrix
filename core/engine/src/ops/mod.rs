//! Semantic patching commands and `GraphView` projection for `matrix-engine`.
mod bundles;
mod debug;
mod layout;
mod patch;
mod subgrid;
mod view;
mod wiring;

pub use subgrid::fold_full_bash;
pub use view::{build_view, sniff_stream_shape};

use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::nodes::{materialize_node_bundle_with_reg, NodeRegistry};
use crate::protocol::*;
use crate::quoting::sanitize_slug;
use crate::session::{
    delete_session, load_session, lock_session, save_session, write_scratch_script, SessionData,
};
use crate::shfmt::parse_bash_to_graph;
use layout::node_grid_size;
use serde_json::Value;
use std::collections::HashMap;
use view::build_view_and_cache;

fn scratch_stem(sess: &SessionData) -> String {
    let base = sess.title.trim_end_matches(".sh");
    let sid = sanitize_slug(&sess.session_id, "s");
    let short_sid = if sid.len() > 12 { &sid[..12] } else { &sid };
    format!("{base}-{short_sid}")
}


pub fn dispatch_command(session_id: &str, cmd: MatrixCommand) -> Result<GraphView, String> {
    let lock_id = match &cmd {
        MatrixCommand::OpenSession { session_id: sid, .. } => sid.as_str(),
        _ => session_id,
    };
    let lock = lock_session(lock_id)?;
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
                    let container_matches = if mode == SessionMode::Container {
                        let cur_container = existing.graph.nodes.iter().find(|n| n.node_type == "container").or_else(|| {
                            existing
                                .subgrid_stack
                                .first()
                                .and_then(|fr| fr.parent_graph.nodes.iter().find(|n| n.node_type == "container"))
                        });
                        let same_bid = match (block_id, cur_container.and_then(|n| n.fields.get("block_id")).and_then(|v| v.as_u64())) {
                            (Some(want), Some(have)) => want == have,
                            _ => true,
                        };
                        let same_stage = match cur_container.and_then(|n| n.fields.get("stage")).and_then(|v| v.as_u64()) {
                            Some(have) => stage as u64 == have,
                            None => true,
                        };
                        same_bid && same_stage
                    } else {
                        true
                    };
                    let same_origin = existing.mode == mode
                        && (existing.cwd == cwd || existing.orig_cwd == cwd)
                        && existing.file == file
                        && container_matches
                        && (!matches!(mode, SessionMode::Block | SessionMode::Scratch)
                            || existing.origin_cmd == cmd);
                    if same_origin {
                        let mut meta_changed = false;
                        if let Some(sp) = spool_path {
                            if existing.spool_path.as_deref() != Some(sp.as_str()) {
                                meta_changed = true;
                            }
                            existing.spool_path = Some(sp.clone());
                            for n in &mut existing.graph.nodes {
                                if n.node_type == "container" {
                                    n.fields.insert("spool_path".into(), Value::String(sp.clone()));
                                }
                            }
                            for fr in &mut existing.subgrid_stack {
                                for n in &mut fr.parent_graph.nodes {
                                    if n.node_type == "container" {
                                        n.fields.insert("spool_path".into(), Value::String(sp.clone()));
                                    }
                                }
                            }
                        }
                        if mode == SessionMode::Container {
                            for n in existing.graph.nodes.iter_mut().chain(
                                existing.subgrid_stack.iter_mut().flat_map(|fr| fr.parent_graph.nodes.iter_mut()),
                            ) {
                                if n.node_type == "container" {
                                    if let Some(ec) = exit_code {
                                        if n.fields.get("exit_code").and_then(|v| v.as_i64()) != Some(ec as i64) {
                                            n.fields.insert("exit_code".into(), Value::Number(ec.into()));
                                            meta_changed = true;
                                        }
                                    }
                                    if let Some(tl) = total_lines {
                                        if n.fields.get("total_lines").and_then(|v| v.as_u64()) != Some(tl as u64) {
                                            n.fields.insert("total_lines".into(), Value::Number((tl as u64).into()));
                                            meta_changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        if meta_changed {
                            existing.clear_debug_playhead();
                            existing.data_rev = existing.data_rev.saturating_add(1);
                            existing.can_split_cache = None;
                        }
                        let bash = fold_full_bash(&existing, &reg);
                        if !bash.trim().is_empty() {
                            existing.scratch =
                                write_scratch_script(&scratch_stem(&existing), &bash).ok();
                        } else if let Some(old) = existing.scratch.take() {
                            let _ = std::fs::remove_file(old.path);
                        }
                        let view = build_view_and_cache(&mut existing, &reg, Vec::new(), Some(bash));
                        save_session(&existing)?;
                        return Ok(view);
                    }
                }
            }
            // Overwriting an existing session: sweep any old `dbg-<sid>-*` spools first!
            crate::session::cleanup_debug_files(&sid, None, None);
            let origin_cmd = cmd.clone();
            let (title, raw_bash) = if let Some(ref f) = file {
                let text = crate::quoting::read_file_bounded_utf8(std::path::Path::new(f), 4 * 1024 * 1024)?;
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
                        GraphState::from_raw_script(&raw_bash, &reg)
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
                    let tails: Vec<GraphNode> = graph
                        .nodes
                        .iter()
                        .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap"))
                        .filter(|n| {
                            !graph
                                .wires
                                .iter()
                                .any(|w| w.from_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Capture))
                        })
                        .cloned()
                        .collect();
                    // Only auto-add a single `OUT` when there is 1 independent pipeline tail
                    // (multi-statement scripts stay un-gated by a single `OUT` so other statements don't vanish!).
                    if tails.len() == 1 {
                        let tn = &tails[0];
                        let has_out_port = reg
                            .get(&tn.node_type)
                            .map(|r| r.spec.ports.outputs.iter().any(|p| p.id == "out"))
                            .unwrap_or(false);
                        if has_out_port {
                            let (tw, _) = node_grid_size(tn, &reg);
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

            let mut sess = SessionData::new(sid.clone(), mode, title, cwd, graph);
            sess.origin_cmd = origin_cmd;
            sess.file = file;
            sess.spool_path = spool_path;
            sess.edited_stage = edited_stage;
            sess.pinned_node_id = pinned_node_id;
            let bash = fold_full_bash(&sess, &reg);
            if !bash.trim().is_empty() {
                sess.scratch = write_scratch_script(&scratch_stem(&sess), &bash).ok();
            }
            let view = build_view_and_cache(&mut sess, &reg, problems, Some(bash));
            save_session(&sess)?;
            Ok(view)
        }
        MatrixCommand::CloseSession => {
            let loaded = load_session(session_id);
            // Always clean up session file + debug spools even when session JSON is corrupt,
            // and unlink the lock inode while STILL holding `LOCK_EX` so `.lock` files never leak!
            delete_session(session_id);
            lock.unlink_if_orphan_and_unlock(lock_id);
            match loaded {
                Ok(sess) => Ok(GraphView {
                    rev: sess.rev,
                    data_rev: sess.data_rev,
                    session_id: sess.session_id,
                    mode: sess.mode,
                    title: sess.title,
                    cwd: sess.cwd,
                    orig_cwd: sess.orig_cwd,
                    bash: String::new(),
                    palette: Vec::new(),
                    nodes: Vec::new(),
                    wires: Vec::new(),
                    snap_rules: SnapRules { forbidden_pairs: Vec::new() },
                    scopes: HashMap::new(),
                    problems: Vec::new(),
                    broken_bundles: Vec::new(),
                    effects: Vec::new(),
                    guard_rail: None,
                    scratch: sess.scratch,
                    last_run: sess.last_run,
                    gate_node_id: None,
                    has_interactive: false,
                    has_breakpoints: false,
                    stale_count: 0,
                    cached_count: 0,
                    debug: None,
                    subgrid: None,
                    starter_kdl: String::new(),
                    starter_run_sh: String::new(),
                    starter_readme_md: String::new(),
                    materialized_bundle: None,
                    can_undo: false,
                    can_redo: false,
                }),
                Err(_) => Ok(GraphView {
                    rev: 0,
                    data_rev: 0,
                    session_id: session_id.to_string(),
                    mode: SessionMode::Scratch,
                    title: String::new(),
                    cwd: String::new(),
                    orig_cwd: String::new(),
                    bash: String::new(),
                    palette: Vec::new(),
                    nodes: Vec::new(),
                    wires: Vec::new(),
                    snap_rules: SnapRules { forbidden_pairs: Vec::new() },
                    scopes: HashMap::new(),
                    problems: Vec::new(),
                    broken_bundles: Vec::new(),
                    effects: Vec::new(),
                    guard_rail: None,
                    scratch: None,
                    last_run: None,
                    gate_node_id: None,
                    has_interactive: false,
                    has_breakpoints: false,
                    stale_count: 0,
                    cached_count: 0,
                    debug: None,
                    subgrid: None,
                    starter_kdl: String::new(),
                    starter_run_sh: String::new(),
                    starter_readme_md: String::new(),
                    materialized_bundle: None,
                    can_undo: false,
                    can_redo: false,
                }),
            }
        }
        MatrixCommand::MaterializeNodeBundle {
            node_type,
            kdl_source,
            run_sh,
            readme_md,
        } => {
            let mut sess = load_session(session_id)?;
            let reg = NodeRegistry::load(Some(&sess.cwd));
            let paths = materialize_node_bundle_with_reg(
                &node_type,
                &reg,
                kdl_source.as_deref(),
                run_sh.as_deref(),
                readme_md.as_deref(),
            )?;
            let fresh_reg = NodeRegistry::load(Some(&sess.cwd));
            let mut view = build_view_and_cache(&mut sess, &fresh_reg, Vec::new(), None);
            view.materialized_bundle = Some(paths);
            Ok(view)
        }
        MatrixCommand::GetView => {
            // Strictly read-only fast path: zero `rev += 1`, zero subprocesses!
            let mut sess = load_session(session_id)?;
            let reg = NodeRegistry::load(Some(&sess.cwd));
            let had_valid_cache = sess
                .can_split_cache
                .as_ref()
                .map(|c| c.data_rev == sess.data_rev)
                .unwrap_or(false);
            let view = build_view_and_cache(&mut sess, &reg, Vec::new(), None);
            if !had_valid_cache {
                let _ = save_session(&sess);
            }
            Ok(view)
        }
        other => {
            let mut sess = load_session(session_id)?;
            let mut reg = NodeRegistry::load(Some(&sess.cwd));
            let mut problems = Vec::new();
            let is_move_cmd = matches!(
                &other,
                MatrixCommand::MoveNode { .. }
                    | MatrixCommand::MoveNodes { .. }
                    | MatrixCommand::ResizeNode { .. }
            );
            let bash_before_move = if is_move_cmd {
                Some(fold_full_bash(&sess, &reg))
            } else {
                None
            };
            let mut layout_only = matches!(
                &other,
                MatrixCommand::GetView
                    | MatrixCommand::MoveNode { .. }
                    | MatrixCommand::MoveNodes { .. }
                    | MatrixCommand::ResizeNode { .. }
                    | MatrixCommand::ToggleBreakpoint { .. }
                    | MatrixCommand::RunInMatrix { .. }
                    | MatrixCommand::RunNode { .. }
                    | MatrixCommand::DebugStep
                    | MatrixCommand::DebugContinue { .. }
                    | MatrixCommand::DebugCancelInteractive
                    | MatrixCommand::DebugReset
                    | MatrixCommand::RecordDebugStepResult { .. }
                    | MatrixCommand::RecordRunResult { .. }
                    | MatrixCommand::ParseBashLine { commit: false, .. }
                    | MatrixCommand::WriteScratch { .. }
                    | MatrixCommand::CreateCategory { .. }
                    | MatrixCommand::RenameCategory { .. }
                    | MatrixCommand::DeleteCategory { delete_nodes: false, .. }
                    | MatrixCommand::ToggleCategoryLock { .. }
            );
            let preserve_debug = layout_only;
            apply_in_memory(&mut sess, &mut reg, other, &mut problems)?;
            if !preserve_debug {
                // DAW cache persistence: reset active step playhead WITHOUT wiping `node_cache`,
                // so unchanged upstream nodes stay `"fresh"` and edited/downstream nodes show `"stale"`!
                sess.clear_debug_playhead();
                sess.prune_node_cache();
            }
            // If `MoveNode`/`MoveNodes`/`ResizeNode` changed statement/branch `(gy, gx)` order and altered emitted Bash,
            // invalidate `data_rev`/`can_split_cache`/`scratch`/playhead so nothing stays stale!
            let mut folded_bash: Option<String> = None;
            if let Some(prev_bash) = bash_before_move {
                let next_bash = fold_full_bash(&sess, &reg);
                if next_bash != prev_bash {
                    layout_only = false;
                    sess.clear_debug_playhead();
                }
                folded_bash = Some(next_bash);
            }
            sess.rev += 1;
            if !layout_only {
                sess.data_rev = sess.data_rev.saturating_add(1);
                sess.can_split_cache = None;
                let bash = folded_bash.take().unwrap_or_else(|| fold_full_bash(&sess, &reg));
                if !bash.trim().is_empty() {
                    sess.scratch = write_scratch_script(&scratch_stem(&sess), &bash).ok();
                } else if let Some(old) = sess.scratch.take() {
                    let _ = std::fs::remove_file(old.path);
                }
                folded_bash = Some(bash);
            }
            let view = build_view_and_cache(&mut sess, &reg, problems, folded_bash);
            save_session(&sess)?;
            Ok(view)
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
        MatrixCommand::RunInMatrix { .. }
        | MatrixCommand::RunNode { .. }
        | MatrixCommand::ToggleBreakpoint { .. }
        | MatrixCommand::DebugReset
        | MatrixCommand::DebugCancelInteractive
        | MatrixCommand::DebugStep
        | MatrixCommand::DebugContinue { .. }
        | MatrixCommand::RecordDebugStepResult { .. }
        | MatrixCommand::RecordRunResult { .. } => {
            debug::apply_debug_cmd(sess, reg, cmd, problems)?;
        }
        MatrixCommand::SaveAsNode { .. }
        | MatrixCommand::SaveNodeBundle { .. }
        | MatrixCommand::ReloadNodeBundles
        | MatrixCommand::ImportNodeFolder { .. }
        | MatrixCommand::MoveNodeToCategory { .. }
        | MatrixCommand::CopyNodeToCategory { .. }
        | MatrixCommand::ResetFactoryNode { .. }
        | MatrixCommand::DeleteUserNode { .. }
        | MatrixCommand::DeleteBrokenBundle { .. }
        | MatrixCommand::CreateCategory { .. }
        | MatrixCommand::RenameCategory { .. }
        | MatrixCommand::DeleteCategory { .. }
        | MatrixCommand::ToggleCategoryLock { .. }
        | MatrixCommand::SwapMatchedNode { .. } => {
            bundles::apply_bundle_cmd(sess, reg, cmd, problems)?;
        }
        MatrixCommand::DiveSubGrid { .. } | MatrixCommand::ExitSubGrid { .. } => {
            subgrid::apply_subgrid_cmd(sess, reg, cmd, problems)?;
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
        other => {
            patch::apply_patch_cmd(sess, reg, other, problems)?;
        }
    }
    Ok(())
}
