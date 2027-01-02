//! Safe automatic live preview evaluator for pure/read nodes.
use super::process::{count_lines, head_lines, read_bounded_spool, run_pure_stage};
use super::safety::{evaluate_effect_receipts, is_node_safe_to_preview, is_safe_pure_bash};
use super::{
    aggregate_out_sources, build_tap_scope, format_bytes, resolve_tap_mode, LivePreviewResult,
    OutWireSource, MAX_SCOPE_HEAD_LINES, MAX_STDERR_HEAD_LINES,
};
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

/// Evaluate live telemetry scopes + virtual dry-run EffectReceipts across both pinned
/// terminal-block pipelines AND safe scratch/read graphs.
pub fn evaluate_live_preview(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    pinned_node_id: Option<u32>,
    spool_path: Option<&str>,
) -> LivePreviewResult {
    let mut scopes: HashMap<u32, NodeScope> = HashMap::new();
    let mut data_out: HashMap<u32, Arc<[u8]>> = HashMap::new();
    let mut data_err: HashMap<u32, Arc<[u8]>> = HashMap::new();
    let mut tap_modes: HashMap<u32, &'static str> = HashMap::new();
    let mut exit_codes: HashMap<u32, i32> = HashMap::new();
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let mut gated_nodes: HashSet<u32> = HashSet::new();

    // 1. Seed pinned terminal block snapshot if present (instant zero-exec!),
    // skipping `container` (handled by Case 0a2 which preserves real `exit_code`) and muted nodes!
    if let (Some(pid), Some(sp)) = (pinned_node_id, spool_path) {
        let seed_allowed = graph
            .node(pid)
            .map(|n| n.node_type != "container" && !n.bypassed)
            .unwrap_or(false);
        if seed_allowed && gate_allowed.as_ref().map(|s| s.contains(&pid)).unwrap_or(true) {
            if let Some((bytes, lines)) = read_bounded_spool(sp) {
                let out_bytes = bytes.len();
                scopes.insert(
                    pid,
                    NodeScope {
                        in_lines: 0,
                        out_lines: lines,
                        out_bytes,
                        in_head: Vec::new(),
                        out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                        stderr_head: Vec::new(),
                        exit_code: Some(0),
                        exit_failed: false,
                        duration_ms: Some(0),
                        status_text: format!("pinned ({lines} lines)"),
                        pinned: true,
                        lifecycle: "done_ok".into(),
                        scope_mode: "stream".into(),
                    },
                );
                data_out.insert(pid, Arc::from(bytes));
                exit_codes.insert(pid, 0);
            }
        }
    }

    let exec_node_count = graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap" | "container") && !n.bypassed)
        .count();
    let max_live_execs: usize = if exec_node_count > 20 { 8 } else { 32 };
    let mut live_execs: usize = 0;

    // Pre-index incoming/outgoing wires & node map once in O(N + W) and compute Kahn topological order!
    let mut node_map: HashMap<u32, &crate::graph::GraphNode> = HashMap::with_capacity(graph.nodes.len());
    let mut wires_in: HashMap<u32, Vec<&crate::graph::GraphWire>> = HashMap::with_capacity(graph.nodes.len());
    let mut in_deg: HashMap<u32, usize> = HashMap::with_capacity(graph.nodes.len());
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::with_capacity(graph.nodes.len());
    for n in &graph.nodes {
        node_map.insert(n.id, n);
        in_deg.insert(n.id, 0);
    }
    for w in &graph.wires {
        wires_in.entry(w.to_node).or_default().push(w);
        if node_map.contains_key(&w.from_node) && node_map.contains_key(&w.to_node) {
            adj.entry(w.from_node).or_default().push(w.to_node);
            *in_deg.entry(w.to_node).or_insert(0) += 1;
        }
    }
    let mut q: VecDeque<u32> = VecDeque::new();
    for n in &graph.nodes {
        if in_deg.get(&n.id).copied().unwrap_or(0) == 0 {
            q.push_back(n.id);
        }
    }
    let mut eval_order: Vec<u32> = Vec::with_capacity(graph.nodes.len());
    while let Some(id) = q.pop_front() {
        eval_order.push(id);
        if let Some(nexts) = adj.get(&id) {
            for &nx in nexts {
                if let Some(d) = in_deg.get_mut(&nx) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        q.push_back(nx);
                    }
                }
            }
        }
    }
    if eval_order.len() < graph.nodes.len() {
        let seen: HashSet<u32> = eval_order.iter().copied().collect();
        for n in &graph.nodes {
            if !seen.contains(&n.id) {
                eval_order.push(n.id);
            }
        }
    }

    // 2. Single O(N + W) topological evaluation pass!
    let mut evaluated: HashSet<u32> = data_out.keys().copied().collect();
    for nid in eval_order {
        let Some(&n) = node_map.get(&nid) else {
            continue;
        };
        if evaluated.contains(&n.id) {
            continue;
        }
        let n_in_wires: &[&crate::graph::GraphWire] = wires_in.get(&n.id).map(|v| v.as_slice()).unwrap_or(&[]);

        // Gate isolation: anything outside the gated ancestor subgraph is paused,
        // EXCEPT `IN` (`in`) and locked `container` which always stay active!
        if let Some(ref allowed) = gate_allowed {
            if !allowed.contains(&n.id) && !matches!(n.node_type.as_str(), "in" | "container") {
                gated_nodes.insert(n.id);
                scopes.insert(
                    n.id,
                    NodeScope {
                        status_text: "gated".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }
        }

        // Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate directly into this node
        // (exempt `out` and `tap` so non-fatal exit codes like `grep` exit 1 still display cleanly!)
        if let Some(&tw) = n_in_wires
            .iter()
            .find(|w| matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
        {
            if n.node_type != "tap" && n.node_type != "out" {
                let up_gated = gated_nodes.contains(&tw.from_node);
                if up_gated {
                    gated_nodes.insert(n.id);
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "gated".into(),
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                let Some(up_code) = exit_codes.get(&tw.from_node).copied() else {
                    // Upstream was paused/unexecuted — NEVER treat paused upstream as exit 0!
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "waiting on upstream · Run".into(),
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                };
                let should_run = (tw.role == WireRole::TriggerOk && up_code == 0)
                    || (tw.role == WireRole::TriggerFail && up_code != 0);
                if !should_run {
                    gated_nodes.insert(n.id);
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: if tw.role == WireRole::TriggerFail {
                                "skipped (exit 0)".into()
                            } else {
                                format!("halted (exit {up_code})")
                            },
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
            }
        }

            // Special Case 0a: `in` (`IN` — inherited cwd/env/stdin/$@)
            if n.node_type == "in" {
                let short_cwd = if let Ok(home) = std::env::var("HOME") {
                    if cwd == home {
                        "~".to_string()
                    } else if let Some(rest) = cwd.strip_prefix(&format!("{home}/")) {
                        format!("~/{rest}")
                    } else {
                        cwd.to_string()
                    }
                } else {
                    cwd.to_string()
                };
                scopes.insert(
                    n.id,
                    NodeScope {
                        out_head: vec![short_cwd.clone()],
                        exit_code: Some(0),
                        exit_failed: false,
                        duration_ms: Some(0),
                        status_text: format!("cwd: {short_cwd}"),
                        lifecycle: "done_ok".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                data_out.insert(n.id, Arc::from(Vec::<u8>::new()));
                exit_codes.insert(n.id, 0);
                evaluated.insert(n.id);
                continue;
            }

            // Special Case 0a2: locked `container` (Modern Term container anchor)
            if n.node_type == "container" {
                let sp = n
                    .fields
                    .get("spool_path")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .or(spool_path);
                let (bytes, lines) = sp.and_then(read_bounded_spool).unwrap_or_else(|| (Vec::new(), 0));
                let rc = n
                    .fields
                    .get("exit_code")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0) as i32;
                let out_bytes = bytes.len();
                scopes.insert(
                    n.id,
                    NodeScope {
                        out_lines: lines,
                        out_bytes,
                        out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                        exit_code: Some(rc),
                        exit_failed: rc != 0,
                        duration_ms: Some(0),
                        status_text: format!("pinned ({lines} lines)"),
                        pinned: true,
                        lifecycle: if rc == 0 { "done_ok".into() } else { "done_err".into() },
                        scope_mode: "stream".into(),
                        ..Default::default()
                    },
                );
                data_out.insert(n.id, Arc::from(bytes));
                exit_codes.insert(n.id, rc);
                evaluated.insert(n.id);
                continue;
            }

            // Special Case 0b: `out` (Terminal Out sink) — mirrors wired stdout/stderr/exit via shared aggregator!
            if n.node_type == "out" {
                let in_wires = n_in_wires;
                if in_wires.is_empty() {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "disconnected".into(),
                            lifecycle: "idle".into(),
                            scope_mode: "stream".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                let empty_slice: &[u8] = &[];
                let empty_head: &[String] = &[];
                let sources: Vec<OutWireSource<'_>> = in_wires
                    .iter()
                    .map(|iw| {
                        let up_sc = scopes.get(&iw.from_node);
                        let is_err = iw.role == WireRole::Stderr
                            || iw.from_port == "stderr"
                            || tap_modes.get(&iw.from_node).copied() == Some("stderr");
                        let bytes: &[u8] = if is_err {
                            data_err
                                .get(&iw.from_node)
                                .map(|a| a.as_ref())
                                .unwrap_or(empty_slice)
                        } else {
                            data_out
                                .get(&iw.from_node)
                                .map(|a| a.as_ref())
                                .unwrap_or(empty_slice)
                        };
                        OutWireSource {
                            from_node: iw.from_node,
                            from_port: iw.from_port.as_str(),
                            to_port: iw.to_port.as_str(),
                            is_stderr_wire: is_err,
                            bytes,
                            stderr_head: up_sc.map(|s| s.stderr_head.as_slice()).unwrap_or(empty_head),
                            exit_code: exit_codes.get(&iw.from_node).copied(),
                            exit_failed: up_sc.map(|s| s.exit_failed).unwrap_or(false),
                            duration_ms: up_sc.and_then(|s| s.duration_ms),
                        }
                    })
                    .collect();
                let (combined_out, combined_err, final_code, any_failed, total_ms) =
                    aggregate_out_sources(&sources);
                let out_lines = count_lines(&combined_out);
                let out_bytes = combined_out.len();
                let out_head = head_lines(&combined_out, MAX_SCOPE_HEAD_LINES);
                let has_err = !combined_err.is_empty() || any_failed;
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: out_lines,
                        out_lines,
                        out_bytes,
                        in_head: out_head.clone(),
                        out_head,
                        stderr_head: combined_err,
                        exit_code: final_code.or(Some(0)),
                        exit_failed: any_failed,
                        duration_ms: Some(total_ms),
                        status_text: if out_lines > 0 {
                            format!("{out_lines} ln · {}", format_bytes(out_bytes))
                        } else if has_err {
                            format!("exit {}", final_code.unwrap_or(1))
                        } else {
                            "0 ln".into()
                        },
                        pinned: false,
                        lifecycle: if has_err { "done_err" } else { "done_ok" }.into(),
                        scope_mode: "stream".into(),
                    },
                );
                data_out.insert(n.id, Arc::from(combined_out));
                exit_codes.insert(n.id, final_code.unwrap_or(0));
                evaluated.insert(n.id);
                continue;
            }

            // Special Case 0: Bypassed / Muted module (`m`) — supports Pipe, Stderr, List, and gated/paused propagation!
            if n.bypassed {
                let in_wire = n_in_wires
                    .iter()
                    .copied()
                    .find(|w| matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List));
                let mut err_arc: Option<Arc<[u8]>> = None;
                let mut from_stderr_wire = false;
                let in_arc: Arc<[u8]> = if let Some(iw) = in_wire {
                    if gated_nodes.contains(&iw.from_node) {
                        gated_nodes.insert(n.id);
                        scopes.insert(
                            n.id,
                            NodeScope {
                                status_text: "gated".into(),
                                lifecycle: "gated".into(),
                                scope_mode: "idle".into(),
                                ..Default::default()
                            },
                        );
                        evaluated.insert(n.id);
                        continue;
                    }
                    from_stderr_wire = iw.role == WireRole::Stderr || iw.from_port == "stderr";
                    if from_stderr_wire {
                        // Stderr wire converts stderr -> stdout for downstream; don't also duplicate onto `data_err`!
                        data_err
                            .get(&iw.from_node)
                            .cloned()
                            .unwrap_or_else(|| Arc::from(Vec::<u8>::new()))
                    } else if let Some(b) = data_out.get(&iw.from_node).cloned() {
                        err_arc = data_err.get(&iw.from_node).cloned();
                        b
                    } else {
                        // Upstream evaluated without output (paused/waiting/error) — don't stall downstream!
                        scopes.insert(
                            n.id,
                            NodeScope {
                                status_text: "muted (waiting)".into(),
                                lifecycle: "muted".into(),
                                scope_mode: "idle".into(),
                                ..Default::default()
                            },
                        );
                        evaluated.insert(n.id);
                        continue;
                    }
                } else {
                    Arc::from(Vec::<u8>::new())
                };
                let up_code = in_wire.and_then(|iw| exit_codes.get(&iw.from_node).copied());
                let up_failed = in_wire
                    .and_then(|iw| scopes.get(&iw.from_node))
                    .map(|s| s.exit_failed)
                    .unwrap_or(false);
                let lines = count_lines(&in_arc);
                let out_b = in_arc.len();
                let head = head_lines(&in_arc, MAX_SCOPE_HEAD_LINES);
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: lines,
                        out_lines: lines,
                        out_bytes: out_b,
                        in_head: head.clone(),
                        out_head: head,
                        stderr_head: err_arc
                            .as_deref()
                            .map(|e| head_lines(e, MAX_STDERR_HEAD_LINES))
                            .unwrap_or_default(),
                        exit_code: up_code,
                        exit_failed: up_failed && !from_stderr_wire,
                        duration_ms: Some(0),
                        status_text: "muted".to_string(),
                        pinned: false,
                        lifecycle: "muted".into(),
                        scope_mode: "stream".into(),
                    },
                );
                data_out.insert(n.id, in_arc);
                if let Some(ea) = err_arc {
                    data_err.insert(n.id, ea);
                }
                if let Some(c) = up_code {
                    exit_codes.insert(n.id, c);
                }
                evaluated.insert(n.id);
                continue;
            }

            // Special Case A: Universal Auto-Morphing `tap` — propagates Gate/Pause and preserves signal mode!
            if n.node_type == "tap" {
                let in_wire = n_in_wires.first().copied();
                let Some(iw) = in_wire else {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "unwired".to_string(),
                            lifecycle: "idle".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                };
                if gated_nodes.contains(&iw.from_node) {
                    gated_nodes.insert(n.id);
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "gated".into(),
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                let up_scope = scopes.get(&iw.from_node);
                let prev_tap_mode = tap_modes.get(&iw.from_node).copied();
                let mode = resolve_tap_mode(iw, prev_tap_mode);
                let up_has_signal = match mode {
                    "stderr" => data_err.contains_key(&iw.from_node) || exit_codes.contains_key(&iw.from_node),
                    "status" => exit_codes.contains_key(&iw.from_node),
                    _ => data_out.contains_key(&iw.from_node),
                };
                if !up_has_signal {
                    // Upstream is paused/waiting — propagate paused state instead of fabricating empty `done_ok`!
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: up_scope
                                .map(|s| s.status_text.clone())
                                .unwrap_or_else(|| "paused · Run".into()),
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                let up_code = exit_codes.get(&iw.from_node).copied();
                let up_failed = up_scope.map(|s| s.exit_failed).unwrap_or(false);
                let up_node = node_map.get(&iw.from_node).copied();
                let ms = up_scope.and_then(|s| s.duration_ms);
                let err_head: &[String] = up_scope.map(|s| s.stderr_head.as_slice()).unwrap_or(&[]);
                let out_head_fb: &[String] = up_scope.map(|s| s.out_head.as_slice()).unwrap_or(&[]);
                let empty_arc: Arc<[u8]> = Arc::from(Vec::<u8>::new());
                let err_arc = data_err.get(&iw.from_node).cloned().unwrap_or_else(|| empty_arc.clone());
                let out_arc = data_out.get(&iw.from_node).cloned().unwrap_or_else(|| empty_arc.clone());
                let src_name = up_node
                    .and_then(|u| reg.get(&u.node_type).map(|r| r.spec.name.as_str()).or(Some(u.node_type.as_str())))
                    .unwrap_or("node");
                let src_status = up_scope.map(|s| s.status_text.as_str()).unwrap_or("done");

                let tap_scope = build_tap_scope(
                    mode,
                    src_name,
                    src_status,
                    &out_arc,
                    &err_arc,
                    out_head_fb,
                    err_head,
                    up_code,
                    up_failed,
                    ms,
                    "",
                    None,
                    None,
                );
                scopes.insert(n.id, tap_scope);
                tap_modes.insert(n.id, mode);
                if mode == "stderr" {
                    data_out.insert(n.id, err_arc.clone());
                    data_err.insert(n.id, err_arc);
                } else {
                    data_out.insert(n.id, out_arc);
                    if !err_arc.is_empty() {
                        data_err.insert(n.id, err_arc);
                    }
                }
                if let Some(c) = up_code {
                    exit_codes.insert(n.id, c);
                }
                evaluated.insert(n.id);
                continue;
            }

            // Special Case D: Terminal Block Sub-Grid (`block`) — PINNED spool vs LIVE command preview!
            if n.node_type == "block" {
                let in_wire = n_in_wires
                    .iter()
                    .copied()
                    .find(|w| matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List));
                let in_bytes: Arc<[u8]> = if let Some(iw) = in_wire {
                    if !evaluated.contains(&iw.from_node) {
                        continue;
                    }
                    if gated_nodes.contains(&iw.from_node) {
                        gated_nodes.insert(n.id);
                        scopes.insert(
                            n.id,
                            NodeScope {
                                status_text: "gated".into(),
                                lifecycle: "gated".into(),
                                scope_mode: "idle".into(),
                                ..Default::default()
                            },
                        );
                        evaluated.insert(n.id);
                        continue;
                    }
                    if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                        data_err
                            .get(&iw.from_node)
                            .cloned()
                            .unwrap_or_else(|| Arc::from(Vec::<u8>::new()))
                    } else if let Some(b) = data_out.get(&iw.from_node).cloned() {
                        b
                    } else {
                        scopes.insert(
                            n.id,
                            NodeScope {
                                status_text: "waiting on upstream · Run".into(),
                                lifecycle: "paused".into(),
                                scope_mode: "idle".into(),
                                ..Default::default()
                            },
                        );
                        evaluated.insert(n.id);
                        continue;
                    }
                } else {
                    Arc::from(Vec::<u8>::new())
                };
                let source_mode = n
                    .fields
                    .get("source_mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("pinned");
                let sp_path = n.fields.get("spool_path").and_then(|v| v.as_str()).unwrap_or("");
                if source_mode == "pinned" && !sp_path.is_empty() && in_wire.is_none() {
                    if let Some((bytes, lines)) = read_bounded_spool(sp_path) {
                        let out_b = bytes.len();
                        scopes.insert(
                            n.id,
                            NodeScope {
                                out_lines: lines,
                                out_bytes: out_b,
                                out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                                exit_code: Some(0),
                                exit_failed: false,
                                duration_ms: Some(0),
                                status_text: format!("pinned ({lines} lines)"),
                                pinned: true,
                                lifecycle: "done_ok".into(),
                                scope_mode: "stream".into(),
                                ..Default::default()
                            },
                        );
                        data_out.insert(n.id, Arc::from(bytes));
                        exit_codes.insert(n.id, 0);
                        evaluated.insert(n.id);
                        continue;
                    } else {
                        scopes.insert(
                            n.id,
                            NodeScope {
                                status_text: "pinned spool missing".into(),
                                lifecycle: "paused".into(),
                                scope_mode: "idle".into(),
                                ..Default::default()
                            },
                        );
                        evaluated.insert(n.id);
                        continue;
                    }
                }
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
                // Even with `pure_override`, still enforce `is_safe_pure_bash` so destructive blocks never auto-exec!
                let pure_ok = is_safe_pure_bash(code);
                let wrap_cwd = n.fields.get("wrap_cwd").and_then(|v| v.as_bool()).unwrap_or(false);
                let eff_cwd = if wrap_cwd {
                    n.fields
                        .get("block_cwd")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty() && Path::new(s).is_dir())
                        .unwrap_or(cwd)
                } else {
                    cwd
                };
                let in_lines = count_lines(&in_bytes);
                if code.is_empty() || !pure_ok {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            status_text: "paused".to_string(),
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                if live_execs < max_live_execs {
                    live_execs += 1;
                    match run_pure_stage(code, eff_cwd, &in_bytes) {
                        Ok(res) => {
                            let out_lines = count_lines(&res.out);
                            let out_len = res.out.len();
                            let err_head = head_lines(&res.err, MAX_STDERR_HEAD_LINES);
                            scopes.insert(
                                n.id,
                                NodeScope {
                                    in_lines,
                                    out_lines,
                                    out_bytes: out_len,
                                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                                    out_head: head_lines(&res.out, MAX_SCOPE_HEAD_LINES),
                                    stderr_head: err_head.clone(),
                                    exit_code: Some(res.exit_code),
                                    exit_failed: res.exit_code != 0,
                                    duration_ms: Some(res.duration_ms),
                                    status_text: format!("live · exit {}", res.exit_code),
                                    pinned: false,
                                    lifecycle: if res.exit_code == 0 && err_head.is_empty() { "done_ok" } else { "done_err" }.into(),
                                    scope_mode: "stream".into(),
                                },
                            );
                            data_out.insert(n.id, Arc::from(res.out));
                            data_err.insert(n.id, Arc::from(res.err));
                            exit_codes.insert(n.id, res.exit_code);
                        }
                        Err((rc, ms, msg)) => {
                            scopes.insert(
                                n.id,
                                NodeScope {
                                    in_lines,
                                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                                    stderr_head: vec![msg],
                                    exit_code: Some(rc),
                                    exit_failed: true,
                                    duration_ms: Some(ms),
                                    status_text: "error".into(),
                                    lifecycle: "done_err".into(),
                                    scope_mode: "stderr".into(),
                                    ..Default::default()
                                },
                            );
                            exit_codes.insert(n.id, rc);
                        }
                    }
                } else {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            status_text: "throttled · Run".into(),
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                }
                evaluated.insert(n.id);
                continue;
            }

            let is_pure_cmd_node = n.node_type == "command"
                && n.fields
                    .get("raw")
                    .and_then(|v| v.as_str())
                    .map(|s| {
                        let t = s.trim();
                        (t.starts_with("printf ")
                            || t.starts_with("echo ")
                            || t == "echo"
                            || t.starts_with("seq ")
                            || t == "true"
                            || t == "false")
                            && is_safe_pure_bash(t)
                    })
                    .unwrap_or(false);

            let effect = reg.get(&n.node_type).map(|r| r.spec.effect).unwrap_or(NodeEffect::Unknown);
            let is_user_reads =
                effect == NodeEffect::Reads && reg.get(&n.node_type).map(|r| r.is_user).unwrap_or(false);

            // Check incoming Pipe, Stderr, or List wire (if any)
            let in_wire = n_in_wires
                .iter()
                .copied()
                .find(|w| matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List));
            let in_bytes: Arc<[u8]> = if let Some(iw) = in_wire {
                if !evaluated.contains(&iw.from_node) {
                    continue;
                }
                if gated_nodes.contains(&iw.from_node) {
                    gated_nodes.insert(n.id);
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "gated".into(),
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                    data_err
                        .get(&iw.from_node)
                        .cloned()
                        .unwrap_or_else(|| Arc::from(Vec::<u8>::new()))
                } else if let Some(b) = data_out.get(&iw.from_node).cloned() {
                    b
                } else {
                    // Upstream was already evaluated (paused/waiting/error) with no stdout — mark paused & move on so `OUT` never stalls!
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: "waiting on upstream · Run".into(),
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
            } else {
                // Root node (no incoming stream): allow `cat`, user `effect="reads"` (like `bat`!),
                // safe pure commands, and pure nodes without a stream input!
                let spec_has_stream_in = reg
                    .get(&n.node_type)
                    .map(|r| {
                        r.spec
                            .ports
                            .inputs
                            .iter()
                            .any(|p| p.kind == PortKind::Stream || p.id == "in")
                    })
                    .unwrap_or(true);
                let root_pure_override = n.node_type == "script"
                    && n.fields
                        .get("pure_override")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                let is_safe_root = n.node_type == "cat"
                    || is_user_reads
                    || is_pure_cmd_node
                    || root_pure_override
                    || (!spec_has_stream_in && effect == NodeEffect::Pure);
                if !is_safe_root {
                    // Mark non-previewable root (e.g. `Changes` / `Interactive` / `Script` with no incoming wire)
                    // as paused & evaluated so downstream nodes + `OUT` resolve cleanly instead of stalling!
                    scopes.insert(
                        n.id,
                        NodeScope {
                            status_text: match effect {
                                NodeEffect::Changes => "changes · Run".to_string(),
                                NodeEffect::Interactive => "interactive".to_string(),
                                _ => "paused · Run".to_string(),
                            },
                            lifecycle: "paused".into(),
                            scope_mode: "idle".into(),
                            ..Default::default()
                        },
                    );
                    evaluated.insert(n.id);
                    continue;
                }
                Arc::from(Vec::<u8>::new())
            };

            let pure_override = n.node_type == "script"
                && n.fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let allow_read_root = in_wire.is_none() && (n.node_type == "cat" || is_user_reads);
            let allow_read_filter = in_wire.is_some() && effect == NodeEffect::Reads;
            let can_run = effect == NodeEffect::Pure
                || pure_override
                || allow_read_root
                || allow_read_filter
                || is_pure_cmd_node;

            let in_lines = count_lines(&in_bytes);
            if !can_run {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        status_text: match effect {
                            NodeEffect::Changes => "changes · Run".to_string(),
                            NodeEffect::Interactive => "interactive".to_string(),
                            _ => "paused · Run".to_string(),
                        },
                        lifecycle: "paused".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }

            // Collect wired scalar/int args if upstream data is already available
            let mut wired_args = HashMap::new();
            let mut gated_arg = false;
            let mut paused_arg = false;
            for cw in n_in_wires.iter().copied().filter(|w| w.role == WireRole::Capture) {
                if gated_nodes.contains(&cw.from_node) {
                    gated_arg = true;
                    break;
                }
                if let Some(arg_bytes) = data_out.get(&cw.from_node) {
                    let s = String::from_utf8_lossy(arg_bytes).trim_end_matches(&['\r', '\n'][..]).to_string();
                    let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
                    let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
                    if mode == PortMode::Int {
                        let num = s.trim().parse::<i64>().unwrap_or(0);
                        wired_args.insert(field, num.to_string());
                    } else {
                        wired_args.insert(field, crate::quoting::quote_arg(&s));
                    }
                } else {
                    paused_arg = true;
                }
            }
            if gated_arg {
                gated_nodes.insert(n.id);
                scopes.insert(
                    n.id,
                    NodeScope {
                        status_text: "gated".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }
            if paused_arg {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        status_text: "waiting on arg · Run".into(),
                        lifecycle: "paused".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }

            // Pre-flight `required=#true` guard: wait quietly instead of running incomplete commands (e.g. `rg ""`)
            if let Some(missing_req) = reg.get(&n.node_type).and_then(|r| {
                r.spec.ui.controls.iter().find(|c| {
                    if !c.required || wired_args.contains_key(&c.field) {
                        return false;
                    }
                    match n.fields.get(&c.field) {
                        None | Some(serde_json::Value::Null) => true,
                        Some(serde_json::Value::String(s)) => s.trim().is_empty(),
                        _ => false,
                    }
                })
            }) {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        status_text: format!("needs {}", missing_req.label),
                        lifecycle: "waiting".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }

            let raw_cmd = reg.render_bash(&n.node_type, &n.fields, &wired_args);
            // Validate resolved runtime tokens (substituting field values, wired_args, and EXTRA_FLAGS
            // into `RunShParsed::Script` bodies so dynamic `awk`/`sed`/`rg` injections are blocked!).
            let safe_to_preview = is_node_safe_to_preview(n, reg, &wired_args);
            let cmd = if in_wire.map(|w| w.role == WireRole::List).unwrap_or(false) {
                let clean = crate::graph::strip_unescaped_trailing_semicolon(raw_cmd.trim());
                if clean.contains('\n') || clean.contains('#') {
                    format!("while IFS= read -r item; do\n{clean}\ndone")
                } else {
                    format!("while IFS= read -r item; do {clean}; done")
                }
            } else {
                raw_cmd
            };
            if !safe_to_preview {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        status_text: "paused · Run".to_string(),
                        lifecycle: "paused".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }

            if live_execs >= max_live_execs {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        status_text: "throttled · Run".into(),
                        lifecycle: "paused".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                );
                evaluated.insert(n.id);
                continue;
            }
            live_execs += 1;

            match run_pure_stage(&cmd, cwd, &in_bytes) {
                Ok(res) => {
                    let out_lines = count_lines(&res.out);
                    let out_len = res.out.len();
                    let err_head = head_lines(&res.err, MAX_STDERR_HEAD_LINES);
                    let spec_opt = reg.get(&n.node_type).map(|r| &r.spec);
                    let failed = spec_opt
                        .map(|sp| sp.is_exit_failed(res.exit_code))
                        .unwrap_or(res.exit_code != 0);
                    let status_text = spec_opt
                        .map(|sp| sp.exit_meaning(res.exit_code))
                        .unwrap_or_else(|| format!("exit {}", res.exit_code));
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            out_lines,
                            out_bytes: out_len,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: head_lines(&res.out, MAX_SCOPE_HEAD_LINES),
                            stderr_head: err_head.clone(),
                            exit_code: Some(res.exit_code),
                            exit_failed: failed,
                            duration_ms: Some(res.duration_ms),
                            status_text,
                            pinned: false,
                            lifecycle: if !failed && err_head.is_empty() { "done_ok" } else { "done_err" }.into(),
                            scope_mode: "stream".into(),
                        },
                    );
                    data_out.insert(n.id, Arc::from(res.out));
                    data_err.insert(n.id, Arc::from(res.err));
                    exit_codes.insert(n.id, res.exit_code);
                }
                Err((rc, ms, msg)) => {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            stderr_head: vec![msg],
                            exit_code: Some(rc),
                            exit_failed: true,
                            duration_ms: Some(ms),
                            status_text: "error".into(),
                            lifecycle: "done_err".into(),
                            scope_mode: "stderr".into(),
                            ..Default::default()
                        },
                    );
                    exit_codes.insert(n.id, rc);
                }
            }
            evaluated.insert(n.id);
    }
    for n in &graph.nodes {
        if n.node_type == "tap" && !scopes.contains_key(&n.id) {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "waiting".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
        }
    }
    let effects = evaluate_effect_receipts(graph, reg, cwd, &gated_nodes);
    LivePreviewResult { scopes, effects }
}

