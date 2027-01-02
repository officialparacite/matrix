//! `run.sh` parsing (`# matrix: inline` vs subshell script) and bash argument/env rendering helpers.
use super::ControlSpec;
use crate::quoting::{
    is_valid_ident, quote_arg, quote_glob, sanitize_slug, split_extra_flags, split_shell_tokens,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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
        let tmpl = code_lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect::<Vec<_>>()
            .join(" ");
        let mut normalized = String::with_capacity(tmpl.len());
        let bytes = tmpl.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(rel_close) = tmpl[i + 2..].find('}') {
                    let inner = &tmpl[i + 2..i + 2 + rel_close];
                    // Only rewrite `${IDENT}` -> `{IDENT}` for declared control fields; preserve `${HOME}`, `${PWD}`, etc.!
                    if is_valid_ident(inner) && declared_fields.contains(inner) {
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
        return RunShParsed::Inline {
            template: if normalized.is_empty() { "true".into() } else { normalized },
            end_of_options: eoo,
        };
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


pub(super) fn quote_glob_list(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "''".to_string();
    }
    let var_inner = t
        .trim_matches('"')
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| t.trim_matches('"').strip_prefix('$'));
    if let Some(v) = var_inner {
        if is_valid_ident(v) || (v.len() == 1 && v.as_bytes()[0].is_ascii_digit()) {
            return format!("\"${v}\"");
        }
    }
    // Use raw UNQUOTED tokenization so each token is passed once to `quote_glob` (never double-quoted!).
    // If the user explicitly quoted paths or entered whitespace-separated tokens, split cleanly;
    // keep a single unquoted existing path with spaces intact.
    let has_explicit_quotes = t.contains('\'') || t.contains('"');
    if (has_explicit_quotes || t.contains(' ')) && (has_explicit_quotes || !Path::new(t).exists()) {
        if let Ok(toks) = split_shell_tokens(t) {
            if toks.len() > 1 || (toks.len() == 1 && has_explicit_quotes) {
                return toks.iter().map(|tok| quote_glob(tok)).collect::<Vec<_>>().join(" ");
            }
        }
    }
    quote_glob(t)
}

pub(super) fn indent_multiline(body: &str) -> String {
    if body.contains("<<") {
        return body.to_string();
    }
    body.lines()
        .map(|l| if l.trim().is_empty() { String::new() } else { format!("  {l}") })
        .collect::<Vec<_>>()
        .join("\n")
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
    if let Some(sp) = trimmed.find(char::is_whitespace) {
        format!("{} {extra}{}", &trimmed[..sp], &trimmed[sp..])
    } else {
        format!("{trimmed} {extra}")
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
            let on = fields.get(&c.field).and_then(|v| v.as_bool()).unwrap_or(false);
            if on {
                quote_arg(c.flag.as_deref().unwrap_or("1"))
            } else {
                "''".to_string()
            }
        }
        "stepper" => {
            let def = c.default.as_ref().and_then(|v| v.as_i64()).unwrap_or(1);
            let n = fields.get(&c.field).and_then(|v| v.as_i64()).unwrap_or(def);
            let n = n.clamp(c.min.unwrap_or(i64::MIN), c.max.unwrap_or(i64::MAX));
            n.to_string()
        }
        "select" => {
            let raw = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
            let chosen = if c.options.iter().any(|o| o == raw) {
                raw
            } else {
                c.options.first().map(|s| s.as_str()).unwrap_or(raw)
            };
            quote_arg(chosen)
        }
        _ => quote_arg(fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("")),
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
            | "LD_PRELOAD"
            | "LD_LIBRARY_PATH"
            | "BASH_ENV"
            | "ENV"
    ) || name.starts_with("BASH_")
}
