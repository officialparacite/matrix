//! Safe automatic live preview evaluator for pure/read nodes.
use super::process::{count_lines, head_lines, read_bounded_spool, run_pure_stage};
use super::safety::{evaluate_effect_receipts, is_safe_pure_bash};
use super::{format_bytes, LivePreviewResult, MAX_PREVIEW_BYTES, MAX_SCOPE_HEAD_LINES, MAX_STDERR_HEAD_LINES};
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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
    let mut data_out: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut data_err: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut exit_codes: HashMap<u32, i32> = HashMap::new();
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let mut gated_nodes: HashSet<u32> = HashSet::new();

    // 1. Seed pinned terminal block snapshot if present (instant zero-exec!)
    if let (Some(pid), Some(sp)) = (pinned_node_id, spool_path) {
        if gate_allowed.as_ref().map(|s| s.contains(&pid)).unwrap_or(true) {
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
                data_out.insert(pid, bytes);
                exit_codes.insert(pid, 0);
            }
        }
    }

    let max_live_execs: usize = if graph.nodes.len() > 20 { 8 } else { 32 };
    let mut live_execs: usize = 0;

    // 2. Topological pass (bounded iterations to guarantee termination)
    let mut evaluated: HashSet<u32> = data_out.keys().copied().collect();
    for _pass in 0..graph.nodes.len().min(64) {
        let mut progressed = false;
        for n in &graph.nodes {
            if evaluated.contains(&n.id) {
                continue;
            }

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
                    progressed = true;
                    continue;
                }
            }

            // Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate directly into this node
            // (exempt `out` and `tap` so non-fatal exit codes like `grep` exit 1 still display cleanly!)
            if let Some(tw) = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
            {
                if n.node_type != "tap" && n.node_type != "out" {
                    if !evaluated.contains(&tw.from_node) {
                        continue;
                    }
                    let up_gated = gated_nodes.contains(&tw.from_node);
                    let up_code = exit_codes.get(&tw.from_node).copied().unwrap_or(0);
                    let should_run = !up_gated
                        && ((tw.role == WireRole::TriggerOk && up_code == 0)
                            || (tw.role == WireRole::TriggerFail && up_code != 0));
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
                        progressed = true;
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
                data_out.insert(n.id, Vec::new());
                exit_codes.insert(n.id, 0);
                evaluated.insert(n.id);
                progressed = true;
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
                data_out.insert(n.id, bytes);
                exit_codes.insert(n.id, rc);
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case 0b: `out` (Terminal Out sink) — mirrors wired stdout/stderr/exit live!
            if n.node_type == "out" {
                let in_wires: Vec<&crate::graph::GraphWire> = graph
                    .wires
                    .iter()
                    .filter(|w| w.to_node == n.id)
                    .collect();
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
                    progressed = true;
                    continue;
                }
                if !in_wires.iter().all(|w| evaluated.contains(&w.from_node)) {
                    continue;
                }
                let mut combined_out = Vec::new();
                let mut combined_err = Vec::new();
                let mut final_code: Option<i32> = None;
                let mut explicit_exit_code: Option<i32> = None;
                let mut any_failed = false;
                let mut total_ms: u64 = 0;
                for iw in &in_wires {
                    let up_sc = scopes.get(&iw.from_node);
                    let up_bytes = if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                        data_err.get(&iw.from_node).cloned().unwrap_or_default()
                    } else {
                        data_out.get(&iw.from_node).cloned().unwrap_or_default()
                    };
                    if let Some(c) = exit_codes.get(&iw.from_node).copied() {
                        if iw.to_port == "exit" {
                            explicit_exit_code = Some(c);
                        } else if final_code.is_none() || c != 0 {
                            final_code = Some(c);
                        }
                    }
                    if up_sc.map(|s| s.exit_failed).unwrap_or(false) {
                        any_failed = true;
                    }
                    if let Some(ms) = up_sc.and_then(|s| s.duration_ms) {
                        total_ms = total_ms.saturating_add(ms);
                    }
                    if iw.to_port == "stderr" {
                        if iw.from_port == "stderr" {
                            if let Some(sc) = up_sc {
                                combined_err.extend(sc.stderr_head.iter().cloned());
                            }
                        } else {
                            combined_err.extend(head_lines(&up_bytes, MAX_STDERR_HEAD_LINES));
                        }
                    } else if iw.to_port != "exit" {
                        let rem = MAX_PREVIEW_BYTES.saturating_sub(combined_out.len());
                        if rem > 0 {
                            let take_n = up_bytes.len().min(rem);
                            combined_out.extend_from_slice(&up_bytes[..take_n]);
                        }
                        if iw.from_port != "stderr" {
                            if let Some(sc) = up_sc {
                                combined_err.extend(sc.stderr_head.iter().cloned());
                            }
                        }
                    }
                }
                final_code = explicit_exit_code.or(final_code);
                combined_err.truncate(MAX_STDERR_HEAD_LINES);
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
                data_out.insert(n.id, combined_out);
                exit_codes.insert(n.id, final_code.unwrap_or(0));
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case 0: Bypassed / Muted module (`m`)
            if n.bypassed {
                let in_wire = graph
                    .wires
                    .iter()
                    .find(|w| w.to_node == n.id && w.role == WireRole::Pipe);
                let in_bytes = if let Some(iw) = in_wire {
                    let Some(b) = data_out.get(&iw.from_node).cloned() else {
                        continue;
                    };
                    b
                } else {
                    Vec::new()
                };
                let up_code = in_wire.and_then(|iw| exit_codes.get(&iw.from_node).copied());
                let lines = count_lines(&in_bytes);
                let out_b = in_bytes.len();
                let head = head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES);
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: lines,
                        out_lines: lines,
                        out_bytes: out_b,
                        in_head: head.clone(),
                        out_head: head,
                        stderr_head: Vec::new(),
                        exit_code: up_code,
                        exit_failed: false,
                        duration_ms: Some(0),
                        status_text: "muted".to_string(),
                        pinned: false,
                        lifecycle: "muted".into(),
                        scope_mode: "stream".into(),
                    },
                );
                data_out.insert(n.id, in_bytes);
                if let Some(c) = up_code {
                    exit_codes.insert(n.id, c);
                }
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case A: Universal Auto-Morphing `tap` — inspects ANY signal wire!
            if n.node_type == "tap" {
                let in_wire = graph.wires.iter().find(|w| w.to_node == n.id);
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
                    progressed = true;
                    continue;
                };
                if !evaluated.contains(&iw.from_node) {
                    continue;
                }
                let up_scope = scopes.get(&iw.from_node).cloned();
                let up_code = exit_codes.get(&iw.from_node).copied();
                let up_failed = up_scope.as_ref().map(|s| s.exit_failed).unwrap_or(false);
                let up_node = graph.node(iw.from_node);
                let ms = up_scope.as_ref().and_then(|s| s.duration_ms);
                let err_head = up_scope.as_ref().map(|s| s.stderr_head.clone()).unwrap_or_default();
                let err_raw = data_err.get(&iw.from_node).cloned().unwrap_or_default();

                if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                    let ln = err_head.len();
                    let err_bytes = if !err_raw.is_empty() {
                        err_raw.len()
                    } else {
                        err_head.iter().map(|s| s.len() + 1).sum()
                    };
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: ln,
                            out_lines: ln,
                            out_bytes: err_bytes,
                            in_head: err_head.clone(),
                            out_head: err_head.clone(),
                            stderr_head: err_head,
                            exit_code: up_code,
                            exit_failed: ln > 0 || up_failed,
                            duration_ms: ms,
                            status_text: format!("stderr · {ln} ln"),
                            pinned: false,
                            lifecycle: if ln > 0 { "done_err" } else { "done_ok" }.into(),
                            scope_mode: "stderr".into(),
                        },
                    );
                    data_out.insert(n.id, err_raw.clone());
                    data_err.insert(n.id, err_raw);
                } else if matches!(iw.role, WireRole::TriggerOk | WireRole::TriggerFail) || iw.from_port == "status" {
                    let c = up_code.unwrap_or(0);
                    let pulse_line = if !up_failed {
                        format!("● PULSE OK · exit {c}{}", ms.map(|m| format!(" ({m}ms)")).unwrap_or_default())
                    } else {
                        format!("✕ FAULT · exit {c}{}", ms.map(|m| format!(" ({m}ms)")).unwrap_or_default())
                    };
                    let src_name = up_node
                        .and_then(|u| reg.get(&u.node_type).map(|r| r.spec.name.as_str()).or(Some(u.node_type.as_str())))
                        .unwrap_or("node");
                    let head = vec![
                        pulse_line,
                        format!("source: {src_name} ({})", up_scope.as_ref().map(|s| s.status_text.as_str()).unwrap_or("done")),
                    ];
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: 1,
                            out_lines: head.len(),
                            out_bytes: 0,
                            in_head: head.clone(),
                            out_head: head,
                            stderr_head: Vec::new(),
                            exit_code: Some(c),
                            exit_failed: up_failed,
                            duration_ms: ms,
                            status_text: if c == 0 { "exit 0".into() } else { format!("exit {c}") },
                            pinned: false,
                            lifecycle: if !up_failed { "done_ok" } else { "done_err" }.into(),
                            scope_mode: "status".into(),
                        },
                    );
                    data_out.insert(n.id, Vec::new());
                } else if iw.role == WireRole::Capture || iw.role == WireRole::List {
                    let in_bytes = data_out.get(&iw.from_node).cloned().unwrap_or_default();
                    let raw_head = up_scope
                        .as_ref()
                        .map(|s| s.out_head.clone())
                        .filter(|h| !h.is_empty())
                        .unwrap_or_else(|| head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES));
                    let lines = raw_head.len();
                    let out_b = in_bytes.len();
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: lines,
                            out_lines: lines,
                            out_bytes: out_b,
                            in_head: raw_head.clone(),
                            out_head: raw_head,
                            stderr_head: err_head,
                            exit_code: up_code,
                            exit_failed: up_failed,
                            duration_ms: ms,
                            status_text: format!("{lines} val"),
                            pinned: false,
                            lifecycle: if !up_failed { "done_ok" } else { "done_err" }.into(),
                            scope_mode: "value".into(),
                        },
                    );
                    data_out.insert(n.id, in_bytes);
                } else {
                    let in_bytes = data_out.get(&iw.from_node).cloned().unwrap_or_default();
                    let lines = count_lines(&in_bytes);
                    let out_b = in_bytes.len();
                    let head = head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES);
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: lines,
                            out_lines: lines,
                            out_bytes: out_b,
                            in_head: head.clone(),
                            out_head: head,
                            stderr_head: err_head.clone(),
                            exit_code: up_code,
                            exit_failed: up_failed,
                            duration_ms: ms,
                            status_text: format!("{lines} ln · {}", format_bytes(out_b)),
                            pinned: false,
                            lifecycle: if up_failed || !err_head.is_empty() {
                                "done_err"
                            } else {
                                "done_ok"
                            }
                            .into(),
                            scope_mode: "stream".into(),
                        },
                    );
                    data_out.insert(n.id, in_bytes);
                }
                if let Some(c) = up_code {
                    exit_codes.insert(n.id, c);
                }
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case D: Terminal Block Sub-Grid (`block`) — PINNED spool vs LIVE command preview!
            if n.node_type == "block" {
                let in_wire = graph
                    .wires
                    .iter()
                    .find(|w| w.to_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Stderr));
                let in_bytes = if let Some(iw) = in_wire {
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
                        progressed = true;
                        continue;
                    }
                    if iw.role == WireRole::Stderr {
                        data_err.get(&iw.from_node).cloned().unwrap_or_default()
                    } else {
                        let Some(b) = data_out.get(&iw.from_node).cloned() else {
                            continue;
                        };
                        b
                    }
                } else {
                    Vec::new()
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
                        data_out.insert(n.id, bytes);
                        exit_codes.insert(n.id, 0);
                        evaluated.insert(n.id);
                        progressed = true;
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
                        progressed = true;
                        continue;
                    }
                }
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
                let pure_ok = n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false)
                    || is_safe_pure_bash(code);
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
                    progressed = true;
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
                            data_out.insert(n.id, res.out);
                            data_err.insert(n.id, res.err);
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
                progressed = true;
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
                            && !t.contains("$(")
                            && !t.contains('`')
                            && is_safe_pure_bash(t)
                    })
                    .unwrap_or(false);

            let effect = reg.get(&n.node_type).map(|r| r.spec.effect).unwrap_or(NodeEffect::Unknown);
            let is_user_reads =
                effect == NodeEffect::Reads && reg.get(&n.node_type).map(|r| r.is_user).unwrap_or(false);

            // Check incoming Pipe or Stderr wire (if any)
            let in_wire = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Stderr));
            let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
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
                    progressed = true;
                    continue;
                }
                if iw.role == WireRole::Stderr {
                    data_err.get(&iw.from_node).cloned().unwrap_or_default()
                } else {
                    let Some(b) = data_out.get(&iw.from_node).cloned() else {
                        continue;
                    };
                    b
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
                let is_safe_root = n.node_type == "cat"
                    || is_user_reads
                    || is_pure_cmd_node
                    || (!spec_has_stream_in && effect == NodeEffect::Pure);
                if !is_safe_root {
                    continue;
                }
                Vec::new()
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
                progressed = true;
                continue;
            }

            // Collect wired scalar/int args if upstream data is already available
            let mut wired_args = HashMap::new();
            let mut missing_arg = false;
            for cw in graph
                .wires
                .iter()
                .filter(|w| w.to_node == n.id && w.role == WireRole::Capture)
            {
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
                    missing_arg = true;
                }
            }
            if missing_arg {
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
                progressed = true;
                continue;
            }

            let cmd = reg.render_bash(&n.node_type, &n.fields, &wired_args);
            if !is_safe_pure_bash(&cmd) {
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
                progressed = true;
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
                progressed = true;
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
                    data_out.insert(n.id, res.out);
                    data_err.insert(n.id, res.err);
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
            progressed = true;
        }
        if !progressed {
            break;
        }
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
    LivePreviewResult {
        scopes,
        effects,
        data_out,
    }
}

