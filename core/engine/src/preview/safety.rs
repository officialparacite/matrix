//! Single-pass fail-closed bash safety allowlist and dry-run side-effect receipts.
use crate::graph::{GraphNode, GraphState};
use crate::nodes::NodeRegistry;
use crate::protocol::{EffectReceipt, NodeEffect};
use crate::quoting::{is_valid_ident, list_glob_matches, split_shell_tokens};
use std::collections::{HashMap, HashSet};

/// Unified risk predicate used across `RunInMatrix`, `DebugContinue`, `guard_rail`, and
/// `evaluate_effect_receipts`: true for `Changes`, `Interactive`, or `Unknown` (`script`/`command`/`block`)
/// when neither explicitly marked `pure_override` nor verified safe by `is_safe_pure_bash`.
pub(crate) fn is_node_risky(n: &GraphNode, reg: &NodeRegistry) -> bool {
    if n.bypassed || matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap") {
        return false;
    }
    let effect = reg
        .get(&n.node_type)
        .map(|r| r.spec.effect)
        .unwrap_or(NodeEffect::Unknown);
    let pure_override = matches!(n.node_type.as_str(), "script" | "block")
        && n.fields
            .get("pure_override")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    match effect {
        NodeEffect::Changes | NodeEffect::Interactive => !pure_override,
        NodeEffect::Unknown => {
            if pure_override {
                return false;
            }
            let cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
            !is_safe_pure_bash(&cmd)
        }
        NodeEffect::Pure | NodeEffect::Reads => false,
    }
}

pub(super) fn evaluate_effect_receipts(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    gated_nodes: &HashSet<u32>,
) -> Vec<EffectReceipt> {
    let routed = graph.active_routed_nodes(reg);
    let mut ordered: Vec<&GraphNode> = graph.nodes.iter().collect();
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
        if !is_node_risky(n, reg) {
            continue;
        }
        let spec = reg.get(&n.node_type).map(|r| &r.spec);
        let node_name = spec.map(|s| s.name.clone()).unwrap_or_else(|| n.node_type.clone());
        let cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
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
        } else if low.starts_with("mv ") || low.starts_with("cp ") || contains_output_redir_hint(&cmd) {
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

/// Lightweight hint for classifying effect receipt action (`WRITE` vs `EXEC`).
fn contains_output_redir_hint(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    let mut in_s = false;
    let mut in_d = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
            }
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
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
        if !in_d && b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if !in_d && b == b'>' {
            let after = cmd[i + 1..].trim_start_matches(' ');
            let safe_devnull = i > 0 && bytes[i - 1] == b'2' && after.starts_with("/dev/null");
            let safe_fd = after.starts_with("&1") || after.starts_with("&2");
            if !safe_devnull && !safe_fd {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Strict single-pass fail-closed Bash safety allowlist for automatic live preview.
///
/// Rejects ALL dangerous shell syntax up front in one unified lexer (preventing comment,
/// `$'...'`, heredoc, arithmetic, or line-continuation desyncs):
/// - `$'...'` ANSI-C strings, `<<` heredocs, `((` / `$((` arithmetic, backticks, `$(...)`, `<(...)`, `>(...)`
/// - `\<newline>` line continuations, unclosed quotes, any `>` redirection other than bounded `2>/dev/null`, `2>&1`, `>&2`, `1>&2`
/// - Complex `${...}` expansions (only plain `${IDENT}` or `$IDENT` allowed; rejects `:=`, `=`, `@`, `[`, `:`, `!`, etc.)
/// - Dynamic/glob/brace command verbs (`$x`, `/bin/r?`, `r{m,m}`) and non-locale env assignments (`PATH=...`, `LD_PRELOAD=...`)
/// - Any command verb outside an explicit read-only allowlist, plus strict per-tool flag checks (`git`, `sed`, `awk`, `find`, `fd`, `rg`, `sort`, `printf`, `set`).
pub fn is_safe_pure_bash(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return true;
    }
    let bytes = cmd.as_bytes();
    let len = bytes.len();
    // Each token: (text, was_quoted, had_unquoted_dynamic_or_glob)
    let mut segments: Vec<Vec<(String, bool, bool)>> = Vec::new();
    let mut cur_seg: Vec<(String, bool, bool)> = Vec::new();
    let mut cur_tok = String::new();
    let mut tok_quoted = false;
    let mut tok_dynamic = false;
    let mut in_s = false;
    let mut in_d = false;
    let mut i = 0usize;

    let flush_tok = |seg: &mut Vec<(String, bool, bool)>,
                     tok: &mut String,
                     quoted: &mut bool,
                     dyn_flag: &mut bool| {
        if !tok.is_empty() || *quoted {
            seg.push((std::mem::take(tok), *quoted, *dyn_flag));
            *quoted = false;
            *dyn_flag = false;
        }
    };

    while i < len {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
                i += 1;
            } else {
                let ch = cmd[i..].chars().next().unwrap();
                cur_tok.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        // Backslash outside single quotes
        if b == b'\\' {
            if i + 1 >= len || bytes[i + 1] == b'\n' || bytes[i + 1] == b'\r' {
                // Reject trailing backslash and `\<newline>` line continuation (prevents verb-splitting)
                return false;
            }
            let ch = cmd[i + 1..].chars().next().unwrap();
            cur_tok.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }

        // Reject backticks and `$(` (command / arithmetic substitution) BOTH outside and inside double quotes
        if b == b'`' || (b == b'$' && i + 1 < len && bytes[i + 1] == b'(') {
            return false;
        }
        // Reject ANSI-C `$'...'` and locale `$"..."` quoting
        if !in_d && b == b'$' && i + 1 < len && matches!(bytes[i + 1], b'\'' | b'"') {
            return false;
        }
        // Validate `${...}` expansions strictly: allow ONLY plain `${IDENT}`, read-only `${IDENT:-default}`,
        // numeric `${1}`, and `${EXTRA_FLAGS[@]}` / `${EXTRA_FLAGS[*]:-}` (NEVER `:=`, `=`, `@P`, `[expr]`, `!`).
        if b == b'$' && i + 1 < len && bytes[i + 1] == b'{' {
            let Some(rel) = cmd[i + 2..].find('}') else {
                return false;
            };
            let inner = &cmd[i + 2..i + 2 + rel];
            if inner.contains("$(") || inner.contains('`') || inner.contains("${") {
                return false;
            }
            let safe_param = if let Some((lhs, _rhs)) = inner.split_once(":-") {
                is_valid_ident(lhs)
                    || lhs == "EXTRA_FLAGS[@]"
                    || lhs == "EXTRA_FLAGS[*]"
                    || (!lhs.is_empty() && lhs.bytes().all(|c| c.is_ascii_digit()))
            } else {
                is_valid_ident(inner)
                    || inner == "EXTRA_FLAGS[@]"
                    || inner == "EXTRA_FLAGS[*]"
                    || (!inner.is_empty() && inner.bytes().all(|c| c.is_ascii_digit()))
            };
            if !safe_param {
                return false;
            }
            tok_dynamic = true;
            cur_tok.push_str(&cmd[i..i + 2 + rel + 1]);
            i = i + 2 + rel + 1;
            continue;
        }
        if b == b'$' {
            tok_dynamic = true;
            cur_tok.push('$');
            i += 1;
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

        // Comments (outside quotes, at token boundary)
        if !in_d && cur_tok.is_empty() && !tok_quoted && b == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if !in_d {
            // Reject arithmetic `((` and process substitutions `<(` / `>(` and heredocs `<<`
            if b == b'(' && i + 1 < len && bytes[i + 1] == b'(' {
                return false;
            }
            if matches!(b, b'<' | b'>') && i + 1 < len && bytes[i + 1] == b'(' {
                return false;
            }
            if b == b'<' && i + 1 < len && bytes[i + 1] == b'<' {
                return false;
            }
            if b == b'<' && i + 1 < len && bytes[i + 1] == b'>' {
                return false;
            }
            // Output redirections: allow ONLY bounded `2>/dev/null`, `2>&1`, `>&2`, `1>&2`
            if b == b'>' {
                let is_boundary_after = |s: &str| {
                    s.is_empty()
                        || s.as_bytes()[0].is_ascii_whitespace()
                        || matches!(s.as_bytes()[0], b';' | b'|' | b'&' | b')' | b'\n')
                };
                let is_fd_prefix = |fd: u8| {
                    cur_tok.len() == 1 && cur_tok.as_bytes()[0] == fd && !tok_quoted
                };
                let is_bare_prefix = cur_tok.is_empty() && !tok_quoted;
                let after = cmd[i + 1..].trim_start_matches(' ');
                let ws_skip = (cmd.len() - (i + 1)) - after.len();
                if is_fd_prefix(b'2') {
                    if let Some(rest) = after.strip_prefix("/dev/null") {
                        if is_boundary_after(rest) {
                            cur_tok.clear();
                            tok_quoted = false;
                            tok_dynamic = false;
                            i = i + 1 + ws_skip + "/dev/null".len();
                            continue;
                        }
                    }
                    if let Some(rest) = after.strip_prefix("&1") {
                        if is_boundary_after(rest) {
                            cur_tok.clear();
                            tok_quoted = false;
                            tok_dynamic = false;
                            i = i + 1 + ws_skip + "&1".len();
                            continue;
                        }
                    }
                }
                if is_bare_prefix || is_fd_prefix(b'1') {
                    if let Some(rest) = after.strip_prefix("&2") {
                        if is_boundary_after(rest) {
                            cur_tok.clear();
                            tok_quoted = false;
                            tok_dynamic = false;
                            i = i + 1 + ws_skip + "&2".len();
                            continue;
                        }
                    }
                }
                return false;
            }
            // Reject brace expansions in verbs by tracking `{`/`}` on tokens vs standalone `{ ...; }` groups
            if matches!(b, b'|' | b';' | b'&' | b'\n' | b'(' | b')') {
                flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted, &mut tok_dynamic);
                if !cur_seg.is_empty() {
                    segments.push(std::mem::take(&mut cur_seg));
                }
                i += 1;
                continue;
            }
            if matches!(b, b'{' | b'}') {
                let prev_sep = i == 0 || bytes[i - 1].is_ascii_whitespace() || matches!(bytes[i - 1], b';' | b'|' | b'&' | b'(' | b'\n');
                let next_sep = i + 1 >= len || bytes[i + 1].is_ascii_whitespace() || matches!(bytes[i + 1], b';' | b'|' | b'&' | b')' | b'\n');
                if prev_sep && next_sep {
                    flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted, &mut tok_dynamic);
                    if !cur_seg.is_empty() {
                        segments.push(std::mem::take(&mut cur_seg));
                    }
                    i += 1;
                    continue;
                }
                // Attached brace (`r{m,m}`): keep attached and mark dynamic so verb check rejects it!
                tok_dynamic = true;
                cur_tok.push(b as char);
                i += 1;
                continue;
            }
            if b.is_ascii_whitespace() {
                flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted, &mut tok_dynamic);
                i += 1;
                continue;
            }
            if matches!(b, b'*' | b'?' | b'[') {
                tok_dynamic = true;
            }
        }

        let ch = cmd[i..].chars().next().unwrap();
        cur_tok.push(ch);
        i += ch.len_utf8();
    }

    if in_s || in_d {
        return false;
    }
    flush_tok(&mut cur_seg, &mut cur_tok, &mut tok_quoted, &mut tok_dynamic);
    if !cur_seg.is_empty() {
        segments.push(cur_seg);
    }

    for seg in segments {
        let mut idx = 0usize;
        // Allow ONLY safe locale/color env prefixes (`LC_ALL=C`, `LANG=...`, `NO_COLOR=1`, `TZ=...`)
        while idx < seg.len() {
            let (ref t, quoted, _) = seg[idx];
            if !quoted && t.contains('=') && !t.starts_with('=') && !t.starts_with('-') {
                let lhs = t.split('=').next().unwrap_or("");
                if matches!(lhs, "LC_ALL" | "LC_CTYPE" | "LANG" | "NO_COLOR" | "TZ") {
                    idx += 1;
                    continue;
                }
                // Any other assignment (`PATH=...`, `LD_PRELOAD=...`, `x=rm`) is rejected!
                return false;
            }
            if !quoted && matches!(t.as_str(), "!" | "if" | "then" | "elif" | "else" | "fi") {
                idx += 1;
                continue;
            }
            break;
        }
        if idx >= seg.len() {
            continue;
        }

        let (ref raw_verb, _verb_quoted, verb_dyn) = seg[idx];
        // Allow pure string/file-existence conditionals `[[ ... ]]` and `[ ... ]` / `test ...`
        // (strictly blocking arithmetic/var-ref operators `-eq`, `-ne`, `-lt`, `-le`, `-gt`, `-ge`, `-v`, `-R`
        // which evaluate Bash arithmetic subscripts like `a[$(id)]`).
        if !_verb_quoted && matches!(raw_verb.as_str(), "[[" | "[" | "test") {
            let args = &seg[idx + 1..];
            let unsafe_cond = args.iter().any(|(a, _, _)| {
                matches!(
                    a.as_str(),
                    "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" | "-v" | "-R" | "-o" | "-a"
                )
            });
            if unsafe_cond {
                return false;
            }
            continue;
        }

        // Reject dynamic, glob, brace, or empty command verbs (`$x`, `/bin/r?`, `r{m,m}`)
        if raw_verb.is_empty()
            || verb_dyn
            || raw_verb.contains('$')
            || raw_verb.contains('*')
            || raw_verb.contains('?')
            || raw_verb.contains('[')
            || raw_verb.contains('{')
            || raw_verb.contains('}')
        {
            return false;
        }
        let verb = raw_verb
            .rsplit('/')
            .next()
            .unwrap_or(raw_verb)
            .to_ascii_lowercase();

        // Allow benign shell option header `set -euo pipefail` / `set -e` inside custom scripts
        if verb == "set" {
            if !is_safe_set_invocation(&seg[idx + 1..]) {
                return false;
            }
            continue;
        }
        // Allow `exit` / `return` with optional numeric code
        if matches!(verb.as_str(), "exit" | "return") {
            let args = &seg[idx + 1..];
            if args.len() > 1
                || args
                    .first()
                    .is_some_and(|(a, _, _)| a.parse::<i32>().is_err())
            {
                return false;
            }
            continue;
        }

        // Strict read-only verb allowlist!
        let allowed_verb = matches!(
            verb.as_str(),
            ":" | "true"
                | "false"
                | "cat"
                | "head"
                | "tail"
                | "grep"
                | "egrep"
                | "fgrep"
                | "rg"
                | "wc"
                | "cut"
                | "tr"
                | "uniq"
                | "sort"
                | "jq"
                | "echo"
                | "printf"
                | "seq"
                | "ls"
                | "eza"
                | "tree"
                | "stat"
                | "file"
                | "basename"
                | "dirname"
                | "realpath"
                | "pwd"
                | "whoami"
                | "id"
                | "uname"
                | "date"
                | "nl"
                | "rev"
                | "tac"
                | "fold"
                | "fmt"
                | "column"
                | "paste"
                | "join"
                | "comm"
                | "diff"
                | "bat"
                | "fd"
                | "find"
                | "sed"
                | "awk"
                | "gawk"
                | "mawk"
                | "nawk"
                | "git"
                | "md5sum"
                | "sha256sum"
                | "sha1sum"
                | "base64"
                | "xxd"
                | "od"
                | "strings"
        );
        if !allowed_verb {
            return false;
        }

        let args = &seg[idx + 1..];
        match verb.as_str() {
            "printf" => {
                // `printf -v varname ...` evaluates `varname` as a subscript expression!
                if args.iter().any(|(a, _, _)| a == "-v" || a.starts_with("-v")) {
                    return false;
                }
            }
            "sort" => {
                for (a, _, _) in args {
                    if a == "-o"
                        || a.starts_with("-o")
                        || a == "--output"
                        || a.starts_with("--output=")
                        || a == "--compress-program"
                        || a.starts_with("--compress-program=")
                        || (a.starts_with('-') && !a.starts_with("--") && a[1..].contains('o'))
                    {
                        return false;
                    }
                }
            }
            "rg" => {
                for (a, _, _) in args {
                    if a == "--pre"
                        || a.starts_with("--pre=")
                        || a == "--pre-glob"
                        || a.starts_with("--pre-glob=")
                    {
                        return false;
                    }
                }
            }
            "fd" => {
                for (a, _, _) in args {
                    if matches!(a.as_str(), "-x" | "-X" | "--exec" | "--exec-batch")
                        || a.starts_with("--exec=")
                        || a.starts_with("--exec-batch=")
                        || (a.starts_with('-')
                            && !a.starts_with("--")
                            && (a[1..].contains('x') || a[1..].contains('X')))
                    {
                        return false;
                    }
                }
            }
            "find" => {
                for (a, _, _) in args {
                    if matches!(
                        a.as_str(),
                        "-delete"
                            | "-exec"
                            | "-execdir"
                            | "-ok"
                            | "-okdir"
                            | "-fprint"
                            | "-fprint0"
                            | "-fprintf"
                            | "-fls"
                    ) {
                        return false;
                    }
                }
            }
            "git" if !is_safe_git_invocation(args) => return false,
            "sed" if !is_safe_sed_invocation(args) => return false,
            "awk" | "gawk" | "mawk" | "nawk" if !is_safe_awk_invocation(args) => return false,
            _ => {}
        }
    }
    true
}

fn is_safe_set_invocation(args: &[(String, bool, bool)]) -> bool {
    if args.is_empty() {
        return false;
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].0.as_str();
        if a == "-o" {
            if i + 1 < args.len() && args[i + 1].0 == "pipefail" {
                i += 2;
                continue;
            }
            return false;
        }
        if a.starts_with('-') && a.len() >= 2 && a[1..].chars().all(|c| matches!(c, 'e' | 'u' | 'o')) {
            if a.ends_with('o') {
                if i + 1 < args.len() && args[i + 1].0 == "pipefail" {
                    i += 2;
                    continue;
                }
                return false;
            }
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn is_safe_git_invocation(args: &[(String, bool, bool)]) -> bool {
    let mut gi = 0usize;
    let mut sub: Option<&str> = None;
    while gi < args.len() {
        let a = args[gi].0.as_str();
        // Reject config/hook/pack injection flags (`-c core.fsmonitor=...`, `--config-env`, `--upload-pack`)
        if a == "-c"
            || a.starts_with("-c")
            || a == "--config-env"
            || a.starts_with("--config-env=")
            || a.starts_with("--upload-pack")
            || a.starts_with("--receive-pack")
            || a == "--exec-path"
            || a.starts_with("--exec-path=")
        {
            return false;
        }
        if matches!(a, "-C" | "--git-dir" | "--work-tree" | "--namespace") {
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
        return true;
    };
    let sc_low = sc.to_ascii_lowercase();
    let allowed_read = matches!(
        sc_low.as_str(),
        "status"
            | "log"
            | "diff"
            | "show"
            | "branch"
            | "tag"
            | "rev-parse"
            | "ls-files"
            | "ls-tree"
            | "blame"
            | "shortlog"
            | "describe"
            | "reflog"
            | "grep"
            | "cat-file"
            | "for-each-ref"
            | "name-rev"
            | "merge-base"
            | "diff-tree"
            | "diff-files"
            | "diff-index"
            | "count-objects"
            | "check-ignore"
    );
    if !allowed_read {
        return false;
    }
    let rest = &args[gi + 1..];
    // Reject `--output` / `--ext-diff` / `--textconv` across all read subcommands
    for (a, _, _) in rest {
        if a == "--output"
            || a.starts_with("--output=")
            || a == "--ext-diff"
            || a == "--textconv"
            || a.starts_with("--output-indicator")
        {
            return false;
        }
    }
    if matches!(sc_low.as_str(), "branch" | "tag") {
        // Require purely read-only listing (no positional creation args unless `-l`/`--list`)
        let has_list_flag = rest.iter().any(|(a, _, _)| a == "-l" || a == "--list");
        for (a, _, _) in rest {
            if a.starts_with('-') {
                let safe_flag = matches!(
                    a.as_str(),
                    "-a" | "--all"
                        | "-r"
                        | "--remotes"
                        | "-l"
                        | "--list"
                        | "-v"
                        | "-vv"
                        | "--verbose"
                        | "--show-current"
                        | "--merged"
                        | "--no-merged"
                        | "--contains"
                        | "--no-contains"
                        | "--points-at"
                        | "--abbrev"
                        | "--no-abbrev"
                        | "--color"
                        | "--no-color"
                        | "--column"
                        | "--no-column"
                        | "-n"
                ) || a.starts_with("--sort=")
                    || a.starts_with("--format=")
                    || a.starts_with("--color=")
                    || a.starts_with("--abbrev=")
                    || a.starts_with("--points-at=")
                    || a.starts_with("--contains=");
                if !safe_flag {
                    return false;
                }
            } else if !has_list_flag {
                return false;
            }
        }
    } else if sc_low == "reflog" {
        // Reject `git reflog expire` / `delete` / `exists`
        if let Some((first, _, _)) = rest.first() {
            if !first.starts_with('-') && first != "show" {
                return false;
            }
        }
    }
    true
}

fn is_safe_sed_invocation(args: &[(String, bool, bool)]) -> bool {
    for (arg, _, _) in args {
        if arg == "--in-place"
            || arg.starts_with("--in-place=")
            || arg == "--file"
            || arg.starts_with("--file=")
        {
            return false;
        }
        // Reject any short-flag cluster containing `i` or `f` (e.g. `-ni`, `-Ei`, `-f`)
        if arg.starts_with('-') && !arg.starts_with("--") && arg.len() > 1 {
            if arg[1..].contains('i') || arg[1..].contains('f') {
                return false;
            }
            continue;
        }
        // Inspect sed script arguments for `e` (execute), `w`/`W` (write file), or `r`/`R` commands
        if sed_script_has_dangerous_cmd(arg) {
            return false;
        }
    }
    true
}

fn sed_script_has_dangerous_cmd(script: &str) -> bool {
    let bytes = script.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        // Skip whitespace, semicolons, newlines, addresses (`0-9`, `$`, `,`, `!`, `/regex/`)
        while i < len && matches!(bytes[i], b' ' | b'\t' | b';' | b'\n' | b'\r' | b'{' | b'}' | b'!') {
            i += 1;
        }
        if i >= len {
            break;
        }
        // Skip numeric/regex addresses
        while i < len {
            if bytes[i].is_ascii_digit() || matches!(bytes[i], b'$' | b',' | b'+' | b'~' | b' ' | b'\t') {
                i += 1;
            } else if bytes[i] == b'/' {
                i += 1;
                while i < len {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else if bytes[i] == b'/' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
            } else {
                break;
            }
        }
        if i >= len {
            break;
        }
        match bytes[i] {
            b'e' | b'w' | b'W' => return true,
            b's' | b'y' => {
                // `s<delim>pat<delim>rep<delim><flags>`: inspect `<flags>` for `e` or `w`!
                i += 1;
                if i >= len {
                    break;
                }
                let delim = bytes[i];
                i += 1;
                let mut parts_seen = 0;
                while i < len && parts_seen < 2 {
                    if bytes[i] == b'\\' && i + 1 < len {
                        i += 2;
                    } else if bytes[i] == delim {
                        parts_seen += 1;
                        i += 1;
                    } else {
                        i += 1;
                    }
                }
                while i < len && !matches!(bytes[i], b';' | b'\n' | b'\r' | b'}') {
                    if matches!(bytes[i], b'e' | b'E' | b'w' | b'W') {
                        return true;
                    }
                    i += 1;
                }
            }
            _ => {
                // Advance to next command separator
                while i < len && !matches!(bytes[i], b';' | b'\n' | b'\r' | b'}') {
                    i += 1;
                }
            }
        }
    }
    false
}

fn is_safe_awk_invocation(args: &[(String, bool, bool)]) -> bool {
    for (arg, _, _) in args {
        if arg == "-f"
            || arg.starts_with("-f")
            || arg == "--file"
            || arg.starts_with("--file=")
            || arg == "-i"
            || arg.starts_with("-i")
            || arg == "--include"
            || arg.starts_with("--include=")
            || arg == "-l"
            || arg.starts_with("-l")
            || arg == "--load"
            || arg.starts_with("--load=")
        {
            return false;
        }
        let low = arg.to_ascii_lowercase();
        if low.contains("getline")
            || low.contains("@load")
            || low.contains("@include")
            || low.contains('>')
            || low.contains('|')
            || contains_ident_word(&low, "system")
        {
            return false;
        }
    }
    true
}

fn contains_ident_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let wlen = word.len();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(word) {
        let pos = start + rel;
        let before_ok = pos == 0 || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
        let after = pos + wlen;
        let after_ok = after >= bytes.len() || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}
