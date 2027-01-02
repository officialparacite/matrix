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
pub use safety::is_safe_pure_bash;

use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::{EffectReceipt, NodeScope, RunResult};
use crate::session::DebugStepRecord;
use process::{compute_line_diff, count_lines, head_lines, is_allowed_capture_path, read_bounded_file};
use std::collections::HashMap;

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
    pub data_out: HashMap<u32, Vec<u8>>,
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

