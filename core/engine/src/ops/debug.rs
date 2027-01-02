//! Unified DAW Cached Transport commands (`Play`, `RunNode`, `Step`, `Continue`, `Rewind`, breakpoints, interactive PTY).
use super::subgrid::fold_full_bash;
use crate::nodes::NodeRegistry;
use crate::preview::{
    build_run_result_from_files, compute_node_ancestors_order, compute_signatures,
    compute_step_order, is_node_risky, record_interactive_node, run_single_node,
    synthesize_run_result, RunResultMeta, StepOutcome, TransportRunCtx,
};
use crate::protocol::{Diagnostic, MatrixCommand, NodeEffect};
use crate::session::{sessions_dir, DebugSessionState, SessionData};

fn session_pin(sess: &SessionData) -> (Option<u32>, Option<String>) {
    if sess.subgrid_stack.is_empty() {
        (sess.pinned_node_id, sess.spool_path.clone())
    } else {
        (None, None)
    }
}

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

fn finalize_transport_run(
    sess: &mut SessionData,
    reg: &NodeRegistry,
    order: &[u32],
    pin_id: Option<u32>,
    sp_path: Option<&str>,
) {
    let bash = if let Some(gid) = sess.graph.gate_node_id {
        sess.graph.emit_bash_up_to(gid, reg)
    } else if sess.subgrid_stack.is_empty() {
        fold_full_bash(sess, reg)
    } else {
        sess.graph.emit_bash(reg)
    };
    sess.last_run = Some(synthesize_run_result(
        order,
        &sess.node_cache,
        &sess.graph,
        reg,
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

fn is_node_fresh(
    sess: &SessionData,
    reg: &NodeRegistry,
    pin_id: Option<u32>,
    sp_path: Option<&str>,
    nid: u32,
) -> bool {
    let sigs = compute_signatures(
        &sess.graph,
        reg,
        &sess.cwd,
        pin_id,
        sp_path,
        &sess.node_cache,
    );
    sigs.cache_states
        .get(&nid)
        .map(|s| s == "fresh")
        .unwrap_or(false)
}

/// Unified DAW Play / Continue engine used by BOTH `RunInMatrix` (`keep_open_on_done = false`)
/// and `DebugContinue` (`keep_open_on_done = true`).
fn run_transport_continue(
    sess: &mut SessionData,
    reg: &NodeRegistry,
    force: bool,
    keep_open_on_done: bool,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    if sess
        .debug
        .as_ref()
        .is_some_and(|d| d.active && d.pending_interactive.is_some())
    {
        return Ok(());
    }

    let (pin_id, sp_path) = session_pin(sess);
    let continuing_active = sess
        .debug
        .as_ref()
        .is_some_and(|d| d.active && !d.order.is_empty() && d.stepped.len() < d.order.len());

    let planned_order = if continuing_active {
        sess.debug.as_ref().map(|d| d.order.clone()).unwrap_or_default()
    } else {
        compute_step_order(&sess.graph, reg)
    };

    if planned_order.is_empty() {
        // Special zero-exec case: `Container -> OUT` with no executable filter nodes wired yet!
        let has_container_out = sess.graph.nodes.iter().any(|n| n.node_type == "out")
            && sess.graph.wires.iter().any(|w| {
                sess.graph
                    .node(w.to_node)
                    .is_some_and(|t| t.node_type == "out")
            });
        if has_container_out {
            finalize_transport_run(sess, reg, &[], pin_id, sp_path.as_deref());
            return Ok(());
        }
        problems.push(Diagnostic {
            severity: "warn".into(),
            message: "Nothing to run — add or wire a node into OUT first.".into(),
            node_id: None,
            help: None,
        });
        return Ok(());
    }

    let sig_rep = compute_signatures(
        &sess.graph,
        reg,
        &sess.cwd,
        pin_id,
        sp_path.as_deref(),
        &sess.node_cache,
    );

    let (force_recook, mut resumed_bp_id) = if continuing_active {
        let d = sess.debug.as_ref().unwrap();
        let bp = if d.paused_at_breakpoint {
            d.paused_node_id
        } else {
            None
        };
        (d.force_recook, bp)
    } else {
        let all_already_fresh = planned_order
            .iter()
            .all(|id| sig_rep.cache_states.get(id).map(|s| s == "fresh").unwrap_or(false));
        (all_already_fresh, None)
    };

    // Guard-rail risk check: ONLY inspect nodes that will actually execute before the next
    // breakpoint or interactive pause (fresh cache hits do NOT trigger disk-write warnings!).
    if !force {
        let mut risky_changes: Vec<String> = Vec::new();
        for &nid in &planned_order {
            if continuing_active
                && sess
                    .debug
                    .as_ref()
                    .is_some_and(|d| d.stepped.contains(&nid))
            {
                continue;
            }
            if !force_recook
                && sig_rep
                    .cache_states
                    .get(&nid)
                    .map(|s| s == "fresh")
                    .unwrap_or(false)
            {
                continue;
            }
            let Some(n) = sess.graph.node(nid) else {
                continue;
            };
            if n.bypassed {
                continue;
            }
            if sess.graph.breakpoints.contains(&nid) && resumed_bp_id != Some(nid) {
                break;
            }
            let is_interactive = reg
                .get(&n.node_type)
                .map(|r| r.spec.effect == NodeEffect::Interactive)
                .unwrap_or(false);
            if is_interactive {
                break;
            }
            if is_node_risky(n, reg) {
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
                    "Writes disk ({}) — click 'Confirm' to execute in Matrix.",
                    risky_changes.join(", ")
                ),
                node_id: None,
                help: Some("Safety check for mutating nodes".into()),
            });
            return Ok(());
        }
    }

    if !continuing_active {
        sess.clear_debug_playhead();
        sess.debug = Some(DebugSessionState {
            active: true,
            order: planned_order.clone(),
            stepped: Vec::new(),
            paused_at_breakpoint: false,
            paused_node_id: None,
            pending_interactive: None,
            force_recook,
            keep_open_on_done,
        });
    } else if let Some(dbg) = sess.debug.as_mut() {
        dbg.keep_open_on_done |= keep_open_on_done;
    }

    let total_order_len = sess.debug.as_ref().map(|d| d.order.len()).unwrap_or(0);
    let max_steps = total_order_len.min(128);
    let mut hit_pause = false;

    for _ in 0..max_steps {
        let next_id = sess.debug.as_ref().and_then(|d| {
            d.order
                .iter()
                .copied()
                .find(|id| !d.stepped.contains(id))
        });
        let Some(nid) = next_id else {
            break;
        };

        // DAW 0ms cache hit! Re-check live signature so if an upstream node re-cooked with
        // identical output bytes, downstream nodes ALSO hit cache without re-running!
        let recook_this = sess.debug.as_ref().map(|d| d.force_recook).unwrap_or(false);
        if !recook_this && is_node_fresh(sess, reg, pin_id, sp_path.as_deref(), nid) {
            if let Some(dbg) = sess.debug.as_mut() {
                dbg.stepped.push(nid);
                dbg.paused_node_id = dbg
                    .order
                    .iter()
                    .copied()
                    .find(|id| !dbg.stepped.contains(id));
            }
            continue;
        }

        let is_muted = sess.graph.node(nid).map(|n| n.bypassed).unwrap_or(false);
        if !is_muted && sess.graph.breakpoints.contains(&nid) && resumed_bp_id != Some(nid) {
            if let Some(dbg) = sess.debug.as_mut() {
                cleanup_pending_stdin(dbg);
                dbg.paused_at_breakpoint = true;
                dbg.paused_node_id = Some(nid);
                dbg.pending_interactive = None;
            }
            hit_pause = true;
            break;
        }
        if resumed_bp_id == Some(nid) {
            resumed_bp_id = None;
        }

        let outcome = {
            let run_ctx = TransportRunCtx {
                session_id: &sess.session_id,
                graph: &sess.graph,
                reg,
                cwd: &sess.cwd,
                node_cache: &sess.node_cache,
                pinned_node_id: pin_id,
                session_spool: sp_path.as_deref(),
            };
            run_single_node(nid, &run_ctx)?
        };
        match outcome {
            StepOutcome::Completed(rec) => {
                sess.node_cache.insert(nid, rec);
                if let Some(dbg) = sess.debug.as_mut() {
                    dbg.paused_at_breakpoint = false;
                    dbg.pending_interactive = None;
                    dbg.stepped.push(nid);
                    dbg.paused_node_id = dbg
                        .order
                        .iter()
                        .copied()
                        .find(|id| !dbg.stepped.contains(id));
                }
            }
            StepOutcome::NeedsInteractive(spec) => {
                if let Some(dbg) = sess.debug.as_mut() {
                    dbg.paused_at_breakpoint = false;
                    dbg.paused_node_id = Some(nid);
                    dbg.pending_interactive = Some(spec);
                }
                hit_pause = true;
                break;
            }
        }
    }

    let (all_done, final_order, keep_open) = sess
        .debug
        .as_ref()
        .map(|d| {
            let done = d.order.iter().all(|id| d.stepped.contains(id));
            (done, d.order.clone(), d.keep_open_on_done)
        })
        .unwrap_or((false, Vec::new(), false));

    if all_done {
        finalize_transport_run(sess, reg, &final_order, pin_id, sp_path.as_deref());
        if !keep_open {
            sess.clear_debug_playhead();
        }
    } else if !hit_pause && total_order_len > 128 {
        problems.push(Diagnostic {
            severity: "warn".into(),
            message: "Transport paused after 128 nodes — click Continue to finish remaining nodes.".into(),
            node_id: None,
            help: None,
        });
    }
    Ok(())
}

pub(super) fn apply_debug_cmd(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::RunInMatrix { force } => {
            run_transport_continue(sess, reg, force, false, problems)?;
        }

        MatrixCommand::RunNode { node_id, force } => {
            if sess
                .debug
                .as_ref()
                .is_some_and(|d| d.active && d.pending_interactive.is_some())
            {
                return Ok(());
            }
            let Some(n_type) = sess.graph.node(node_id).map(|n| n.node_type.clone()) else {
                return Err(format!("node {node_id} not found"));
            };
            if n_type == "out" {
                return run_transport_continue(sess, reg, force, false, problems);
            }
            let target_id = if n_type == "tap" {
                let (rf, _) = crate::preview::resolve_passthrough_source(&sess.graph, node_id);
                rf
            } else {
                node_id
            };
            let order = compute_node_ancestors_order(&sess.graph, target_id);
            if order.is_empty() {
                return Ok(());
            }
            let (pin_id, sp_path) = session_pin(sess);
            let sig_rep = compute_signatures(
                &sess.graph,
                reg,
                &sess.cwd,
                pin_id,
                sp_path.as_deref(),
                &sess.node_cache,
            );

            // Risk check only on ancestors that will cook + target_id itself (stopping before Interactive)
            if !force {
                let mut risky: Vec<String> = Vec::new();
                for &nid in &order {
                    if nid != target_id
                        && sig_rep
                            .cache_states
                            .get(&nid)
                            .map(|s| s == "fresh")
                            .unwrap_or(false)
                    {
                        continue;
                    }
                    let Some(n) = sess.graph.node(nid) else {
                        continue;
                    };
                    if n.bypassed {
                        continue;
                    }
                    if reg
                        .get(&n.node_type)
                        .map(|r| r.spec.effect == NodeEffect::Interactive)
                        .unwrap_or(false)
                    {
                        break;
                    }
                    if is_node_risky(n, reg) {
                        let name = reg
                            .get(&n.node_type)
                            .map(|r| r.spec.name.clone())
                            .unwrap_or_else(|| n.node_type.clone());
                        if !risky.contains(&name) {
                            risky.push(name);
                        }
                    }
                }
                if !risky.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: format!(
                            "Writes disk ({}) — click 'Confirm' to run this node.",
                            risky.join(", ")
                        ),
                        node_id: Some(target_id),
                        help: Some("Safety check for mutating nodes".into()),
                    });
                    return Ok(());
                }
            }

            sess.clear_debug_playhead();
            let mut stepped_so_far = Vec::with_capacity(order.len());
            for &nid in &order {
                // Ancestors reuse fresh cache in 0ms; target_id itself ALWAYS re-auditions!
                if nid != target_id && is_node_fresh(sess, reg, pin_id, sp_path.as_deref(), nid) {
                    stepped_so_far.push(nid);
                    continue;
                }
                let outcome = {
                    let run_ctx = TransportRunCtx {
                        session_id: &sess.session_id,
                        graph: &sess.graph,
                        reg,
                        cwd: &sess.cwd,
                        node_cache: &sess.node_cache,
                        pinned_node_id: pin_id,
                        session_spool: sp_path.as_deref(),
                    };
                    run_single_node(nid, &run_ctx)?
                };
                match outcome {
                    StepOutcome::Completed(rec) => {
                        sess.node_cache.insert(nid, rec);
                        stepped_so_far.push(nid);
                    }
                    StepOutcome::NeedsInteractive(spec) => {
                        sess.debug = Some(DebugSessionState {
                            active: true,
                            order: order.clone(),
                            stepped: stepped_so_far,
                            paused_at_breakpoint: false,
                            paused_node_id: Some(nid),
                            pending_interactive: Some(spec),
                            force_recook: false,
                            keep_open_on_done: false,
                        });
                        return Ok(());
                    }
                }
            }

            // If all routed nodes are now fresh (or we auditioned the gated node), refresh `last_run`!
            let full_order = compute_step_order(&sess.graph, reg);
            let after_sigs = compute_signatures(
                &sess.graph,
                reg,
                &sess.cwd,
                pin_id,
                sp_path.as_deref(),
                &sess.node_cache,
            );
            let all_routed_fresh = !full_order.is_empty()
                && full_order
                    .iter()
                    .all(|id| after_sigs.cache_states.get(id).map(|s| s == "fresh").unwrap_or(false));
            if all_routed_fresh || sess.graph.gate_node_id == Some(target_id) {
                finalize_transport_run(sess, reg, &full_order, pin_id, sp_path.as_deref());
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
            // Full DAW Rewind: clears playhead, ALL cached node spools, AND last_run!
            sess.clear_debug();
            sess.last_run = None;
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
                    .find(|id| !dbg.stepped.contains(id));
            }
        }

        MatrixCommand::DebugStep => {
            if sess
                .debug
                .as_ref()
                .is_some_and(|d| d.active && d.pending_interactive.is_some())
            {
                return Ok(());
            }
            let (pin_id, sp_path) = session_pin(sess);
            let need_init = sess
                .debug
                .as_ref()
                .map(|d| !d.active || d.order.is_empty() || d.stepped.len() >= d.order.len())
                .unwrap_or(true);
            if need_init {
                sess.clear_debug_playhead();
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
                let sig_rep = compute_signatures(
                    &sess.graph,
                    reg,
                    &sess.cwd,
                    pin_id,
                    sp_path.as_deref(),
                    &sess.node_cache,
                );
                let all_fresh = order
                    .iter()
                    .all(|id| sig_rep.cache_states.get(id).map(|s| s == "fresh").unwrap_or(false));
                // If some nodes are stale/uncooked, skip already-fresh leading nodes so Step
                // immediately cooks the FIRST stale/uncooked node; if all fresh, re-step from node 0!
                let mut pre_stepped = Vec::new();
                if !all_fresh {
                    for &id in &order {
                        if sig_rep.cache_states.get(&id).map(|s| s == "fresh").unwrap_or(false) {
                            pre_stepped.push(id);
                        } else {
                            break;
                        }
                    }
                }
                sess.debug = Some(DebugSessionState {
                    active: true,
                    order,
                    stepped: pre_stepped,
                    paused_at_breakpoint: false,
                    paused_node_id: None,
                    pending_interactive: None,
                    force_recook: all_fresh,
                    keep_open_on_done: true,
                });
            }

            let next_id = sess.debug.as_ref().and_then(|d| {
                d.order
                    .iter()
                    .copied()
                    .find(|id| !d.stepped.contains(id))
            });
            let Some(nid) = next_id else {
                return Ok(());
            };
            let outcome = {
                let run_ctx = TransportRunCtx {
                    session_id: &sess.session_id,
                    graph: &sess.graph,
                    reg,
                    cwd: &sess.cwd,
                    node_cache: &sess.node_cache,
                    pinned_node_id: pin_id,
                    session_spool: sp_path.as_deref(),
                };
                run_single_node(nid, &run_ctx)?
            };
            let mut all_done = false;
            let mut final_order = Vec::new();
            match outcome {
                StepOutcome::Completed(rec) => {
                    sess.node_cache.insert(nid, rec);
                    if let Some(dbg) = sess.debug.as_mut() {
                        dbg.paused_at_breakpoint = false;
                        dbg.pending_interactive = None;
                        dbg.stepped.push(nid);
                        let upcoming = dbg
                            .order
                            .iter()
                            .copied()
                            .find(|id| !dbg.stepped.contains(id));
                        dbg.paused_node_id = upcoming;
                        if let Some(up_id) = upcoming {
                            if sess.graph.breakpoints.contains(&up_id) {
                                dbg.paused_at_breakpoint = true;
                            }
                        } else {
                            all_done = true;
                            final_order = dbg.order.clone();
                        }
                    }
                }
                StepOutcome::NeedsInteractive(spec) => {
                    if let Some(dbg) = sess.debug.as_mut() {
                        dbg.paused_at_breakpoint = false;
                        dbg.paused_node_id = Some(nid);
                        dbg.pending_interactive = Some(spec);
                    }
                }
            }
            if all_done {
                finalize_transport_run(sess, reg, &final_order, pin_id, sp_path.as_deref());
            }
        }

        MatrixCommand::DebugContinue { force } => {
            run_transport_continue(sess, reg, force, true, problems)?;
        }

        MatrixCommand::RecordDebugStepResult {
            node_id,
            stdout_file,
            stderr_file,
            exit_code,
            duration_ms,
        } => {
            // Never resurrect a cancelled or cleared debug step!
            let Some(ref dbg) = sess.debug else {
                return Ok(());
            };
            if !dbg.active || !dbg.order.contains(&node_id) {
                return Ok(());
            }
            let Some(ref pi) = dbg.pending_interactive else {
                return Ok(());
            };
            if pi.node_id != node_id {
                return Ok(());
            }
            cleanup_pending_stdin(dbg);
            let (pin_id, sp_path) = session_pin(sess);
            let rec = {
                let run_ctx = TransportRunCtx {
                    session_id: &sess.session_id,
                    graph: &sess.graph,
                    reg,
                    cwd: &sess.cwd,
                    node_cache: &sess.node_cache,
                    pinned_node_id: pin_id,
                    session_spool: sp_path.as_deref(),
                };
                record_interactive_node(
                    node_id,
                    &run_ctx,
                    &stdout_file,
                    &stderr_file,
                    exit_code,
                    duration_ms,
                )
            };
            sess.node_cache.insert(node_id, rec);
            let mut all_done = false;
            let mut final_order = Vec::new();
            let mut keep_open = false;
            if let Some(dbg) = sess.debug.as_mut() {
                dbg.active = true;
                dbg.pending_interactive = None;
                dbg.paused_at_breakpoint = false;
                if !dbg.stepped.contains(&node_id) {
                    dbg.stepped.push(node_id);
                }
                let upcoming = dbg
                    .order
                    .iter()
                    .copied()
                    .find(|id| !dbg.stepped.contains(id));
                dbg.paused_node_id = upcoming;
                if let Some(up_id) = upcoming {
                    if sess.graph.breakpoints.contains(&up_id) {
                        dbg.paused_at_breakpoint = true;
                    }
                } else {
                    all_done = true;
                    final_order = dbg.order.clone();
                    keep_open = dbg.keep_open_on_done;
                }
            }
            if all_done {
                finalize_transport_run(sess, reg, &final_order, pin_id, sp_path.as_deref());
                if !keep_open {
                    sess.clear_debug_playhead();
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
