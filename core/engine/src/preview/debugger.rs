//! Step-by-step debugger ordering, passthrough resolution, interactive PTY handoff, and scope overlays.
use super::process::{
    count_lines, head_lines, is_allowed_capture_path, read_bounded_file, read_bounded_spool,
    run_bash_bounded,
};
use super::{
    aggregate_out_sources, build_run_result_from_bytes, build_tap_scope, DebugRunCtx,
    OutWireSource, RunResultMeta, MAX_PREVIEW_BYTES, MAX_SCOPE_HEAD_LINES, MAX_STDERR_BYTES,
    MAX_STDERR_HEAD_LINES, RUN_IN_MATRIX_TIMEOUT_MS,
};
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use crate::session::{write_debug_spool, DebugSessionState, DebugStepRecord};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Walk backwards across zero-overhead pass-through `tap` nodes to find the real upstream producer
/// AND the original tapped signal mode (`"stderr"`, `"status"`, `"value"`, or `"stream"`).
fn resolve_passthrough_source(graph: &GraphState, mut nid: u32) -> (u32, &'static str) {
    let mut seen = HashSet::new();
    let mut mode: &'static str = "stream";
    while seen.insert(nid) {
        let Some(node) = graph.node(nid) else {
            break;
        };
        if node.node_type != "tap" {
            break;
        }
        if let Some(iw) = graph.wires.iter().find(|w| w.to_node == nid) {
            if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                mode = "stderr";
            } else if matches!(iw.role, WireRole::TriggerOk | WireRole::TriggerFail)
                || iw.from_port == "status"
            {
                mode = "status";
            } else if matches!(iw.role, WireRole::Capture | WireRole::List) {
                mode = "value";
            }
            nid = iw.from_node;
        } else {
            break;
        }
    }
    (nid, mode)
}

/// Deterministic topological order of executable routed nodes for Step-by-Step Debugging
/// (resolving transitive dependencies across pass-through `tap` nodes!).
pub fn compute_step_order(graph: &GraphState, reg: &NodeRegistry) -> Vec<u32> {
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let routed: Option<HashSet<u32>> = graph.active_routed_nodes(reg);

    let eligible: HashSet<u32> = graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap"))
        .filter(|n| gate_allowed.as_ref().map(|s| s.contains(&n.id)).unwrap_or(true))
        .filter(|n| routed.as_ref().map(|s| s.contains(&n.id)).unwrap_or(true))
        .map(|n| n.id)
        .collect();

    if eligible.is_empty() {
        return Vec::new();
    }

    let mut indeg: HashMap<u32, usize> = eligible.iter().map(|&id| (id, 0)).collect();
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
    for w in &graph.wires {
        if !eligible.contains(&w.to_node) {
            continue;
        }
        let (real_from, _) = resolve_passthrough_source(graph, w.from_node);
        if eligible.contains(&real_from) && real_from != w.to_node {
            let list = adj.entry(real_from).or_default();
            if !list.contains(&w.to_node) {
                list.push(w.to_node);
                if let Some(d) = indeg.get_mut(&w.to_node) {
                    *d += 1;
                }
            }
        }
    }

    let pos_map: HashMap<u32, (i32, i32, u32)> = graph
        .nodes
        .iter()
        .map(|n| (n.id, (n.gy, n.gx, n.id)))
        .collect();
    let pos_key = |id: u32| -> (i32, i32, u32) {
        pos_map.get(&id).copied().unwrap_or((i32::MAX, i32::MAX, id))
    };

    type StepKey = (i32, i32, u32);
    let mut ready: std::collections::BinaryHeap<std::cmp::Reverse<(StepKey, u32)>> =
        std::collections::BinaryHeap::new();
    for (&id, &d) in &indeg {
        if d == 0 {
            ready.push(std::cmp::Reverse((pos_key(id), id)));
        }
    }

    let mut order = Vec::with_capacity(eligible.len());
    while let Some(std::cmp::Reverse((_, cur))) = ready.pop() {
        order.push(cur);
        if let Some(nexts) = adj.get(&cur) {
            for &nx in nexts {
                if let Some(d) = indeg.get_mut(&nx) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.push(std::cmp::Reverse((pos_key(nx), nx)));
                    }
                }
            }
        }
    }
    if order.len() < eligible.len() {
        let seen: HashSet<u32> = order.iter().copied().collect();
        let mut rem: Vec<u32> = eligible.into_iter().filter(|id| !seen.contains(id)).collect();
        rem.sort_by_key(|&id| pos_key(id));
        order.extend(rem);
    }
    order
}

/// Outcome of attempting to execute a single node in Step-by-Step Debug mode.
pub enum DebugStepOutcome {
    Completed(DebugStepRecord),
    NeedsInteractive(InteractiveStepSpec),
}

fn read_debug_upstream_bytes(
    from_node: u32,
    want_stderr: bool,
    graph: &GraphState,
    completed: &HashMap<u32, DebugStepRecord>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> Vec<u8> {
    let (real_from, tap_mode) = resolve_passthrough_source(graph, from_node);
    let read_err = want_stderr || tap_mode == "stderr";
    if let Some(rec) = completed.get(&real_from) {
        let file = if read_err {
            rec.stderr_file.as_deref()
        } else {
            rec.stdout_file.as_deref()
        };
        if let Some(f) = file {
            let cap = if read_err { MAX_STDERR_BYTES } else { MAX_PREVIEW_BYTES };
            if let Some((b, _)) = read_bounded_file(f, cap) {
                return b;
            }
        }
        return Vec::new();
    }
    if read_err {
        return Vec::new();
    }
    if let Some(src) = graph.node(real_from) {
        if src.node_type == "container" {
            let sp = src
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or(session_spool);
            if let Some((b, _)) = sp.and_then(read_bounded_spool) {
                return b;
            }
        } else if src.node_type == "block" {
            let sp = src
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            if let Some((b, _)) = sp.and_then(read_bounded_spool) {
                return b;
            }
        } else if pinned_node_id == Some(real_from) {
            if let Some((b, _)) = session_spool.and_then(read_bounded_spool) {
                return b;
            }
        }
    }
    Vec::new()
}

/// Execute ONE node in Step-by-Step debug mode (regardless of `effect`!).
pub fn run_single_debug_node(node_id: u32, ctx: &DebugRunCtx<'_>) -> Result<DebugStepOutcome, String> {
    let graph = ctx.graph;
    let reg = ctx.reg;
    let completed = ctx.completed;
    let n = graph
        .node(node_id)
        .ok_or_else(|| format!("node {node_id} not found"))?;
    let spec_opt = reg.get(&n.node_type).map(|r| &r.spec);
    let effect = spec_opt.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
    let node_name = spec_opt
        .map(|s| s.name.clone())
        .unwrap_or_else(|| n.node_type.clone());

    // 1. Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate check (resolving through `tap` AND honoring `container` exit_code)
    if let Some(tw) = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
    {
        let (real_from, _) = resolve_passthrough_source(graph, tw.from_node);
        let up_state: Option<(bool, i32)> = completed
            .get(&real_from)
            .map(|up| (up.gated, up.exit_code))
            .or_else(|| {
                graph.node(real_from).and_then(|sn| {
                    if sn.node_type == "container" {
                        let rc = sn
                            .fields
                            .get("exit_code")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0) as i32;
                        Some((false, rc))
                    } else {
                        None
                    }
                })
            });
        if let Some((up_gated, up_code)) = up_state {
            let should_run = !up_gated
                && ((tw.role == WireRole::TriggerOk && up_code == 0)
                    || (tw.role == WireRole::TriggerFail && up_code != 0));
            if !should_run {
                return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                    scope: NodeScope {
                        status_text: if tw.role == WireRole::TriggerFail {
                            "skipped (exit 0)".into()
                        } else {
                            format!("halted (exit {up_code})")
                        },
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up_code,
                    duration_ms: 0,
                    gated: true,
                }));
            }
        }
    }

    // 2. Incoming stdin bytes from wired Pipe, Stderr, or List (propagating upstream `gated`!)
    let in_wire = graph.wires.iter().find(|w| {
        w.to_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List)
    });
    if let Some(iw) = in_wire {
        let (real_from, _) = resolve_passthrough_source(graph, iw.from_node);
        if let Some(up) = completed.get(&real_from) {
            if up.gated {
                return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                    scope: NodeScope {
                        status_text: "gated (upstream halted)".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up.exit_code,
                    duration_ms: 0,
                    gated: true,
                }));
            }
        }
    }
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_debug_upstream_bytes(
            iw.from_node,
            iw.role == WireRole::Stderr || iw.from_port == "stderr",
            graph,
            completed,
            ctx.pinned_node_id,
            ctx.session_spool,
        )
    } else {
        Vec::new()
    };
    let in_lines = count_lines(&in_bytes);

    // 3. Bypassed / Muted pass-through (preserving upstream stderr, exit_code, exit_failed, and container exit_code!)
    if n.bypassed {
        let up_rec = in_wire.and_then(|iw| {
            let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
            completed.get(&rf)
        });
        let container_exit = in_wire.and_then(|iw| {
            let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
            graph
                .node(rf)
                .filter(|u| u.node_type == "container")
                .and_then(|u| u.fields.get("exit_code").and_then(|v| v.as_i64()).map(|c| c as i32))
        });
        let up_code = up_rec
            .map(|r| r.exit_code)
            .or(container_exit)
            .unwrap_or(0);
        let from_stderr_wire = in_wire
            .map(|iw| iw.role == WireRole::Stderr || iw.from_port == "stderr")
            .unwrap_or(false);
        let up_failed = if from_stderr_wire {
            false
        } else {
            up_rec
                .map(|r| r.scope.exit_failed)
                .unwrap_or(container_exit.map(|c| c != 0).unwrap_or(false))
        };
        let stdout_file = if !in_bytes.is_empty() {
            write_debug_spool(ctx.session_id, n.id, "out", &in_bytes).ok()
        } else {
            None
        };
        let (stderr_file, stderr_head) = if from_stderr_wire {
            (None, Vec::new())
        } else if let Some(ur) = up_rec {
            let ef = ur
                .stderr_file
                .as_deref()
                .and_then(|p| read_bounded_file(p, MAX_STDERR_BYTES))
                .and_then(|(b, _)| write_debug_spool(ctx.session_id, n.id, "err", &b).ok());
            (ef, ur.scope.stderr_head.clone())
        } else {
            (None, Vec::new())
        };
        let head = head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES);
        return Ok(DebugStepOutcome::Completed(DebugStepRecord {
            scope: NodeScope {
                in_lines,
                out_lines: in_lines,
                out_bytes: in_bytes.len(),
                in_head: head.clone(),
                out_head: head,
                stderr_head,
                exit_code: Some(up_code),
                exit_failed: up_failed,
                duration_ms: Some(0),
                status_text: "muted (pass-through)".into(),
                pinned: false,
                lifecycle: "muted".into(),
                scope_mode: "stream".into(),
            },
            stdout_file,
            stderr_file,
            exit_code: up_code,
            duration_ms: 0,
            gated: false,
        }));
    }

    // 3b. Pinned `block` node: serve pinned spool directly — NEVER fall through to live execution if spool is missing!
    if n.node_type == "block" && in_wire.is_none() {
        let source_mode = n
            .fields
            .get("source_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("pinned");
        let sp_path = n.fields.get("spool_path").and_then(|v| v.as_str()).unwrap_or("");
        if source_mode == "pinned" && !sp_path.is_empty() {
            if let Some((bytes, lines)) = read_bounded_spool(sp_path) {
                let stdout_file = write_debug_spool(ctx.session_id, n.id, "out", &bytes).ok();
                let out_len = bytes.len();
                return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                    scope: NodeScope {
                        in_lines: 0,
                        out_lines: lines,
                        out_bytes: out_len,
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
                    stdout_file,
                    stderr_file: None,
                    exit_code: 0,
                    duration_ms: 0,
                    gated: false,
                }));
            }
            return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                scope: NodeScope {
                    in_lines: 0,
                    out_lines: 0,
                    out_bytes: 0,
                    in_head: Vec::new(),
                    out_head: Vec::new(),
                    stderr_head: vec!["pinned spool missing".into()],
                    exit_code: Some(1),
                    exit_failed: true,
                    duration_ms: Some(0),
                    status_text: "pinned spool missing".into(),
                    pinned: true,
                    lifecycle: "done_err".into(),
                    scope_mode: "stderr".into(),
                },
                stdout_file: None,
                stderr_file: None,
                exit_code: 1,
                duration_ms: 0,
                gated: false,
            }));
        }
    }

    // 4. Collect wired scalar/int args from upstream completed outputs (propagating upstream `gated`!)
    let mut wired_args = HashMap::new();
    for cw in graph
        .wires
        .iter()
        .filter(|w| w.to_node == n.id && w.role == WireRole::Capture)
    {
        let (real_from, _) = resolve_passthrough_source(graph, cw.from_node);
        if let Some(up) = completed.get(&real_from) {
            if up.gated {
                return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                    scope: NodeScope {
                        status_text: "gated (arg upstream halted)".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up.exit_code,
                    duration_ms: 0,
                    gated: true,
                }));
            }
        }
        let arg_bytes = read_debug_upstream_bytes(
            cw.from_node,
            false,
            graph,
            completed,
            ctx.pinned_node_id,
            ctx.session_spool,
        );
        let s = String::from_utf8_lossy(&arg_bytes)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
        let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
        if mode == PortMode::Int {
            let num = s.trim().parse::<i64>().unwrap_or(0);
            wired_args.insert(field, num.to_string());
        } else {
            wired_args.insert(field, crate::quoting::quote_arg(&s));
        }
    }

    let exec_cmd = if n.node_type == "block" {
        n.fields
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        reg.render_bash(&n.node_type, &n.fields, &wired_args)
    };
    let eff_cwd = if n.node_type == "block"
        && n.fields.get("wrap_cwd").and_then(|v| v.as_bool()).unwrap_or(false)
    {
        n.fields
            .get("block_cwd")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && Path::new(s).is_dir())
            .unwrap_or(ctx.cwd)
    } else {
        ctx.cwd
    };

    // 5. Interactive TUI / prompt node -> hand off to floating Herdr PTY!
    if effect == NodeEffect::Interactive {
        let stdin_file = if !in_bytes.is_empty() {
            write_debug_spool(ctx.session_id, n.id, "in", &in_bytes).ok()
        } else {
            None
        };
        return Ok(DebugStepOutcome::NeedsInteractive(InteractiveStepSpec {
            node_id: n.id,
            node_name,
            cmd: exec_cmd,
            cwd: eff_cwd.to_string(),
            stdin_file,
        }));
    }

    // 6. Execute single step node regardless of effect (Pure, Reads, Changes, Unknown)!
    let final_exec_cmd = if in_wire.map(|w| w.role == WireRole::List).unwrap_or(false) {
        let clean = crate::graph::strip_unescaped_trailing_semicolon(exec_cmd.trim());
        if clean.contains('\n') || clean.contains('#') {
            format!("while IFS= read -r item; do\n{clean}\ndone")
        } else {
            format!("while IFS= read -r item; do {clean}; done")
        }
    } else {
        exec_cmd
    };
    match run_bash_bounded(&final_exec_cmd, eff_cwd, &in_bytes, RUN_IN_MATRIX_TIMEOUT_MS) {
        Ok(res) => {
            let stdout_file = write_debug_spool(ctx.session_id, n.id, "out", &res.out).ok();
            let stderr_file = if !res.err.is_empty() {
                write_debug_spool(ctx.session_id, n.id, "err", &res.err).ok()
            } else {
                None
            };
            let out_lines = count_lines(&res.out);
            let out_len = res.out.len();
            let err_head = head_lines(&res.err, MAX_STDERR_HEAD_LINES);
            let failed = spec_opt
                .map(|sp| sp.is_exit_failed(res.exit_code))
                .unwrap_or(res.exit_code != 0);
            let meaning = spec_opt
                .map(|sp| sp.exit_meaning(res.exit_code))
                .unwrap_or_else(|| format!("exit {}", res.exit_code));
            Ok(DebugStepOutcome::Completed(DebugStepRecord {
                scope: NodeScope {
                    in_lines,
                    out_lines,
                    out_bytes: out_len,
                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                    out_head: head_lines(&res.out, MAX_SCOPE_HEAD_LINES),
                    stderr_head: err_head.clone(),
                    exit_code: Some(res.exit_code),
                    exit_failed: failed,
                    duration_ms: Some(res.duration_ms),
                    status_text: format!("step · {meaning}"),
                    pinned: false,
                    lifecycle: if !failed && err_head.is_empty() {
                        "done_ok"
                    } else {
                        "done_err"
                    }
                    .into(),
                    scope_mode: "stream".into(),
                },
                stdout_file,
                stderr_file,
                exit_code: res.exit_code,
                duration_ms: res.duration_ms,
                gated: false,
            }))
        }
        Err((rc, ms, msg)) => Ok(DebugStepOutcome::Completed(DebugStepRecord {
            scope: NodeScope {
                in_lines,
                in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                stderr_head: vec![msg],
                exit_code: Some(rc),
                exit_failed: true,
                duration_ms: Some(ms),
                status_text: "step error".into(),
                lifecycle: "done_err".into(),
                scope_mode: "stderr".into(),
                ..Default::default()
            },
            stdout_file: None,
            stderr_file: None,
            exit_code: rc,
            duration_ms: ms,
            gated: false,
        })),
    }
}

/// Convert captured files from an Interactive Floating-PTY step back into a `DebugStepRecord`.
pub fn record_interactive_debug_step(
    node_id: u32,
    ctx: &DebugRunCtx<'_>,
    stdout_file_in: &str,
    stderr_file_in: &str,
    exit_code: i32,
    duration_ms: u64,
) -> DebugStepRecord {
    let graph = ctx.graph;
    let reg = ctx.reg;
    let spec_opt = graph
        .node(node_id)
        .and_then(|n| reg.get(&n.node_type))
        .map(|r| &r.spec);
    let in_wire = graph
        .wires
        .iter()
        .find(|w| w.to_node == node_id && matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List));
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_debug_upstream_bytes(
            iw.from_node,
            iw.role == WireRole::Stderr || iw.from_port == "stderr",
            graph,
            ctx.completed,
            ctx.pinned_node_id,
            ctx.session_spool,
        )
    } else {
        Vec::new()
    };
    let out_bytes = if !stdout_file_in.is_empty() && is_allowed_capture_path(stdout_file_in) {
        read_bounded_file(stdout_file_in, MAX_PREVIEW_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let err_bytes = if !stderr_file_in.is_empty() && is_allowed_capture_path(stderr_file_in) {
        read_bounded_file(stderr_file_in, MAX_STDERR_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let stdout_file = write_debug_spool(ctx.session_id, node_id, "out", &out_bytes).ok();
    let stderr_file = if !err_bytes.is_empty() {
        write_debug_spool(ctx.session_id, node_id, "err", &err_bytes).ok()
    } else {
        None
    };
    let out_lines = count_lines(&out_bytes);
    let err_head = head_lines(&err_bytes, MAX_STDERR_HEAD_LINES);
    let failed = spec_opt
        .map(|sp| sp.is_exit_failed(exit_code))
        .unwrap_or(exit_code != 0);
    let meaning = spec_opt
        .map(|sp| sp.exit_meaning(exit_code))
        .unwrap_or_else(|| format!("exit {exit_code}"));
    DebugStepRecord {
        scope: NodeScope {
            in_lines: count_lines(&in_bytes),
            out_lines,
            out_bytes: out_bytes.len(),
            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
            out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
            stderr_head: err_head.clone(),
            exit_code: Some(exit_code),
            exit_failed: failed,
            duration_ms: Some(duration_ms),
            status_text: format!("pty · {meaning}"),
            pinned: false,
            lifecycle: if !failed && err_head.is_empty() {
                "done_ok"
            } else {
                "done_err"
            }
            .into(),
            scope_mode: "stream".into(),
        },
        stdout_file,
        stderr_file,
        exit_code,
        duration_ms,
        gated: false,
    }
}

struct OwnedDebugOutSource {
    from_node: u32,
    from_port: String,
    to_port: String,
    is_stderr_wire: bool,
    bytes: Vec<u8>,
    stderr_head: Vec<String>,
    exit_code: Option<i32>,
    exit_failed: bool,
    duration_ms: Option<u64>,
}

fn collect_debug_out_sources(
    wires: &[&crate::graph::GraphWire],
    dbg: &DebugSessionState,
    graph: &GraphState,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> Vec<OwnedDebugOutSource> {
    let mut out = Vec::new();
    for iw in wires {
        let (rf, tap_mode) = resolve_passthrough_source(graph, iw.from_node);
        let is_err = tap_mode == "stderr" || iw.role == WireRole::Stderr || iw.from_port == "stderr";
        if let Some(rec) = dbg.completed.get(&rf) {
            let b = read_debug_upstream_bytes(
                iw.from_node,
                is_err,
                graph,
                &dbg.completed,
                pinned_node_id,
                session_spool,
            );
            out.push(OwnedDebugOutSource {
                from_node: rf,
                from_port: iw.from_port.clone(),
                to_port: iw.to_port.clone(),
                is_stderr_wire: is_err,
                bytes: b,
                stderr_head: rec.scope.stderr_head.clone(),
                exit_code: Some(rec.exit_code),
                exit_failed: rec.scope.exit_failed,
                duration_ms: Some(rec.duration_ms),
            });
        } else if graph.node(rf).map(|sn| sn.node_type == "container").unwrap_or(false) {
            let b = read_debug_upstream_bytes(
                iw.from_node,
                is_err,
                graph,
                &dbg.completed,
                pinned_node_id,
                session_spool,
            );
            let rc = graph
                .node(rf)
                .and_then(|sn| sn.fields.get("exit_code").and_then(|v| v.as_i64()))
                .unwrap_or(0) as i32;
            out.push(OwnedDebugOutSource {
                from_node: rf,
                from_port: iw.from_port.clone(),
                to_port: iw.to_port.clone(),
                is_stderr_wire: is_err,
                bytes: b,
                stderr_head: Vec::new(),
                exit_code: Some(rc),
                exit_failed: rc != 0,
                duration_ms: Some(0),
            });
        }
    }
    out
}

fn as_out_wire_sources(owned: &[OwnedDebugOutSource]) -> Vec<OutWireSource<'_>> {
    owned
        .iter()
        .map(|x| OutWireSource {
            from_node: x.from_node,
            from_port: x.from_port.as_str(),
            to_port: x.to_port.as_str(),
            is_stderr_wire: x.is_stderr_wire,
            bytes: x.bytes.as_slice(),
            stderr_head: x.stderr_head.as_slice(),
            exit_code: x.exit_code,
            exit_failed: x.exit_failed,
            duration_ms: x.duration_ms,
        })
        .collect()
}

/// Overlay completed Step-Debugger scopes onto `build_view`'s `scopes` map and refresh
/// `tap` (including chained `tap -> tap`) and `out` scopes from the real stepped outputs!
pub fn overlay_debug_scopes(
    dbg: &DebugSessionState,
    graph: &GraphState,
    reg: &NodeRegistry,
    scopes: &mut HashMap<u32, NodeScope>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) {
    if !dbg.active {
        return;
    }
    for (&nid, rec) in &dbg.completed {
        scopes.insert(nid, rec.scope.clone());
    }
    for n in &graph.nodes {
        if n.node_type != "tap" {
            continue;
        }
        let Some(iw) = graph.wires.iter().find(|w| w.to_node == n.id) else {
            continue;
        };
        let (real_from, tap_mode) = resolve_passthrough_source(graph, iw.from_node);
        let Some(rec) = dbg.completed.get(&real_from) else {
            continue;
        };
        let up_sc = &rec.scope;
        let mode = super::resolve_tap_mode(iw, if tap_mode != "stream" { Some(tap_mode) } else { None });
        let src_name = graph
            .node(real_from)
            .and_then(|u| reg.get(&u.node_type).map(|r| r.spec.name.as_str()).or(Some(u.node_type.as_str())))
            .unwrap_or("node");
        let scope = build_tap_scope(
            mode,
            src_name,
            &up_sc.status_text,
            &[],
            &[],
            &up_sc.out_head,
            &up_sc.stderr_head,
            Some(rec.exit_code),
            up_sc.exit_failed,
            Some(rec.duration_ms),
            "step ",
            Some(up_sc.out_lines),
            Some(up_sc.out_bytes),
        );
        scopes.insert(n.id, scope);
    }

    for n in &graph.nodes {
        if n.node_type != "out" {
            continue;
        }
        let in_wires: Vec<&crate::graph::GraphWire> =
            graph.wires.iter().filter(|w| w.to_node == n.id).collect();
        let any_stepped = in_wires.iter().any(|w| {
            let (rf, _) = resolve_passthrough_source(graph, w.from_node);
            dbg.completed.contains_key(&rf)
        });
        if in_wires.is_empty() || !any_stepped {
            continue;
        }
        let owned = collect_debug_out_sources(&in_wires, dbg, graph, pinned_node_id, session_spool);
        let sources = as_out_wire_sources(&owned);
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
                status_text: format!("step · {out_lines} ln"),
                pinned: false,
                lifecycle: if has_err { "done_err" } else { "done_ok" }.into(),
                scope_mode: "stream".into(),
            },
        );
    }
}

/// Synthesize a `RunResult` when all nodes in `dbg.order` have finished stepping
/// (using the shared `aggregate_out_sources` across ALL `OUT` nodes and `container` anchors).
pub fn synthesize_debug_run_result(
    dbg: &DebugSessionState,
    graph: &GraphState,
    meta: RunResultMeta<'_>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> RunResult {
    let mut total_ms = 0u64;
    for rec in dbg.completed.values() {
        total_ms = total_ms.saturating_add(rec.duration_ms);
    }
    let mut out_nodes: Vec<&crate::graph::GraphNode> = graph
        .nodes
        .iter()
        .filter(|n| n.node_type == "out")
        .collect();
    out_nodes.sort_by_key(|n| (n.gy, n.gx, n.id));

    let mut all_out_wires: Vec<&crate::graph::GraphWire> = Vec::new();
    for on in &out_nodes {
        all_out_wires.extend(graph.wires.iter().filter(|w| w.to_node == on.id));
    }

    let (final_out, final_err_lines, final_code) = if !all_out_wires.is_empty() {
        let owned = collect_debug_out_sources(&all_out_wires, dbg, graph, pinned_node_id, session_spool);
        let sources = as_out_wire_sources(&owned);
        let (co, mut ce_lines, fc, _af, _ms) = aggregate_out_sources(&sources);
        let mut code = fc.unwrap_or(0);
        // Also surface failures from routed side-effect sinks not wired into OUT!
        for &nid in &dbg.order {
            if let Some(rec) = dbg.completed.get(&nid) {
                if !rec.gated && rec.scope.exit_failed && code == 0 {
                    code = rec.exit_code;
                }
                if !rec.gated && rec.scope.exit_failed {
                    for l in &rec.scope.stderr_head {
                        if ce_lines.len() < MAX_STDERR_HEAD_LINES && !ce_lines.contains(l) {
                            ce_lines.push(l.clone());
                        }
                    }
                }
            }
        }
        (co, ce_lines, code)
    } else if let Some(&last_id) = dbg.order.last() {
        if let Some(rec) = dbg.completed.get(&last_id) {
            let fo = read_debug_upstream_bytes(
                last_id,
                false,
                graph,
                &dbg.completed,
                pinned_node_id,
                session_spool,
            );
            let mut fe = rec.scope.stderr_head.clone();
            let mut code = rec.exit_code;
            for &nid in &dbg.order {
                if let Some(r) = dbg.completed.get(&nid) {
                    if !r.gated && r.scope.exit_failed && code == 0 {
                        code = r.exit_code;
                    }
                    if !r.gated && r.scope.exit_failed {
                        for l in &r.scope.stderr_head {
                            if fe.len() < MAX_STDERR_HEAD_LINES && !fe.contains(l) {
                                fe.push(l.clone());
                            }
                        }
                    }
                }
            }
            (fo, fe, code)
        } else {
            (Vec::new(), Vec::new(), 0)
        }
    } else {
        (Vec::new(), Vec::new(), 0)
    };

    let mut rr = build_run_result_from_bytes(
        &final_out,
        &[],
        RunResultMeta {
            exit_code: final_code,
            duration_ms: total_ms,
            ..meta
        },
    );
    rr.stderr_lines = final_err_lines;
    rr
}
