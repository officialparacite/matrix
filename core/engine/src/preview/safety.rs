//! Quote-aware bash safety validation and dry-run side-effect receipts.
use crate::graph::GraphState;
use crate::nodes::NodeRegistry;
use crate::protocol::{EffectReceipt, NodeEffect};
use crate::quoting::{is_valid_ident, list_glob_matches, split_shell_tokens};
use std::collections::{HashMap, HashSet};

pub(super) fn evaluate_effect_receipts(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    gated_nodes: &HashSet<u32>,
) -> Vec<EffectReceipt> {
    let routed = graph.active_routed_nodes(reg);
    let mut ordered: Vec<&crate::graph::GraphNode> = graph.nodes.iter().collect();
    ordered.sort_by_key(|n| (n.gy, n.gx, n.id));
    let mut receipts = Vec::new();

    for n in ordered {
        if n.bypassed || gated_nodes.contains(&n.id) || n.node_type == "tap" {
            continue;
        }
        if let Some(ref rset) = routed {
            if !rset.contains(&n.id) {
                continue;
            }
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
        let low = cmd.trim().to_ascii_lowercase();
        let (action, summary, detail_lines) = if low.starts_with("rm ") {
            let mut matched = Vec::new();
            let toks = split_shell_tokens(cmd.trim())
                .unwrap_or_else(|_| cmd.split_whitespace().map(|s| s.to_string()).collect());
            let mut after_eoo = false;
            for tok in toks.into_iter().skip(1) {
                if !after_eoo && tok == "--" {
                    after_eoo = true;
                    continue;
                }
                if !after_eoo && tok.starts_with('-') {
                    continue;
                }
                for m in list_glob_matches(&tok, cwd, 32) {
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
            let mut details = vec![format!("$ {cmd}")];
            for m in matched {
                details.push(format!("- {m}"));
            }
            ("DELETE".to_string(), sum, details)
        } else if low.starts_with("curl ") || low.starts_with("wget ") || low.contains(" curl ") {
            (
                "NET".to_string(),
                "Would send network request".to_string(),
                vec![format!("$ {cmd}")],
            )
        } else if low.starts_with("mv ") || low.starts_with("cp ") || has_shell_redirection(&cmd) {
            (
                "WRITE".to_string(),
                "Would modify files on disk".to_string(),
                vec![format!("$ {cmd}")],
            )
        } else {
            (
                "EXEC".to_string(),
                "Would execute side-effect command".to_string(),
                vec![format!("$ {cmd}")],
            )
        };
        receipts.push(EffectReceipt {
            node_id: n.id,
            node_name,
            action,
            target: cmd.lines().next().unwrap_or("").to_string(),
            summary,
            detail_lines,
            diff_added: 0,
            diff_removed: 0,
            executed: false,
        });
    }
    receipts
}

/// Returns true if `cmd` contains any shell output redirection (`>` / `>>` / `>&` / `>|` / `<>`)
/// outside quotes and arithmetic `(( ... ))`, allowing only safe `2>/dev/null` and `2>&1`.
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
            let is_boundary_after = |s: &str| {
                s.is_empty()
                    || s.as_bytes()[0].is_ascii_whitespace()
                    || matches!(s.as_bytes()[0], b';' | b'|' | b'&' | b')' | b'\n')
            };
            let is_fd_prefix = |fd: u8| {
                i > 0
                    && bytes[i - 1] == fd
                    && (i == 1
                        || bytes[i - 2].is_ascii_whitespace()
                        || matches!(bytes[i - 2], b';' | b'|' | b'&' | b'('))
            };
            let is_bare_prefix = i == 0
                || bytes[i - 1].is_ascii_whitespace()
                || matches!(bytes[i - 1], b';' | b'|' | b'&' | b'(');
            let after = cmd[i + 1..].trim_start_matches(' ');
            // Allow strictly safe stderr/stdout FD duplication & `/dev/null` sinks:
            // `2>/dev/null`, `2>&1`, `>&2`, `1>&2` (only when followed by boundary).
            let safe_fd2 = is_fd_prefix(b'2')
                && (after.strip_prefix("/dev/null").is_some_and(is_boundary_after)
                    || after.strip_prefix("&1").is_some_and(is_boundary_after));
            let safe_to_fd2 = (is_bare_prefix || is_fd_prefix(b'1'))
                && after.strip_prefix("&2").is_some_and(is_boundary_after);
            if safe_fd2 || safe_to_fd2 {
                i += 1;
                continue;
            }
            return true;
        }
        i += 1;
    }
    false
}

/// Strict quote-aware bash safety validator for automatic live preview.
pub fn is_safe_pure_bash(cmd: &str) -> bool {
    if has_shell_redirection(cmd) {
        return false;
    }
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
        // Reject unescaped command substitution `$(` or backticks `` ` `` BOTH outside AND inside double quotes!
        if b == b'`' || (b == b'$' && i + 1 < len && bytes[i + 1] == b'(') {
            return false;
        }
        // Reject mutating parameter expansions `${var:=val}` / `${var=val}`
        if b == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
            if let Some(rel) = cmd[i + 2..].find('}') {
                let inner = &cmd[i + 2..i + 2 + rel];
                if inner.contains(":=") || inner.contains('=') {
                    return false;
                }
            }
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
        // Reject process substitutions `<(` and `>(`
        if !in_d && matches!(b, b'<' | b'>') && i + 1 < len && bytes[i + 1] == b'(' {
            return false;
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
    if in_s || in_d {
        return false;
    }
    flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted);
    if !cur_seg.is_empty() {
        segments.push(cur_seg);
    }

    for seg in segments {
        let mut idx = 0;
        loop {
            if idx >= seg.len() {
                break;
            }
            let (ref t, quoted) = seg[idx];
            if !quoted && t.contains('=') && !t.starts_with('=') && !t.starts_with('-') {
                let lhs = t.split('=').next().unwrap_or("");
                if is_valid_ident(lhs) {
                    idx += 1;
                    continue;
                }
            }
            if !quoted {
                let low = t.to_ascii_lowercase();
                if matches!(
                    low.as_str(),
                    "if" | "then" | "elif" | "else" | "fi" | "do" | "done" | "while" | "until"
                        | "!" | "time" | "coproc" | "command" | "builtin"
                ) {
                    idx += 1;
                    while idx < seg.len() && seg[idx].0.starts_with('-') && !seg[idx].1 {
                        idx += 1;
                    }
                    continue;
                }
            }
            break;
        }
        if idx >= seg.len() {
            continue;
        }
        let verb = seg[idx].0.rsplit('/').next().unwrap_or(&seg[idx].0).to_ascii_lowercase();
        if verb == "env" && idx + 1 < seg.len() {
            return false;
        }
        if matches!(
            verb.as_str(),
            "rm" | "mv" | "cp" | "tee" | "mkdir" | "rmdir" | "touch" | "chmod" | "chown" | "chgrp"
                | "chattr" | "setfacl" | "ln" | "install" | "tar" | "unzip" | "zip" | "gzip"
                | "gunzip" | "bzip2" | "xz" | "7z" | "patch" | "curl" | "wget" | "http" | "ssh"
                | "scp" | "sftp" | "rsync" | "nc" | "ncat" | "socat" | "ftp" | "telnet" | "sudo"
                | "doas" | "su" | "pkexec" | "dd" | "kill" | "pkill" | "killall" | "truncate"
                | "shred" | "mktemp" | "mkfifo" | "mknod" | "sponge" | "eval" | "exec" | "source"
                | "." | "bash" | "sh" | "zsh" | "dash" | "fish" | "ksh" | "csh" | "tcsh"
                | "python" | "python3" | "perl" | "ruby" | "node" | "bun" | "deno" | "php"
                | "lua" | "xargs" | "parallel" | "nohup" | "setsid" | "timeout" | "nice"
                | "ionice" | "systemctl" | "service" | "docker" | "podman" | "kubectl" | "cargo"
                | "npm" | "npx" | "pnpm" | "yarn" | "pip" | "pip3" | "make" | "cmake" | "ninja"
                | "vi" | "vim" | "nvim" | "nano" | "emacs" | "ed" | "ex" | "wl-copy" | "xclip"
                | "xsel" | "open" | "xdg-open" | "mount" | "umount" | "reboot" | "shutdown"
        ) || verb.starts_with("python3.")
        {
            return false;
        }
        if verb == "git" {
            let mut gi = idx + 1;
            let mut sub: Option<&str> = None;
            while gi < seg.len() {
                let a = seg[gi].0.as_str();
                if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env") {
                    gi += 2;
                    continue;
                }
                if a.starts_with('-') {
                    gi += 1;
                    continue;
                }
                sub = Some(a);
                break;
            }
            let Some(sc) = sub else {
                continue;
            };
            let sc_low = sc.to_ascii_lowercase();
            let allowed_read = matches!(
                sc_low.as_str(),
                "status" | "log" | "diff" | "show" | "branch" | "tag" | "rev-parse" | "ls-files"
                    | "ls-tree" | "blame" | "shortlog" | "describe" | "reflog" | "grep"
                    | "cat-file" | "for-each-ref" | "name-rev" | "merge-base" | "diff-tree"
                    | "diff-files" | "diff-index" | "count-objects" | "check-ignore"
            );
            if !allowed_read {
                return false;
            }
            if matches!(sc_low.as_str(), "branch" | "tag") {
                for (a, _) in &seg[gi + 1..] {
                    if matches!(a.as_str(), "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "-f" | "--delete" | "--force") {
                        return false;
                    }
                }
            }
        }
        if verb == "sed" {
            for (arg, _) in &seg[idx + 1..] {
                if arg == "-i" || arg.starts_with("-i") || arg.starts_with("--in-place") {
                    return false;
                }
                let low = arg.to_ascii_lowercase();
                if low.contains(";w ") || low.contains(";e") || low.starts_with("w ") || low == "e" {
                    return false;
                }
            }
        }
        if matches!(verb.as_str(), "awk" | "gawk" | "mawk" | "nawk") {
            for (arg, _) in &seg[idx + 1..] {
                let low = arg.to_ascii_lowercase();
                if low.contains("system(")
                    || low.contains("getline")
                    || low.contains('>')
                    || low.contains('|')
                {
                    return false;
                }
            }
        }
        if verb == "find" {
            for (arg, _) in &seg[idx + 1..] {
                if matches!(
                    arg.as_str(),
                    "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0"
                        | "-fprintf" | "-fls"
                ) {
                    return false;
                }
            }
        }
    }
    true
}

