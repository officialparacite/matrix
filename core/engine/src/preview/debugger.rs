//! Step-by-step debugger ordering, passthrough resolution, interactive PTY handoff, and scope overlays.
use super::process::{
    count_lines, head_lines, is_allowed_capture_path, read_bounded_file, read_bounded_spool,
    run_bash_bounded,
};
use super::{
    build_run_result_from_bytes, DebugRunCtx, RunResultMeta, MAX_PREVIEW_BYTES,
    MAX_SCOPE_HEAD_LINES, MAX_STDERR_BYTES, MAX_STDERR_HEAD_LINES, RUN_IN_MATRIX_TIMEOUT_MS,
};
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use crate::session::{write_debug_spool, DebugSessionState, DebugStepRecord};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Walk backwards across zero-overhead pass-through `tap` nodes to find the real upstream producer
/// (and whether any wire in the chain tapped `stderr`).
fn resolve_passthrough_source(graph: &GraphState, mut nid: u32) -> (u32, bool) {
    let mut seen = HashSet::new();
    let mut is_stderr = false;
    while seen.insert(nid) {
        let Some(node) = graph.node(nid) else {
            break;
        };
        if node.node_type != "tap" {
            break;
        }
        if let Some(iw) = graph.wires.iter().find(|w| w.to_node == nid) {
            if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                is_stderr = true;
            }
            nid = iw.from_node;
        } else {
            break;
        }
    }
    (nid, is_stderr)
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

    let pos_key = |id: u32| -> (i32, i32, u32) {
        graph
            .node(id)
            .map(|n| (n.gx, n.gy, n.id))
            .unwrap_or((i32::MAX, i32::MAX, id))
    };

    let mut ready: Vec<u32> = indeg
        .iter()
        .filter(|(_, &d)| d == 0)
        .map(|(&id, _)| id)
        .collect();
    ready.sort_by_key(|&id| pos_key(id));

    let mut order = Vec::with_capacity(eligible.len());
    while !ready.is_empty() {
        let cur = ready.remove(0);
        order.push(cur);
        if let Some(nexts) = adj.get(&cur) {
            for &nx in nexts {
                if let Some(d) = indeg.get_mut(&nx) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.push(nx);
                    }
                }
            }
            ready.sort_by_key(|&id| pos_key(id));
        }
    }
    if order.len() < eligible.len() {
        let mut rem: Vec<u32> = eligible.into_iter().filter(|id| !order.contains(id)).collect();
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
    let (real_from, tap_stderr) = resolve_passthrough_source(graph, from_node);
    let read_err = want_stderr || tap_stderr;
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

    // 1. Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate check (resolving through `tap`)
    if let Some(tw) = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
    {
        let (real_from, _) = resolve_passthrough_source(graph, tw.from_node);
        if let Some(up) = completed.get(&real_from) {
            let should_run = !up.gated
                && ((tw.role == WireRole::TriggerOk && up.exit_code == 0)
                    || (tw.role == WireRole::TriggerFail && up.exit_code != 0));
            if !should_run {
                return Ok(DebugStepOutcome::Completed(DebugStepRecord {
                    scope: NodeScope {
                        status_text: if tw.role == WireRole::TriggerFail {
                            "skipped (exit 0)".into()
                        } else {
                            format!("halted (exit {})", up.exit_code)
                        },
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

    // 2. Incoming stdin bytes from wired Pipe or Stderr (propagating upstream `gated`!)
    let in_wire = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Stderr));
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

    // 3. Bypassed / Muted pass-through
    if n.bypassed {
        let up_code = in_wire
            .and_then(|iw| {
                let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
                completed.get(&rf).map(|r| r.exit_code)
            })
            .unwrap_or(0);
        let stdout_file = if !in_bytes.is_empty() {
            write_debug_spool(ctx.session_id, n.id, "out", &in_bytes).ok()
        } else {
            None
        };
        let head = head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES);
        return Ok(DebugStepOutcome::Completed(DebugStepRecord {
            scope: NodeScope {
                in_lines,
                out_lines: in_lines,
                out_bytes: in_bytes.len(),
                in_head: head.clone(),
                out_head: head,
                stderr_head: Vec::new(),
                exit_code: Some(up_code),
                exit_failed: false,
                duration_ms: Some(0),
                status_text: "muted (pass-through)".into(),
                pinned: false,
                lifecycle: "muted".into(),
                scope_mode: "stream".into(),
            },
            stdout_file,
            stderr_file: None,
            exit_code: up_code,
            duration_ms: 0,
            gated: false,
        }));
    }

    // 3b. Pinned `block` node: serve pinned spool directly instead of re-executing live!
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
        }
    }

    // 4. Collect wired scalar/int args from upstream completed outputs
    let mut wired_args = HashMap::new();
    for cw in graph
        .wires
        .iter()
        .filter(|w| w.to_node == n.id && w.role == WireRole::Capture)
    {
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
    match run_bash_bounded(&exec_cmd, eff_cwd, &in_bytes, RUN_IN_MATRIX_TIMEOUT_MS) {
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
        .find(|w| w.to_node == node_id && matches!(w.role, WireRole::Pipe | WireRole::Stderr));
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
        let (real_from, tap_stderr) = resolve_passthrough_source(graph, iw.from_node);
        let Some(rec) = dbg.completed.get(&real_from) else {
            continue;
        };
        let up_sc = &rec.scope;
        let is_stderr = tap_stderr || iw.role == WireRole::Stderr || iw.from_port == "stderr";
        if is_stderr {
            let ln = up_sc.stderr_head.len();
            scopes.insert(
                n.id,
                NodeScope {
                    in_lines: ln,
                    out_lines: ln,
                    out_bytes: up_sc.stderr_head.iter().map(|s| s.len() + 1).sum(),
                    in_head: up_sc.stderr_head.clone(),
                    out_head: up_sc.stderr_head.clone(),
                    stderr_head: up_sc.stderr_head.clone(),
                    exit_code: Some(rec.exit_code),
                    exit_failed: ln > 0 || up_sc.exit_failed,
                    duration_ms: Some(rec.duration_ms),
                    status_text: format!("step stderr · {ln} ln"),
                    pinned: false,
                    lifecycle: if ln > 0 { "done_err" } else { "done_ok" }.into(),
                    scope_mode: "stderr".into(),
                },
            );
        } else if matches!(iw.role, WireRole::TriggerOk | WireRole::TriggerFail) || iw.from_port == "status" {
            let c = rec.exit_code;
            let pulse_line = if !up_sc.exit_failed {
                format!("● PULSE OK · exit {c} ({}ms)", rec.duration_ms)
            } else {
                format!("✕ FAULT · exit {c} ({}ms)", rec.duration_ms)
            };
            let src_name = graph
                .node(real_from)
                .and_then(|u| reg.get(&u.node_type).map(|r| r.spec.name.as_str()).or(Some(u.node_type.as_str())))
                .unwrap_or("node");
            let head = vec![pulse_line, format!("source: {src_name} ({})", up_sc.status_text)];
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
                    exit_failed: up_sc.exit_failed,
                    duration_ms: Some(rec.duration_ms),
                    status_text: format!("exit {c}"),
                    pinned: false,
                    lifecycle: if !up_sc.exit_failed { "done_ok" } else { "done_err" }.into(),
                    scope_mode: "status".into(),
                },
            );
        } else if iw.role == WireRole::Capture || iw.role == WireRole::List {
            scopes.insert(
                n.id,
                NodeScope {
                    in_lines: up_sc.out_head.len(),
                    out_lines: up_sc.out_head.len(),
                    out_bytes: up_sc.out_bytes,
                    in_head: up_sc.out_head.clone(),
                    out_head: up_sc.out_head.clone(),
                    stderr_head: up_sc.stderr_head.clone(),
                    exit_code: Some(rec.exit_code),
                    exit_failed: up_sc.exit_failed,
                    duration_ms: Some(rec.duration_ms),
                    status_text: format!("{} val", up_sc.out_head.len()),
                    pinned: false,
                    lifecycle: up_sc.lifecycle.clone(),
                    scope_mode: "value".into(),
                },
            );
        } else {
            scopes.insert(
                n.id,
                NodeScope {
                    in_lines: up_sc.out_lines,
                    out_lines: up_sc.out_lines,
                    out_bytes: up_sc.out_bytes,
                    in_head: up_sc.out_head.clone(),
                    out_head: up_sc.out_head.clone(),
                    stderr_head: up_sc.stderr_head.clone(),
                    exit_code: Some(rec.exit_code),
                    exit_failed: up_sc.exit_failed,
                    duration_ms: Some(rec.duration_ms),
                    status_text: format!("step · {} ln", up_sc.out_lines),
                    pinned: false,
                    lifecycle: up_sc.lifecycle.clone(),
                    scope_mode: "stream".into(),
                },
            );
        }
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
        let mut combined_out = Vec::new();
        let mut combined_err = Vec::new();
        let mut final_code: Option<i32> = None;
        let mut explicit_exit_code: Option<i32> = None;
        let mut any_failed = false;
        let mut total_ms: u64 = 0;
        for iw in &in_wires {
            let (rf, tap_err) = resolve_passthrough_source(graph, iw.from_node);
            if let Some(rec) = dbg.completed.get(&rf) {
                if iw.to_port == "exit" {
                    explicit_exit_code = Some(rec.exit_code);
                } else if final_code.is_none() || rec.exit_code != 0 {
                    final_code = Some(rec.exit_code);
                }
                if rec.scope.exit_failed {
                    any_failed = true;
                }
                total_ms = total_ms.saturating_add(rec.duration_ms);
                let b = read_debug_upstream_bytes(
                    iw.from_node,
                    tap_err || iw.role == WireRole::Stderr || iw.from_port == "stderr",
                    graph,
                    &dbg.completed,
                    pinned_node_id,
                    session_spool,
                );
                if iw.to_port == "stderr" {
                    combined_err.extend(rec.scope.stderr_head.iter().cloned());
                } else if iw.to_port != "exit" {
                    let rem = MAX_PREVIEW_BYTES.saturating_sub(combined_out.len());
                    if rem > 0 {
                        combined_out.extend_from_slice(&b[..b.len().min(rem)]);
                    }
                    combined_err.extend(rec.scope.stderr_head.iter().cloned());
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
                status_text: format!("step · {out_lines} ln"),
                pinned: false,
                lifecycle: if has_err { "done_err" } else { "done_ok" }.into(),
                scope_mode: "stream".into(),
            },
        );
    }
}

/// Synthesize a `RunResult` when all nodes in `dbg.order` have finished stepping.
pub fn synthesize_debug_run_result(
    dbg: &DebugSessionState,
    graph: &GraphState,
    meta: RunResultMeta<'_>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> RunResult {
    let mut final_out = Vec::new();
    let mut final_err = Vec::new();
    let mut final_code = 0i32;
    let mut total_ms = 0u64;
    for rec in dbg.completed.values() {
        total_ms = total_ms.saturating_add(rec.duration_ms);
    }
    let out_node = graph.nodes.iter().find(|n| n.node_type == "out");
    if let Some(on) = out_node {
        for iw in graph.wires.iter().filter(|w| w.to_node == on.id) {
            let (rf, tap_err) = resolve_passthrough_source(graph, iw.from_node);
            if let Some(rec) = dbg.completed.get(&rf) {
                if final_code == 0 || iw.to_port == "exit" {
                    final_code = rec.exit_code;
                }
                let b = read_debug_upstream_bytes(
                    iw.from_node,
                    tap_err || iw.role == WireRole::Stderr || iw.from_port == "stderr",
                    graph,
                    &dbg.completed,
                    pinned_node_id,
                    session_spool,
                );
                if iw.to_port != "stderr" && iw.to_port != "exit" {
                    let rem = MAX_PREVIEW_BYTES.saturating_sub(final_out.len());
                    if rem > 0 {
                        final_out.extend_from_slice(&b[..b.len().min(rem)]);
                    }
                }
                for l in &rec.scope.stderr_head {
                    final_err.extend_from_slice(l.as_bytes());
                    final_err.push(b'\n');
                }
            }
        }
    } else if let Some(&last_id) = dbg.order.last() {
        if let Some(rec) = dbg.completed.get(&last_id) {
            final_code = rec.exit_code;
            final_out = read_debug_upstream_bytes(
                last_id,
                false,
                graph,
                &dbg.completed,
                pinned_node_id,
                session_spool,
            );
            for l in &rec.scope.stderr_head {
                final_err.extend_from_slice(l.as_bytes());
                final_err.push(b'\n');
            }
        }
    }
    build_run_result_from_bytes(
        &final_out,
        &final_err,
        RunResultMeta {
            exit_code: final_code,
            duration_ms: total_ms,
            ..meta
        },
    )
}
