//! Hard-bounded live preview & Scope oscilloscope telemetry runner.
//!
//! Safety guarantees:
//!   - Reads at most `MAX_PREVIEW_BYTES` (1 MiB) stdout and 32 KiB stderr.
//!   - Evaluates pinned terminal block snapshots instantly AND safely previews
//!     non-mutating root `pure` / `reads` sources (`echo`, `cat`, `find`, `var=`,
//!     `if`, `for`) on scratch canvases so users ALWAYS see live feedback!
//!   - NEVER executes `changes`, `interactive`, or `unknown` nodes (unless a
//!     `Script` node explicitly has `pure_override == true`).
//!   - Strict `awk`/`sed`/shell side-effect filter rejects mutating commands.
//!   - Enforces a 2 s timeout with full process-group (`SIGKILL`) cleanup.
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::{
    EffectReceipt, FlagHint, InteractiveStepSpec, NodeEffect, NodeScope, PortKind, PortMode,
    RunResult, WireRole,
};
use crate::quoting::{is_valid_ident, list_glob_matches};
use crate::session::{write_debug_spool, DebugSessionState, DebugStepRecord};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
pub const MAX_STDERR_BYTES: usize = 32 * 1024;
pub const MAX_SCOPE_HEAD_LINES: usize = 250;
pub const MAX_STDERR_HEAD_LINES: usize = 80;
pub const PREVIEW_TIMEOUT_MS: u64 = 2000;
pub const RUN_IN_MATRIX_TIMEOUT_MS: u64 = 10_000;
pub const MAX_HELP_BYTES: u64 = 64 * 1024;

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
    let mut child = match unsafe {
        cmd.arg("--help")
            .env("LC_ALL", "C")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            })
            .spawn()
    } {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    let pid = child.id() as i32;
    let out_h = child.stdout.take().map(|mut o| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut o).take(MAX_HELP_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let err_h = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut e).take(MAX_HELP_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let deadline = Instant::now() + Duration::from_millis(300);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => break,
        }
    }
    let mut raw = out_h.and_then(|h| h.join().ok()).unwrap_or_default();
    if raw.is_empty() {
        raw = err_h.and_then(|h| h.join().ok()).unwrap_or_default();
    } else if let Some(h) = err_h {
        let _ = h.join();
    }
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

fn expand_preview_vars(raw: &str, var_env: &[(String, String)]) -> String {
    if !raw.contains('$') || var_env.is_empty() {
        return raw.to_string();
    }
    let mut out = raw.to_string();
    for (k, v) in var_env {
        if is_valid_ident(k) {
            out = out.replace(&format!("${{{k}}}"), v);
            let needle = format!("${k}");
            let mut next = String::with_capacity(out.len());
            let mut rest = out.as_str();
            while let Some(pos) = rest.find(&needle) {
                next.push_str(&rest[..pos]);
                let after = &rest[pos + needle.len()..];
                let boundary_ok = after
                    .chars()
                    .next()
                    .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(true);
                if boundary_ok {
                    next.push_str(v);
                } else {
                    next.push_str(&needle);
                }
                rest = after;
            }
            next.push_str(rest);
            out = next;
        }
    }
    out
}

fn evaluate_effect_receipts(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    var_env: &[(String, String)],
    gated_nodes: &HashSet<u32>,
) -> Vec<EffectReceipt> {
    let mut ordered: Vec<&crate::graph::GraphNode> = graph.nodes.iter().collect();
    ordered.sort_by_key(|n| (n.gy, n.gx, n.id));
    let mut receipts = Vec::new();

    for n in ordered {
        if n.bypassed || gated_nodes.contains(&n.id) || n.node_type == "tap" {
            continue;
        }
        let spec = reg.get(&n.node_type).map(|r| &r.spec);
        let effect = spec.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
        let node_name = spec.map(|s| s.name.clone()).unwrap_or_else(|| n.node_type.clone());

        let cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
        let is_mut = matches!(effect, NodeEffect::Changes)
            || (matches!(n.node_type.as_str(), "command" | "script") && !is_safe_pure_bash(&cmd));
        if !is_mut {
            continue;
        }
        let expanded_cmd = expand_preview_vars(&cmd, var_env);
        let low = expanded_cmd.trim().to_ascii_lowercase();
        let (action, summary, detail_lines) = if low.starts_with("rm ") {
            let mut matched = Vec::new();
            for tok in expanded_cmd.split_whitespace().skip(1) {
                if tok.starts_with('-') {
                    continue;
                }
                let clean = tok.trim_matches(|c| c == '\'' || c == '"');
                for m in list_glob_matches(clean, cwd, 32) {
                    if matched.len() < 32 && !matched.contains(&m) {
                        matched.push(m);
                    }
                }
            }
            let sum = if matched.is_empty() {
                "Would run rm (0 existing local matches)".to_string()
            } else {
                format!("Would delete {} path(s)", matched.len())
            };
            let mut details = vec![format!("$ {expanded_cmd}")];
            for m in matched {
                details.push(format!("- {m}"));
            }
            ("DELETE".to_string(), sum, details)
        } else if low.starts_with("curl ") || low.starts_with("wget ") || low.contains(" curl ") {
            (
                "NET".to_string(),
                "Would send network request".to_string(),
                vec![format!("$ {expanded_cmd}")],
            )
        } else if low.starts_with("mv ") || low.starts_with("cp ") || has_shell_redirection(&expanded_cmd) {
            (
                "WRITE".to_string(),
                "Would modify files on disk".to_string(),
                vec![format!("$ {expanded_cmd}")],
            )
        } else {
            (
                "EXEC".to_string(),
                "Would execute side-effect command".to_string(),
                vec![format!("$ {expanded_cmd}")],
            )
        };
        receipts.push(EffectReceipt {
            node_id: n.id,
            node_name,
            action,
            target: expanded_cmd.lines().next().unwrap_or("").to_string(),
            summary,
            detail_lines,
            diff_added: 0,
            diff_removed: 0,
            executed: false,
        });
    }
    receipts
}

/// Returns true if `cmd` contains a shell output redirection (`>` / `>>`) OUTSIDE
/// quotes and OUTSIDE Bash `(( ... ))` / `$(( ... ))` arithmetic comparisons (`>`, `>=`).
fn has_shell_redirection(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_s = false;
    let mut in_d = false;
    let mut arith_depth: usize = 0;
    while i < len {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
            }
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < len {
            i += 2;
            continue;
        }
        if b == b'"' {
            in_d = !in_d;
            i += 1;
            continue;
        }
        if !in_d && b == b'\'' {
            in_s = true;
            i += 1;
            continue;
        }
        if !in_d && b == b'(' && i + 1 < len && bytes[i + 1] == b'(' {
            arith_depth += 1;
            i += 2;
            continue;
        }
        if !in_d && arith_depth > 0 && b == b')' && i + 1 < len && bytes[i + 1] == b')' {
            arith_depth -= 1;
            i += 2;
            continue;
        }
        if !in_d && arith_depth == 0 && b == b'>' {
            return true;
        }
        i += 1;
    }
    false
}

/// Returns true if a bash snippet is free of destructive or side-effecting directives.
/// Uses quote-aware command tokenization so quoted arguments like `grep 'add user'` or
/// `grep 'form data'` NEVER falsely trigger on `"dd "` / `"rm "` substrings!
pub fn is_safe_pure_bash(cmd: &str) -> bool {
    if has_shell_redirection(cmd) {
        return false;
    }
    // Split into statement segments on unquoted separators, skipping comments.
    let bytes = cmd.as_bytes();
    let len = bytes.len();
    let mut segments: Vec<Vec<(String, bool)>> = Vec::new();
    let mut cur_seg: Vec<(String, bool)> = Vec::new();
    let mut cur_tok = String::new();
    let mut tok_quoted = false;
    let mut in_s = false;
    let mut in_d = false;
    let mut i = 0;

    let flush_tok = |seg: &mut Vec<(String, bool)>, tok: &mut String, quoted: &mut bool| {
        if !tok.is_empty() {
            seg.push((std::mem::take(tok), *quoted));
            *quoted = false;
        }
    };

    while i < len {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
            } else {
                let ch = cmd[i..].chars().next().unwrap();
                cur_tok.push(ch);
                i += ch.len_utf8();
                continue;
            }
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < len {
            let ch = cmd[i + 1..].chars().next().unwrap();
            cur_tok.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_d = !in_d;
            tok_quoted = true;
            i += 1;
            continue;
        }
        if !in_d && b == b'\'' {
            in_s = true;
            tok_quoted = true;
            i += 1;
            continue;
        }
        if !in_d && cur_tok.is_empty() && b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if !in_d && matches!(b, b'|' | b';' | b'&' | b'\n' | b'(' | b')' | b'{' | b'}') {
            flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted);
            if !cur_seg.is_empty() {
                segments.push(std::mem::take(&mut cur_seg));
            }
            i += 1;
            continue;
        }
        if !in_d && b.is_ascii_whitespace() {
            flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted);
            i += 1;
            continue;
        }
        let ch = cmd[i..].chars().next().unwrap();
        cur_tok.push(ch);
        i += ch.len_utf8();
    }
    flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted);
    if !cur_seg.is_empty() {
        segments.push(cur_seg);
    }

    for seg in segments {
        // Skip leading `VAR=val` env assignments before the command verb
        let mut idx = 0;
        while idx < seg.len() {
            let (ref t, quoted) = seg[idx];
            if !quoted && t.contains('=') && !t.starts_with('=') && !t.starts_with('-') {
                let lhs = t.split('=').next().unwrap_or("");
                if is_valid_ident(lhs) {
                    idx += 1;
                    continue;
                }
            }
            break;
        }
        if idx >= seg.len() {
            continue;
        }
        let verb = seg[idx].0.rsplit('/').next().unwrap_or(&seg[idx].0).to_ascii_lowercase();
        if matches!(
            verb.as_str(),
            "rm" | "mv" | "cp" | "tee" | "mkdir" | "rmdir" | "touch" | "chmod" | "chown"
                | "curl" | "wget" | "ssh" | "scp" | "rsync" | "sudo" | "dd" | "kill" | "pkill"
                | "truncate" | "shred" | "eval"
        ) {
            return false;
        }
        if verb == "git" {
            if let Some((sub, _)) = seg.get(idx + 1) {
                if matches!(
                    sub.to_ascii_lowercase().as_str(),
                    "commit" | "push" | "reset" | "checkout" | "clean" | "rebase" | "merge" | "rm"
                ) {
                    return false;
                }
            }
        }
        if verb == "sed" {
            for (arg, _) in &seg[idx + 1..] {
                if arg == "-i" || arg.starts_with("-i") || arg.starts_with("--in-place") {
                    return false;
                }
            }
        }
        if verb == "awk" {
            for (arg, _) in &seg[idx + 1..] {
                let low = arg.to_ascii_lowercase();
                if low.contains("system(")
                    || low.contains("getline")
                    || low.contains("print >")
                    || low.contains("printf >")
                {
                    return false;
                }
            }
        }
        if verb == "find" {
            for (arg, _) in &seg[idx + 1..] {
                if matches!(arg.as_str(), "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir") {
                    return false;
                }
            }
        }
    }
    true
}

/// Read up to `MAX_PREVIEW_BYTES` from a pinned spool file.
pub fn read_bounded_spool(path: &str) -> Option<(Vec<u8>, usize)> {
    let p = Path::new(path);
    if !p.is_file() {
        return None;
    }
    let mut f = std::fs::File::open(p).ok()?;
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut take = (&mut f).take((MAX_PREVIEW_BYTES + 1) as u64);
    let _ = take.read_to_end(&mut buf);
    if buf.len() > MAX_PREVIEW_BYTES {
        buf.truncate(MAX_PREVIEW_BYTES);
    }
    let lines = count_lines(&buf);
    Some((buf, lines))
}

fn count_lines(bytes: &[u8]) -> usize {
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
                        i = (i + 2).min(len);
                    }
                    _ => {
                        i += 1;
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

fn head_lines(bytes: &[u8], limit: usize) -> Vec<String> {
    const MAX_LINE_CHARS: usize = 1024;
    let txt = strip_ansi_clean(bytes);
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
/// capturing bounded stdout AND stderr.
fn run_bash_bounded(cmd: &str, cwd: &str, input: &[u8], timeout_ms: u64) -> Result<(Vec<u8>, Vec<u8>, i32, u64), String> {
    let t0 = Instant::now();
    let mut child = unsafe {
        Command::new("bash")
            .arg("-c")
            .arg(cmd)
            .current_dir(if Path::new(cwd).is_dir() { cwd } else { "." })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            })
            .spawn()
            .map_err(|e| format!("preview spawn failed: {e}"))?
    };

    let pid = child.id() as i32;
    let stdin_data = input.to_vec();
    let stdin_handle = child.stdin.take().map(|mut s| {
        std::thread::spawn(move || {
            let _ = s.write_all(&stdin_data);
        })
    });
    let stdout_handle = child.stdout.take().map(|mut o| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut limited = (&mut o).take(MAX_PREVIEW_BYTES as u64);
            let _ = limited.read_to_end(&mut out);
            out
        })
    });
    let stderr_handle = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut err = Vec::new();
            let mut limited = (&mut e).take(MAX_STDERR_BYTES as u64);
            let _ = limited.read_to_end(&mut err);
            err
        })
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    if let Some(h) = stdin_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(format!("timed out ({}s)", timeout_ms / 1000));
                }
                std::thread::sleep(Duration::from_millis(8));
            }
            Err(e) => return Err(format!("wait error: {e}")),
        }
    };
    if let Some(h) = stdin_handle {
        let _ = h.join();
    }
    let out = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let err = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let code = status.code().unwrap_or(1);
    let ms = t0.elapsed().as_millis() as u64;
    Ok((out, err, code, ms))
}

fn run_pure_stage(cmd: &str, cwd: &str, input: &[u8]) -> Result<(Vec<u8>, Vec<u8>, i32, u64), String> {
    run_bash_bounded(cmd, cwd, input, PREVIEW_TIMEOUT_MS)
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
        Ok((out, err, code, ms)) => {
            let total_stdout_lines = count_lines(&out);
            let total_bytes = out.len();
            let stdout_lines = head_lines(&out, MAX_SCOPE_HEAD_LINES);
            let stderr_lines = head_lines(&err, MAX_STDERR_HEAD_LINES);
            let (diff_added, diff_removed, diff_lines) = if let Some(prev_run) = prev {
                compute_line_diff(&prev_run.stdout_lines, &stdout_lines)
            } else {
                (0, 0, Vec::new())
            };
            RunResult {
                rev,
                data_rev,
                cmd: trimmed.to_string(),
                exit_code: code,
                duration_ms: ms,
                stdout_lines,
                stderr_lines,
                total_stdout_lines,
                total_bytes,
                diff_added,
                diff_removed,
                diff_lines,
            }
        }
        Err(msg) => RunResult {
            rev,
            data_rev,
            cmd: trimmed.to_string(),
            exit_code: 124,
            duration_ms: RUN_IN_MATRIX_TIMEOUT_MS,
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

/// Compact bounded LCS diff between previous run and current run (up to 250 lines).
fn compute_line_diff(old: &[String], new: &[String]) -> (usize, usize, Vec<String>) {
    let n = old.len().min(200);
    let m = new.len().min(200);
    let mut dp = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if old[i] == new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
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
        } else if dp[i + 1][j] >= dp[i][j + 1] {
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

/// Build a safe Bash variable + positional `$1` prelude for live preview inside Sub-Grids.
fn build_var_prelude(var_env: &[(String, String)]) -> String {
    let mut prelude = String::new();
    for (k, v) in var_env {
        if k == "$1" {
            prelude.push_str(&format!("set -- {}; ", crate::quoting::quote_arg(v)));
        } else if is_valid_ident(k) {
            prelude.push_str(&format!("{k}={}; ", crate::quoting::quote_arg(v)));
        }
    }
    prelude
}

/// Evaluate live telemetry scopes + virtual dry-run EffectReceipts across both pinned
/// terminal-block pipelines AND safe scratch/read graphs.
pub fn evaluate_live_preview(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    pinned_node_id: Option<u32>,
    spool_path: Option<&str>,
    initial_vars: &[(String, String)],
) -> (
    HashMap<u32, NodeScope>,
    Vec<EffectReceipt>,
    HashMap<u32, Vec<u8>>,
) {
    let mut scopes: HashMap<u32, NodeScope> = HashMap::new();
    let mut data_out: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut exit_codes: HashMap<u32, i32> = HashMap::new();
    let var_env: Vec<(String, String)> = initial_vars.to_vec();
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
                let mut any_failed = false;
                let mut total_ms: u64 = 0;
                for iw in &in_wires {
                    let up_sc = scopes.get(&iw.from_node);
                    let up_bytes = data_out.get(&iw.from_node).cloned().unwrap_or_default();
                    if let Some(c) = exit_codes.get(&iw.from_node).copied() {
                        final_code = Some(c);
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
                        combined_out.extend_from_slice(&up_bytes);
                        if let Some(sc) = up_sc {
                            combined_err.extend(sc.stderr_head.iter().cloned());
                        }
                    }
                }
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
                let up_code = exit_codes.get(&iw.from_node).copied().or(Some(0));
                let up_failed = up_scope.as_ref().map(|s| s.exit_failed).unwrap_or(false);
                let up_node = graph.node(iw.from_node);
                let ms = up_scope.as_ref().and_then(|s| s.duration_ms);
                let err_head = up_scope.as_ref().map(|s| s.stderr_head.clone()).unwrap_or_default();

                if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                    let ln = err_head.len();
                    let err_bytes: usize = err_head.iter().map(|s| s.len() + 1).sum();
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
                    data_out.insert(n.id, Vec::new());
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
                    .find(|w| w.to_node == n.id && w.role == WireRole::Pipe);
                let in_bytes = if let Some(iw) = in_wire {
                    let Some(b) = data_out.get(&iw.from_node).cloned() else {
                        continue;
                    };
                    b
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
                    }
                }
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
                let pure_ok = n.fields.get("pure_override").and_then(|v| v.as_bool()).unwrap_or(false)
                    || is_safe_pure_bash(code);
                let eff_cwd = n
                    .fields
                    .get("block_cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty() && Path::new(s).is_dir())
                    .unwrap_or(cwd);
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
                        Ok((out_bytes, err_bytes, code_rc, ms)) => {
                            let out_lines = count_lines(&out_bytes);
                            let out_len = out_bytes.len();
                            let err_head = head_lines(&err_bytes, MAX_STDERR_HEAD_LINES);
                            scopes.insert(
                                n.id,
                                NodeScope {
                                    in_lines,
                                    out_lines,
                                    out_bytes: out_len,
                                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                                    out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
                                    stderr_head: err_head.clone(),
                                    exit_code: Some(code_rc),
                                    exit_failed: code_rc != 0,
                                    duration_ms: Some(ms),
                                    status_text: format!("live · exit {code_rc}"),
                                    pinned: false,
                                    lifecycle: if code_rc == 0 && err_head.is_empty() { "done_ok" } else { "done_err" }.into(),
                                    scope_mode: "stream".into(),
                                },
                            );
                            data_out.insert(n.id, out_bytes);
                            exit_codes.insert(n.id, code_rc);
                        }
                        Err(msg) => {
                            scopes.insert(
                                n.id,
                                NodeScope {
                                    in_lines,
                                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                                    stderr_head: vec![msg.clone()],
                                    exit_code: Some(1),
                                    exit_failed: true,
                                    status_text: "error".into(),
                                    lifecycle: "done_err".into(),
                                    scope_mode: "stderr".into(),
                                    ..Default::default()
                                },
                            );
                            exit_codes.insert(n.id, 1);
                        }
                    }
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

            // Check incoming Pipe wire (if any)
            let in_wire = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && w.role == WireRole::Pipe);
            let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
                let Some(b) = data_out.get(&iw.from_node).cloned() else {
                    continue;
                };
                b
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
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }
            live_execs += 1;

            let exec_cmd = if cmd.contains('$') && !var_env.is_empty() {
                format!("{}{cmd}", build_var_prelude(&var_env))
            } else {
                cmd.clone()
            };

            match run_pure_stage(&exec_cmd, cwd, &in_bytes) {
                Ok((out_bytes, err_bytes, code, ms)) => {
                    let out_lines = count_lines(&out_bytes);
                    let out_len = out_bytes.len();
                    let err_head = head_lines(&err_bytes, MAX_STDERR_HEAD_LINES);
                    let spec_opt = reg.get(&n.node_type).map(|r| &r.spec);
                    let failed = spec_opt
                        .map(|sp| sp.is_exit_failed(code))
                        .unwrap_or(code != 0);
                    let status_text = spec_opt
                        .map(|sp| sp.exit_meaning(code))
                        .unwrap_or_else(|| format!("exit {code}"));
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            out_lines,
                            out_bytes: out_len,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
                            stderr_head: err_head.clone(),
                            exit_code: Some(code),
                            exit_failed: failed,
                            duration_ms: Some(ms),
                            status_text,
                            pinned: false,
                            lifecycle: if !failed && err_head.is_empty() { "done_ok" } else { "done_err" }.into(),
                            scope_mode: "stream".into(),
                        },
                    );
                    data_out.insert(n.id, out_bytes);
                    exit_codes.insert(n.id, code);
                }
                Err(msg) => {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            stderr_head: vec![msg],
                            exit_code: Some(1),
                            exit_failed: true,
                            status_text: "error".into(),
                            lifecycle: "done_err".into(),
                            scope_mode: "stderr".into(),
                            ..Default::default()
                        },
                    );
                    exit_codes.insert(n.id, 1);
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
    let effects = evaluate_effect_receipts(graph, reg, cwd, &var_env, &gated_nodes);
    (scopes, effects, data_out)
}

fn format_bytes(b: usize) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1024 * 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

/// Build a bounded `RunResult` from captured stdout/stderr bytes (used by both
/// Interactive Floating-PTY `RecordRunResult` and completed Step-Debugger runs).
pub fn build_run_result_from_bytes(
    cmd: &str,
    out: &[u8],
    err: &[u8],
    exit_code: i32,
    duration_ms: u64,
    prev: Option<&RunResult>,
    rev: u64,
    data_rev: u64,
) -> RunResult {
    let total_stdout_lines = count_lines(out);
    let total_bytes = out.len();
    let stdout_lines = head_lines(out, MAX_SCOPE_HEAD_LINES);
    let stderr_lines = head_lines(err, MAX_STDERR_HEAD_LINES);
    let (diff_added, diff_removed, diff_lines) = if let Some(prev_run) = prev {
        compute_line_diff(&prev_run.stdout_lines, &stdout_lines)
    } else {
        (0, 0, Vec::new())
    };
    RunResult {
        rev,
        data_rev,
        cmd: cmd.trim().to_string(),
        exit_code,
        duration_ms,
        stdout_lines,
        stderr_lines,
        total_stdout_lines,
        total_bytes,
        diff_added,
        diff_removed,
        diff_lines,
    }
}

/// Read bounded captured stdout/stderr files produced by an Interactive Floating-PTY run.
pub fn build_run_result_from_files(
    cmd: &str,
    stdout_file: &str,
    stderr_file: &str,
    exit_code: i32,
    duration_ms: u64,
    prev: Option<&RunResult>,
    rev: u64,
    data_rev: u64,
) -> RunResult {
    let out = if !stdout_file.is_empty() {
        read_bounded_spool(stdout_file).map(|(b, _)| b).unwrap_or_default()
    } else {
        Vec::new()
    };
    let err = if !stderr_file.is_empty() {
        read_bounded_spool(stderr_file).map(|(b, _)| b).unwrap_or_default()
    } else {
        Vec::new()
    };
    build_run_result_from_bytes(cmd, &out, &err, exit_code, duration_ms, prev, rev, data_rev)
}

/// Deterministic topological order of executable routed nodes for Step-by-Step Debugging
/// (excludes structural `in`, `container`, `out`, `tap`, breaking ties left-to-right, top-to-bottom).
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
        if eligible.contains(&w.from_node) && eligible.contains(&w.to_node) && w.from_node != w.to_node {
            let list = adj.entry(w.from_node).or_default();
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
    // Safety fallback if any disconnected cycle remnant existed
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
    graph: &GraphState,
    completed: &HashMap<u32, DebugStepRecord>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> Vec<u8> {
    if let Some(rec) = completed.get(&from_node) {
        if let Some(ref f) = rec.stdout_file {
            if let Some((b, _)) = read_bounded_spool(f) {
                return b;
            }
        }
        return Vec::new();
    }
    if let Some(src) = graph.node(from_node) {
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
        } else if pinned_node_id == Some(from_node) {
            if let Some((b, _)) = session_spool.and_then(read_bounded_spool) {
                return b;
            }
        }
    }
    Vec::new()
}

/// Execute ONE node in Step-by-Step debug mode (regardless of `effect`!).
/// - `Pure` / `Reads` / `Changes` / `Unknown`: runs immediately with real upstream stdin/args and captures bounded stdout/stderr/exit.
/// - `Interactive`: prepares optional stdin spool file and returns `NeedsInteractive` so the frontend pops a live floating PTY!
pub fn run_single_debug_node(
    session_id: &str,
    node_id: u32,
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    completed: &HashMap<u32, DebugStepRecord>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
    var_env: &[(String, String)],
) -> Result<DebugStepOutcome, String> {
    let n = graph
        .node(node_id)
        .ok_or_else(|| format!("node {node_id} not found"))?;
    let spec_opt = reg.get(&n.node_type).map(|r| &r.spec);
    let effect = spec_opt.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
    let node_name = spec_opt
        .map(|s| s.name.clone())
        .unwrap_or_else(|| n.node_type.clone());

    // 1. Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate check
    if let Some(tw) = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
    {
        if let Some(up) = completed.get(&tw.from_node) {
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
                    exit_code: up.exit_code,
                    duration_ms: 0,
                    gated: true,
                }));
            }
        }
    }

    // 2. Incoming stdin bytes from wired Pipe (if any)
    let in_wire = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && w.role == WireRole::Pipe);
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_debug_upstream_bytes(iw.from_node, graph, completed, pinned_node_id, session_spool)
    } else {
        Vec::new()
    };
    let in_lines = count_lines(&in_bytes);

    // 3. Bypassed / Muted pass-through
    if n.bypassed {
        let up_code = in_wire
            .and_then(|iw| completed.get(&iw.from_node).map(|r| r.exit_code))
            .unwrap_or(0);
        let stdout_file = if !in_bytes.is_empty() {
            write_debug_spool(session_id, n.id, "out", &in_bytes).ok()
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
            exit_code: up_code,
            duration_ms: 0,
            gated: false,
        }));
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
            graph,
            completed,
            pinned_node_id,
            session_spool,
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

    let raw_cmd = if n.node_type == "block" {
        n.fields
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        reg.render_bash(&n.node_type, &n.fields, &wired_args)
    };
    let eff_cwd = if n.node_type == "block" {
        n.fields
            .get("block_cwd")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && Path::new(s).is_dir())
            .unwrap_or(cwd)
    } else {
        cwd
    };
    let exec_cmd = if raw_cmd.contains('$') && !var_env.is_empty() {
        format!("{}{raw_cmd}", build_var_prelude(var_env))
    } else {
        raw_cmd
    };

    // 5. Interactive TUI / prompt node -> hand off to floating Herdr PTY!
    if effect == NodeEffect::Interactive {
        let stdin_file = if !in_bytes.is_empty() {
            write_debug_spool(session_id, n.id, "in", &in_bytes).ok()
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
        Ok((out_bytes, err_bytes, code, ms)) => {
            let stdout_file = write_debug_spool(session_id, n.id, "out", &out_bytes).ok();
            let out_lines = count_lines(&out_bytes);
            let out_len = out_bytes.len();
            let err_head = head_lines(&err_bytes, MAX_STDERR_HEAD_LINES);
            let failed = spec_opt
                .map(|sp| sp.is_exit_failed(code))
                .unwrap_or(code != 0);
            let meaning = spec_opt
                .map(|sp| sp.exit_meaning(code))
                .unwrap_or_else(|| format!("exit {code}"));
            Ok(DebugStepOutcome::Completed(DebugStepRecord {
                scope: NodeScope {
                    in_lines,
                    out_lines,
                    out_bytes: out_len,
                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                    out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
                    stderr_head: err_head.clone(),
                    exit_code: Some(code),
                    exit_failed: failed,
                    duration_ms: Some(ms),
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
                exit_code: code,
                duration_ms: ms,
                gated: false,
            }))
        }
        Err(msg) => Ok(DebugStepOutcome::Completed(DebugStepRecord {
            scope: NodeScope {
                in_lines,
                in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                stderr_head: vec![msg],
                exit_code: Some(124),
                exit_failed: true,
                duration_ms: Some(RUN_IN_MATRIX_TIMEOUT_MS),
                status_text: "step error".into(),
                lifecycle: "done_err".into(),
                scope_mode: "stderr".into(),
                ..Default::default()
            },
            stdout_file: None,
            exit_code: 124,
            duration_ms: RUN_IN_MATRIX_TIMEOUT_MS,
            gated: false,
        })),
    }
}

/// Convert captured files from an Interactive Floating-PTY step back into a `DebugStepRecord`.
pub fn record_interactive_debug_step(
    session_id: &str,
    node_id: u32,
    graph: &GraphState,
    reg: &NodeRegistry,
    completed: &HashMap<u32, DebugStepRecord>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
    stdout_file_in: &str,
    stderr_file_in: &str,
    exit_code: i32,
    duration_ms: u64,
) -> DebugStepRecord {
    let spec_opt = graph
        .node(node_id)
        .and_then(|n| reg.get(&n.node_type))
        .map(|r| &r.spec);
    let in_wire = graph
        .wires
        .iter()
        .find(|w| w.to_node == node_id && w.role == WireRole::Pipe);
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_debug_upstream_bytes(iw.from_node, graph, completed, pinned_node_id, session_spool)
    } else {
        Vec::new()
    };
    let out_bytes = if !stdout_file_in.is_empty() {
        read_bounded_spool(stdout_file_in).map(|(b, _)| b).unwrap_or_default()
    } else {
        Vec::new()
    };
    let err_bytes = if !stderr_file_in.is_empty() {
        read_bounded_spool(stderr_file_in).map(|(b, _)| b).unwrap_or_default()
    } else {
        Vec::new()
    };
    let stdout_file = write_debug_spool(session_id, node_id, "out", &out_bytes).ok();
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
        exit_code,
        duration_ms,
        gated: false,
    }
}

/// Overlay completed Step-Debugger scopes onto `build_view`'s `scopes` map and refresh
/// `tap` and `out` scopes from the real stepped outputs so Taps, Wires, and OUT reflect each step live!
pub fn overlay_debug_scopes(
    dbg: &DebugSessionState,
    graph: &GraphState,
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
    // Refresh `tap` nodes fed by a stepped node
    for n in &graph.nodes {
        if n.node_type != "tap" {
            continue;
        }
        let Some(iw) = graph.wires.iter().find(|w| w.to_node == n.id) else {
            continue;
        };
        let Some(rec) = dbg.completed.get(&iw.from_node) else {
            continue;
        };
        let up_sc = &rec.scope;
        if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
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
    // Refresh `out` nodes when any upstream node has stepped
    for n in &graph.nodes {
        if n.node_type != "out" {
            continue;
        }
        let in_wires: Vec<&crate::graph::GraphWire> =
            graph.wires.iter().filter(|w| w.to_node == n.id).collect();
        if in_wires.is_empty() || !in_wires.iter().any(|w| dbg.completed.contains_key(&w.from_node)) {
            continue;
        }
        let mut combined_out = Vec::new();
        let mut combined_err = Vec::new();
        let mut final_code: Option<i32> = None;
        let mut any_failed = false;
        let mut total_ms: u64 = 0;
        for iw in &in_wires {
            if let Some(rec) = dbg.completed.get(&iw.from_node) {
                final_code = Some(rec.exit_code);
                if rec.scope.exit_failed {
                    any_failed = true;
                }
                total_ms = total_ms.saturating_add(rec.duration_ms);
                let b = read_debug_upstream_bytes(
                    iw.from_node,
                    graph,
                    &dbg.completed,
                    pinned_node_id,
                    session_spool,
                );
                if iw.to_port == "stderr" {
                    combined_err.extend(rec.scope.stderr_head.iter().cloned());
                } else if iw.to_port != "exit" {
                    combined_out.extend_from_slice(&b);
                    combined_err.extend(rec.scope.stderr_head.iter().cloned());
                }
            }
        }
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
    bash: &str,
    prev: Option<&RunResult>,
    rev: u64,
    data_rev: u64,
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
            if let Some(rec) = dbg.completed.get(&iw.from_node) {
                final_code = rec.exit_code;
                let b = read_debug_upstream_bytes(
                    iw.from_node,
                    graph,
                    &dbg.completed,
                    pinned_node_id,
                    session_spool,
                );
                if iw.to_port != "stderr" && iw.to_port != "exit" {
                    final_out.extend_from_slice(&b);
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
        bash,
        &final_out,
        &final_err,
        final_code,
        total_ms,
        prev,
        rev,
        data_rev,
    )
}
