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
use crate::protocol::{EffectReceipt, FlagHint, NodeEffect, NodeScope, PortMode, RunResult, WireRole};
use crate::quoting::{is_valid_ident, list_glob_matches};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
pub const MAX_STDERR_BYTES: usize = 32 * 1024;
pub const MAX_PREVIEW_LINES: usize = 1000;
pub const MAX_SCOPE_HEAD_LINES: usize = 250;
pub const MAX_STDERR_HEAD_LINES: usize = 80;
pub const PREVIEW_TIMEOUT_MS: u64 = 2000;
pub const RUN_IN_MATRIX_TIMEOUT_MS: u64 = 10_000;
pub const MAX_DRY_RUN_DIFF_BYTES: u64 = 512 * 1024;
pub const MAX_HELP_BYTES: u64 = 64 * 1024;

/// On-demand bounded `<bin> --help` flag hint parser for the `Extra flags` escape hatch.
pub fn suggest_cli_flags(bin: &str, query: &str) -> Vec<FlagHint> {
    let b = bin.trim();
    if b.is_empty()
        || b.len() > 64
        || !b
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Vec::new();
    }
    let mut child = match unsafe {
        Command::new(b)
            .arg("--help")
            .env("LC_ALL", "C")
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
    let deadline = Instant::now() + Duration::from_millis(400);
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
        // Pick the cleanest short/long token for clicking (e.g. `-n, --line-number` -> `-n`)
        let primary_flag = flag_part
            .split(',')
            .next()
            .unwrap_or(flag_part)
            .split_whitespace()
            .next()
            .unwrap_or(flag_part)
            .trim()
            .to_string();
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

enum ExistingFileState {
    Missing,
    RegularText(Vec<String>),
    SpecialFile(&'static str),
    TooLarge(u64),
    Binary(u64),
}

/// Symlink & special-file guarded text reader for dry-run file diffs:
/// NEVER opens FIFOs, sockets, device nodes, directories, or >512 KB / binary files!
fn read_existing_regular_text_file(path: &Path) -> ExistingFileState {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ExistingFileState::Missing,
        Err(_) => return ExistingFileState::SpecialFile("unreadable path"),
        Ok(_) => {}
    }
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return ExistingFileState::SpecialFile("broken symlink"),
    };
    let ft = meta.file_type();
    if !ft.is_file() {
        return ExistingFileState::SpecialFile(if ft.is_dir() {
            "directory"
        } else {
            "special file (FIFO/device)"
        });
    }
    let len = meta.len();
    if len > MAX_DRY_RUN_DIFF_BYTES {
        return ExistingFileState::TooLarge(len);
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return ExistingFileState::SpecialFile("unreadable file");
    };
    let mut buf = Vec::with_capacity(len.min(64 * 1024) as usize);
    if (&mut f).take(MAX_DRY_RUN_DIFF_BYTES + 1).read_to_end(&mut buf).is_err() {
        return ExistingFileState::SpecialFile("read error");
    }
    if buf.len() as u64 > MAX_DRY_RUN_DIFF_BYTES {
        return ExistingFileState::TooLarge(buf.len() as u64);
    }
    if buf.contains(&0) {
        return ExistingFileState::Binary(len);
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<String> = text.lines().take(200).map(|s| s.to_string()).collect();
    ExistingFileState::RegularText(lines)
}

fn expand_preview_vars(raw: &str, var_env: &[(String, String)]) -> String {
    if !raw.contains('$') || var_env.is_empty() {
        return raw.to_string();
    }
    let mut out = raw.to_string();
    for (k, v) in var_env {
        if is_valid_ident(k) {
            out = out.replace(&format!("${{{k}}}"), v);
            // Replace `$KEY` only at identifier boundary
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

fn resolve_preview_path(target: &str, cwd: &str) -> std::path::PathBuf {
    let t = target.trim();
    let expanded = if let Some(rest) = t.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            format!("{home}/{rest}")
        } else {
            t.to_string()
        }
    } else {
        t.to_string()
    };
    if Path::new(&expanded).is_absolute() {
        std::path::PathBuf::from(expanded)
    } else {
        Path::new(cwd).join(expanded)
    }
}

fn evaluate_effect_receipts(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    data_out: &HashMap<u32, Vec<u8>>,
    var_env: &[(String, String)],
    gated_nodes: &HashSet<u32>,
    scopes: &mut HashMap<u32, NodeScope>,
) -> Vec<EffectReceipt> {
    let mut ordered: Vec<&crate::graph::GraphNode> = graph.nodes.iter().collect();
    ordered.sort_by_key(|n| (n.gy, n.gx, n.id));
    let mut receipts = Vec::new();

    for n in ordered {
        if n.bypassed || gated_nodes.contains(&n.id) || n.node_type == "probe" {
            continue;
        }
        let spec = reg.get(&n.node_type).map(|r| &r.spec);
        let effect = spec.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
        let node_name = spec.map(|s| s.name.clone()).unwrap_or_else(|| n.node_type.clone());

        if n.node_type == "save-copy" || n.node_type == "write-file" {
            let raw_file = n.fields.get("file").and_then(|v| v.as_str()).unwrap_or("out.txt");
            let target = expand_preview_vars(raw_file, var_env);
            let append = n.fields.get("append").and_then(|v| v.as_bool()).unwrap_or(false);
            let in_bytes = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && w.role == WireRole::Pipe)
                .and_then(|w| data_out.get(&w.from_node))
                .cloned()
                .unwrap_or_default();
            let in_lines_cnt = count_lines(&in_bytes);
            let in_lines = head_lines(&in_bytes, 200);
            let abs = resolve_preview_path(&target, cwd);
            let (summary, detail_lines, diff_added, diff_removed) = match read_existing_regular_text_file(&abs) {
                ExistingFileState::Missing => {
                    let details: Vec<String> = in_lines.iter().take(60).map(|l| format!("+ {l}")).collect();
                    (
                        format!("Would create {target} ({in_lines_cnt} ln · {})", format_bytes(in_bytes.len())),
                        details,
                        in_lines_cnt,
                        0,
                    )
                }
                ExistingFileState::RegularText(old_lines) => {
                    let next_lines = if append {
                        let mut combined = old_lines.clone();
                        combined.extend(in_lines.iter().cloned());
                        combined
                    } else {
                        in_lines.clone()
                    };
                    let (add, rem, diff) = compute_line_diff(&old_lines, &next_lines);
                    let verb = if append { "append to" } else { "overwrite" };
                    (
                        format!("Would {verb} {target} (+{add} -{rem} · {})", format_bytes(in_bytes.len())),
                        diff.into_iter().take(80).collect(),
                        add,
                        rem,
                    )
                }
                ExistingFileState::SpecialFile(kind) => (
                    format!("Target {target} is {kind} — diff skipped"),
                    Vec::new(),
                    0,
                    0,
                ),
                ExistingFileState::TooLarge(sz) => (
                    format!("Existing {target} ({}) > 512 KB — diff skipped", format_bytes(sz as usize)),
                    Vec::new(),
                    0,
                    0,
                ),
                ExistingFileState::Binary(sz) => (
                    format!("Existing {target} is binary ({}) — diff skipped", format_bytes(sz as usize)),
                    Vec::new(),
                    0,
                    0,
                ),
            };
            if let Some(sc) = scopes.get_mut(&n.id) {
                sc.status_text = summary.clone();
            }
            receipts.push(EffectReceipt {
                node_id: n.id,
                node_name,
                action: "WRITE".into(),
                target,
                summary,
                detail_lines,
                diff_added,
                diff_removed,
                executed: false,
            });
            continue;
        }

        if n.node_type == "curl" {
            let method = n.fields.get("method").and_then(|v| v.as_str()).unwrap_or("GET").trim();
            let raw_url = n.fields.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let url = expand_preview_vars(raw_url, var_env);
            let raw_cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
            let expanded_cmd = expand_preview_vars(&raw_cmd, var_env);
            let summary = format!("Would send HTTP {method} → {url}");
            if let Some(sc) = scopes.get_mut(&n.id) {
                sc.status_text = summary.clone();
            }
            receipts.push(EffectReceipt {
                node_id: n.id,
                node_name,
                action: "NET".into(),
                target: url,
                summary,
                detail_lines: vec![format!("$ {expanded_cmd}")],
                diff_added: 0,
                diff_removed: 0,
                executed: false,
            });
            continue;
        }

        if n.node_type == "make-dir" {
            let raw_path = n.fields.get("path").and_then(|v| v.as_str()).unwrap_or("out");
            let target = expand_preview_vars(raw_path, var_env);
            let abs = resolve_preview_path(&target, cwd);
            let exists = abs.exists();
            let summary = if exists {
                format!("Already exists: {target}")
            } else {
                format!("Would create dir: {target}")
            };
            if let Some(sc) = scopes.get_mut(&n.id) {
                sc.status_text = summary.clone();
            }
            receipts.push(EffectReceipt {
                node_id: n.id,
                node_name,
                action: "CREATE".into(),
                target,
                summary,
                detail_lines: Vec::new(),
                diff_added: 0,
                diff_removed: 0,
                executed: false,
            });
            continue;
        }

        // Any other mutating node (`effect == Changes`) or unsafe `command`/`script`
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
        if let Some(sc) = scopes.get_mut(&n.id) {
            sc.status_text = summary.clone();
        }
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
pub fn is_safe_pure_bash(cmd: &str) -> bool {
    if has_shell_redirection(cmd) {
        return false;
    }
    let low = cmd.to_ascii_lowercase();
    for forbidden in [
        "rm ", "mv ", "cp ", "tee ", "mkdir ", "rmdir ", "touch ", "chmod ", "chown ",
        "curl ", "wget ", "ssh ", "scp ", "rsync ", "sudo ", "dd ", "kill ", "pkill ",
        "git commit", "git push", "git reset", "git checkout",
    ] {
        if low.contains(forbidden) {
            return false;
        }
    }
    if low.contains("awk") {
        for bad in ["system(", "getline", "print >", "printf >"] {
            if low.contains(bad) {
                return false;
            }
        }
    }
    if low.contains("sed ") && (low.contains(" -i") || low.contains("--in-place")) {
        return false;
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

/// Compute up to 64 iteration items for a `for-each` loop (glob matches or space-separated word list).
pub fn compute_for_each_items(pattern: &str, cwd: &str) -> Vec<String> {
    let pat = pattern.trim();
    if pat.is_empty() {
        return Vec::new();
    }
    if pat.contains('*') || pat.contains('?') || pat.contains('[') {
        list_glob_matches(pat, cwd, 64)
    } else {
        pat.split_whitespace().take(64).map(|s| s.to_string()).collect()
    }
}

/// Safely evaluate an `if-cond` condition expression to determine which branch (`"then"` vs `"else"`) is active.
pub fn eval_if_taken_lane(cond: &str, cwd: &str, var_env: &[(String, String)]) -> Option<String> {
    let c = cond.trim();
    if c.is_empty() || !is_safe_pure_bash(c) {
        return None;
    }
    let exec_cmd = if c.contains('$') && !var_env.is_empty() {
        format!("{}{c}", build_var_prelude(var_env))
    } else {
        c.to_string()
    };
    match run_pure_stage(&exec_cmd, cwd, &[]) {
        Ok((_, _, code, _)) => Some(if code == 0 { "then" } else { "else" }.to_string()),
        Err(_) => None,
    }
}

/// Evaluate live telemetry scopes + virtual dry-run EffectReceipts across both pinned
/// terminal-block pipelines AND safe scratch/read graphs (with optional Sub-Grid context vars!).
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
    HashMap<u32, String>,
    HashMap<u32, Vec<u8>>,
) {
    let mut scopes: HashMap<u32, NodeScope> = HashMap::new();
    let mut data_out: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut exit_codes: HashMap<u32, i32> = HashMap::new();
    let mut taken_lanes: HashMap<u32, String> = HashMap::new();
    let mut var_env: Vec<(String, String)> = initial_vars.to_vec();
    let solo_allowed: Option<HashSet<u32>> = graph.solo_node_id.map(|sid| graph.ancestors_of(sid));
    let mut gated_nodes: HashSet<u32> = HashSet::new();

    // 1. Seed pinned terminal block snapshot if present (instant zero-exec!)
    if let (Some(pid), Some(sp)) = (pinned_node_id, spool_path) {
        if solo_allowed.as_ref().map(|s| s.contains(&pid)).unwrap_or(true) {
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

    // Limit live root spawns on huge imported scripts so open_session stays snappy (<150ms)!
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
            // EXCEPT `IN` (`start`) and locked `container` which always stay active!
            if let Some(ref allowed) = solo_allowed {
                if !allowed.contains(&n.id) && !matches!(n.node_type.as_str(), "start" | "container") {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: 0,
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: Vec::new(),
                            out_head: Vec::new(),
                            stderr_head: Vec::new(),
                            exit_code: None,
                            duration_ms: None,
                            status_text: "gated (paused)".into(),
                            pinned: false,
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
                        },
                    );
                    evaluated.insert(n.id);
                    progressed = true;
                    continue;
                }
            }

            // Check incoming TriggerOk (`&&`) / TriggerFail (`||`) gate directly into this node!
            if let Some(tw) = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
            {
                if n.node_type != "and-then" && n.node_type != "or-else" && n.node_type != "probe" {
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
                                in_lines: 0,
                                out_lines: 0,
                                out_bytes: 0,
                                in_head: Vec::new(),
                                out_head: Vec::new(),
                                stderr_head: Vec::new(),
                                exit_code: None,
                                duration_ms: None,
                                status_text: if tw.role == WireRole::TriggerFail {
                                    "skipped (upstream exit 0)".into()
                                } else {
                                    format!("halted (upstream exit {up_code})")
                                },
                                pinned: false,
                                lifecycle: "gated".into(),
                                scope_mode: "idle".into(),
                            },
                        );
                        evaluated.insert(n.id);
                        progressed = true;
                        continue;
                    }
                }
            }

            // Special Case 0a: `start` (`IN` — inherited cwd/env/stdin/$@) — ready bookend with zero subprocess overhead!
            if n.node_type == "start" {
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
                        in_lines: 0,
                        out_lines: 0,
                        out_bytes: 0,
                        in_head: Vec::new(),
                        out_head: vec![short_cwd.clone()],
                        stderr_head: Vec::new(),
                        exit_code: Some(0),
                        duration_ms: Some(0),
                        status_text: format!("cwd: {short_cwd}"),
                        pinned: false,
                        lifecycle: "done_ok".into(),
                        scope_mode: "idle".into(),
                    },
                );
                data_out.insert(n.id, Vec::new());
                exit_codes.insert(n.id, 0);
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case 0a2: locked `container` (Modern Term container anchor) — reads spooled output with 0 exec!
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
                        in_lines: 0,
                        out_lines: lines,
                        out_bytes,
                        in_head: Vec::new(),
                        out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                        stderr_head: Vec::new(),
                        exit_code: Some(rc),
                        duration_ms: Some(0),
                        status_text: format!("pinned ({lines} lines)"),
                        pinned: true,
                        lifecycle: if rc == 0 { "done_ok".into() } else { "done_err".into() },
                        scope_mode: "stream".into(),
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
                            in_lines: 0,
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: Vec::new(),
                            out_head: Vec::new(),
                            stderr_head: Vec::new(),
                            exit_code: None,
                            duration_ms: None,
                            status_text: "wire stream → container stdout".into(),
                            pinned: false,
                            lifecycle: "idle".into(),
                            scope_mode: "stream".into(),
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
                let mut total_ms: u64 = 0;
                for iw in &in_wires {
                    let up_sc = scopes.get(&iw.from_node);
                    let up_bytes = data_out.get(&iw.from_node).cloned().unwrap_or_default();
                    if let Some(c) = exit_codes.get(&iw.from_node).copied() {
                        final_code = Some(c);
                    }
                    if let Some(ms) = up_sc.and_then(|s| s.duration_ms) {
                        total_ms = total_ms.saturating_add(ms);
                    }
                    if iw.to_port == "stderr" {
                        combined_err.extend(head_lines(&up_bytes, MAX_STDERR_HEAD_LINES));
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
                let has_err = !combined_err.is_empty() || final_code.unwrap_or(0) != 0;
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
                        duration_ms: Some(total_ms),
                        status_text: if out_lines > 0 {
                            format!("stdout · {out_lines} ln · {}", format_bytes(out_bytes))
                        } else if has_err {
                            format!("stderr / exit {}", final_code.unwrap_or(1))
                        } else {
                            "stdout ready (0 ln)".into()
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

            // Special Case 0: Bypassed / Muted module (`m`) — bridges stdin -> stdout cleanly without running!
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
                        duration_ms: Some(0),
                        status_text: "muted (pass-through)".to_string(),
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

            // Special Case A: Universal Auto-Morphing `probe` (Oscilloscope) — inspects ANY signal wire!
            if n.node_type == "probe" {
                let in_wire = graph.wires.iter().find(|w| w.to_node == n.id);
                let Some(iw) = in_wire else {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: 0,
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: Vec::new(),
                            out_head: Vec::new(),
                            stderr_head: Vec::new(),
                            exit_code: None,
                            duration_ms: None,
                            status_text: "wire any signal here".to_string(),
                            pinned: false,
                            lifecycle: "idle".into(),
                            scope_mode: "idle".into(),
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
                let up_node = graph.node(iw.from_node);
                let ms = up_scope.as_ref().and_then(|s| s.duration_ms);
                let err_head = up_scope.as_ref().map(|s| s.stderr_head.clone()).unwrap_or_default();

                // Auto-morph oscilloscope display mode based on incoming signal packet type!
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
                    let pulse_line = if c == 0 {
                        format!("● PULSE OK · exit 0{}", ms.map(|m| format!(" ({m}ms)")).unwrap_or_default())
                    } else {
                        format!("✕ FAULT · exit {c}{}", ms.map(|m| format!(" ({m}ms)")).unwrap_or_default())
                    };
                    let src_name = up_node.map(|u| u.node_type.as_str()).unwrap_or("node");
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
                            duration_ms: ms,
                            status_text: if c == 0 { "PULSE OK (0)".into() } else { format!("FAULT ({c})") },
                            pinned: false,
                            lifecycle: if c == 0 { "done_ok" } else { "done_err" }.into(),
                            scope_mode: "status".into(),
                        },
                    );
                    data_out.insert(n.id, Vec::new());
                } else if iw.role == WireRole::Capture || iw.role == WireRole::List || up_node.map(|u| u.node_type == "set-var").unwrap_or(false) {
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
                            duration_ms: ms,
                            status_text: format!("LATCH · {lines} val"),
                            pinned: false,
                            lifecycle: if up_code == Some(0) { "done_ok" } else { "done_err" }.into(),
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
                            duration_ms: ms,
                            status_text: format!("{lines} ln · {}", format_bytes(out_b)),
                            pinned: false,
                            lifecycle: if up_code.unwrap_or(0) != 0 || !err_head.is_empty() {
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

            // Special Case B: Logic gates (`&&` / `||`) reflect live short-circuit telemetry + branch ghosting!
            if n.node_type == "and-then" || n.node_type == "or-else" {
                let first_w = graph.wires.iter().find(|w| w.to_node == n.id && w.to_port == "first");
                let sec_port = if n.node_type == "and-then" { "then" } else { "else" };
                let sec_w = graph.wires.iter().find(|w| w.to_node == n.id && w.to_port == sec_port);
                let first_ready = first_w.map(|w| evaluated.contains(&w.from_node)).unwrap_or(true);
                let sec_ready = sec_w.map(|w| evaluated.contains(&w.from_node)).unwrap_or(true);
                if !first_ready || !sec_ready {
                    continue;
                }
                let c1 = first_w.and_then(|w| exit_codes.get(&w.from_node).copied()).unwrap_or(0);
                let b1 = first_w.and_then(|w| data_out.get(&w.from_node).cloned()).unwrap_or_default();
                let run_sec = if n.node_type == "and-then" { c1 == 0 } else { c1 != 0 };
                let mut combined = b1;
                let final_code = if run_sec {
                    if let Some(sw) = sec_w {
                        if let Some(b2) = data_out.get(&sw.from_node) {
                            combined.extend_from_slice(b2);
                        }
                        exit_codes.get(&sw.from_node).copied().unwrap_or(0)
                    } else {
                        c1
                    }
                } else {
                    // Ghost the untaken branch node so users immediately see why it did not fire!
                    if let Some(sw) = sec_w {
                        gated_nodes.insert(sw.from_node);
                        if let Some(sc) = scopes.get_mut(&sw.from_node) {
                            sc.lifecycle = "gated".into();
                            sc.status_text = format!("skipped ({sec_port} not taken)");
                        }
                    }
                    c1
                };
                let lines = count_lines(&combined);
                let out_b = combined.len();
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: lines,
                        out_lines: lines,
                        out_bytes: out_b,
                        in_head: Vec::new(),
                        out_head: head_lines(&combined, MAX_SCOPE_HEAD_LINES),
                        stderr_head: Vec::new(),
                        exit_code: Some(final_code),
                        duration_ms: Some(0),
                        status_text: if run_sec {
                            format!("ran {sec_port} (exit {final_code})")
                        } else {
                            format!("short-circuited (exit {c1})")
                        },
                        pinned: false,
                        lifecycle: if final_code == 0 { "done_ok" } else { "done_err" }.into(),
                        scope_mode: "status".into(),
                    },
                );
                data_out.insert(n.id, combined);
                exit_codes.insert(n.id, final_code);
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case C: `set-var` evaluates formatted/interpolated strings & forwards to wired args
            if n.node_type == "set-var" {
                let mut wired_val = None;
                let mut missing_arg = false;
                for cw in graph.wires.iter().filter(|w| w.to_node == n.id && w.role == WireRole::Capture) {
                    if let Some(arg_bytes) = data_out.get(&cw.from_node) {
                        wired_val = Some(
                            String::from_utf8_lossy(arg_bytes)
                                .trim_end_matches(&['\r', '\n'][..])
                                .to_string(),
                        );
                    } else {
                        missing_arg = true;
                    }
                }
                if missing_arg {
                    continue;
                }
                let vname = n.fields.get("name").and_then(|v| v.as_str()).unwrap_or("VAR").trim();
                let vname = if vname.is_empty() { "VAR" } else { vname };
                let literal = n.fields.get("literal").and_then(|v| v.as_bool()).unwrap_or(false);
                let raw_val = n.fields.get("value").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let vval = if let Some(wv) = wired_val {
                    wv
                } else if !literal && raw_val.contains('$') && live_execs < max_live_execs {
                    let rendered = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
                    if is_safe_pure_bash(&rendered) {
                        live_execs += 1;
                        let prelude = build_var_prelude(&var_env);
                        let eval_cmd = format!("{prelude}{rendered}; printf '%s' \"${vname}\"");
                        match run_pure_stage(&eval_cmd, cwd, &[]) {
                            Ok((ob, _, 0, _)) => String::from_utf8_lossy(&ob).to_string(),
                            _ => raw_val,
                        }
                    } else {
                        raw_val
                    }
                } else {
                    raw_val
                };
                if let Some(slot) = var_env.iter_mut().find(|(k, _)| k == vname) {
                    slot.1 = vval.clone();
                } else {
                    var_env.push((vname.to_string(), vval.clone()));
                }
                let bytes = format!("{vval}\n").into_bytes();
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: 0,
                        out_lines: 1,
                        out_bytes: bytes.len(),
                        in_head: Vec::new(),
                        out_head: vec![format!("${vname} = {vval}")],
                        stderr_head: Vec::new(),
                        exit_code: Some(0),
                        duration_ms: Some(0),
                        status_text: format!("${vname} set"),
                        pinned: false,
                        lifecycle: "done_ok".into(),
                        scope_mode: "value".into(),
                    },
                );
                data_out.insert(n.id, bytes);
                exit_codes.insert(n.id, 0);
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
                                in_lines: 0,
                                out_lines: lines,
                                out_bytes: out_b,
                                in_head: Vec::new(),
                                out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                                stderr_head: Vec::new(),
                                exit_code: Some(0),
                                duration_ms: Some(0),
                                status_text: format!("pinned ({lines} lines)"),
                                pinned: true,
                                lifecycle: "done_ok".into(),
                                scope_mode: "stream".into(),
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
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: Vec::new(),
                            stderr_head: Vec::new(),
                            exit_code: None,
                            duration_ms: None,
                            status_text: "live · enable 'allow live preview' or press ^R".to_string(),
                            pinned: false,
                            lifecycle: "gated".into(),
                            scope_mode: "idle".into(),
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
                                    out_lines: 0,
                                    out_bytes: 0,
                                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                                    out_head: Vec::new(),
                                    stderr_head: vec![msg.clone()],
                                    exit_code: Some(1),
                                    duration_ms: None,
                                    status_text: msg,
                                    pinned: false,
                                    lifecycle: "done_err".into(),
                                    scope_mode: "stderr".into(),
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

            // Special Case E: Interactive TUI picker (`fzf`) — never hangs in headless preview!
            // Forwards the user's selected `mock_pick` line (default line 1) so downstream stays 100% live!
            if n.node_type == "fzf" {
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
                let choices = head_lines(&in_bytes, 60);
                let in_lines = count_lines(&in_bytes);
                if choices.is_empty() {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines: 0,
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: Vec::new(),
                            out_head: Vec::new(),
                            stderr_head: Vec::new(),
                            exit_code: None,
                            duration_ms: Some(0),
                            status_text: "wire choices · real fzf on ^R".into(),
                            pinned: false,
                            lifecycle: "idle".into(),
                            scope_mode: "stream".into(),
                        },
                    );
                    data_out.insert(n.id, Vec::new());
                } else {
                    let mock_idx = n
                        .fields
                        .get("mock_pick")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    let idx = mock_idx.min(choices.len() - 1);
                    let chosen = choices[idx].clone();
                    let out_bytes = format!("{chosen}\n").into_bytes();
                    let out_len = out_bytes.len();
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            out_lines: 1,
                            out_bytes: out_len,
                            in_head: choices.clone(),
                            out_head: vec![chosen],
                            stderr_head: Vec::new(),
                            exit_code: Some(0),
                            duration_ms: Some(0),
                            status_text: format!("mock #{}/{} · real fzf on ^R", idx + 1, choices.len()),
                            pinned: false,
                            lifecycle: "done_ok".into(),
                            scope_mode: "stream".into(),
                        },
                    );
                    data_out.insert(n.id, out_bytes);
                    exit_codes.insert(n.id, 0);
                }
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Special Case F: `func-def` defines a reusable Bash function without executing its body
            if n.node_type == "func-def" {
                let fn_name = n
                    .fields
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("process")
                    .trim();
                let fn_name = if fn_name.is_empty() { "process" } else { fn_name };
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines: 0,
                        out_lines: 0,
                        out_bytes: 0,
                        in_head: Vec::new(),
                        out_head: Vec::new(),
                        stderr_head: Vec::new(),
                        exit_code: Some(0),
                        duration_ms: Some(0),
                        status_text: format!("defined {fn_name}() · click ↘ Dive"),
                        pinned: false,
                        lifecycle: "done_ok".into(),
                        scope_mode: "idle".into(),
                    },
                );
                exit_codes.insert(n.id, 0);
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
                // Root node (no incoming stream): only auto-preview safe root sources/pure generators!
                let spec_has_stream_in = reg
                    .get(&n.node_type)
                    .map(|r| r.spec.ports.inputs.iter().any(|p| p.id == "in"))
                    .unwrap_or(true);
                let is_safe_root = matches!(
                    n.node_type.as_str(),
                    "read-file" | "print" | "find-files" | "if-cond" | "for-each"
                ) || is_pure_cmd_node
                    || (!spec_has_stream_in
                        && reg.get(&n.node_type).map(|r| r.spec.effect) == Some(NodeEffect::Pure));
                if !is_safe_root {
                    continue;
                }
                Vec::new()
            };

            let effect = reg.get(&n.node_type).map(|r| r.spec.effect).unwrap_or(NodeEffect::Unknown);
            let pure_override = n.node_type == "script"
                && n.fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let allow_read_root = in_wire.is_none()
                && effect == NodeEffect::Reads
                && (matches!(n.node_type.as_str(), "read-file" | "find-files")
                    || reg.get(&n.node_type).map(|r| r.is_user).unwrap_or(false));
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
                        out_lines: 0,
                        out_bytes: 0,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        out_head: Vec::new(),
                        stderr_head: Vec::new(),
                        exit_code: None,
                        duration_ms: None,
                        status_text: match effect {
                            NodeEffect::Changes => "writes disk · preview paused".to_string(),
                            NodeEffect::Reads => "reads disk · runs on Run".to_string(),
                            NodeEffect::Interactive => "interactive · runs in terminal".to_string(),
                            _ => "script · mark pure or press Run".to_string(),
                        },
                        pinned: false,
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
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

            // For `if-cond`, evaluate its pure condition to show live `● THEN` / `● ELSE` branch badge
            // even when a branch body contains side effects!
            if n.node_type == "if-cond" && live_execs < max_live_execs {
                let cond = n.fields.get("cond").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(lane) = eval_if_taken_lane(cond, cwd, &var_env) {
                    live_execs += 1;
                    taken_lanes.insert(n.id, lane);
                }
            }

            let cmd = reg.render_bash(&n.node_type, &n.fields, &wired_args);
            if !is_safe_pure_bash(&cmd) {
                let taken_hint = taken_lanes
                    .get(&n.id)
                    .map(|l| format!("{} active · preview paused", l.to_uppercase()))
                    .unwrap_or_else(|| "blocked unsafe preview · runs on Run".to_string());
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        out_lines: 0,
                        out_bytes: 0,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        out_head: Vec::new(),
                        stderr_head: Vec::new(),
                        exit_code: None,
                        duration_ms: None,
                        status_text: taken_hint,
                        pinned: false,
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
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
                    let base_status = reg
                        .get(&n.node_type)
                        .and_then(|r| r.spec.exit.get(&code.to_string()))
                        .map(|ex| ex.means.clone())
                        .unwrap_or_else(|| format!("exit {code}"));
                    let status_text = if let Some(lane) = taken_lanes.get(&n.id) {
                        format!("{} taken · exit {code}", lane.to_uppercase())
                    } else {
                        base_status
                    };
                    let smode = if n.node_type == "compare" {
                        "status"
                    } else if n.node_type == "math" {
                        "value"
                    } else {
                        "stream"
                    };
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
                            duration_ms: Some(ms),
                            status_text,
                            pinned: false,
                            lifecycle: if code == 0 && err_head.is_empty() { "done_ok" } else { "done_err" }.into(),
                            scope_mode: smode.into(),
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
                            out_lines: 0,
                            out_bytes: 0,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: Vec::new(),
                            stderr_head: vec![msg.clone()],
                            exit_code: Some(1),
                            duration_ms: None,
                            status_text: msg,
                            pinned: false,
                            lifecycle: "done_err".into(),
                            scope_mode: "stderr".into(),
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
    // Ensure any connected Scope (`probe`) waiting on an un-previewed upstream still renders cleanly
    for n in &graph.nodes {
        if n.node_type == "probe" && !scopes.contains_key(&n.id) {
            scopes.insert(
                n.id,
                NodeScope {
                    in_lines: 0,
                    out_lines: 0,
                    out_bytes: 0,
                    in_head: Vec::new(),
                    out_head: Vec::new(),
                    stderr_head: Vec::new(),
                    exit_code: None,
                    duration_ms: None,
                    status_text: "waiting · press ^R to inspect".into(),
                    pinned: false,
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                },
            );
        }
    }
    let effects = evaluate_effect_receipts(
        graph,
        reg,
        cwd,
        &data_out,
        &var_env,
        &gated_nodes,
        &mut scopes,
    );
    (scopes, effects, taken_lanes, data_out)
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
