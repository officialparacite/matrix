//! Run-in-Matrix execution, breakpoints, step-by-step debugger, and interactive PTY result recording.
use super::subgrid::fold_full_bash;
use super::wiring::collect_risky_nodes_in_session;
use crate::nodes::NodeRegistry;
use crate::preview::{
    build_run_result_from_files, compute_step_order, record_interactive_debug_step,
    run_full_graph_in_matrix, run_single_debug_node, synthesize_debug_run_result,
    DebugRunCtx, DebugStepOutcome, RunResultMeta,
};
use crate::protocol::{Diagnostic, MatrixCommand, NodeEffect, SessionMode};
use crate::session::{sessions_dir, DebugSessionState, SessionData};
use std::collections::HashMap;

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
                if let Some(pi) = dbg.pending_interactive.take() {
                    if let Some(ref f) = pi.stdin_file {
                        let p = std::path::PathBuf::from(f);
                        if p.starts_with(sessions_dir()) {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                }
                dbg.paused_at_breakpoint = false;
                dbg.paused_node_id = dbg
                    .order
                    .iter()
                    .copied()
                    .find(|id| !dbg.completed.contains_key(id));
            }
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
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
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
                        sp_path.as_deref(),
                    ));
                }
            }
        }

        MatrixCommand::DebugContinue { force } => {
            if !force {
                let risky_changes: Vec<String> = sess
                    .graph
                    .nodes
                    .iter()
                    .filter(|n| !n.bypassed)
                    .filter(|n| {
                        reg.get(&n.node_type)
                            .map(|r| r.spec.effect == NodeEffect::Changes)
                            .unwrap_or(false)
                    })
                    .filter(|n| {
                        sess.debug
                            .as_ref()
                            .map(|d| !d.completed.contains_key(&n.id))
                            .unwrap_or(true)
                    })
                    .map(|n| {
                        reg.get(&n.node_type)
                            .map(|r| r.spec.name.clone())
                            .unwrap_or_else(|| n.node_type.clone())
                    })
                    .collect();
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
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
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
            if let Some(ref dbg) = sess.debug {
                if !dbg.order.contains(&node_id) {
                    return Err(format!("node {node_id} is not in the active step order"));
                }
            }
            let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
                (sess.pinned_node_id, sess.spool_path.clone())
            } else {
                (None, None)
            };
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
                if let Some(ref dbg) = sess.debug {
                    let bash = fold_full_bash(sess, reg);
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
