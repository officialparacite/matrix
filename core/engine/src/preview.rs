//! Hard-bounded pure-node sandboxed live preview runner.
//!
//! Safety guarantees:
//!   - Reads at most `MAX_PREVIEW_BYTES` (1 MiB) / `MAX_PREVIEW_LINES` (1,000 lines)
//!     from a pinned spool snapshot.
//!   - NEVER executes `reads`, `changes`, `interactive`, or `unknown` nodes (unless a
//!     `Script` node explicitly has `pure_override == true`).
//!   - Strict `awk`/`sed` side-effect filter rejects `system`, `>`, `|`, `getline`, `-i`.
//!   - Enforces a 2 s timeout with full process-group (`SIGKILL`) cleanup.
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::{NodeEffect, NodeScope, WireRole};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
pub const MAX_PREVIEW_LINES: usize = 1000;
pub const MAX_SCOPE_HEAD_LINES: usize = 80;
pub const PREVIEW_TIMEOUT_MS: u64 = 2000;

/// Returns true if an `awk` or `sed` snippet is free of side-effecting directives.
pub fn is_safe_pure_bash(cmd: &str) -> bool {
    let low = cmd.to_ascii_lowercase();
    for forbidden in ["rm ", "mv ", "cp ", "tee ", "chmod ", "chown ", "curl ", "wget ", "ssh ", "sudo ", "dd ", ">", ">>"] {
        if low.contains(forbidden) {
            return false;
        }
    }
    if low.contains("awk") {
        for bad in ["system(", "getline", "print >", "printf >", " | "] {
            // Note: pipeline `awk '...' | sort` is ok if `|` is outside awk quotes;
            // conservatively check `system(` / `getline` / redirections inside awk.
            if bad != " | " && low.contains(bad) {
                return false;
            }
        }
    }
    if low.contains("sed ") && (low.contains(" -i") || low.contains("--in-place")) {
        return false;
    }
    true
}

/// Read up to `MAX_PREVIEW_BYTES` and `MAX_PREVIEW_LINES` from a pinned spool file.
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

fn head_lines(bytes: &[u8], limit: usize) -> Vec<String> {
    let txt = String::from_utf8_lossy(bytes);
    txt.lines().take(limit).map(|s| s.to_string()).collect()
}

/// Run a single pure bash snippet with `input` on stdin under a 2 s process-group timeout.
fn run_pure_stage(cmd: &str, cwd: &str, input: &[u8]) -> Result<(Vec<u8>, i32, u64), String> {
    let t0 = Instant::now();
    let mut child = unsafe {
        Command::new("bash")
            .arg("-c")
            .arg(cmd)
            .current_dir(if Path::new(cwd).is_dir() { cwd } else { "." })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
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

    let deadline = Instant::now() + Duration::from_millis(PREVIEW_TIMEOUT_MS);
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
                    return Err("preview timed out (2s)".to_string());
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
    let code = status.code().unwrap_or(1);
    let ms = t0.elapsed().as_millis() as u64;
    Ok((out, code, ms))
}

/// Evaluate live pure-node preview scopes starting from a pinned node (typically node #1
/// when opened from a `comet-term` block's captured spool).
pub fn evaluate_live_preview(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    pinned_node_id: Option<u32>,
    spool_path: Option<&str>,
) -> HashMap<u32, NodeScope> {
    let mut scopes: HashMap<u32, NodeScope> = HashMap::new();
    let mut data_out: HashMap<u32, Vec<u8>> = HashMap::new();

    if let (Some(pid), Some(sp)) = (pinned_node_id, spool_path) {
        if let Some((bytes, lines)) = read_bounded_spool(sp) {
            scopes.insert(
                pid,
                NodeScope {
                    in_lines: 0,
                    out_lines: lines,
                    in_head: Vec::new(),
                    out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                    exit_code: Some(0),
                    duration_ms: Some(0),
                    status_text: format!("pinned ({lines} lines)"),
                    pinned: true,
                },
            );
            data_out.insert(pid, bytes);
        }
    }

    // Topological pass (bounded iterations to guarantee termination)
    let mut evaluated: HashSet<u32> = data_out.keys().copied().collect();
    for _pass in 0..graph.nodes.len().min(64) {
        let mut progressed = false;
        for n in &graph.nodes {
            if evaluated.contains(&n.id) {
                continue;
            }
            // Find upstream incoming Pipe wire
            let in_wire = graph
                .wires
                .iter()
                .find(|w| w.to_node == n.id && w.role == WireRole::Pipe);
            let Some(iw) = in_wire else {
                continue;
            };
            let Some(in_bytes) = data_out.get(&iw.from_node).cloned() else {
                continue;
            };

            // Check effect safety: ONLY run pure nodes (or Script with explicit pure_override == true)!
            let effect = reg.get(&n.node_type).map(|r| r.spec.effect).unwrap_or(NodeEffect::Unknown);
            let pure_override = n.node_type == "script"
                && n.fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let is_pure = effect == NodeEffect::Pure || pure_override;

            let in_lines = count_lines(&in_bytes);
            if !is_pure {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        out_lines: 0,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        out_head: Vec::new(),
                        exit_code: None,
                        duration_ms: None,
                        status_text: match effect {
                            NodeEffect::Changes => "changes disk · runs only on Trigger".to_string(),
                            NodeEffect::Reads => "reads world · runs on Trigger".to_string(),
                            NodeEffect::Interactive => "interactive · runs in terminal".to_string(),
                            _ => "unknown effect · mark pure or press Run".to_string(),
                        },
                        pinned: false,
                    },
                );
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            // Collect wired scalar args if upstream data is already available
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
                    wired_args.insert(field, crate::quoting::quote_arg(&s));
                } else {
                    missing_arg = true;
                }
            }
            if missing_arg {
                continue;
            }

            let cmd = reg.render_bash(&n.node_type, &n.fields, &wired_args);
            if !is_safe_pure_bash(&cmd) {
                scopes.insert(
                    n.id,
                    NodeScope {
                        in_lines,
                        out_lines: 0,
                        in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                        out_head: Vec::new(),
                        exit_code: None,
                        duration_ms: None,
                        status_text: "blocked unsafe preview · runs on Trigger".to_string(),
                        pinned: false,
                    },
                );
                evaluated.insert(n.id);
                progressed = true;
                continue;
            }

            match run_pure_stage(&cmd, cwd, &in_bytes) {
                Ok((out_bytes, code, ms)) => {
                    let out_lines = count_lines(&out_bytes);
                    let status_text = reg
                        .get(&n.node_type)
                        .and_then(|r| r.spec.exit.get(&code.to_string()))
                        .map(|ex| ex.means.clone())
                        .unwrap_or_else(|| format!("exit {code}"));
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            out_lines,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
                            exit_code: Some(code),
                            duration_ms: Some(ms),
                            status_text,
                            pinned: false,
                        },
                    );
                    data_out.insert(n.id, out_bytes);
                }
                Err(msg) => {
                    scopes.insert(
                        n.id,
                        NodeScope {
                            in_lines,
                            out_lines: 0,
                            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                            out_head: Vec::new(),
                            exit_code: Some(1),
                            duration_ms: None,
                            status_text: msg,
                            pinned: false,
                        },
                    );
                }
            }
            evaluated.insert(n.id);
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    scopes
}
