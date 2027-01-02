//! Hard-bounded live preview & Scope oscilloscope telemetry runner.
//!
//! Safety guarantees:
//!   - Reads at most `MAX_PREVIEW_BYTES` (1 MiB) stdout and 32 KiB stderr.
//!   - Evaluates pinned terminal block snapshots instantly AND safely previews
//!     non-mutating root `pure` / `reads` sources (`cat`, user `reads`, safe pure commands).
//!   - NEVER executes `changes`, `interactive`, or `unknown` nodes (unless a
//!     `Script` node explicitly has `pure_override == true`).
//!   - Strict shell safety filter blocks redirections, command/process substitutions
//!     (including inside double quotes), compound wrappers, interpreters, and mutating verbs.
//!   - Enforces a bounded timeout with RAII process-group (`SIGKILL`) cleanup on ALL exit paths.
mod debugger;
mod live;
mod process;
mod safety;

pub use debugger::{
    compute_step_order, overlay_debug_scopes, record_interactive_debug_step,
    run_single_debug_node, synthesize_debug_run_result, DebugStepOutcome,
};
pub use live::evaluate_live_preview;
pub use process::{
    read_bounded_spool, run_full_graph_in_matrix, strip_ansi_clean, suggest_cli_flags,
};
pub(crate) use safety::is_node_risky;
pub use safety::is_safe_pure_bash;

use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::{EffectReceipt, NodeScope, RunResult};
use crate::session::DebugStepRecord;
use process::{compute_line_diff, count_lines, head_lines, is_allowed_capture_path, read_bounded_file};
use std::collections::{HashMap, HashSet};

pub const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
pub const MAX_STDERR_BYTES: usize = 32 * 1024;
pub const MAX_SCOPE_HEAD_LINES: usize = 250;
pub const MAX_STDERR_HEAD_LINES: usize = 80;
pub const PREVIEW_TIMEOUT_MS: u64 = 2000;
pub const RUN_IN_MATRIX_TIMEOUT_MS: u64 = 10_000;
pub const MAX_HELP_BYTES: usize = 64 * 1024;

pub struct LivePreviewResult {
    pub scopes: HashMap<u32, NodeScope>,
    pub effects: Vec<EffectReceipt>,
}

/// Shared source input for canonical `OUT` aggregation across live preview, debug scope overlay,
/// and debug `RunResult` synthesis (preventing stderr duplication, `OUT.stderr` drops, and `OUT.exit` order bugs).
pub(super) struct OutWireSource<'a> {
    pub from_node: u32,
    pub from_port: &'a str,
    pub to_port: &'a str,
    pub is_stderr_wire: bool,
    pub bytes: &'a [u8],
    pub stderr_head: &'a [String],
    pub exit_code: Option<i32>,
    pub exit_failed: bool,
    pub duration_ms: Option<u64>,
}

pub(super) fn aggregate_out_sources(
    sources: &[OutWireSource<'_>],
) -> (Vec<u8>, Vec<String>, Option<i32>, bool, u64) {
    let mut combined_out = Vec::new();
    let mut combined_err = Vec::new();
    let mut explicit_exit_code: Option<i32> = None;
    let mut fallback_code: Option<i32> = None;
    let mut any_failed = false;
    let mut total_ms: u64 = 0;
    let mut seen_ms_nodes: HashSet<u32> = HashSet::new();
    let mut seen_err_nodes: HashSet<u32> = HashSet::new();
    // If a node already has an explicit wire to `OUT.stderr`, don't also copy its `stderr_head`
    // passively when processing its `OUT.stdout` wire.
    let mut explicit_exit_failed: Option<bool> = None;
    let explicit_stderr_nodes: HashSet<u32> = sources
        .iter()
        .filter(|s| s.to_port == "stderr" && (s.is_stderr_wire || s.from_port == "stderr"))
        .map(|s| s.from_node)
        .collect();

    for s in sources {
        if let Some(c) = s.exit_code {
            if s.to_port == "exit" {
                explicit_exit_code = Some(c);
                explicit_exit_failed = Some(s.exit_failed);
            } else if fallback_code.is_none() || c != 0 {
                fallback_code = Some(c);
            }
        }
        if s.to_port != "exit" && s.exit_failed {
            any_failed = true;
        }
        if seen_ms_nodes.insert(s.from_node) {
            if let Some(ms) = s.duration_ms {
                total_ms = total_ms.saturating_add(ms);
            }
        }
        if s.to_port == "stderr" {
            if s.is_stderr_wire || s.from_port == "stderr" {
                if seen_err_nodes.insert(s.from_node) {
                    if !s.stderr_head.is_empty() {
                        combined_err.extend(s.stderr_head.iter().cloned());
                    } else if !s.bytes.is_empty() {
                        combined_err.extend(head_lines(s.bytes, MAX_STDERR_HEAD_LINES));
                    }
                }
            } else {
                // `Node.out -> OUT.stderr` routes stdout bytes into stderr!
                combined_err.extend(head_lines(s.bytes, MAX_STDERR_HEAD_LINES));
            }
        } else if s.to_port != "exit" {
            let rem = MAX_PREVIEW_BYTES.saturating_sub(combined_out.len());
            if rem > 0 && !s.bytes.is_empty() {
                let take_n = s.bytes.len().min(rem);
                combined_out.extend_from_slice(&s.bytes[..take_n]);
            }
            // Only forward incidental `stderr_head` when this is NOT a `stderr -> OUT.stdout` wire
            // and this producer isn't already explicitly wired to `OUT.stderr`.
            if !s.is_stderr_wire
                && s.from_port != "stderr"
                && !explicit_stderr_nodes.contains(&s.from_node)
                && seen_err_nodes.insert(s.from_node)
            {
                combined_err.extend(s.stderr_head.iter().cloned());
            }
        }
    }
    combined_err.truncate(MAX_STDERR_HEAD_LINES);
    let final_failed = explicit_exit_failed.unwrap_or(any_failed);
    (
        combined_out,
        combined_err,
        explicit_exit_code.or(fallback_code),
        final_failed,
        total_ms,
    )
}

/// Shared signal-mode resolver for `Tap` across both live preview and step-debugger overlays.
/// Explicit wire roles/ports (`status`, `stderr`, `value`) take precedence over inheriting an upstream Tap's mode!
pub(super) fn resolve_tap_mode(iw: &crate::graph::GraphWire, prev_tap_mode: Option<&'static str>) -> &'static str {
    if matches!(iw.role, crate::protocol::WireRole::TriggerOk | crate::protocol::WireRole::TriggerFail)
        || iw.from_port == "status"
    {
        "status"
    } else if iw.role == crate::protocol::WireRole::Stderr || iw.from_port == "stderr" {
        "stderr"
    } else if iw.role == crate::protocol::WireRole::Capture || iw.role == crate::protocol::WireRole::List {
        "value"
    } else if let Some(pm) = prev_tap_mode {
        pm
    } else {
        "stream"
    }
}

/// Shared 4-mode `Tap` scope renderer (`stderr`, `status`, `value`, `stream`) for both live preview
/// and step-debugger overlays (accepting optional upstream line/byte totals so >250-line step scopes aren't truncated).
#[allow(clippy::too_many_arguments)]
pub(super) fn build_tap_scope(
    mode: &str,
    src_name: &str,
    src_status_text: &str,
    in_bytes: &[u8],
    err_raw: &[u8],
    out_head_fallback: &[String],
    err_head: &[String],
    up_code: Option<i32>,
    up_failed: bool,
    ms: Option<u64>,
    status_prefix: &str,
    fallback_lines: Option<usize>,
    fallback_bytes: Option<usize>,
) -> NodeScope {
    match mode {
        "stderr" => {
            let lines_vec = if !err_head.is_empty() {
                err_head.to_vec()
            } else {
                head_lines(err_raw, MAX_STDERR_HEAD_LINES)
            };
            let ln = lines_vec.len();
            let err_bytes = if !err_raw.is_empty() {
                err_raw.len()
            } else {
                lines_vec.iter().map(|s| s.len() + 1).sum()
            };
            NodeScope {
                in_lines: ln,
                out_lines: ln,
                out_bytes: err_bytes,
                in_head: lines_vec.clone(),
                out_head: lines_vec.clone(),
                stderr_head: lines_vec,
                exit_code: up_code,
                exit_failed: ln > 0 || up_failed,
                duration_ms: ms,
                status_text: format!("{status_prefix}stderr · {ln} ln"),
                pinned: false,
                lifecycle: if ln > 0 { "done_err" } else { "done_ok" }.into(),
                scope_mode: "stderr".into(),
            }
        }
        "status" => {
            let c = up_code.unwrap_or(0);
            let pulse_line = if !up_failed {
                format!(
                    "● PULSE OK · exit {c}{}",
                    ms.map(|m| format!(" ({m}ms)")).unwrap_or_default()
                )
            } else {
                format!(
                    "✕ FAULT · exit {c}{}",
                    ms.map(|m| format!(" ({m}ms)")).unwrap_or_default()
                )
            };
            let head = vec![
                pulse_line,
                format!("source: {src_name} ({src_status_text})"),
            ];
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
                status_text: if c == 0 {
                    "exit 0".into()
                } else {
                    format!("exit {c}")
                },
                pinned: false,
                lifecycle: if !up_failed { "done_ok" } else { "done_err" }.into(),
                scope_mode: "status".into(),
            }
        }
        "value" => {
            let raw_head = if !out_head_fallback.is_empty() {
                out_head_fallback.to_vec()
            } else {
                head_lines(in_bytes, MAX_SCOPE_HEAD_LINES)
            };
            let lines = if !in_bytes.is_empty() {
                raw_head.len()
            } else {
                fallback_lines.unwrap_or(raw_head.len())
            };
            let out_b = if !in_bytes.is_empty() {
                in_bytes.len()
            } else {
                fallback_bytes.unwrap_or_else(|| raw_head.iter().map(|s| s.len() + 1).sum())
            };
            NodeScope {
                in_lines: lines,
                out_lines: lines,
                out_bytes: out_b,
                in_head: raw_head.clone(),
                out_head: raw_head,
                stderr_head: err_head.to_vec(),
                exit_code: up_code,
                exit_failed: up_failed,
                duration_ms: ms,
                status_text: format!("{lines} val"),
                pinned: false,
                lifecycle: if !up_failed { "done_ok" } else { "done_err" }.into(),
                scope_mode: "value".into(),
            }
        }
        _ => {
            let (lines, out_b, head) = if !in_bytes.is_empty() {
                (
                    count_lines(in_bytes),
                    in_bytes.len(),
                    head_lines(in_bytes, MAX_SCOPE_HEAD_LINES),
                )
            } else {
                (
                    fallback_lines.unwrap_or(out_head_fallback.len()),
                    fallback_bytes.unwrap_or_else(|| out_head_fallback.iter().map(|s| s.len() + 1).sum()),
                    out_head_fallback.to_vec(),
                )
            };
            NodeScope {
                in_lines: lines,
                out_lines: lines,
                out_bytes: out_b,
                in_head: head.clone(),
                out_head: head,
                stderr_head: err_head.to_vec(),
                exit_code: up_code,
                exit_failed: up_failed,
                duration_ms: ms,
                status_text: if status_prefix.is_empty() {
                    format!("{lines} ln · {}", format_bytes(out_b))
                } else {
                    format!("{status_prefix}{lines} ln")
                },
                pinned: false,
                lifecycle: if up_failed || !err_head.is_empty() {
                    "done_err"
                } else {
                    "done_ok"
                }
                .into(),
                scope_mode: "stream".into(),
            }
        }
    }
}

pub struct RunResultMeta<'a> {
    pub cmd: &'a str,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub prev: Option<&'a RunResult>,
    pub rev: u64,
    pub data_rev: u64,
}

pub struct DebugRunCtx<'a> {
    pub session_id: &'a str,
    pub graph: &'a GraphState,
    pub reg: &'a NodeRegistry,
    pub cwd: &'a str,
    pub completed: &'a HashMap<u32, DebugStepRecord>,
    pub pinned_node_id: Option<u32>,
    pub session_spool: Option<&'a str>,
}


pub fn format_bytes(b: usize) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

/// Build a bounded `RunResult` from captured stdout/stderr bytes.
pub fn build_run_result_from_bytes(out: &[u8], err: &[u8], meta: RunResultMeta<'_>) -> RunResult {
    let total_stdout_lines = count_lines(out);
    let total_bytes = out.len();
    let stdout_lines = head_lines(out, MAX_SCOPE_HEAD_LINES);
    let stderr_lines = head_lines(err, MAX_STDERR_HEAD_LINES);
    let (diff_added, diff_removed, diff_lines) = if let Some(prev_run) = meta.prev {
        compute_line_diff(&prev_run.stdout_lines, &stdout_lines)
    } else {
        (0, 0, Vec::new())
    };
    RunResult {
        rev: meta.rev,
        data_rev: meta.data_rev,
        cmd: meta.cmd.trim().to_string(),
        exit_code: meta.exit_code,
        duration_ms: meta.duration_ms,
        stdout_lines,
        stderr_lines,
        total_stdout_lines,
        total_bytes,
        diff_added,
        diff_removed,
        diff_lines,
    }
}

/// Read bounded captured stdout (1 MiB) / stderr (32 KiB) files produced by an Interactive Floating-PTY run.
pub fn build_run_result_from_files(
    stdout_file: &str,
    stderr_file: &str,
    meta: RunResultMeta<'_>,
) -> RunResult {
    let out = if !stdout_file.is_empty() && is_allowed_capture_path(stdout_file) {
        read_bounded_file(stdout_file, MAX_PREVIEW_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let err = if !stderr_file.is_empty() && is_allowed_capture_path(stderr_file) {
        read_bounded_file(stderr_file, MAX_STDERR_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    build_run_result_from_bytes(&out, &err, meta)
}

