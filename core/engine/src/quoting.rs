//! Safe bash argument, glob, and identifier quoting helpers.
//!
//! Verified by property tests against real `bash` (`printf '[%s]\n'`).
use std::path::Path;

/// Characters that need no quoting in bash arguments.
fn is_bare_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'=' | b':' | b',' | b'@' | b'%' | b'+' | b'-')
}

/// Returns true if `s` contains any ASCII/C1 control char or Unicode line separator.
pub fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        u < 0x20 || (0x7f..=0x9f).contains(&u) || u == 0x2028 || u == 0x2029
    })
}

/// Quote a single bash argument so bash always passes `s` verbatim as one argument.
pub fn quote_arg(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    if s.bytes().all(is_bare_safe) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Quote a path/glob field: keeps leading `~/`, `/` separators, and wildcard runs (`*`, `?`, `[...]`)
/// bare so bash still expands them, while single-quoting spaces & metacharacters in each segment.
/// Example: `my logs/*.log` -> `'my logs'/*.log`
pub fn quote_glob(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let mut rest = s;
    let mut out = String::with_capacity(s.len() + 4);
    if let Some(after) = rest.strip_prefix("~/") {
        out.push_str("~/");
        rest = after;
    }
    for (idx, part) in rest.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        if !part.is_empty() {
            quote_glob_component(part, &mut out);
        }
    }
    if out.is_empty() {
        "''".to_string()
    } else {
        out
    }
}

fn quote_glob_component(part: &str, out: &mut String) {
    let bytes = part.as_bytes();
    let mut i = 0;
    let mut seg_start = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'*' || b == b'?' {
            if i > seg_start {
                out.push_str(&quote_arg(&part[seg_start..i]));
            }
            out.push(b as char);
            i += 1;
            seg_start = i;
        } else if b == b'[' {
            if let Some(rel_close) = part[i + 1..].find(']') {
                let close = i + 1 + rel_close;
                let inner = &part[i + 1..close];
                // Only treat as glob bracket if free of whitespace/quotes/control chars
                if !inner.is_empty()
                    && !inner
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '$' | '`' | '\\'))
                {
                    if i > seg_start {
                        out.push_str(&quote_arg(&part[seg_start..i]));
                    }
                    out.push_str(&part[i..=close]);
                    i = close + 1;
                    seg_start = i;
                    continue;
                }
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    if seg_start < bytes.len() {
        out.push_str(&quote_arg(&part[seg_start..]));
    }
}

/// True when an argument starts with `-` and needs `--` before it.
pub fn needs_end_of_options(s: &str) -> bool {
    s.starts_with('-')
}

/// True when `s` is a valid bash identifier (`[A-Za-z_][A-Za-z0-9_]*`).
pub fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

/// Sanitize a script/node filename stem to safe ASCII `[a-z0-9_-]`.
pub fn sanitize_slug(s: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        let low = ch.to_ascii_lowercase();
        if low.is_ascii_alphanumeric() || low == '-' || low == '_' {
            out.push(low);
        } else if (low.is_whitespace() || low == '.' || low == '/') && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

/// Quote-safe POSIX/Bash splitter for per-node `extra_flags` (e.g. `-n --format="%H %s" -C 3`).
/// Handles single quotes, double quotes, and backslash escapes; rejects control chars,
/// unclosed quotes, and unquoted shell operators (`; | & > < ` $()`).
pub fn split_extra_flags(raw: &str) -> Result<Vec<String>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    if has_control_chars(s) {
        return Err("control characters are not allowed in extra flags".into());
    }
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut tokens: Vec<String> = Vec::new();
    while i < len {
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let mut tok = String::new();
        let mut had_token = false;
        while i < len && !chars[i].is_whitespace() {
            let ch = chars[i];
            match ch {
                '\'' => {
                    had_token = true;
                    i += 1;
                    let mut closed = false;
                    while i < len {
                        if chars[i] == '\'' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        tok.push(chars[i]);
                        i += 1;
                    }
                    if !closed {
                        return Err("unclosed single quote in extra flags".into());
                    }
                }
                '"' => {
                    had_token = true;
                    i += 1;
                    let mut closed = false;
                    while i < len {
                        if chars[i] == '\\' && i + 1 < len && matches!(chars[i + 1], '"' | '\\' | '$' | '`') {
                            tok.push(chars[i + 1]);
                            i += 2;
                        } else if chars[i] == '"' {
                            i += 1;
                            closed = true;
                            break;
                        } else {
                            tok.push(chars[i]);
                            i += 1;
                        }
                    }
                    if !closed {
                        return Err("unclosed double quote in extra flags".into());
                    }
                }
                '\\' => {
                    had_token = true;
                    if i + 1 < len {
                        tok.push(chars[i + 1]);
                        i += 2;
                    } else {
                        return Err("trailing backslash in extra flags".into());
                    }
                }
                ';' | '|' | '&' | '>' | '<' | '`' => {
                    return Err(format!("shell operator '{ch}' is not allowed in extra flags"));
                }
                '$' if i + 1 < len && chars[i + 1] == '(' => {
                    return Err("command substitution '$(' is not allowed in extra flags".into());
                }
                _ => {
                    had_token = true;
                    tok.push(ch);
                    i += 1;
                }
            }
        }
        if had_token {
            // Render `--flag=value with spaces` cleanly as `--flag='value with spaces'`
            let formatted = if let Some(eq) = tok.find('=') {
                let (k, v) = (&tok[..eq], &tok[eq + 1..]);
                if k.starts_with('-') && k.bytes().all(is_bare_safe) {
                    format!("{k}={}", quote_arg(v))
                } else {
                    quote_arg(&tok)
                }
            } else {
                quote_arg(&tok)
            };
            tokens.push(formatted);
        }
        if tokens.len() >= 32 {
            break;
        }
    }
    Ok(tokens)
}

/// Safe read-only glob expansion lister (bounded, never runs shell) for dry-run previews.
pub fn list_glob_matches(pattern: &str, cwd: &str, max_items: usize) -> Vec<String> {
    let pat = pattern.trim();
    if pat.is_empty() || pat.contains("$(") || pat.contains('`') || has_control_chars(pat) {
        return Vec::new();
    }
    let expanded = if let Some(rest) = pat.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            format!("{home}/{rest}")
        } else {
            pat.to_string()
        }
    } else {
        pat.to_string()
    };
    let path = if Path::new(&expanded).is_absolute() {
        std::path::PathBuf::from(&expanded)
    } else {
        Path::new(cwd).join(&expanded)
    };
    if !expanded.contains('*') && !expanded.contains('?') {
        return if path.exists() {
            vec![pat.to_string()]
        } else {
            Vec::new()
        };
    }
    let Some(parent) = path.parent() else {
        return Vec::new();
    };
    let Some(file_pat) = path.file_name().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let dir_prefix = Path::new(pat)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("");
    let mut matched = Vec::new();
    for entry in entries.flatten().take(4096) {
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with('.') && !file_pat.starts_with('.') {
                continue;
            }
            if wildcard_match(file_pat, name) {
                let display = if dir_prefix.is_empty() {
                    name.to_string()
                } else {
                    format!("{dir_prefix}/{name}")
                };
                matched.push(display);
                if matched.len() >= max_items {
                    break;
                }
            }
        }
    }
    matched.sort();
    matched
}

/// Fast bounded filesystem path suggester for `file-input` / `glob-input` nodes (`cat`, etc.).
/// Walks at most 400 entries (skipping `.git`, `target`, `node_modules`), ranking directories
/// and prefix matches first. Never executes shell commands.
pub fn suggest_paths(cwd: &str, query: &str, limit: usize) -> Vec<crate::protocol::PathHint> {
    let lim = limit.clamp(1, 32);
    let q = query.trim();
    if has_control_chars(q) {
        return Vec::new();
    }
    let home = std::env::var("HOME").ok();
    let (base_dir, display_prefix, needle, show_hidden) = if let Some(slash) = q.rfind('/') {
        let dir_part = &q[..=slash];
        let leaf = &q[slash + 1..];
        let resolved = if let Some(rest) = dir_part.strip_prefix("~/") {
            match &home {
                Some(h) => std::path::PathBuf::from(format!("{h}/{rest}")),
                None => std::path::PathBuf::from(dir_part),
            }
        } else if dir_part.starts_with('/') {
            std::path::PathBuf::from(dir_part)
        } else {
            Path::new(cwd).join(dir_part)
        };
        (resolved, dir_part.to_string(), leaf.to_ascii_lowercase(), leaf.starts_with('.'))
    } else if q == "~" {
        match &home {
            Some(h) => (std::path::PathBuf::from(h), "~/".to_string(), String::new(), false),
            None => (std::path::PathBuf::from(cwd), String::new(), String::new(), false),
        }
    } else {
        (
            std::path::PathBuf::from(cwd),
            String::new(),
            q.to_ascii_lowercase(),
            q.starts_with('.'),
        )
    };

    let Ok(rd) = std::fs::read_dir(&base_dir) else {
        return Vec::new();
    };
    let mut scored: Vec<(u8, bool, String)> = Vec::new();
    for entry in rd.flatten().take(400) {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if name.starts_with('.') && !show_hidden {
            continue;
        }
        if matches!(name.as_str(), ".git" | "target" | "node_modules") && needle.is_empty() {
            continue;
        }
        let low = name.to_ascii_lowercase();
        let rank = if needle.is_empty() {
            1
        } else if low.starts_with(&needle) {
            0
        } else if low.contains(&needle) {
            2
        } else if is_subseq(&needle, &low) {
            3
        } else {
            continue;
        };
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let full = if is_dir {
            format!("{display_prefix}{name}/")
        } else {
            format!("{display_prefix}{name}")
        };
        scored.push((rank, !is_dir, full));
    }

    // If single-token query has few matches in immediate dir, also check 1 level deeper (bounded)!
    if display_prefix.is_empty() && !needle.is_empty() && scored.len() < lim {
        if let Ok(rd2) = std::fs::read_dir(&base_dir) {
            let mut visited = 0usize;
            for entry in rd2.flatten().take(64) {
                if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let Some(dname) = entry.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                if dname.starts_with('.') || matches!(dname.as_str(), "target" | "node_modules") {
                    continue;
                }
                let Ok(sub) = std::fs::read_dir(entry.path()) else {
                    continue;
                };
                for se in sub.flatten().take(80) {
                    visited += 1;
                    if visited > 320 {
                        break;
                    }
                    let Some(sname) = se.file_name().to_str().map(|s| s.to_string()) else {
                        continue;
                    };
                    if sname.starts_with('.') && !show_hidden {
                        continue;
                    }
                    let rel = format!("{dname}/{sname}");
                    let low = rel.to_ascii_lowercase();
                    if low.contains(&needle) || is_subseq(&needle, &low) {
                        let is_dir = se.file_type().map(|t| t.is_dir()).unwrap_or(false);
                        scored.push((
                            if low.contains(&needle) { 4 } else { 5 },
                            !is_dir,
                            if is_dir { format!("{rel}/") } else { rel },
                        ));
                    }
                }
                if visited > 320 {
                    break;
                }
            }
        }
    }

    scored.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    scored
        .into_iter()
        .take(lim)
        .map(|(_, not_dir, path)| crate::protocol::PathHint {
            path,
            is_dir: !not_dir,
        })
        .collect()
}

fn is_subseq(needle: &str, hay: &str) -> bool {
    let mut hi = hay.chars();
    for nc in needle.chars() {
        if !hi.any(|c| c == nc) {
            return false;
        }
    }
    true
}

/// Simple safe glob expansion counter (never runs shell / `$(...)`) for Read/For-each badges.
/// Handles common `dir/*.ext`, `*.ext`, or single existing file paths.
pub fn count_glob_matches(pattern: &str, cwd: &str) -> Option<usize> {
    let pat = pattern.trim();
    if pat.is_empty() || pat.contains("$(") || pat.contains('`') || has_control_chars(pat) {
        return None;
    }
    let expanded = if let Some(rest) = pat.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            format!("{home}/{rest}")
        } else {
            pat.to_string()
        }
    } else {
        pat.to_string()
    };
    let path = if Path::new(&expanded).is_absolute() {
        std::path::PathBuf::from(&expanded)
    } else {
        Path::new(cwd).join(&expanded)
    };
    if !expanded.contains('*') && !expanded.contains('?') {
        return Some(if path.exists() { 1 } else { 0 });
    }
    let parent = path.parent()?;
    let file_pat = path.file_name()?.to_str()?;
    let entries = std::fs::read_dir(parent).ok()?;
    let mut count = 0usize;
    for entry in entries.flatten().take(4096) {
        if let Some(name) = entry.file_name().to_str() {
            if name.starts_with('.') && !file_pat.starts_with('.') {
                continue;
            }
            if wildcard_match(file_pat, name) {
                count += 1;
            }
        }
    }
    Some(count)
}

fn wildcard_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star_p, mut star_t) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn quote_arg_basics_and_real_bash_roundtrip() {
        let cases = [
            "",
            "simple",
            "my logs",
            "it's a 'quoted' test",
            "-n",
            "*.log",
            "$HOME $(whoami) `id`",
            "line1\nline2",
            "unicode 🚀 café",
            "   trailing spaces   ",
        ];
        for s in cases {
            let q = quote_arg(s);
            let script = format!("printf -- '[%s]' {q}");
            let out = Command::new("bash").arg("-c").arg(&script).output().expect("bash");
            assert!(out.status.success(), "bash failed for {s:?}: {script}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), format!("[{s}]"));
        }
    }

    #[test]
    fn quote_glob_preserves_wildcards_and_tilde() {
        assert_eq!(quote_glob("my logs/*.log"), "'my logs'/*.log");
        assert_eq!(quote_glob("~/my logs/a?.txt"), "~/'my logs'/a?.txt");
        assert_eq!(quote_glob("a b/[0-9]*.log"), "'a b'/[0-9]*.log");
        assert_eq!(quote_glob("plain.txt"), "plain.txt");
    }

    #[test]
    fn control_chars_rejected() {
        assert!(has_control_chars("foo\nbar"));
        assert!(has_control_chars("foo\x1bbar"));
        assert!(has_control_chars("foo\u{2028}bar"));
        assert!(!has_control_chars("my logs/*.log"));
    }

    #[test]
    fn split_extra_flags_preserves_quoted_spaces_and_blocks_operators() {
        assert_eq!(
            split_extra_flags("-n -C 3 --color=never").unwrap(),
            vec!["-n", "-C", "3", "--color=never"]
        );
        assert_eq!(
            split_extra_flags("--format=\"%H %s\" -e 'foo bar'").unwrap(),
            vec!["--format='%H %s'", "-e", "'foo bar'"]
        );
        assert!(split_extra_flags("--bad 'unclosed").is_err());
        assert!(split_extra_flags("-n; rm -rf /").is_err());
        assert!(split_extra_flags("-n | cat").is_err());
        assert!(split_extra_flags("$(whoami)").is_err());
        // Verify real bash receives exact 2 argv items for `--format='%H %s'` and `'foo bar'`!
        let joined = split_extra_flags("--format=\"%H %s\" 'foo bar'").unwrap().join(" ");
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("printf '[%s]\\n' {joined}"))
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "[--format=%H %s]\n[foo bar]\n"
        );
    }
}
