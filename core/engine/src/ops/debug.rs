//! Run-in-Matrix execution, breakpoints, step-by-step debugger, and interactive PTY result recording.
use super::subgrid::fold_full_bash;
use super::wiring::collect_risky_nodes_in_session;
use crate::nodes::NodeRegistry;
use crate::preview::{
    build_run_result_from_files, compute_step_order, record_interactive_debug_step,
    run_full_graph_in_matrix, run_single_debug_node, synthesize_debug_run_result,
    DebugRunCtx, DebugStepOutcome, RunResultMeta,
};
use crate::protocol::{Diagnostic, MatrixCommand, SessionMode};
use crate::session::{sessions_dir, DebugSessionState, SessionData};
use std::collections::HashMap;

fn cleanup_pending_stdin(dbg: &DebugSessionState) {
    if let Some(ref pi) = dbg.pending_interactive {
        if let Some(ref f) = pi.stdin_file {
            let p = std::path::PathBuf::from(f);
            if p.starts_with(sessions_dir()) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

fn ensure_debug_initialized(
    sess: &mut SessionData,
    reg: &NodeRegistry,
    empty_msg: &str,
    problems: &mut Vec<Diagnostic>,
) -> bool {
    let restart = sess
        .debug
        .as_ref()
        .map(|d| !d.active || d.order.is_empty() || d.completed.len() >= d.order.len())
        .unwrap_or(true);
    if !restart {
        return true;
    }
    sess.clear_debug();
    let order = compute_step_order(&sess.graph, reg);
    if order.is_empty() {
        problems.push(Diagnostic {
            severity: "warn".into(),
            message: empty_msg.into(),
            node_id: None,
            help: None,
        });
        return false;
    }
    sess.debug = Some(DebugSessionState {
        active: true,
        order,
        completed: HashMap::new(),
        paused_at_breakpoint: false,
        paused_node_id: None,
        pending_interactive: None,
    });
    true
}

fn finalize_debug_run(
    sess: &mut SessionData,
    reg: &NodeRegistry,
    pin_id: Option<u32>,
    sp_path: Option<&str>,
) {
    if let Some(ref dbg) = sess.debug {
        let bash = if sess.subgrid_stack.is_empty() {
            fold_full_bash(sess, reg)
        } else {
            sess.graph.emit_bash(reg)
        };
        sess.last_run = Some(synthesize_debug_run_result(
            dbg,
            &sess.graph,
            RunResultMeta {
                cmd: &bash,
                exit_code: 0,
                duration_ms: 0,
                prev: sess.last_run.as_ref(),
                rev: sess.rev + 1,
                data_rev: sess.data_rev,
            },
            pin_id,
            sp_path,
        ));
    }
}

pub(super) fn apply_debug_cmd(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::RunInMatrix { force } => {
            let risky = collect_risky_nodes_in_session(sess, reg);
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
            let sink_graph = if sess.graph.gate_node_id.is_some() || sess.subgrid_stack.is_empty() {
                &sess.graph
            } else {
                &sess.subgrid_stack[0].parent_graph
            };
            let has_out_sink = sink_graph.nodes.iter().any(|n| n.node_type == "out");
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
                sess.data_rev,
                has_out_sink,
                stdin_spool,
            );
            sess.last_run = Some(res);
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
                if let Some(ref mut dbg) = sess.debug {
                    if dbg.paused_node_id == Some(node_id) {
                        dbg.paused_at_breakpoint = false;
                    }
                }
            } else {
                sess.graph.breakpoints.push(node_id);
                sess.graph.breakpoints.sort_unstable();
                sess.graph.breakpoints.dedup();
            }
        }

        MatrixCommand::DebugReset => {
            sess.clear_debug();
        }

        MatrixCommand::DebugCancelInteractive => {
            if let Some(ref mut dbg) = sess.debug {
                cleanup_pending_stdin(dbg);
                dbg.pending_interactive = None;
                dbg.paused_at_breakpoint = false;
                dbg.paused_node_id = dbg
                    .order
                    .iter()
                    .copied()
                    .find(|id| !dbg.completed.contains_key(id));
            }
        }

        MatrixCommand::DebugStep => {
            if !ensure_debug_initialized(
                sess,
                reg,
                "Nothing to step — add or wire a node into OUT first.",
                problems,
            ) {
                return Ok(());
            }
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
            let outcome = {
                let dbg_ref = sess.debug.as_ref().unwrap();
                let run_ctx = DebugRunCtx {
                    session_id: &sess.session_id,
                    graph: &sess.graph,
                    reg,
                    cwd: &sess.cwd,
                    completed: &dbg_ref.completed,
                    pinned_node_id: pin_id,
                    session_spool: sp_path.as_deref(),
                };
                run_single_debug_node(nid, &run_ctx)?
            };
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
                finalize_debug_run(sess, reg, pin_id, sp_path.as_deref());
            }
        }

        MatrixCommand::DebugContinue { force } => {
            if !force {
                let active_set = sess.graph.gate_node_id.map(|gid| sess.graph.ancestors_of(gid));
                let routed_set = sess.graph.active_routed_nodes(reg);
                let mut risky_changes: Vec<String> = Vec::new();
                for n in &sess.graph.nodes {
                    if n.bypassed {
                        continue;
                    }
                    if let Some(ref set) = active_set {
                        if !set.contains(&n.id) {
                            continue;
                        }
                    }
                    if let Some(ref rset) = routed_set {
                        if !rset.contains(&n.id) {
                            continue;
                        }
                    }
                    if sess
                        .debug
                        .as_ref()
                        .map(|d| d.completed.contains_key(&n.id))
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    // Interactive nodes pause cleanly for floating PTY; guard disk-writing / unknown nodes!
                    let is_interactive = reg
                        .get(&n.node_type)
                        .map(|r| r.spec.effect == crate::protocol::NodeEffect::Interactive)
                        .unwrap_or(false);
                    if !is_interactive && crate::preview::is_node_risky(n, reg) {
                        let name = reg
                            .get(&n.node_type)
                            .map(|r| r.spec.name.clone())
                            .unwrap_or_else(|| n.node_type.clone());
                        if !risky_changes.contains(&name) {
                            risky_changes.push(name);
                        }
                    }
                }
                if !risky_changes.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: format!(
                            "Writes disk ({}) — click 'Confirm Run' to continue debugging.",
                            risky_changes.join(", ")
                        ),
                        node_id: None,
                        help: Some("Safety check for mutating nodes".into()),
                    });
                    return Ok(());
                }
            }
            let mut resumed_bp_id = sess
                .debug
                .as_ref()
                .filter(|d| d.active && d.paused_at_breakpoint && d.completed.len() < d.order.len())
                .and_then(|d| d.paused_node_id);
            if !ensure_debug_initialized(
                sess,
                reg,
                "Nothing to run — add or wire a node into OUT first.",
                problems,
            ) {
                return Ok(());
            }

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
                if sess.graph.breakpoints.contains(&nid) && resumed_bp_id != Some(nid) {
                    if let Some(dbg) = sess.debug.as_mut() {
                        dbg.paused_at_breakpoint = true;
                        dbg.paused_node_id = Some(nid);
                        dbg.pending_interactive = None;
                    }
                    break;
                }
                if resumed_bp_id == Some(nid) {
                    resumed_bp_id = None;
                }
                let outcome = {
                    let dbg_ref = sess.debug.as_ref().unwrap();
                    let run_ctx = DebugRunCtx {
                        session_id: &sess.session_id,
                        graph: &sess.graph,
                        reg,
                        cwd: &sess.cwd,
                        completed: &dbg_ref.completed,
                        pinned_node_id: pin_id,
                        session_spool: sp_path.as_deref(),
                    };
                    run_single_debug_node(nid, &run_ctx)?
                };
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
                finalize_debug_run(sess, reg, pin_id, sp_path.as_deref());
            }
        }

        MatrixCommand::RecordDebugStepResult {
            node_id,
            stdout_file,
            stderr_file,
            exit_code,
            duration_ms,
        } => {
            // Never resurrect a debug session that was cleared/reset by a concurrent graph edit!
            let Some(ref dbg) = sess.debug else {
                return Ok(());
            };
            if !dbg.active || !dbg.order.contains(&node_id) {
                return Ok(());
            }
            if let Some(ref pi) = dbg.pending_interactive {
                if pi.node_id != node_id {
                    return Ok(());
                }
            }
            cleanup_pending_stdin(dbg);
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.clone())
            } else {
                (None, None)
            };
            let rec = {
                let dbg_ref = sess.debug.as_ref().unwrap();
                let run_ctx = DebugRunCtx {
                    session_id: &sess.session_id,
                    graph: &sess.graph,
                    reg,
                    cwd: &sess.cwd,
                    completed: &dbg_ref.completed,
                    pinned_node_id: pin_id,
                    session_spool: sp_path.as_deref(),
                };
                record_interactive_debug_step(
                    node_id,
                    &run_ctx,
                    &stdout_file,
                    &stderr_file,
                    exit_code,
                    duration_ms,
                )
            };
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
                finalize_debug_run(sess, reg, pin_id, sp_path.as_deref());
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
                &stdout_file,
                &stderr_file,
                RunResultMeta {
                    cmd: &cmd,
                    exit_code,
                    duration_ms,
                    prev: sess.last_run.as_ref(),
                    rev: sess.rev + 1,
                    data_rev: sess.data_rev,
                },
            );
            sess.last_run = Some(res);
        }

        _ => {}
    }
    Ok(())
}
