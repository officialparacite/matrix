//! `run.sh` parsing (`# matrix: inline` vs subshell script) and bash argument/env rendering helpers.
use super::ControlSpec;
use crate::quoting::{
    is_valid_ident, quote_arg, quote_glob, sanitize_slug, split_extra_flags,
    split_shell_token_segments,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub enum RunShParsed {
    /// Built-in / `# matrix: inline` single-command template -> emits crisp 1-liner!
    Inline {
        template: String,
        end_of_options: Option<String>,
    },
    /// Arbitrary custom Bash script -> compiles to subshell-isolated `_mx_<slug>() ( ... )`!
    Script { func_name: String, body: String },
}

/// Parse a bundle's `run.sh` into either an inline 1-liner template or a scoped subshell function body.
pub fn parse_run_sh(node_id: &str, raw: &str, declared_fields: &HashSet<String>) -> RunShParsed {
    let mut is_inline = false;
    let mut eoo: Option<String> = None;
    let mut code_lines: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("#!") && code_lines.is_empty() {
            continue;
        }
        if t == "# matrix: inline" || t.starts_with("# matrix: inline ") {
            is_inline = true;
            continue;
        }
        if let Some(rest) = t.strip_prefix("# matrix: end-of-options=") {
            let v = rest.trim();
            if !v.is_empty() {
                eoo = Some(v.to_string());
            }
            continue;
        }
        if t.starts_with("# shellcheck ") {
            continue;
        }
        code_lines.push(line);
    }
    if is_inline {
        let strip_unquoted_comment = |line: &str| -> String {
            let mut in_s = false;
            let mut in_d = false;
            let mut esc = false;
            let mut prev_ws = true;
            for (idx, ch) in line.char_indices() {
                if esc {
                    esc = false;
                    prev_ws = false;
                    continue;
                }
                if ch == '\\' && !in_s {
                    esc = true;
                    prev_ws = false;
                    continue;
                }
                if ch == '\'' && !in_d {
                    in_s = !in_s;
                    prev_ws = false;
                    continue;
                }
                if ch == '"' && !in_s {
                    in_d = !in_d;
                    prev_ws = false;
                    continue;
                }
                if ch == '#' && !in_s && !in_d && prev_ws {
                    return line[..idx].trim().to_string();
                }
                prev_ws = ch.is_whitespace();
            }
            line.trim().to_string()
        };
        let tmpl = code_lines
            .iter()
            .map(|l| strip_unquoted_comment(l))
            .filter(|l| {
                !l.is_empty()
                    && !l.starts_with('#')
                    // Strip standalone `set -...` lines so users adding `# matrix: inline` to starter templates
                    // never produce broken `set -euo pipefail grep ...`!
                    && !(l.starts_with("set -") && !l.contains(';') && !l.contains('|') && !l.contains('&'))
            })
            .collect::<Vec<_>>()
            .join(" ");
        let mut normalized = String::with_capacity(tmpl.len());
        let bytes = tmpl.as_bytes();
        let mut i = 0;
        let mut in_single = false;
        let mut in_double = false;
        let mut escaped = false;
        let mut can_inline = true;
        while i < bytes.len() {
            if escaped {
                let ch = tmpl[i..].chars().next().unwrap();
                normalized.push(ch);
                i += ch.len_utf8();
                escaped = false;
                continue;
            }
            if bytes[i] == b'\\' && !in_single {
                normalized.push('\\');
                i += 1;
                escaped = true;
                continue;
            }
            if bytes[i] == b'\'' && !in_double {
                in_single = !in_single;
                normalized.push('\'');
                i += 1;
                continue;
            }
            // Rewrite `"${field}"` -> `{field}` for declared fields outside single quotes!
            if !in_single && !in_double && bytes[i] == b'"' && i + 3 < bytes.len() && bytes[i + 1] == b'$' && bytes[i + 2] == b'{' {
                if let Some(rel_close) = tmpl[i + 3..].find('}') {
                    let close_idx = i + 3 + rel_close;
                    let inner = &tmpl[i + 3..close_idx];
                    if close_idx + 1 < bytes.len()
                        && bytes[close_idx + 1] == b'"'
                        && is_valid_ident(inner)
                        && declared_fields.contains(inner)
                    {
                        normalized.push('{');
                        normalized.push_str(inner);
                        normalized.push('}');
                        i = close_idx + 2;
                        continue;
                    }
                }
            }
            if bytes[i] == b'"' && !in_single {
                in_double = !in_double;
                normalized.push('"');
                i += 1;
                continue;
            }
            if !in_single && bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(rel_close) = tmpl[i + 2..].find('}') {
                    let inner = &tmpl[i + 2..i + 2 + rel_close];
                    // Only rewrite `${IDENT}` -> `{IDENT}` for declared control fields outside double quotes;
                    // if a declared field appears inside a compound `"prefix_${field}_suffix"` string,
                    // fall back to RunShParsed::Script so single-quoted `quote_arg` is never interpolated inside `"..."`!
                    if is_valid_ident(inner) && declared_fields.contains(inner) {
                        if in_double {
                            can_inline = false;
                            break;
                        }
                        normalized.push('{');
                        normalized.push_str(inner);
                        normalized.push('}');
                        i = i + 2 + rel_close + 1;
                        continue;
                    }
                }
            }
            let ch = tmpl[i..].chars().next().unwrap();
            normalized.push(ch);
            i += ch.len_utf8();
        }
        if can_inline {
            return RunShParsed::Inline {
                template: if normalized.is_empty() { "true".into() } else { normalized },
                end_of_options: eoo,
            };
        }
    }

    while code_lines.first().map(|l| l.trim().is_empty()).unwrap_or(false) {
        code_lines.remove(0);
    }
    while code_lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        code_lines.pop();
    }
    let body = if code_lines.is_empty() {
        ":".to_string()
    } else {
        code_lines.join("\n")
    };
    let clean = sanitize_slug(node_id, "node");
    let fn_slug = clean.replace('-', "_");
    // Disambiguate `foo_bar` vs `foo-bar` so two distinct node IDs never collide on `_mx_foo_bar`
    let func_name = if clean.contains('_') {
        let mut h: u16 = 0x9dc5;
        for &b in clean.as_bytes() {
            h ^= b as u16;
            h = h.wrapping_mul(0x0193);
        }
        format!("_mx_{fn_slug}_{h:04x}")
    } else {
        format!("_mx_{fn_slug}")
    };
    RunShParsed::Script { func_name, body }
}


/// Render a `glob` / `paths` field cleanly without touching the process CWD:
/// - Preserves `$var`, `"$@"`, `"$*"`, and multi-digit positional params (`$10`).
/// - Quoted tokens (`'*.log'`, `'my file.log'`) stay literal via `quote_arg` (no surprise glob expansion).
/// - Unquoted tokens (`*.log`, `src/*.rs`) stay expanding via `quote_glob`.
///
/// Returns `(rendered_args, any_token_starts_with_dash)` so `--` is inserted even for 2nd+ dash args!
pub(super) fn quote_glob_list(raw: &str) -> (String, bool) {
    let t = raw.trim();
    if t.is_empty() {
        return ("''".to_string(), false);
    }
    // Only treat `$var` / `"$var"` as a variable expansion — NEVER single-quoted `'$HOME'`!
    if !t.starts_with('\'') {
        let var_inner = t
            .trim_matches('"')
            .strip_prefix("${")
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| t.trim_matches('"').strip_prefix('$'));
        if let Some(v) = var_inner {
            if is_valid_ident(v)
                || v == "@"
                || v == "*"
                || (!v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            {
                let expr = if v.len() > 1 && v.bytes().all(|b| b.is_ascii_digit()) {
                    format!("\"${{{v}}}\"")
                } else {
                    format!("\"${v}\"")
                };
                return (expr, false);
            }
        }
    }
    let has_explicit_quotes = t.contains('\'') || t.contains('"') || t.contains('\\');
    let has_ws = t.contains(' ') || t.contains('\t');
    if has_explicit_quotes || has_ws {
        if let Ok(seg_toks) = split_shell_token_segments(t) {
            if !seg_toks.is_empty() {
                let mut any_dash = false;
                let mut rendered_toks = Vec::with_capacity(seg_toks.len());
                for segs in &seg_toks {
                    let first_ch = segs.iter().find_map(|(s, _)| s.chars().next());
                    if first_ch == Some('-') {
                        any_dash = true;
                    }
                    let tok_str = if segs.len() == 1 {
                        let (s, q) = &segs[0];
                        if *q {
                            quote_arg(s)
                        } else {
                            quote_glob(s)
                        }
                    } else {
                        // Mixed quoting in one token (e.g. `'my logs'/*.log`): quote literal segments, keep unquoted glob segments!
                        let mut piece = String::new();
                        for (s, q) in segs {
                            if *q {
                                piece.push_str(&quote_arg(s));
                            } else {
                                piece.push_str(&quote_glob(s));
                            }
                        }
                        piece
                    };
                    rendered_toks.push(tok_str);
                }
                return (rendered_toks.join(" "), any_dash);
            }
        }
    }
    let rendered = quote_glob(t);
    let starts_dash = t.starts_with('-') || rendered.starts_with('-') || rendered.starts_with("'-");
    (rendered, starts_dash)
}

pub(super) fn extra_flags_str(fields: &HashMap<String, Value>) -> String {
    let raw = fields
        .get("extra_flags")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        return String::new();
    }
    match split_extra_flags(raw) {
        Ok(toks) => toks.join(" "),
        Err(_) => String::new(),
    }
}

pub(super) fn inject_extra_flags_after_cmd(cmd: &str, extra: &str) -> String {
    let trimmed = cmd.trim();
    if trimmed.starts_with('(') || trimmed.starts_with('{') {
        return trimmed.to_string();
    }
    // Skip leading `NAME=VALUE` env assignments so `LC_ALL=C grep foo` becomes `LC_ALL=C grep -n foo`!
    let mut prefix_end = 0usize;
    loop {
        let rem = &trimmed[prefix_end..];
        let ws_skip = rem.len() - rem.trim_start().len();
        let tok_start = prefix_end + ws_skip;
        if tok_start >= trimmed.len() {
            return format!("{trimmed} {extra}");
        }
        let tok_end = trimmed[tok_start..]
            .find(char::is_whitespace)
            .map(|o| tok_start + o)
            .unwrap_or(trimmed.len());
        let tok = &trimmed[tok_start..tok_end];
        let is_env_assign = tok
            .find('=')
            .map(|eq| eq > 0 && is_valid_ident(&tok[..eq]))
            .unwrap_or(false);
        if is_env_assign && tok_end < trimmed.len() {
            prefix_end = tok_end;
            continue;
        }
        let env_prefix = &trimmed[..tok_start];
        let verb = tok;
        let after_verb = &trimmed[tok_end..];
        if after_verb.is_empty() {
            return format!("{trimmed} {extra}");
        }
        let rest = after_verb.trim_start();
        // Keep subcommand verbs intact (`git log` -> `git log -n 5`, not `git -n 5 log`).
        if matches!(verb, "git" | "cargo" | "docker" | "kubectl" | "systemctl" | "npm" | "pnpm") {
            let sub_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let sub = &rest[..sub_end];
            if !sub.is_empty() && !sub.starts_with('-') && sub.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                let tail = &rest[sub_end..];
                return format!("{env_prefix}{verb} {sub} {extra}{tail}");
            }
        }
        return format!("{env_prefix}{verb} {extra}{after_verb}");
    }
}

pub(super) fn sanitize_int_operand(raw: &str) -> String {
    let t = raw.trim();
    if t.parse::<i64>().is_ok() {
        return t.to_string();
    }
    let inner = t
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| t.strip_prefix('$'))
        .unwrap_or(t);
    if is_valid_ident(inner) {
        return format!("${{{inner}:-0}}");
    }
    "0".to_string()
}

pub(super) fn format_run_sh_env_value(
    c: &ControlSpec,
    fields: &HashMap<String, Value>,
    wired_args: &HashMap<String, String>,
) -> String {
    if let Some(w) = wired_args.get(&c.field) {
        return w.clone();
    }
    match c.widget.as_str() {
        "switch" => {
            let def = c.default.as_ref().and_then(|v| v.as_bool()).unwrap_or(false);
            let on = fields.get(&c.field).and_then(|v| v.as_bool()).unwrap_or(def);
            if on {
                quote_arg(c.flag.as_deref().unwrap_or("1"))
            } else {
                "''".to_string()
            }
        }
        "stepper" => {
            let def = c.default.as_ref().and_then(|v| v.as_i64()).unwrap_or(1);
            let n = fields.get(&c.field).and_then(|v| v.as_i64()).unwrap_or(def);
            let lo = c.min.unwrap_or(i64::MIN);
            let hi = c.max.unwrap_or(i64::MAX);
            let n = n.clamp(lo.min(hi), lo.max(hi));
            n.to_string()
        }
        "select" => {
            let def = c.default.as_ref().and_then(|v| v.as_str()).unwrap_or("");
            let raw = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or(def);
            let chosen = if c.options.iter().any(|o| o == raw) {
                raw
            } else {
                c.options.first().map(|s| s.as_str()).unwrap_or(raw)
            };
            quote_arg(chosen)
        }
        _ => {
            let def = c.default.as_ref().and_then(|v| v.as_str()).unwrap_or("");
            quote_arg(fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or(def))
        }
    }
}

pub(super) fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_s = false;
    let mut in_d = false;
    let mut prev_sp = false;
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            out.push(ch);
            esc = false;
            prev_sp = false;
            continue;
        }
        if ch == '\\' && !in_s {
            out.push(ch);
            esc = true;
            prev_sp = false;
            continue;
        }
        if ch == '\'' && !in_d {
            in_s = !in_s;
            out.push(ch);
            prev_sp = false;
            continue;
        }
        if ch == '"' && !in_s {
            in_d = !in_d;
            out.push(ch);
            prev_sp = false;
            continue;
        }
        if !in_s && !in_d && ch == ' ' {
            if !prev_sp && !out.is_empty() {
                out.push(' ');
            }
            prev_sp = true;
        } else {
            out.push(ch);
            prev_sp = false;
        }
    }
    out.trim_end().to_string()
}

pub(super) fn is_reserved_control_env(name: &str) -> bool {
    matches!(
        name,
        "EXTRA_FLAGS"
            | "PATH"
            | "IFS"
            | "HOME"
            | "PWD"
            | "OLDPWD"
            | "SHELL"
            | "USER"
            | "TERM"
            | "UID"
            | "EUID"
            | "PPID"
            | "CDPATH"
            | "GLOBIGNORE"
            | "SHELLOPTS"
            | "PROMPT_COMMAND"
            | "PS4"
            | "TMPDIR"
            | "LD_PRELOAD"
            | "LD_LIBRARY_PATH"
            | "LD_AUDIT"
            | "BASH_ENV"
            | "ENV"
    ) || name.starts_with("BASH_")
}
