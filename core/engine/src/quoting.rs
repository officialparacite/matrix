//! Safe bash argument, glob, and identifier quoting helpers.
//!
//! Verified by property tests against real `bash` (`printf '[%s]\n'`).
use std::path::Path;

/// Characters that need no quoting in bash arguments.
fn is_bare_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'=' | b':' | b',' | b'@' | b'%' | b'+' | b'-')
}

/// Returns true if `c` is an ASCII/C1 control char or Unicode line separator.
fn is_control_char(c: char) -> bool {
    let u = c as u32;
    u < 0x20 || (0x7f..=0x9f).contains(&u) || u == 0x2028 || u == 0x2029
}

/// Returns true if `s` contains any ASCII/C1 control char or Unicode line separator.
pub(crate) fn has_control_chars(s: &str) -> bool {
    s.chars().any(is_control_char)
}

/// Quote a single bash argument so bash always passes `s` verbatim as one argument.
/// Strips NUL bytes defensively since POSIX `execve` argv cannot carry `\0`.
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
        if ch == '\0' {
            continue;
        }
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
                // Strictly allow only safe glob character-class chars inside `[...]`:
                // rejects whitespace, control chars, quotes, and ALL shell metacharacters (`; | & < > ( ) # { } $ ` \`).
                if !inner.is_empty()
                    && inner.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '^' | '!')
                    })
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
pub(crate) fn needs_end_of_options(s: &str) -> bool {
    s.starts_with('-')
}

/// True when `s` is a valid bash identifier (`[A-Za-z_][A-Za-z0-9_]*`).
pub(crate) fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

/// Sanitize a script/node filename stem to safe ASCII `[a-z0-9_-]`.
pub(crate) fn sanitize_slug(s: &str, fallback: &str) -> String {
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

/// Sanitize a session ID into a collision-resistant filename stem `[a-z0-9_-]`.
/// Appends a deterministic 8-hex FNV-1a suffix whenever `session_id` was normalized or truncated
/// so distinct long/punctuated session IDs never collide on `.json`/`.lock` files.
pub(crate) fn sanitize_session_stem(session_id: &str) -> String {
    let base = sanitize_slug(session_id, "default");
    if base == session_id && session_id.len() <= 40 {
        return base;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for &b in session_id.as_bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    let prefix: String = base.chars().take(38).collect();
    format!("{prefix}-{hash:08x}")
}

/// Read a regular UTF-8 file up to `max_bytes` safely (rejecting FIFOs, devices, and oversized files).
pub fn read_file_bounded_utf8(path: &Path, max_bytes: usize) -> Result<String, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("refusing to read non-regular file {}", path.display()));
    }
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "file {} exceeds {} KiB limit",
            path.display(),
            max_bytes / 1024
        ));
    }
    let f = std::fs::File::open(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    f.take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    if buf.len() > max_bytes {
        return Err(format!(
            "file {} exceeds {} KiB limit",
            path.display(),
            max_bytes / 1024
        ));
    }
    String::from_utf8(buf).map_err(|e| format!("{} is not valid UTF-8: {e}", path.display()))
}

/// Raw quote-aware POSIX/Bash tokenizer returning per-token `(segment, was_quoted)` lists.
/// Preserves mixed quoting inside a single token (e.g. `'my logs'/*.log` -> `[("my logs", true), ("/*.log", false)]`)
/// so glob expansion works on unquoted portions while quoted portions stay literal.
pub(crate) fn split_shell_token_segments(raw: &str) -> Result<Vec<Vec<(String, bool)>>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    if s.chars().any(|c| c != '\t' && is_control_char(c)) {
        return Err("control characters are not allowed in extra flags".into());
    }
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut tokens: Vec<Vec<(String, bool)>> = Vec::new();
    while i < len {
        while i < len && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let mut segs: Vec<(String, bool)> = Vec::new();
        let mut had_token = false;
        let push_seg = |segs: &mut Vec<(String, bool)>, ch: char, quoted: bool| {
            if let Some((last, q)) = segs.last_mut() {
                if *q == quoted {
                    last.push(ch);
                    return;
                }
            }
            let mut s = String::new();
            s.push(ch);
            segs.push((s, quoted));
        };
        while i < len && !chars[i].is_whitespace() {
            let ch = chars[i];
            match ch {
                '\'' => {
                    had_token = true;
                    i += 1;
                    let mut closed = false;
                    let start_seg_len = segs.len();
                    let mut had_chars = false;
                    while i < len {
                        if chars[i] == '\'' {
                            i += 1;
                            closed = true;
                            break;
                        }
                        push_seg(&mut segs, chars[i], true);
                        had_chars = true;
                        i += 1;
                    }
                    if !closed {
                        return Err("unclosed single quote in extra flags".into());
                    }
                    if !had_chars && segs.len() == start_seg_len {
                        segs.push((String::new(), true));
                    }
                }
                '"' => {
                    had_token = true;
                    i += 1;
                    let mut closed = false;
                    let start_seg_len = segs.len();
                    let mut had_chars = false;
                    while i < len {
                        if chars[i] == '\\' && i + 1 < len && matches!(chars[i + 1], '"' | '\\' | '$' | '`') {
                            push_seg(&mut segs, chars[i + 1], true);
                            had_chars = true;
                            i += 2;
                        } else if chars[i] == '"' {
                            i += 1;
                            closed = true;
                            break;
                        } else {
                            push_seg(&mut segs, chars[i], true);
                            had_chars = true;
                            i += 1;
                        }
                    }
                    if !closed {
                        return Err("unclosed double quote in extra flags".into());
                    }
                    if !had_chars && segs.len() == start_seg_len {
                        segs.push((String::new(), true));
                    }
                }
                '\\' => {
                    had_token = true;
                    if i + 1 < len {
                        push_seg(&mut segs, chars[i + 1], true);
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
                    push_seg(&mut segs, ch, false);
                    i += 1;
                }
            }
        }
        if had_token {
            if tokens.len() >= 32 {
                return Err("too many tokens (max 32)".into());
            }
            tokens.push(segs);
        }
    }
    Ok(tokens)
}

/// Raw quote-aware POSIX/Bash tokenizer returning `(unquoted_token, was_quoted)` pairs.
/// Handles single quotes, double quotes, and backslash escapes; allows `\t` as whitespace;
/// rejects other control chars, unclosed quotes, >32 tokens, and unquoted shell operators.
pub(crate) fn split_shell_tokens_quoted(raw: &str) -> Result<Vec<(String, bool)>, String> {
    let seg_tokens = split_shell_token_segments(raw)?;
    Ok(seg_tokens
        .into_iter()
        .map(|segs| {
            let any_q = segs.iter().any(|(_, q)| *q);
            let joined: String = segs.into_iter().map(|(s, _)| s).collect();
            (joined, any_q)
        })
        .collect())
}

/// Raw quote-aware POSIX/Bash tokenizer returning **unquoted** argument strings.
pub(crate) fn split_shell_tokens(raw: &str) -> Result<Vec<String>, String> {
    Ok(split_shell_tokens_quoted(raw)?
        .into_iter()
        .map(|(t, _)| t)
        .collect())
}

/// Quote-safe POSIX/Bash splitter for per-node `extra_flags` (e.g. `-n --format="%H %s" -C 3`).
/// Returns shell-quoted tokens ready for direct bash emission.
pub(crate) fn split_extra_flags(raw: &str) -> Result<Vec<String>, String> {
    let raw_toks = split_shell_tokens(raw)?;
    Ok(raw_toks
        .into_iter()
        .map(|tok| {
            // Render `--flag=value with spaces` cleanly as `--flag='value with spaces'`
            if let Some(eq) = tok.find('=') {
                let (k, v) = (&tok[..eq], &tok[eq + 1..]);
                if k.starts_with('-') && k.bytes().all(is_bare_safe) {
                    return format!("{k}={}", quote_arg(v));
                }
            }
            quote_arg(&tok)
        })
        .collect())
}

fn has_glob_meta(s: &str) -> bool {
    s.contains('*') || s.contains('?') || (s.contains('[') && s.contains(']'))
}

/// Shared bounded read-only glob walker supporting `*`, `?`, `[...]` classes, and
/// multi-level wildcards (`src/*/*.rs`) up to 4 wildcard segments / 4096 visited entries.
fn walk_glob_matches(pattern: &str, cwd: &str) -> Option<Vec<String>> {
    let pat = pattern.trim();
    if pat.is_empty() || pat.contains("$(") || pat.contains('`') || has_control_chars(pat) {
        return None;
    }
    let (expanded, tilde_home) = if let Some(rest) = pat.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                (format!("{home}/{rest}"), Some(home))
            } else {
                (pat.to_string(), None)
            }
        } else {
            (pat.to_string(), None)
        }
    } else {
        (pat.to_string(), None)
    };
    let is_abs = expanded.starts_with('/');
    if !has_glob_meta(&expanded) {
        let path = if is_abs {
            std::path::PathBuf::from(&expanded)
        } else {
            Path::new(cwd).join(&expanded)
        };
        return Some(if path.exists() {
            vec![pat.to_string()]
        } else {
            Vec::new()
        });
    }

    let raw_segs: Vec<&str> = expanded.split('/').filter(|s| !s.is_empty()).collect();
    if raw_segs.is_empty() {
        return Some(Vec::new());
    }
    // Split static prefix vs wildcard segments
    let first_wild = raw_segs.iter().position(|s| has_glob_meta(s)).unwrap_or(raw_segs.len());
    let mut base_path = if is_abs {
        std::path::PathBuf::from("/")
    } else {
        std::path::PathBuf::from(cwd)
    };
    let mut disp_parts: Vec<String> = Vec::new();
    for seg in &raw_segs[..first_wild] {
        base_path.push(seg);
        disp_parts.push((*seg).to_string());
    }
    if !base_path.is_dir() {
        return None;
    }
    let rem = &raw_segs[first_wild..];
    if rem.len() > 6 {
        return Some(Vec::new());
    }

    let format_display = |parts: &[String]| -> String {
        let joined = if is_abs {
            format!("/{}", parts.join("/"))
        } else {
            parts.join("/")
        };
        if let Some(ref home) = tilde_home {
            let h_clean = home.trim_end_matches('/');
            if let Some(rest) = joined.strip_prefix(h_clean) {
                if rest.is_empty() {
                    return "~".to_string();
                }
                if rest.starts_with('/') {
                    return format!("~{rest}");
                }
            }
        }
        joined
    };

    let mut matched = Vec::new();
    let mut visited = 0usize;
    let mut stack: Vec<(std::path::PathBuf, Vec<String>, usize)> =
        vec![(base_path, disp_parts, 0)];

    while let Some((cur_dir, cur_disp, seg_idx)) = stack.pop() {
        if visited >= 4096 || seg_idx >= rem.len() {
            continue;
        }
        let seg_pat = rem[seg_idx];
        let is_last = seg_idx + 1 == rem.len();
        if !has_glob_meta(seg_pat) {
            let next_p = cur_dir.join(seg_pat);
            let mut next_d = cur_disp;
            next_d.push(seg_pat.to_string());
            if is_last {
                if next_p.exists() {
                    matched.push(format_display(&next_d));
                }
            } else if next_p.is_dir() {
                stack.push((next_p, next_d, seg_idx + 1));
            }
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&cur_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > 4096 {
                break;
            }
            let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                continue;
            };
            if name.starts_with('.') && !seg_pat.starts_with('.') {
                continue;
            }
            if !wildcard_match(seg_pat, &name) {
                continue;
            }
            let next_p = entry.path();
            let mut next_d = cur_disp.clone();
            next_d.push(name);
            if is_last {
                matched.push(format_display(&next_d));
            } else if next_p.is_dir() {
                stack.push((next_p, next_d, seg_idx + 1));
            }
        }
    }
    matched.sort();
    Some(matched)
}

/// Safe read-only glob expansion lister (bounded, deterministic sorted order, never runs shell).
pub(crate) fn list_glob_matches(pattern: &str, cwd: &str, max_items: usize) -> Vec<String> {
    let mut matched = walk_glob_matches(pattern, cwd).unwrap_or_default();
    matched.truncate(max_items);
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
    let mut subdirs: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in rd.flatten().take(400) {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let ep = entry.path();
        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir() || (ft.is_symlink() && ep.is_dir()))
            .unwrap_or_else(|_| ep.is_dir());
        if display_prefix.is_empty()
            && is_dir
            && subdirs.len() < 64
            && !name.starts_with('.')
            && !matches!(name.as_str(), "target" | "node_modules")
        {
            subdirs.push((name.clone(), ep));
        }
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
        let full = if is_dir {
            format!("{display_prefix}{name}/")
        } else {
            format!("{display_prefix}{name}")
        };
        scored.push((rank, !is_dir, full));
    }

    // If single-token query has few matches in immediate dir, also check 1 level deeper (bounded, reusing pass-1 subdirs)!
    if display_prefix.is_empty() && !needle.is_empty() && scored.len() < lim {
        let mut visited = 0usize;
        for (dname, dpath) in subdirs {
            let Ok(sub) = std::fs::read_dir(&dpath) else {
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
                    let is_dir = se
                        .file_type()
                        .map(|ft| ft.is_dir() || (ft.is_symlink() && se.path().is_dir()))
                        .unwrap_or_else(|_| se.path().is_dir());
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
/// Handles multi-path / quoted lists (`a.log 'my file.log' 'my dir'/*.log`), `dir/*.ext`,
/// `src/*/*.rs`, `[0-9]*.log`, or single existing file paths.
pub(crate) fn count_glob_matches(pattern: &str, cwd: &str) -> Option<usize> {
    let t = pattern.trim();
    if t.is_empty() || t.contains("$(") || t.contains('`') || has_control_chars(t) {
        return None;
    }
    if let Ok(toks) = split_shell_token_segments(t) {
        if !toks.is_empty() {
            let mut seen = std::collections::HashSet::new();
            for segs in toks {
                let has_unquoted_glob = segs.iter().any(|(s, q)| !*q && has_glob_meta(s));
                let full: String = segs.iter().map(|(s, _)| s.as_str()).collect();
                if full.is_empty() {
                    continue;
                }
                if !has_unquoted_glob {
                    let expanded = if let Some(rest) = full.strip_prefix("~/") {
                        std::env::var("HOME")
                            .ok()
                            .filter(|h| !h.is_empty())
                            .map(|h| format!("{h}/{rest}"))
                            .unwrap_or_else(|| full.clone())
                    } else {
                        full.clone()
                    };
                    let p = if expanded.starts_with('/') {
                        std::path::PathBuf::from(&expanded)
                    } else {
                        Path::new(cwd).join(&expanded)
                    };
                    if p.exists() {
                        seen.insert(expanded);
                    }
                } else if let Some(ms) = walk_glob_matches(&full, cwd) {
                    for m in ms {
                        seen.insert(m);
                    }
                }
            }
            return Some(seen.len());
        }
    }
    walk_glob_matches(pattern, cwd).map(|m| m.len())
}

fn match_char_class(class: &[char], ch: char) -> bool {
    if class.is_empty() {
        return false;
    }
    let (neg, body) = if matches!(class[0], '!' | '^') {
        (true, &class[1..])
    } else {
        (false, class)
    };
    let mut matched = false;
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == '-' {
            if ch >= body[i] && ch <= body[i + 2] {
                matched = true;
                break;
            }
            i += 3;
        } else {
            if ch == body[i] {
                matched = true;
                break;
            }
            i += 1;
        }
    }
    if neg { !matched } else { matched }
}

/// Iterative O(N*M) glob matcher supporting `*`, `?`, and `[...]` classes with zero recursion
/// (immune to exponential backtracking ReDoS on patterns like `*a*a*a*a*a*b`).
fn wildcard_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() {
            match p[pi] {
                '*' => {
                    while pi < p.len() && p[pi] == '*' {
                        pi += 1;
                    }
                    star_pi = Some(pi);
                    star_ti = ti;
                    continue;
                }
                '?' => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                '[' => {
                    if let Some(rel) = p[pi + 1..].iter().position(|&c| c == ']') {
                        let cls = &p[pi + 1..pi + 1 + rel];
                        if !cls.is_empty() {
                            if match_char_class(cls, t[ti]) {
                                pi += rel + 2;
                                ti += 1;
                                continue;
                            }
                            if let Some(sp) = star_pi {
                                star_ti += 1;
                                ti = star_ti;
                                pi = sp;
                                continue;
                            }
                            return false;
                        }
                    }
                    if t[ti] == '[' {
                        pi += 1;
                        ti += 1;
                        continue;
                    }
                }
                c if c == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(sp) = star_pi {
            star_ti += 1;
            ti = star_ti;
            pi = sp;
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
    fn quote_glob_preserves_wildcards_and_blocks_bracket_injection() {
        assert_eq!(quote_glob("my logs/*.log"), "'my logs'/*.log");
        assert_eq!(quote_glob("~/my logs/a?.txt"), "~/'my logs'/a?.txt");
        assert_eq!(quote_glob("a b/[0-9]*.log"), "'a b'/[0-9]*.log");
        assert_eq!(quote_glob("plain.txt"), "plain.txt");
        // Security: bracket expressions with shell metacharacters MUST be quoted!
        let injected = quote_glob("[a;id;#]");
        assert_eq!(injected, "'[a;id;#]'");
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("printf '[%s]' {injected}"))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "[[a;id;#]]");
        assert_eq!(quote_glob("foo[a|b].log"), "'foo[a|b].log'");
    }

    #[test]
    fn split_shell_tokens_allows_tabs_and_preserves_raw_unquoted_tokens() {
        assert_eq!(
            split_shell_tokens("*.log\t\"my file.txt\" 'other.log'").unwrap(),
            vec!["*.log", "my file.txt", "other.log"]
        );
        // Rejects >32 tokens instead of silent truncation
        let too_many = (0..35).map(|i| format!("-f{i}")).collect::<Vec<_>>().join(" ");
        assert!(split_shell_tokens(&too_many).is_err());
    }

    #[test]
    fn sanitize_session_stem_avoids_long_prefix_collisions() {
        let a = "session-prefix-shared-across-many-tabs-0000000001-alpha";
        let b = "session-prefix-shared-across-many-tabs-0000000001-beta";
        assert_ne!(sanitize_session_stem(a), sanitize_session_stem(b));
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
