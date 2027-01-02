//! Bounded subprocess execution, RAII process-group cleanup, spool I/O, ANSI stripping, and diffing.
use super::{
    build_run_result_from_bytes, RunResultMeta, MAX_HELP_BYTES, MAX_PREVIEW_BYTES,
    MAX_SCOPE_HEAD_LINES, MAX_STDERR_BYTES, PREVIEW_TIMEOUT_MS, RUN_IN_MATRIX_TIMEOUT_MS,
};
use crate::protocol::{FlagHint, RunResult};
use crate::session::sessions_dir;
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// RAII process-group guard: guarantees `-pid` receives `SIGKILL` and `child` is reaped
/// on normal exit (killing any lingering backgrounded grandchildren holding pipes open!),
/// on timeout, AND on error/panic paths.
struct ProcessGroupGuard {
    child: Child,
    pid: i32,
    reaped: bool,
}

impl ProcessGroupGuard {
    fn new(child: Child) -> Self {
        let pid = child.id() as i32;
        Self {
            child,
            pid,
            reaped: false,
        }
    }

    fn kill_group_and_reap(&mut self) {
        if self.pid > 0 {
            let pgid = self.pid;
            self.pid = 0;
            // Only signal `-pgid` while child is NOT yet reaped (so PID cannot have been recycled!).
            if !self.reaped {
                unsafe {
                    libc::kill(-pgid, libc::SIGKILL);
                }
            }
        }
        if !self.reaped {
            let _ = self.child.wait();
            self.reaped = true;
        }
    }
}

/// Non-reaping child-exited check using `waitid(P_PID, pid, ..., WEXITED | WNOWAIT | WNOHANG)` so
/// the zombie stays pinned (preventing PID reuse) while we `SIGKILL` its process group before reaping!
fn child_exited_without_reaping(pid: i32) -> Result<bool, std::io::Error> {
    let mut si: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut si,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    if rc == 0 {
        let exited_pid = unsafe { si.si_pid() };
        Ok(exited_pid == pid)
    } else {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(false)
        } else {
            Err(err)
        }
    }
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        self.kill_group_and_reap();
    }
}

pub(super) struct BoundedExecOut {
    pub(super) out: Vec<u8>,
    pub(super) err: Vec<u8>,
    pub(super) exit_code: i32,
    pub(super) duration_ms: u64,
    pub(super) total_out_bytes: usize,
    pub(super) total_out_lines: usize,
}

fn run_command_bounded(
    mut cmd: Command,
    input: Option<&[u8]>,
    timeout_ms: u64,
    max_out: usize,
    max_err: usize,
    drain_stdout_past_cap: bool,
) -> Result<BoundedExecOut, (i32, u64, String)> {
    let t0 = Instant::now();
    let has_stdin = input.is_some_and(|d| !d.is_empty());
    let child = unsafe {
        cmd.stdin(if has_stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            })
            .spawn()
            .map_err(|e| (1, t0.elapsed().as_millis() as u64, format!("spawn failed: {e}")))?
    };
    let mut guard = ProcessGroupGuard::new(child);

    let stdin_rx = if has_stdin {
        if let (Some(data), Some(mut s)) = (input, guard.child.stdin.take()) {
            let owned = data.to_vec();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = s.write_all(&owned);
                let _ = tx.send(());
            });
            Some(rx)
        } else {
            None
        }
    } else {
        None
    };
    let stdout_rx = guard.child.stdout.take().map(|mut o| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if drain_stdout_past_cap {
                // Real runs (`RunInMatrix`, step debugger): keep draining past `max_out` until EOF
                // so healthy >1 MiB commands NEVER die from SIGPIPE!
                let mut out = Vec::new();
                let mut total_bytes = 0usize;
                let mut total_lines = 0usize;
                let mut last_byte: Option<u8> = None;
                let mut chunk = [0u8; 8192];
                loop {
                    match o.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let sl = &chunk[..n];
                            total_bytes = total_bytes.saturating_add(n);
                            total_lines = total_lines.saturating_add(sl.iter().filter(|&&b| b == b'\n').count());
                            last_byte = Some(sl[n - 1]);
                            if out.len() < max_out {
                                let keep = (max_out - out.len()).min(n);
                                out.extend_from_slice(&sl[..keep]);
                            }
                        }
                    }
                }
                if total_bytes > 0 && last_byte != Some(b'\n') {
                    total_lines = total_lines.saturating_add(1);
                }
                let _ = tx.send((out, false, total_bytes, total_lines));
            } else {
                // Live preview (`run_pure_stage`): cap + drop pipe so infinite `yes` terminates via SIGPIPE.
                let mut out = Vec::new();
                let mut limited = (&mut o).take((max_out + 1) as u64);
                let _ = limited.read_to_end(&mut out);
                let truncated = out.len() > max_out;
                if truncated {
                    out.truncate(max_out);
                }
                let total_bytes = out.len();
                let total_lines = count_lines(&out);
                let _ = tx.send((out, truncated, total_bytes, total_lines));
            }
        });
        rx
    });
    // Keep draining stderr past `max_err` until EOF so >32 KiB stderr warnings never trigger
    // SIGPIPE and abort healthy commands that produce valid stdout!
    let stderr_rx = guard.child.stderr.take().map(|mut e| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut err = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match e.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if err.len() < max_err {
                            let keep = (max_err - err.len()).min(n);
                            err.extend_from_slice(&chunk[..keep]);
                        }
                    }
                }
            }
            let _ = tx.send(err);
        });
        rx
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut poll_us: u64 = 500;
    let status = loop {
        match child_exited_without_reaping(guard.pid) {
            Ok(true) => {
                // Child exited (still unreaped zombie -> PID pinned!). Kill lingering grandchildren BEFORE reaping!
                let pgid = guard.pid;
                guard.pid = 0;
                if pgid > 0 {
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                let st = guard.child.wait().map_err(|e| {
                    guard.reaped = true;
                    (1, t0.elapsed().as_millis() as u64, format!("wait error: {e}"))
                })?;
                guard.reaped = true;
                break st;
            }
            Ok(false) => {
                if Instant::now() >= deadline {
                    guard.kill_group_and_reap();
                    if let Some(rx) = stdin_rx {
                        let _ = rx.recv_timeout(Duration::from_millis(100));
                    }
                    if let Some(rx) = stdout_rx {
                        let _ = rx.recv_timeout(Duration::from_millis(100));
                    }
                    if let Some(rx) = stderr_rx {
                        let _ = rx.recv_timeout(Duration::from_millis(100));
                    }
                    return Err((
                        124,
                        t0.elapsed().as_millis() as u64,
                        format!("timed out ({}s)", (timeout_ms / 1000).max(1)),
                    ));
                }
                std::thread::sleep(Duration::from_micros(poll_us));
                poll_us = (poll_us * 2).min(6_000);
            }
            Err(e) => {
                guard.kill_group_and_reap();
                if let Some(rx) = stdin_rx {
                    let _ = rx.recv_timeout(Duration::from_millis(100));
                }
                if let Some(rx) = stdout_rx {
                    let _ = rx.recv_timeout(Duration::from_millis(100));
                }
                if let Some(rx) = stderr_rx {
                    let _ = rx.recv_timeout(Duration::from_millis(100));
                }
                return Err((1, t0.elapsed().as_millis() as u64, format!("wait error: {e}")));
            }
        }
    };
    if let Some(rx) = stdin_rx {
        let _ = rx.recv_timeout(Duration::from_millis(150));
    }
    let (out, stdout_truncated, total_out_bytes, total_out_lines) = stdout_rx
        .and_then(|rx| rx.recv_timeout(Duration::from_millis(400)).ok())
        .unwrap_or_else(|| (Vec::new(), false, 0, 0));
    let err = stderr_rx
        .and_then(|rx| rx.recv_timeout(Duration::from_millis(400)).ok())
        .unwrap_or_default();
    let code = if let Some(c) = status.code() {
        // Only treat exit 141 as truncated-OK in live preview (`!drain_stdout_past_cap`)!
        if c == 141 && stdout_truncated && !drain_stdout_past_cap {
            0
        } else {
            c
        }
    } else if let Some(sig) = status.signal() {
        if sig == libc::SIGPIPE && stdout_truncated && !drain_stdout_past_cap {
            0
        } else {
            128 + sig
        }
    } else {
        1
    };
    Ok(BoundedExecOut {
        out,
        err,
        exit_code: code,
        duration_ms: t0.elapsed().as_millis() as u64,
        total_out_bytes,
        total_out_lines,
    })
}

/// On-demand bounded `<bin> --help` flag hint parser for the `Extra flags` escape hatch.
pub fn suggest_cli_flags(bin: &str, subcmd: Option<&str>, query: &str) -> Vec<FlagHint> {
    let b = bin.trim();
    if b.is_empty()
        || b.len() > 64
        || !b
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Vec::new();
    }
    let clean_sub = subcmd
        .map(|s| s.trim())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 48
                && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        });
    let mut cmd = Command::new(b);
    if let Some(sc) = clean_sub {
        cmd.arg(sc);
    }
    cmd.arg("--help").env("LC_ALL", "C").env("NO_COLOR", "1");
    let Ok(res) = run_command_bounded(cmd, None, 300, MAX_HELP_BYTES, MAX_HELP_BYTES, false) else {
        return Vec::new();
    };
    let raw = if res.out.is_empty() { res.err } else { res.out };
    let text = String::from_utf8_lossy(&raw);
    let q = query.trim().to_ascii_lowercase();
    let mut seen = HashSet::new();
    let mut hints = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if !t.starts_with('-') || t.starts_with("---") {
            continue;
        }
        // Split flag column from description (2+ spaces or tab)
        let split_at = t.find("  ").or_else(|| t.find('\t'));
        let (flag_part, desc_part) = match split_at {
            Some(idx) => (t[..idx].trim(), t[idx..].trim()),
            None => continue,
        };
        if flag_part.len() > 40 || desc_part.is_empty() {
            continue;
        }
        // Prefer `--long-flag` (with trailing `=` if `<VAL>` expected) or short `-f` when no long exists
        let mut primary_flag = flag_part
            .split(',')
            .map(|p| p.trim())
            .find(|p| p.starts_with("--"))
            .or_else(|| flag_part.split(',').next().map(|p| p.trim()))
            .unwrap_or(flag_part)
            .split_whitespace()
            .next()
            .unwrap_or(flag_part)
            .trim()
            .to_string();
        if let Some((lhs, rhs)) = primary_flag.split_once('=') {
            if rhs.starts_with('<') || rhs.starts_with('[') || rhs.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                primary_flag = format!("{lhs}=");
            }
        }
        if !primary_flag.starts_with('-') || !seen.insert(primary_flag.clone()) {
            continue;
        }
        if !q.is_empty()
            && !flag_part.to_ascii_lowercase().contains(&q)
            && !desc_part.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        let desc = if desc_part.len() > 72 {
            format!("{}…", &desc_part[..desc_part.floor_char_boundary(71)])
        } else {
            desc_part.to_string()
        };
        hints.push(FlagHint {
            flag: primary_flag,
            desc: if flag_part.contains(',') {
                format!("{flag_part} — {desc}")
            } else {
                desc
            },
        });
        if hints.len() >= 24 {
            break;
        }
    }
    hints
}


pub(super) fn read_bounded_file(path: &str, max_bytes: usize) -> Option<(Vec<u8>, usize)> {
    let p = Path::new(path);
    if !p.is_file() {
        return None;
    }
    let mut f = std::fs::File::open(p).ok()?;
    let mut buf = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut take = (&mut f).take((max_bytes + 1) as u64);
    let _ = take.read_to_end(&mut buf);
    if buf.len() > max_bytes {
        buf.truncate(max_bytes);
    }
    let lines = count_lines(&buf);
    Some((buf, lines))
}

/// Read up to `MAX_PREVIEW_BYTES` from a pinned spool file.
pub fn read_bounded_spool(path: &str) -> Option<(Vec<u8>, usize)> {
    read_bounded_file(path, MAX_PREVIEW_BYTES)
}

/// Validate that a captured PTY output file is a regular non-symlink file owned by the current UID
/// inside Matrix's private runtime directories (`matrix-sessions`, `matrix-pty`) or legacy `/tmp/mx_pty_*`.
pub(super) fn is_allowed_capture_path(path: &str) -> bool {
    let p = Path::new(path);
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return false;
    }
    let euid = unsafe { libc::geteuid() };
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.uid() != euid {
        return false;
    }
    let Ok(canon) = std::fs::canonicalize(p) else {
        return false;
    };
    let sdir = sessions_dir();
    if let Ok(cs) = std::fs::canonicalize(&sdir) {
        if canon.starts_with(&cs) {
            return true;
        }
    }
    if let Some(pdir) = sdir.parent().map(|r| r.join("matrix-pty")) {
        if let Ok(cp) = std::fs::canonicalize(&pdir) {
            if canon.starts_with(&cp) {
                return true;
            }
        }
    }
    if let Ok(ctmp) = std::fs::canonicalize("/tmp") {
        if canon.parent() == Some(ctmp.as_path()) {
            if let Some(name) = canon.file_name().and_then(|s| s.to_str()) {
                if name.starts_with("mx_pty_") {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn count_lines(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let n = bytes.iter().filter(|&&b| b == b'\n').count();
    if bytes.last() == Some(&b'\n') {
        n
    } else {
        n + 1
    }
}

/// Strip ANSI CSI/OSC/ESC sequences, carriage returns, and stray C0 controls while
/// expanding tabs to 4 spaces so terminal spools (`ls`, `eza`, `rg`) render cleanly in
/// `Tap`, Inspector, and Wire Monitors (raw bytes remain untouched for downstream pipes!).
pub fn strip_ansi_clean(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let b = raw.as_bytes();
    let len = b.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    while i < len {
        match b[i] {
            0x1b => {
                i += 1;
                if i >= len {
                    break;
                }
                match b[i] {
                    b'[' => {
                        // CSI sequence: ESC [ params intermediates final (0x40..=0x7E)
                        i += 1;
                        while i < len && !(0x40..=0x7e).contains(&b[i]) {
                            i += 1;
                        }
                        if i < len {
                            i += 1;
                        }
                    }
                    b']' | b'P' | b'^' | b'_' => {
                        // OSC / DCS / PM / APC: terminated by BEL (0x07) or ST (ESC \)
                        i += 1;
                        while i < len {
                            if b[i] == 0x07 {
                                i += 1;
                                break;
                            }
                            if b[i] == 0x1b && i + 1 < len && b[i + 1] == b'\\' {
                                i += 2;
                                break;
                            }
                            i += 1;
                        }
                    }
                    b'(' | b')' | b'*' | b'+' => {
                        i += 1;
                        if i < len && b[i] < 0x80 {
                            i += 1;
                        }
                    }
                    c if c < 0x80 => {
                        i += 1;
                    }
                    _ => {
                        // ESC followed by multibyte UTF-8: advance by full char so `raw[i..]` never panics!
                        i += raw[i..].chars().next().map(|ch| ch.len_utf8()).unwrap_or(1);
                    }
                }
            }
            b'\r' => {
                i += 1;
            }
            b'\t' => {
                out.push_str("    ");
                i += 1;
            }
            b'\n' => {
                out.push('\n');
                i += 1;
            }
            c if c < 0x20 || c == 0x7f => {
                i += 1;
            }
            _ => {
                // Copy full UTF-8 char safely
                let ch = raw[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

pub(super) fn head_lines(bytes: &[u8], limit: usize) -> Vec<String> {
    const MAX_LINE_CHARS: usize = 1024;
    if limit == 0 || bytes.is_empty() {
        return Vec::new();
    }
    // Slice raw bytes to at most `limit` newlines (with a hard cap) BEFORE running ANSI stripping,
    // avoiding 1 MiB full-buffer UTF-8/ANSI work when only the first 250 lines are displayed!
    let hard_cap = limit.saturating_mul(4096).min(bytes.len());
    let mut slice_end = hard_cap;
    let mut nl_count = 0usize;
    for (idx, &b) in bytes[..hard_cap].iter().enumerate() {
        if b == b'\n' {
            nl_count += 1;
            if nl_count >= limit {
                slice_end = idx + 1;
                break;
            }
        }
    }
    let txt = strip_ansi_clean(&bytes[..slice_end]);
    txt.lines()
        .take(limit)
        .map(|s| {
            if s.chars().count() > MAX_LINE_CHARS {
                let mut t: String = s.chars().take(MAX_LINE_CHARS - 1).collect();
                t.push('…');
                t
            } else {
                s.to_string()
            }
        })
        .collect()
}

/// Run a single bash snippet with `input` on stdin under a bounded process-group timeout,
/// draining stdout past `MAX_PREVIEW_BYTES` (no SIGPIPE on real >1 MiB runs).
pub(super) fn run_bash_bounded(cmd: &str, cwd: &str, input: &[u8], timeout_ms: u64) -> Result<BoundedExecOut, (i32, u64, String)> {
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(if Path::new(cwd).is_dir() { cwd } else { "." });
    let stdin_opt = if input.is_empty() { None } else { Some(input) };
    run_command_bounded(command, stdin_opt, timeout_ms, MAX_PREVIEW_BYTES, MAX_STDERR_BYTES, true)
}

pub(super) fn run_pure_stage(cmd: &str, cwd: &str, input: &[u8]) -> Result<BoundedExecOut, (i32, u64, String)> {
    let mut command = Command::new("bash");
    command
        .arg("-c")
        .arg(cmd)
        .current_dir(if Path::new(cwd).is_dir() { cwd } else { "." });
    let stdin_opt = if input.is_empty() { None } else { Some(input) };
    run_command_bounded(command, stdin_opt, PREVIEW_TIMEOUT_MS, MAX_PREVIEW_BYTES, MAX_STDERR_BYTES, false)
}

/// Execute the full emitted bash script directly INSIDE Matrix (without leaving Matrix!),
/// capturing bounded stdout/stderr, exit code, timing, AND Run-to-Run Diff vs previous run.
pub fn run_full_graph_in_matrix(
    bash: &str,
    cwd: &str,
    prev: Option<&RunResult>,
    rev: u64,
    data_rev: u64,
    has_out_sink: bool,
    stdin_spool: Option<&str>,
) -> RunResult {
    let trimmed = bash.trim();
    if trimmed.is_empty() {
        return RunResult {
            rev,
            data_rev,
            cmd: String::new(),
            exit_code: 0,
            duration_ms: 0,
            stdout_lines: Vec::new(),
            stderr_lines: vec![if has_out_sink {
                "Nothing wired to OUT — wire a node into OUT to emit output.".into()
            } else {
                "(nothing to run — add a module first)".into()
            }],
            total_stdout_lines: 0,
            total_bytes: 0,
            diff_added: 0,
            diff_removed: 0,
            diff_lines: Vec::new(),
        };
    }
    let stdin_bytes: Vec<u8> = stdin_spool
        .and_then(read_bounded_spool)
        .map(|(b, _)| b)
        .unwrap_or_default();
    match run_bash_bounded(trimmed, cwd, &stdin_bytes, RUN_IN_MATRIX_TIMEOUT_MS) {
        Ok(res) => {
            let mut rr = build_run_result_from_bytes(
                &res.out,
                &res.err,
                RunResultMeta {
                    cmd: trimmed,
                    exit_code: res.exit_code,
                    duration_ms: res.duration_ms,
                    prev,
                    rev,
                    data_rev,
                },
            );
            rr.total_bytes = res.total_out_bytes;
            rr.total_stdout_lines = res.total_out_lines;
            rr
        }
        Err((code, ms, msg)) => RunResult {
            rev,
            data_rev,
            cmd: trimmed.to_string(),
            exit_code: code,
            duration_ms: ms,
            stdout_lines: Vec::new(),
            stderr_lines: vec![msg],
            total_stdout_lines: 0,
            total_bytes: 0,
            diff_added: 0,
            diff_removed: 0,
            diff_lines: Vec::new(),
        },
    }
}

/// Compact bounded LCS diff between previous run and current run (up to 250 lines, flat 1D DP buffer).
pub(super) fn compute_line_diff(old: &[String], new: &[String]) -> (usize, usize, Vec<String>) {
    let n = old.len().min(MAX_SCOPE_HEAD_LINES);
    let m = new.len().min(MAX_SCOPE_HEAD_LINES);
    let stride = m + 1;
    let mut dp = vec![0u16; (n + 1) * stride];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * stride + j] = if old[i] == new[j] {
                dp[(i + 1) * stride + (j + 1)] + 1
            } else {
                dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
            };
        }
    }
    let mut out = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old[i] == new[j] {
            out.push(format!("  {}", new[j]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
            out.push(format!("- {}", old[i]));
            removed += 1;
            i += 1;
        } else {
            out.push(format!("+ {}", new[j]));
            added += 1;
            j += 1;
        }
    }
    while i < n {
        out.push(format!("- {}", old[i]));
        removed += 1;
        i += 1;
    }
    while j < m {
        out.push(format!("+ {}", new[j]));
        added += 1;
        j += 1;
    }
    (added, removed, out)
}

