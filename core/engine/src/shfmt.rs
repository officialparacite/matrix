//! `shfmt v3.14.x` JSON AST bridge and bidirectional `Code -> Graph` parser.
//!
//! Recognizes:
//!   - Pipelines (`|`), logical triggers (`&&`, `||`)
//!   - Scalar argument substitutions (`"$(cmd)"`) & variable fan-out (`_vN=$(cmd); ... "$_vN"`)
//!   - Canonical deterministic stream fan-out subshells (`( _m1=$(mktemp); trap ... )`)
//!   - Factory & user KDL `read` rules + inline custom node templates
//!   - Lossless `Command` / `Script` fallback for anything unrecognized
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::nodes::NodeRegistry;
use crate::protocol::{PortKind, WireRole};
use crate::quoting::quote_arg;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SHFMT_TIMEOUT_MS: u64 = 5000;
const MAX_SHFMT_JSON_BYTES: u64 = 4 * 1024 * 1024;

/// Check `shfmt --version` is installed and reports v3.x.
pub fn shfmt_version() -> Result<String, String> {
    let out = Command::new("shfmt")
        .arg("--version")
        .output()
        .map_err(|e| format!("shfmt not found on PATH: {e}"))?;
    if !out.status.success() {
        return Err("shfmt --version exited non-zero".to_string());
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !ver.starts_with("v3.") {
        return Err(format!("expected shfmt v3.x, found {ver}"));
    }
    Ok(ver)
}

/// Run `shfmt -ln bash --to-json` on `src` and return the parsed JSON AST.
/// Feeds stdin on a worker thread and drains stdout/stderr concurrently with a bounded timeout
/// so scripts >64 KiB can never deadlock the pipe buffers.
pub fn parse_to_json(src: &str) -> Result<Value, String> {
    let mut child = unsafe {
        Command::new("shfmt")
            .args(["-ln", "bash", "--to-json"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            })
            .spawn()
            .map_err(|e| format!("failed to launch shfmt: {e}"))?
    };
    let pid = child.id() as i32;
    let src_bytes = src.as_bytes().to_vec();
    let in_h = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&src_bytes);
        })
    });
    let out_h = child.stdout.take().map(|mut o| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut o).take(MAX_SHFMT_JSON_BYTES + 1).read_to_end(&mut buf);
            buf
        })
    });
    let err_h = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = (&mut e).take(64 * 1024).read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + Duration::from_millis(SHFMT_TIMEOUT_MS);
    let mut poll_us: u64 = 500;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    if let Some(h) = in_h {
                        let _ = h.join();
                    }
                    if let Some(h) = out_h {
                        let _ = h.join();
                    }
                    if let Some(h) = err_h {
                        let _ = h.join();
                    }
                    return Err("shfmt timed out".to_string());
                }
                std::thread::sleep(Duration::from_micros(poll_us));
                poll_us = (poll_us * 2).min(5_000);
            }
            Err(e) => {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                let _ = child.wait();
                if let Some(h) = in_h {
                    let _ = h.join();
                }
                if let Some(h) = out_h {
                    let _ = h.join();
                }
                if let Some(h) = err_h {
                    let _ = h.join();
                }
                return Err(format!("shfmt wait failed: {e}"));
            }
        }
    };
    if let Some(h) = in_h {
        let _ = h.join();
    }
    let stdout = out_h.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err_h.and_then(|h| h.join().ok()).unwrap_or_default();
    if stdout.len() as u64 > MAX_SHFMT_JSON_BYTES {
        return Err("script AST exceeds 4 MiB limit".to_string());
    }
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if err.is_empty() {
            "bash syntax error".to_string()
        } else {
            err
        });
    }
    serde_json::from_slice(&stdout).map_err(|e| format!("invalid shfmt JSON: {e}"))
}

/// Validate bash syntax using `shfmt`.
pub fn check_bash_syntax(src: &str) -> Result<(), String> {
    parse_to_json(src).map(|_| ())
}

fn max_end_offset(node: &Value, cur: usize) -> usize {
    let mut best = cur;
    match node {
        Value::Object(map) => {
            // Skip `Semicolon` and `Comments` so Law-1 local span patches never swallow `;` or `# comments`!
            let is_stmt = map.contains_key("Position")
                && (map.contains_key("Cmd") || map.contains_key("Redirs"));
            if !is_stmt {
                if let Some(end_off) = map.get("End").and_then(|e| e.get("Offset")).and_then(|o| o.as_u64()) {
                    best = best.max(end_off as usize);
                }
            }
            for (k, v) in map {
                if k != "Pos" && k != "End" && k != "Comments" && k != "Semicolon" {
                    best = max_end_offset(v, best);
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                best = max_end_offset(v, best);
            }
        }
        _ => {}
    }
    best
}

fn span_of(node: &Value) -> Option<(usize, usize)> {
    let start = node.get("Pos")?.get("Offset")?.as_u64()? as usize;
    let base_end = node.get("End")?.get("Offset")?.as_u64()? as usize;
    let is_stmt = node.get("Position").is_some()
        && (node.get("Cmd").is_some() || node.get("Redirs").is_some());
    let is_bg = node.get("Background").and_then(|v| v.as_bool()) == Some(true);
    let semi_off = node
        .get("Semicolon")
        .and_then(|s| s.get("Offset"))
        .and_then(|o| o.as_u64())
        .map(|o| o as usize)
        .filter(|&o| o >= start);
    let mut end = if is_bg {
        // Keep trailing `&` (which shfmt stores in `Semicolon`) intact on background jobs!
        max_end_offset(node, base_end)
    } else if is_stmt {
        // Compute Stmt end from Cmd + Redirs (excluding Semicolon and trailing Comments).
        let child_end = max_end_offset(node, start);
        if child_end > start {
            child_end
        } else {
            base_end
        }
    } else {
        max_end_offset(node, base_end)
    };
    if !is_bg {
        if let Some(so) = semi_off {
            // Do not truncate heredoc bodies that extend past an inline `;` (`cat <<EOF; echo x\n...\nEOF`).
            if !(stmt_has_heredoc(node) && end > so) {
                end = end.min(so);
            }
        }
    }
    if start <= end {
        Some((start, end))
    } else {
        None
    }
}

fn slice_span<'a>(src: &'a str, node: &Value) -> &'a str {
    if let Some((s, e)) = span_of(node) {
        if e <= src.len() && src.is_char_boundary(s) && src.is_char_boundary(e) {
            return &src[s..e];
        }
    }
    ""
}

fn unescape_posix_lit(raw: &str, in_double_quotes: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if !in_double_quotes || matches!(next, '"' | '\\' | '$' | '`' | '\n') {
                    chars.next();
                    if next != '\n' {
                        out.push(next);
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

/// Extract plain unquoted text of a shfmt `Word`, or `None` if it contains dynamic parts
/// (such as `$(...)`, `$var`, `$'...'` ANSI-C strings, or `$"..."` locale strings).
fn word_literal(word: &Value) -> Option<String> {
    let parts = word.get("Parts")?.as_array()?;
    let mut out = String::new();
    for p in parts {
        match p.get("Type")?.as_str()? {
            "Lit" => {
                out.push_str(&unescape_posix_lit(p.get("Value")?.as_str()?, false));
            }
            "SglQuoted" => {
                // Reject `$'...'` ANSI-C strings so `\n`/`\t` escapes stay verbatim in `command`
                if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                    return None;
                }
                out.push_str(p.get("Value")?.as_str()?);
            }
            "DblQuoted" => {
                if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                    return None;
                }
                for inner in p.get("Parts")?.as_array()? {
                    if inner.get("Type").and_then(|t| t.as_str()) == Some("Lit") {
                        out.push_str(&unescape_posix_lit(inner.get("Value")?.as_str()?, true));
                    } else {
                        return None;
                    }
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// If `word` is `"$(...)"` or `$(...)` (excluding `$"..."` and backticks), return its parsed `Stmts` slice
/// so callers can walk the existing JSON AST directly with zero redundant `shfmt` forks!
fn word_cmd_subst_stmts(word: &Value) -> Option<&[Value]> {
    let parts = word.get("Parts")?.as_array()?;
    if parts.len() != 1 {
        return None;
    }
    let p = &parts[0];
    let cs = match p.get("Type")?.as_str()? {
        "CmdSubst" => p,
        "DblQuoted" => {
            if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                return None;
            }
            let inner = p.get("Parts")?.as_array()?;
            if inner.len() == 1 && inner[0].get("Type").and_then(|t| t.as_str()) == Some("CmdSubst") {
                &inner[0]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if cs.get("Backquotes").and_then(|b| b.as_bool()).unwrap_or(false) {
        return None;
    }
    let stmts = cs.get("Stmts")?.as_array()?;
    if stmts.is_empty() {
        return None;
    }
    Some(stmts.as_slice())
}

/// If `word` is `"$(...)"` or `$(...)`, return the inner command slice.
fn word_cmd_subst<'a>(src: &'a str, word: &Value) -> Option<&'a str> {
    let stmts = word_cmd_subst_stmts(word)?;
    let (s, _) = span_of(stmts.first()?)?;
    let (_, e) = span_of(stmts.last()?)?;
    if s <= e && e <= src.len() && src.is_char_boundary(s) && src.is_char_boundary(e) {
        Some(src[s..e].trim())
    } else {
        None
    }
}

/// If `word` is a plain `"$var"` or `$var` (with ZERO expansion modifiers), return the variable name.
fn word_param_ref(word: &Value) -> Option<String> {
    let parts = word.get("Parts")?.as_array()?;
    if parts.len() != 1 {
        return None;
    }
    let p = &parts[0];
    let pe = match p.get("Type")?.as_str()? {
        "ParamExp" => p,
        "DblQuoted" => {
            if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                return None;
            }
            let inner = p.get("Parts")?.as_array()?;
            if inner.len() == 1 && inner[0].get("Type").and_then(|t| t.as_str()) == Some("ParamExp") {
                &inner[0]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    // Reject any parameter expansion modifier (`${arr[@]}`, `${foo:-bar}`, `${#foo}`, `${foo/a/b}`, etc.)
    const MOD_KEYS: &[&str] = &[
        "Index", "Exp", "Length", "Excl", "Width", "Slice", "Repl", "Names", "Modifiers",
        "NestedParam",
    ];
    for key in MOD_KEYS {
        if let Some(v) = pe.get(*key) {
            if !v.is_null() && v.as_bool() != Some(false) {
                return None;
            }
        }
    }
    pe.get("Param")?.get("Value")?.as_str().map(|s| s.to_string())
}

/// Parse bash source code into a `GraphState` (preserving original source for byte-span edits).
/// If `start_collapsed` is true and the script has >1 statements or is a file, starts as 1 Script node.
pub fn parse_bash_to_graph(
    src: &str,
    reg: &NodeRegistry,
    start_collapsed: bool,
) -> Result<GraphState, String> {
    let trimmed = src.trim();
    let mut g = GraphState::new();
    g.original_source = Some(src.to_string());
    if trimmed.is_empty() {
        return Ok(g);
    }

    let ast = parse_to_json(src)?;
    let stmts = ast
        .get("Stmts")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();

    if stmts.is_empty() {
        return Ok(g);
    }

    if start_collapsed {
        let mut fields = reg.default_fields("script");
        fields.insert("code".into(), Value::String(trimmed.to_string()));
        let nid = g.alloc_node_id();
        g.nodes.push(GraphNode {
            id: nid,
            node_type: "script".to_string(),
            gx: 2,
            gy: 2,
            fields,
            span: Some((0, src.len())),
            ..Default::default()
        });
        g.dirty_topology = false;
        return Ok(g);
    }

    let mut parser = AstToGraph {
        src,
        reg,
        graph: &mut g,
        var_producers: HashMap::new(),
        outer_vars: HashMap::new(),
    };
    parser.parse_stmt_list(&stmts, 2, 2);
    g.dirty_topology = false;
    Ok(g)
}

/// Check if a Script node's bash can be split one level further (either >1 statements,
/// or a single pipeline/trigger/for-each/recognized command).
/// Includes an O(1) fast-path before forking `shfmt` so simple unrecognized single commands
/// (e.g. `echo ok`) never incur a subprocess fork during `build_view_and_cache`.
pub fn script_can_split(code: &str, reg: &NodeRegistry) -> bool {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Fast-path: a single-line command without shell separators (`|`, `;`, `&`, `(`, `\n`)
    // can only split if its leading verb matches a registered `read.command` or custom inline template.
    let has_compound_syntax = trimmed.bytes().any(|b| matches!(b, b'|' | b';' | b'&' | b'(' | b'\n'));
    if !has_compound_syntax {
        let first_verb = trimmed.split_whitespace().next().unwrap_or("");
        let matches_any_node = reg.all().any(|it| {
            if let Some(ref rd) = it.spec.read {
                if rd.command == first_verb {
                    return true;
                }
            }
            if !it.has_factory_default
                && it.spec.read.is_none()
                && it.spec.id != "script"
                && it.spec.id != "command"
            {
                if let Some(ref run) = it.spec.bash.run {
                    if run.split_whitespace().next() == Some(first_verb) {
                        return true;
                    }
                }
            }
            false
        });
        if !matches_any_node {
            return false;
        }
    }
    let Ok(ast) = parse_to_json(trimmed) else {
        return false;
    };
    let Some(stmts) = ast.get("Stmts").and_then(|s| s.as_array()) else {
        return false;
    };
    if stmts.len() > 1 {
        return true;
    }
    let Some(first) = stmts.first() else {
        return false;
    };
    // Mirror `parse_stmt` guards so negated, backgrounded, or redirected single statements don't falsely claim splittable!
    let has_neg = first.get("Negated").and_then(|v| v.as_bool()) == Some(true);
    let has_bg = first.get("Background").and_then(|v| v.as_bool()) == Some(true);
    let has_redirs = first
        .get("Redirs")
        .and_then(|r| r.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    if has_neg || has_bg {
        return false;
    }
    if !has_redirs {
        let stmt_text = slice_span(trimmed, first).trim();
        if match_custom_pipeline_node(stmt_text, reg).is_some() {
            return true;
        }
    }
    let Some(cmd) = first.get("Cmd") else {
        return false;
    };
    let ctype = cmd.get("Type").and_then(|t| t.as_str()).unwrap_or("");
    if has_redirs && ctype != "Subshell" {
        return false;
    }
    match ctype {
        "BinaryCmd" => {
            if cmd.get("Op").and_then(|o| o.as_str()).unwrap_or("") != "|" {
                return false;
            }
            let mut stages = Vec::new();
            flatten_pipe(first, &mut stages);
            let has_heredoc_or_overlap = stages.iter().any(|stg| stmt_has_heredoc(stg))
                || stages.windows(2).any(|pair| {
                    match (span_of(pair[0]), span_of(pair[1])) {
                        (Some((_, e0)), Some((s1, _))) => e0 > s1,
                        _ => false,
                    }
                });
            !has_heredoc_or_overlap
        }
        "Subshell" => {
            if has_redirs {
                return false;
            }
            let sub_stmts = cmd.get("Stmts").and_then(|s| s.as_array());
            sub_stmts
                .map(|arr| {
                    arr.len() >= 5
                        && is_matrix_var_assign(&arr[0])
                            .map(|(v, _)| v.starts_with("_m"))
                            .unwrap_or(false)
                })
                .unwrap_or(false)
        }
        "CallExpr" => match_call_expr(trimmed, first, reg).is_some(),
        _ => false,
    }
}

/// Split a single Script node ONE level at a time (per `DESIGN.md` §4.7):
///   - If >1 top-level statements: split into one Script node per statement (stacked rows),
///     preserving variable bindings (`_vN=$(...)`) across statements!
///   - If 1 statement: explode that statement into its pipeline stages / nodes / wires!
pub fn split_script_one_level(
    code: &str,
    reg: &NodeRegistry,
    base_gx: i32,
    base_gy: i32,
) -> Result<GraphState, String> {
    let trimmed = code.trim();
    let ast = parse_to_json(trimmed)?;
    let stmts = ast
        .get("Stmts")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default();
    if stmts.is_empty() {
        return Err("script is empty".to_string());
    }

    let mut sub = GraphState::new();
    if stmts.len() > 1 {
        // Check if it's Matrix internal `_vN=$(...)` variable-producer + consumer(s) — preserve wires!
        let has_var_assign = stmts
            .iter()
            .any(|st| is_matrix_var_assign(st).map(|(n, _)| is_matrix_fanout_var(&n)).unwrap_or(false));
        if has_var_assign {
            let mut p = AstToGraph {
                src: trimmed,
                reg,
                graph: &mut sub,
                var_producers: HashMap::new(),
                outer_vars: HashMap::new(),
            };
            p.parse_stmt_list(&stmts, base_gx, base_gy);
            return Ok(sub);
        }
        // Progressive level 1: split file into one Script node per top-level statement!
        for (idx, st) in stmts.iter().enumerate() {
            let text = slice_span(trimmed, st).trim().to_string();
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), Value::String(text));
            let nid = sub.alloc_node_id();
            sub.nodes.push(GraphNode {
                id: nid,
                node_type: "script".to_string(),
                gx: base_gx,
                gy: base_gy + (idx as i32) * 12,
                fields,
                span: span_of(st),
                ..Default::default()
            });
        }
        return Ok(sub);
    }

    // Progressive level 2: explode single statement into its stages / fan-out / loop!
    let mut p = AstToGraph {
        src: trimmed,
        reg,
        graph: &mut sub,
        var_producers: HashMap::new(),
        outer_vars: HashMap::new(),
    };
    p.parse_stmt_list(&stmts, base_gx, base_gy);
    Ok(sub)
}

fn is_matrix_fanout_var(name: &str) -> bool {
    name.starts_with("_v")
        && name.len() >= 3
        && name[2..].chars().all(|c| c.is_ascii_digit())
}

fn is_matrix_var_assign(st: &Value) -> Option<(String, Value)> {
    if st.get("Negated").and_then(|v| v.as_bool()) == Some(true)
        || st.get("Background").and_then(|v| v.as_bool()) == Some(true)
        || st.get("Redirs").and_then(|r| r.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
    {
        return None;
    }
    let cmd = st.get("Cmd")?;
    if cmd.get("Type")?.as_str()? != "CallExpr" {
        return None;
    }
    if cmd.get("Args").and_then(|a| a.as_array()).map(|a| !a.is_empty()).unwrap_or(false) {
        return None;
    }
    let assigns = cmd.get("Assigns")?.as_array()?;
    if assigns.len() != 1 {
        return None;
    }
    let a = &assigns[0];
    if a.get("Append").and_then(|v| v.as_bool()) == Some(true)
        || a.get("Naked").and_then(|v| v.as_bool()) == Some(true)
        || a.get("Array").is_some()
        || a.get("Index").is_some()
    {
        return None;
    }
    let name = a.get("Name")?.get("Value")?.as_str()?.to_string();
    let val = a.get("Value")?.clone();
    Some((name, val))
}

struct AstToGraph<'a> {
    src: &'a str,
    reg: &'a NodeRegistry,
    graph: &'a mut GraphState,
    var_producers: HashMap<String, u32>,
    /// External parent-graph `_vN` producers visible inside transactional sub-AST parses
    /// (encoded as negative/sentinel `from_node` resolved on merge so fan-out subshells inherit `_vN`!).
    outer_vars: HashMap<String, u32>,
}

const OUTER_VAR_SENTINEL: u32 = 0x8000_0000;

impl<'a> AstToGraph<'a> {
    /// Parse an already-parsed sub-AST (`Stmts` slice) transactionally into a local `GraphState`
    /// with ZERO additional `shfmt` subprocess forks, inheriting parent `_vN` variable bindings!
    fn parse_sub_ast_stmts(&self, stmts: &[Value]) -> Option<GraphState> {
        let mut sub = GraphState::new();
        let mut inherited = self.outer_vars.clone();
        for (k, &v) in &self.var_producers {
            inherited.insert(k.clone(), v);
        }
        let mut p = AstToGraph {
            src: self.src,
            reg: self.reg,
            graph: &mut sub,
            var_producers: HashMap::new(),
            outer_vars: inherited,
        };
        p.parse_stmt_list(stmts, 2, 2);
        if sub.nodes.is_empty() {
            None
        } else {
            Some(sub)
        }
    }

    fn parse_stmt_list(&mut self, stmts: &[Value], start_gx: i32, start_gy: i32) {
        let mut row_y = start_gy;
        for st in stmts {
            let before_len = self.graph.nodes.len();
            // Internal Matrix variable fan-out `_v1=$(...)` -> walk existing sub-AST directly (0 extra shfmt forks!)
            if let Some((var_name, val_word)) = is_matrix_var_assign(st) {
                if is_matrix_fanout_var(&var_name) {
                    if let Some(cs_stmts) = word_cmd_subst_stmts(&val_word) {
                        if let Some(inner_g) = self.parse_sub_ast_stmts(cs_stmts) {
                            if let Some(out_id) = self.merge_subgraph(inner_g, start_gx, row_y) {
                                self.var_producers.insert(var_name, out_id);
                                let max_y = self.graph.nodes[before_len..]
                                    .iter()
                                    .map(|n| n.gy + 10)
                                    .max()
                                    .unwrap_or(row_y + 10);
                                row_y = max_y + 3;
                                continue;
                            }
                        }
                    }
                }
            }
            let _ = self.parse_stmt(st, start_gx, row_y);
            let max_y = self.graph.nodes[before_len..]
                .iter()
                .map(|n| n.gy + 10)
                .max()
                .unwrap_or(row_y + 10);
            row_y = max_y + 3;
        }
    }

    fn merge_subgraph(&mut self, sub: GraphState, dx: i32, dy: i32) -> Option<u32> {
        let mut id_map = HashMap::new();
        let mut last_id = None;
        for n in sub.nodes {
            let old = n.id;
            let nid = self.graph.alloc_node_id();
            id_map.insert(old, nid);
            last_id = Some(nid);
            self.graph.nodes.push(GraphNode {
                id: nid,
                node_type: n.node_type,
                gx: n.gx - 2 + dx,
                gy: n.gy - 2 + dy,
                gw: n.gw,
                gh: n.gh,
                fields: n.fields,
                span: None,
                bypassed: n.bypassed,
                raw_cmd: n.raw_cmd,
                alt_matches: n.alt_matches,
            });
        }
        for w in sub.wires {
            let from_opt = if (w.from_node & OUTER_VAR_SENTINEL) != 0 {
                Some(w.from_node & !OUTER_VAR_SENTINEL)
            } else {
                id_map.get(&w.from_node).copied()
            };
            if let (Some(f), Some(&t)) = (from_opt, id_map.get(&w.to_node)) {
                let wid = self.graph.alloc_wire_id();
                self.graph.wires.push(GraphWire {
                    id: wid,
                    from_node: f,
                    from_port: w.from_port,
                    to_node: t,
                    to_port: w.to_port,
                    kind: w.kind,
                    role: w.role,
                });
            }
        }
        last_id
    }

    /// Returns `(first_node_id, last_node_id, next_gx)` for a statement.
    fn parse_stmt(&mut self, st: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        // Preserve negated (`! cmd`), backgrounded (`cmd &`), or top-level redirected statements losslessly!
        let has_neg = st.get("Negated").and_then(|v| v.as_bool()) == Some(true);
        let has_bg = st.get("Background").and_then(|v| v.as_bool()) == Some(true);
        let has_redirs = st.get("Redirs").and_then(|r| r.as_array()).map(|a| !a.is_empty()).unwrap_or(false);
        if has_neg || has_bg {
            return self.make_script_node(st, gx, gy);
        }

        // Check if whole statement matches a multi-command custom user node (e.g. `top-errors`)!
        let stmt_text = slice_span(self.src, st).trim();
        if !has_redirs {
            if let Some((ntype, fields)) = match_custom_pipeline_node(stmt_text, self.reg) {
                let nid = self.graph.alloc_node_id();
                self.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: ntype,
                    gx,
                    gy,
                    fields,
                    span: span_of(st),
                    ..Default::default()
                });
                return Some((nid, nid, gx + 20));
            }
        }

        let Some(cmd) = st.get("Cmd") else {
            // Preserve bare redirection statements (`> foo`, `< file`) losslessly instead of dropping them!
            return if has_redirs {
                self.make_script_node(st, gx, gy)
            } else {
                None
            };
        };
        let ctype = cmd.get("Type")?.as_str()?;

        if has_redirs && ctype != "Subshell" {
            return self.make_script_node(st, gx, gy);
        }

        match ctype {
            "BinaryCmd" => {
                let op = cmd.get("Op")?.as_str()?;
                if op == "|" {
                    let mut stages = Vec::new();
                    flatten_pipe(st, &mut stages);
                    // Piped heredocs (`cat <<'EOF' | grep h\n...\nEOF`) have overlapping stage spans
                    // in shfmt JSON — keep them verbatim in a lossless `script` node so re-emit stays valid!
                    let has_heredoc_or_overlap = stages.iter().any(|stg| stmt_has_heredoc(stg))
                        || stages.windows(2).any(|pair| {
                            match (span_of(pair[0]), span_of(pair[1])) {
                                (Some((_, e0)), Some((s1, _))) => e0 > s1,
                                _ => false,
                            }
                        });
                    if has_heredoc_or_overlap {
                        return self.make_script_node(st, gx, gy);
                    }
                    return self.parse_pipe_stages(&stages, gx, gy);
                }
                self.make_script_node(st, gx, gy)
            }
            "Subshell" => {
                if !has_redirs {
                    if let Some(res) = self.try_parse_fanout_subshell(cmd, gx, gy) {
                        return Some(res);
                    }
                }
                self.make_script_node(st, gx, gy)
            }
            "CallExpr" => self.parse_call_expr(st, gx, gy),
            _ => self.make_script_node(st, gx, gy),
        }
    }

    fn parse_pipe_stages(&mut self, stages: &[&Value], gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        // Scan left-to-right, greedily checking if a contiguous suffix/slice matches a multi-stage user node
        // (such as `awk '{print $3}' | sort | uniq -c | sort -nr | head -n 5` -> `top-errors`)!
        let mut cur_x = gx;
        let mut first_id = None;
        let mut prev_out: Option<u32> = None;
        let mut i = 0;
        while i < stages.len() {
            let mut matched_multi = None;
            if stages.len() - i >= 2 {
                for end in (i + 2..=stages.len()).rev() {
                    if let (Some((s0, _)), Some((_, e1))) = (span_of(stages[i]), span_of(stages[end - 1])) {
                        if s0 <= e1
                            && e1 <= self.src.len()
                            && self.src.is_char_boundary(s0)
                            && self.src.is_char_boundary(e1)
                        {
                            let slice = self.src[s0..e1].trim();
                            if let Some((ntype, fields)) = match_custom_pipeline_node_stages(slice, Some(end - i), self.reg) {
                                matched_multi = Some((end, ntype, fields, (s0, e1)));
                                break;
                            }
                        }
                    }
                }
            }
            let (node_in, node_out, next_x) = if let Some((end, ntype, fields, sp)) = matched_multi {
                let nid = self.graph.alloc_node_id();
                self.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: ntype,
                    gx: cur_x,
                    gy,
                    fields,
                    span: Some(sp),
                    ..Default::default()
                });
                i = end;
                (nid, nid, cur_x + 20)
            } else {
                let res = self.parse_stmt(stages[i], cur_x, gy)?;
                i += 1;
                res
            };
            if first_id.is_none() {
                first_id = Some(node_in);
            }
            if let Some(p) = prev_out {
                let wid = self.graph.alloc_wire_id();
                self.graph.wires.push(GraphWire {
                    id: wid,
                    from_node: p,
                    from_port: "out".to_string(),
                    to_node: node_in,
                    to_port: "in".to_string(),
                    kind: PortKind::Stream,
                    role: WireRole::Pipe,
                });
            }
            prev_out = Some(node_out);
            cur_x = next_x;
        }
        Some((first_id?, prev_out?, cur_x))
    }

    fn try_parse_fanout_subshell(&mut self, sub: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        let stmts = sub.get("Stmts")?.as_array()?;
        // Expected: [ _m1=$(mktemp), trap 'rm -f "$_m1"' EXIT, producer > "$_m1", consumer1 < "$_m1", consumer2 < "$_m1", ... ]
        if stmts.len() < 5 {
            return None;
        }
        let (var_name, val_word) = is_matrix_var_assign(&stmts[0])?;
        if !var_name.starts_with("_m") {
            return None;
        }
        if word_cmd_subst(self.src, &val_word)? != "mktemp" {
            return None;
        }
        let trap_txt = slice_span(self.src, &stmts[1]).trim();
        let expected_trap = format!("trap 'rm -f \"${var_name}\"' EXIT");
        if trap_txt != expected_trap {
            return None;
        }
        // Statement 2 must redirect `>` (FD 1) into `"$_mN"`
        let prod_stmt = &stmts[2];
        if !stmt_has_redir_to_var(prod_stmt, ">", &var_name) {
            return None;
        }
        // Transactional phase: strip matching `>`/`<` redir directly on the JSON AST (zero shfmt forks when
        // the stripped redir was at the end of the statement; splice+reparse if another redir/`&&`/`||` follows it!)
        let parse_stripped_branch = |st: &Value, op: &str| -> Option<GraphState> {
            let (stmts_out, removed_span, final_end) = strip_redir_from_ast(st, op, &var_name)?;
            if let (Some((st_s, st_e)), Some((rs, re))) = (span_of(st), removed_span) {
                if re < final_end
                    && rs >= st_s
                    && re <= st_e
                    && st_e <= self.src.len()
                    && self.src.is_char_boundary(st_s)
                    && self.src.is_char_boundary(rs)
                    && self.src.is_char_boundary(re)
                    && self.src.is_char_boundary(st_e)
                {
                    let spliced = format!("{}{}", &self.src[st_s..rs], &self.src[re..st_e]);
                    let trimmed = spliced.trim();
                    if !trimmed.is_empty() {
                        if let Ok(ast) = parse_to_json(trimmed) {
                            if let Some(s_arr) = ast.get("Stmts").and_then(|v| v.as_array()) {
                                let mut sub = GraphState::new();
                                let mut inherited = self.outer_vars.clone();
                                for (k, &v) in &self.var_producers {
                                    inherited.insert(k.clone(), v);
                                }
                                let mut p = AstToGraph {
                                    src: trimmed,
                                    reg: self.reg,
                                    graph: &mut sub,
                                    var_producers: HashMap::new(),
                                    outer_vars: inherited,
                                };
                                p.parse_stmt_list(s_arr, 2, 2);
                                if !sub.nodes.is_empty() {
                                    return Some(sub);
                                }
                            }
                        }
                    }
                }
            }
            self.parse_sub_ast_stmts(&stmts_out)
        };
        let prod_sub = parse_stripped_branch(prod_stmt, ">")?;
        let mut cons_subs: Vec<GraphState> = Vec::with_capacity(stmts.len() - 3);
        for cons_st in &stmts[3..] {
            let cons_sub = parse_stripped_branch(cons_st, "<")?;
            cons_subs.push(cons_sub);
        }

        // All parsed cleanly — now merge atomically into `self.graph`
        let prod_entry_local = prod_sub.first_pipeline_entry_idx();
        let prod_idx_before = self.graph.nodes.len();
        let prod_out_id = self.merge_subgraph(prod_sub, gx, gy)?;
        let prod_first_id = self
            .graph
            .nodes
            .get(prod_idx_before + prod_entry_local)
            .or_else(|| self.graph.nodes.get(prod_idx_before))
            .map(|n| n.id)
            .unwrap_or(prod_out_id);
        let branch_x = self
            .graph
            .nodes
            .iter()
            .find(|n| n.id == prod_out_id)
            .map(|n| n.gx + 20)
            .unwrap_or(gx + 20);

        let mut last_branch_out = prod_out_id;
        let mut cur_branch_y = gy;
        for cons_sub in cons_subs {
            // Find the pipeline entry node transitively (skip multi-hop Capture-only arg producers like `cat a | tr ...` in `grep "$(cat a | tr ...)"`)
            let entry_local_idx = cons_sub.first_pipeline_entry_idx();
            let first_idx_before = self.graph.nodes.len();
            let cons_out = self.merge_subgraph(cons_sub, branch_x, cur_branch_y)?;
            let cons_in = self
                .graph
                .nodes
                .get(first_idx_before + entry_local_idx)
                .or_else(|| self.graph.nodes.get(first_idx_before))?
                .id;
            let wid = self.graph.alloc_wire_id();
            self.graph.wires.push(GraphWire {
                id: wid,
                from_node: prod_out_id,
                from_port: "out".to_string(),
                to_node: cons_in,
                to_port: "in".to_string(),
                kind: PortKind::Stream,
                role: WireRole::Pipe,
            });
            last_branch_out = cons_out;
            let br_max_y = self.graph.nodes[first_idx_before..]
                .iter()
                .map(|n| n.gy + 10)
                .max()
                .unwrap_or(cur_branch_y + 10);
            cur_branch_y = br_max_y + 3;
        }
        Some((prod_first_id, last_branch_out, branch_x + 20))
    }

    fn parse_call_expr(&mut self, st: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        // Check for recognized factory node (including wired scalar arg `"$(...)"` or `"$_vN"`)
        if let Some(matched) = match_call_expr(self.src, st, self.reg) {
            // Validate all VarRefs exist and all CmdSubsts parse cleanly BEFORE mutating `self.graph`!
            let mut prepared: Vec<(String, Result<GraphState, u32>)> = Vec::new();
            let mut all_valid = true;
            for (field_name, arg_src) in matched.wired_fields {
                match arg_src {
                    WiredArgSource::CmdSubst(cs_stmts) => {
                        match self.parse_sub_ast_stmts(&cs_stmts) {
                            Some(sub) => {
                                prepared.push((field_name, Ok(sub)));
                            }
                            None => {
                                all_valid = false;
                                break;
                            }
                        }
                    }
                    WiredArgSource::VarRef(vname) => {
                        if let Some(&prod_id) = self.var_producers.get(&vname) {
                            prepared.push((field_name, Err(prod_id)));
                        } else if let Some(&outer_id) = self.outer_vars.get(&vname) {
                            prepared.push((field_name, Err(outer_id | OUTER_VAR_SENTINEL)));
                        } else {
                            all_valid = false;
                            break;
                        }
                    }
                }
            }
            if all_valid {
                let mut node_gx = gx;
                let mut wired_sources: Vec<(String, u32)> = Vec::new();
                for (field_name, src_item) in prepared {
                    match src_item {
                        Ok(sub) => {
                            if let Some(prod_id) = self.merge_subgraph(sub, gx, gy + 12) {
                                wired_sources.push((field_name, prod_id));
                                node_gx = node_gx.max(gx + 20);
                            }
                        }
                        Err(prod_id) => {
                            wired_sources.push((field_name, prod_id));
                        }
                    }
                }
                let nid = self.graph.alloc_node_id();
                self.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: matched.node_type,
                    gx: node_gx,
                    gy,
                    fields: matched.fields,
                    span: span_of(st),
                    raw_cmd: Some(matched.raw_cmd),
                    alt_matches: matched.alt_matches,
                    ..Default::default()
                });
                for (field_name, prod_id) in wired_sources {
                    let wid = self.graph.alloc_wire_id();
                    self.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: prod_id,
                        from_port: "out".to_string(),
                        to_node: nid,
                        to_port: format!("arg:{field_name}"),
                        kind: PortKind::Value,
                        role: WireRole::Capture,
                    });
                }
                return Some((nid, nid, node_gx + 20));
            }
        }

        // Unrecognized simple command -> Command node (preserving exact raw text!)
        let raw = slice_span(self.src, st).trim().to_string();
        let mut fields = self.reg.default_fields("command");
        fields.insert("raw".into(), Value::String(raw));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "command".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 20))
    }

    fn make_script_node(&mut self, st: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        let code = slice_span(self.src, st).trim().to_string();
        let mut fields = self.reg.default_fields("script");
        fields.insert("code".into(), Value::String(code));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "script".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 20))
    }
}

fn stmt_has_heredoc(st: &Value) -> bool {
    if let Some(redirs) = st.get("Redirs").and_then(|r| r.as_array()) {
        if redirs.iter().any(|r| {
            r.get("Hdoc").map(|h| !h.is_null()).unwrap_or(false)
                || matches!(r.get("Op").and_then(|o| o.as_str()), Some("<<" | "<<-"))
        }) {
            return true;
        }
    }
    if let Some(cmd) = st.get("Cmd") {
        if cmd.get("Type").and_then(|t| t.as_str()) == Some("BinaryCmd")
            && (cmd.get("X").map(stmt_has_heredoc).unwrap_or(false)
                || cmd.get("Y").map(stmt_has_heredoc).unwrap_or(false))
        {
            return true;
        }
    }
    false
}

fn flatten_pipe<'a>(st: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(cmd) = st.get("Cmd") {
        if cmd.get("Type").and_then(|t| t.as_str()) == Some("BinaryCmd")
            && cmd.get("Op").and_then(|o| o.as_str()) == Some("|")
        {
            if let Some(x) = cmd.get("X") {
                flatten_pipe(x, out);
            }
            if let Some(y) = cmd.get("Y") {
                flatten_pipe(y, out);
            }
            return;
        }
    }
    out.push(st);
}

fn redir_matches_var(r: &Value, op: &str, var_name: &str) -> bool {
    // Check FD number: only allow default FD (None) or explicit "1" for `>` / "0" for `<`
    let fd_ok = match r.get("N").and_then(|n| n.get("Value")).and_then(|v| v.as_str()) {
        None => true,
        Some("1") if op == ">" => true,
        Some("0") if op == "<" => true,
        _ => false,
    };
    fd_ok
        && r.get("Op").and_then(|o| o.as_str()) == Some(op)
        && r.get("Word").and_then(word_param_ref).as_deref() == Some(var_name)
}

fn find_matching_redir<'a>(st: &'a Value, op: &str, var_name: &str) -> Option<&'a Value> {
    if let Some(redirs) = st.get("Redirs").and_then(|r| r.as_array()) {
        if let Some(r) = redirs.iter().find(|r| redir_matches_var(r, op, var_name)) {
            return Some(r);
        }
    }
    if let Some(cmd) = st.get("Cmd") {
        if cmd.get("Type").and_then(|t| t.as_str()) == Some("BinaryCmd")
            && matches!(cmd.get("Op").and_then(|o| o.as_str()), Some("|" | "&&" | "||"))
        {
            if op == ">" {
                if let Some(y) = cmd.get("Y") {
                    return find_matching_redir(y, op, var_name);
                }
            } else if op == "<" {
                if let Some(x) = cmd.get("X") {
                    return find_matching_redir(x, op, var_name);
                }
            }
        }
    }
    None
}

fn stmt_has_redir_to_var(st: &Value, op: &str, var_name: &str) -> bool {
    find_matching_redir(st, op, var_name).is_some()
}

fn recompute_stmt_end_mut(st: &mut Value) {
    let mut best_end: Option<Value> = st
        .get("Cmd")
        .and_then(|c| c.get("End"))
        .cloned();
    let best_off = |v: &Option<Value>| -> u64 {
        v.as_ref()
            .and_then(|e| e.get("Offset"))
            .and_then(|o| o.as_u64())
            .unwrap_or(0)
    };
    if let Some(redirs) = st.get("Redirs").and_then(|r| r.as_array()) {
        for r in redirs {
            if let Some(re) = r.get("End") {
                if re.get("Offset").and_then(|o| o.as_u64()).unwrap_or(0) > best_off(&best_end) {
                    best_end = Some(re.clone());
                }
            }
        }
    }
    if let Some(new_end) = best_end {
        if let Some(obj) = st.as_object_mut() {
            obj.insert("End".into(), new_end);
        }
    }
}

/// Remove the matching `< "$_mN"` / `> "$_mN"` redirection directly from a cloned shfmt AST node,
/// returning the removed redirection's byte span `(start, end)` so callers can splice the source
/// if another redirection or `&&`/`||` follows it.
fn strip_redir_from_stmt_mut(st: &mut Value, op: &str, var_name: &str) -> Option<(usize, usize)> {
    if let Some(redirs) = st.get_mut("Redirs").and_then(|r| r.as_array_mut()) {
        if let Some(idx) = redirs.iter().position(|r| redir_matches_var(r, op, var_name)) {
            let removed = redirs.remove(idx);
            let rspan = span_of(&removed).unwrap_or((0, 0));
            recompute_stmt_end_mut(st);
            return Some(rspan);
        }
    }
    let mut removed_span = None;
    if let Some(cmd) = st.get_mut("Cmd") {
        if cmd.get("Type").and_then(|t| t.as_str()) == Some("BinaryCmd")
            && matches!(cmd.get("Op").and_then(|o| o.as_str()), Some("|" | "&&" | "||"))
        {
            if op == ">" {
                if let Some(y) = cmd.get_mut("Y") {
                    removed_span = strip_redir_from_stmt_mut(y, op, var_name);
                }
            } else if op == "<" {
                if let Some(x) = cmd.get_mut("X") {
                    removed_span = strip_redir_from_stmt_mut(x, op, var_name);
                }
            }
            if removed_span.is_some() {
                if let Some(y_end) = cmd.get("Y").and_then(|y| y.get("End")).cloned() {
                    if let Some(cobj) = cmd.as_object_mut() {
                        cobj.insert("End".into(), y_end);
                    }
                }
            }
        }
    }
    if removed_span.is_some() {
        recompute_stmt_end_mut(st);
    }
    removed_span
}

type StrippedRedirAst = (Vec<Value>, Option<(usize, usize)>, usize);

fn strip_redir_from_ast(st: &Value, op: &str, var_name: &str) -> Option<StrippedRedirAst> {
    let mut cloned = st.clone();
    let rspan = strip_redir_from_stmt_mut(&mut cloned, op, var_name)?;
    let final_end = span_of(&cloned).map(|(_, e)| e).unwrap_or(0);
    let has_other_redirs = cloned
        .get("Redirs")
        .and_then(|r| r.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    if !has_other_redirs
        && cloned.get("Cmd").and_then(|c| c.get("Type")).and_then(|t| t.as_str()) == Some("Block")
    {
        if let Some(inner) = cloned.get("Cmd").and_then(|c| c.get("Stmts")).and_then(|s| s.as_array()) {
            if !inner.is_empty() {
                return Some((inner.clone(), Some(rspan), final_end));
            }
        }
    }
    Some((vec![cloned], Some(rspan), final_end))
}

enum WiredArgSource {
    CmdSubst(Vec<Value>),
    VarRef(String),
}

struct MatchedCall {
    node_type: String,
    fields: HashMap<String, Value>,
    wired_fields: Vec<(String, WiredArgSource)>,
    raw_cmd: String,
    alt_matches: Vec<String>,
}

type MatchedItem = (HashMap<String, Value>, Vec<(String, WiredArgSource)>, i32, usize);

fn has_glob_meta_chars(s: &str) -> bool {
    s.contains('*') || s.contains('?') || (s.contains('[') && s.contains(']'))
}

fn is_path_bare_safe(tok: &str) -> bool {
    if tok.is_empty() {
        return false;
    }
    // Allow unquoted leading `~/` (expanded by bash & preserved by `quote_glob`).
    let check = tok.strip_prefix("~/").unwrap_or(tok);
    !check.bytes().any(|b| {
        b.is_ascii_whitespace()
            || matches!(
                b,
                b'\'' | b'"' | b'\\' | b'$' | b'`' | b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' | b'{' | b'}' | b'!' | b'#' | b'~'
            )
    })
}

fn format_path_token_for_list(tok: &str, was_quoted: bool) -> String {
    if !is_path_bare_safe(tok) || (was_quoted && (has_glob_meta_chars(tok) || tok.starts_with("~/"))) {
        quote_arg(tok)
    } else {
        tok.to_string()
    }
}

/// Format a shfmt `Word` for a `paths` field preserving per-part quoting (`'my logs'/*.log`, `a\ b/*.log`, `~/notes.txt`, `'$HOME'`).
/// Returns `None` for unquoted brace expansions (`{a,b}.log`) so they fall back losslessly to `command`.
fn format_word_for_paths(word: &Value) -> Option<String> {
    let parts = word.get("Parts")?.as_array()?;
    if parts.is_empty() {
        return Some("''".to_string());
    }
    let mut segs: Vec<(String, bool)> = Vec::with_capacity(parts.len());
    for p in parts {
        match p.get("Type")?.as_str()? {
            "Lit" => {
                let raw = p.get("Value")?.as_str()?;
                // Split backslash-escaped chars into quoted segments while keeping unescaped globs unquoted!
                let mut cur_unquoted = String::new();
                let mut cur_escaped = String::new();
                let mut chars = raw.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch == '\\' {
                        if let Some(next) = chars.next() {
                            if !cur_unquoted.is_empty() {
                                if cur_unquoted.contains('{') && cur_unquoted.contains('}') {
                                    return None;
                                }
                                segs.push((std::mem::take(&mut cur_unquoted), false));
                            }
                            cur_escaped.push(next);
                        } else {
                            cur_escaped.push('\\');
                        }
                    } else {
                        if !cur_escaped.is_empty() {
                            segs.push((std::mem::take(&mut cur_escaped), true));
                        }
                        cur_unquoted.push(ch);
                    }
                }
                if !cur_escaped.is_empty() {
                    segs.push((cur_escaped, true));
                }
                if !cur_unquoted.is_empty() {
                    if cur_unquoted.contains('{') && cur_unquoted.contains('}') {
                        return None;
                    }
                    segs.push((cur_unquoted, false));
                }
            }
            "SglQuoted" => {
                if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                    return None;
                }
                segs.push((p.get("Value")?.as_str()?.to_string(), true));
            }
            "DblQuoted" => {
                if p.get("Dollar").and_then(|d| d.as_bool()).unwrap_or(false) {
                    return None;
                }
                let mut s = String::new();
                for inner in p.get("Parts")?.as_array()? {
                    if inner.get("Type").and_then(|t| t.as_str()) == Some("Lit") {
                        s.push_str(&unescape_posix_lit(inner.get("Value")?.as_str()?, true));
                    } else {
                        return None;
                    }
                }
                segs.push((s, true));
            }
            _ => return None,
        }
    }
    let has_quoted = segs.iter().any(|(_, q)| *q);
    let has_unquoted = segs.iter().any(|(_, q)| !*q);
    if has_quoted && has_unquoted {
        let mut out = String::new();
        for (idx, (s, q)) in segs.into_iter().enumerate() {
            let allow_tilde = idx == 0 && !q && s.starts_with("~/");
            if q || (!allow_tilde && !is_path_bare_safe(&s)) || (allow_tilde && !is_path_bare_safe(&s)) {
                out.push_str(&quote_arg(&s));
            } else {
                out.push_str(&s);
            }
        }
        return Some(out);
    }
    let full: String = segs.into_iter().map(|(s, _)| s).collect();
    Some(format_path_token_for_list(&full, has_quoted))
}

fn try_match_item(
    _src: &str,
    cmd_name: &str,
    args: &[Value],
    item: &crate::nodes::RegisteredNode,
    reg: &NodeRegistry,
) -> Option<MatchedItem> {
    let read = item.spec.read.as_ref()?;
    if read.command != cmd_name {
        return None;
    }
    let mut fields = reg.default_fields(&item.spec.id);
    for c in &item.spec.ui.controls {
        if c.widget == "switch" {
            fields.insert(c.field.clone(), Value::Bool(false));
        }
    }
    let mut seen_required: Vec<String> = Vec::new();
    let mut matched_flag_count: usize = 0;
    let mut positionals: Vec<&Value> = Vec::new();
    let mut after_eoo = false;

    for arg in &args[1..] {
        if !after_eoo {
            if let Some(lit) = word_literal(arg) {
                if read.end_of_options.as_deref() == Some(lit.as_str()) {
                    after_eoo = true;
                    continue;
                }
                if lit.starts_with('-') && lit.len() > 1 {
                    if let Some(field) = read.flags.get(&lit) {
                        fields.insert(field.clone(), Value::Bool(true));
                        matched_flag_count += 1;
                        continue;
                    }
                    if read.required_flags.contains(&lit) {
                        seen_required.push(lit);
                        matched_flag_count += 2;
                        continue;
                    }
                    return None;
                }
            }
        }
        positionals.push(arg);
    }
    if !read.required_flags.iter().all(|rf| seen_required.contains(rf)) {
        return None;
    }
    if positionals.len() != read.positional.len() {
        let accepts_multi_paths = read.positional.len() == 1
            && read.positional[0] == "paths"
            && !positionals.is_empty();
        if !accepts_multi_paths {
            return None;
        }
    }

    let mut wired_fields = Vec::new();
    if read.positional.len() == 1 && read.positional[0] == "paths" && positionals.len() > 1 {
        let mut lits = Vec::new();
        for w in &positionals {
            lits.push(format_word_for_paths(w)?);
        }
        fields.insert("paths".into(), Value::String(lits.join(" ")));
    } else {
        for (pos_w, fname) in positionals.iter().zip(read.positional.iter()) {
            let ctrl_opt = item.spec.ui.controls.iter().find(|c| c.field == *fname);
            let has_port = ctrl_opt.map(|c| c.port).unwrap_or(false);
            let is_stepper = ctrl_opt.map(|c| c.widget == "stepper").unwrap_or(false);
            if let Some(cs_stmts) = word_cmd_subst_stmts(pos_w) {
                if !has_port {
                    return None;
                }
                wired_fields.push((fname.clone(), WiredArgSource::CmdSubst(cs_stmts.to_vec())));
                fields.insert(fname.clone(), Value::String(String::new()));
            } else if let Some(vref) = word_param_ref(pos_w) {
                if is_matrix_fanout_var(&vref) {
                    if !has_port {
                        return None;
                    }
                    wired_fields.push((fname.clone(), WiredArgSource::VarRef(vref)));
                    fields.insert(fname.clone(), Value::String(String::new()));
                } else if fname == "paths"
                    && (crate::quoting::is_valid_ident(&vref)
                        || vref == "@"
                        || vref == "*"
                        || (!vref.is_empty() && vref.bytes().all(|b| b.is_ascii_digit())))
                {
                    let expr = if vref.len() > 1 && vref.bytes().all(|b| b.is_ascii_digit()) {
                        format!("${{{vref}}}")
                    } else {
                        format!("${vref}")
                    };
                    fields.insert(fname.clone(), Value::String(expr));
                } else {
                    return None;
                }
            } else if is_stepper {
                let lit = word_literal(pos_w)?;
                let n: i64 = lit.trim().parse().ok()?;
                fields.insert(fname.clone(), Value::Number(n.into()));
            } else if fname == "paths" {
                let stored = format_word_for_paths(pos_w)?;
                fields.insert(fname.clone(), Value::String(stored));
            } else {
                let lit = word_literal(pos_w)?;
                fields.insert(fname.clone(), Value::String(lit));
            }
        }
    }

    let specificity = matched_flag_count + read.required_flags.len() * 2 + read.positional.len();
    Some((fields, wired_fields, read.priority, specificity))
}

fn match_call_expr(src: &str, st: &Value, reg: &NodeRegistry) -> Option<MatchedCall> {
    // Don't strip non-empty redirections on simple CallExprs yet (preserve them in Command node)
    if st.get("Redirs").and_then(|r| r.as_array()).map(|a| !a.is_empty()).unwrap_or(false) {
        return None;
    }
    let cmd = st.get("Cmd")?;
    if cmd.get("Type")?.as_str()? != "CallExpr" {
        return None;
    }
    if cmd.get("Assigns").and_then(|a| a.as_array()).map(|a| !a.is_empty()).unwrap_or(false) {
        return None;
    }
    let args = cmd.get("Args")?.as_array()?;
    if args.is_empty() {
        return None;
    }
    let cmd_name = word_literal(&args[0])?;

    struct Candidate {
        node_type: String,
        fields: HashMap<String, Value>,
        wired_fields: Vec<(String, WiredArgSource)>,
        priority: i32,
        specificity: usize,
        exact_name: bool,
    }

    let mut cands: Vec<Candidate> = Vec::new();
    for item in reg.all() {
        if let Some((fields, wired_fields, priority, specificity)) =
            try_match_item(src, &cmd_name, args, item, reg)
        {
            cands.push(Candidate {
                node_type: item.spec.id.clone(),
                fields,
                wired_fields,
                priority,
                specificity,
                exact_name: item.spec.id == cmd_name,
            });
        }
    }
    if cands.is_empty() {
        return None;
    }

    // Deterministic smart ranking:
    // 1) Explicit `priority` in node.kdl (higher wins)
    // 2) Higher specificity (more matched/required flags)
    // 3) Exact ID match (`cat` beats `bat` for `command="cat"`)
    // 4) Alphabetical tie-break
    cands.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.specificity.cmp(&a.specificity))
            .then_with(|| b.exact_name.cmp(&a.exact_name))
            .then_with(|| a.node_type.cmp(&b.node_type))
    });

    let alt_matches: Vec<String> = if cands.len() >= 2 {
        cands.iter().map(|c| c.node_type.clone()).collect()
    } else {
        Vec::new()
    };
    let best = cands.into_iter().next()?;
    let raw_cmd = slice_span(src, st).trim().to_string();
    Some(MatchedCall {
        node_type: best.node_type,
        fields: best.fields,
        wired_fields: best.wired_fields,
        raw_cmd,
        alt_matches,
    })
}

/// Re-parse a single raw Bash command string into a specific target node's fields (for 1-click conflict swap).
pub fn reparse_single_command_as(
    raw_cmd: &str,
    target_type: &str,
    reg: &NodeRegistry,
) -> Option<HashMap<String, Value>> {
    let trimmed = raw_cmd.trim();
    if target_type == "script" {
        let mut f = reg.default_fields("script");
        f.insert("code".into(), Value::String(trimmed.to_string()));
        return Some(f);
    }
    let item = reg.get(target_type)?;
    let ast = parse_to_json(trimmed).ok()?;
    let stmts = ast.get("Stmts")?.as_array()?;
    if stmts.len() != 1 {
        return None;
    }
    let st = stmts.first()?;
    if st.get("Redirs").and_then(|r| r.as_array()).map(|a| !a.is_empty()).unwrap_or(false) {
        return None;
    }
    let cmd = st.get("Cmd")?;
    if cmd.get("Type")?.as_str()? != "CallExpr" {
        return None;
    }
    let args = cmd.get("Args")?.as_array()?;
    let cmd_name = word_literal(args.first()?)?;
    if let Some((fields, _, _, _)) = try_match_item(trimmed, &cmd_name, args, item, reg) {
        return Some(fields);
    }
    // Fallback if user swaps to another node whose `read.command` differs: forward positionals + unknown flags cleanly!
    let mut fields = reg.default_fields(&item.spec.id);
    let mut extra: Vec<String> = Vec::new();
    let mut pos: Vec<String> = Vec::new();
    let mut after_eoo = false;
    for arg in &args[1..] {
        let lit = word_literal(arg)?;
        if !after_eoo && lit == "--" {
            after_eoo = true;
            continue;
        }
        if !after_eoo && lit.starts_with('-') && lit.len() > 1 {
            if let Some(ref rd) = item.spec.read {
                if let Some(fl) = rd.flags.get(&lit) {
                    fields.insert(fl.clone(), Value::Bool(true));
                    continue;
                }
            }
            extra.push(quote_arg(&lit));
        } else {
            pos.push(lit);
        }
    }
    if !pos.is_empty() {
        if let Some(ref rd) = item.spec.read {
            if rd.positional.len() == 1 && rd.positional[0] == "paths" {
                let joined = pos.iter().map(|p| format_path_token_for_list(p, false)).collect::<Vec<_>>().join(" ");
                fields.insert("paths".into(), Value::String(joined));
            } else {
                for (p, fname) in pos.iter().zip(rd.positional.iter()) {
                    let is_stepper = item
                        .spec
                        .ui
                        .controls
                        .iter()
                        .find(|c| c.field == *fname)
                        .map(|c| c.widget == "stepper")
                        .unwrap_or(false);
                    if is_stepper {
                        if let Ok(n) = p.trim().parse::<i64>() {
                            fields.insert(fname.clone(), Value::Number(n.into()));
                            continue;
                        }
                    }
                    fields.insert(fname.clone(), Value::String(p.clone()));
                }
            }
        } else if let Some(first_txt) = item.spec.ui.controls.iter().find(|c| matches!(c.widget.as_str(), "glob" | "file" | "text")) {
            let joined = if first_txt.widget == "glob" {
                pos.iter().map(|p| format_path_token_for_list(p, false)).collect::<Vec<_>>().join(" ")
            } else {
                pos.join(" ")
            };
            fields.insert(first_txt.field.clone(), Value::String(joined));
        }
    }
    if !extra.is_empty() {
        fields.insert("extra_flags".into(), Value::String(extra.join(" ")));
    }
    Some(fields)
}

fn count_unquoted_pipes(s: &str) -> usize {
    let mut count = 0usize;
    let mut in_s = false;
    let mut in_d = false;
    let mut esc = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if esc {
            esc = false;
            i += 1;
            continue;
        }
        if ch == '\\' && !in_s {
            esc = true;
            i += 1;
            continue;
        }
        if ch == '\'' && !in_d {
            in_s = !in_s;
            i += 1;
            continue;
        }
        if ch == '"' && !in_s {
            in_d = !in_d;
            i += 1;
            continue;
        }
        if !in_s && !in_d && ch == '|' {
            if i + 1 < chars.len() && chars[i + 1] == '|' {
                i += 2;
                continue;
            }
            count += 1;
        }
        i += 1;
    }
    count
}

fn is_single_shell_word(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut in_s = false;
    let mut in_d = false;
    let mut esc = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if esc {
            esc = false;
            i += 1;
            continue;
        }
        if ch == '\\' && !in_s {
            esc = true;
            i += 1;
            continue;
        }
        if ch == '\'' && !in_d {
            in_s = !in_s;
            i += 1;
            continue;
        }
        if ch == '"' && !in_s {
            in_d = !in_d;
            i += 1;
            continue;
        }
        if !in_s && !in_d {
            if ch.is_whitespace() || matches!(ch, '|' | ';' | '&' | '<' | '>' | '`' | '\n' | '\r') {
                return false;
            }
            if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
                return false;
            }
        }
        i += 1;
    }
    !in_s && !in_d && !esc
}

/// Match multi-stage custom nodes against a bash slice via template extraction.
fn match_custom_pipeline_node(slice: &str, reg: &NodeRegistry) -> Option<(String, HashMap<String, Value>)> {
    match_custom_pipeline_node_stages(slice, None, reg)
}

fn match_custom_pipeline_node_stages(
    slice: &str,
    expected_stages: Option<usize>,
    reg: &NodeRegistry,
) -> Option<(String, HashMap<String, Value>)> {
    let norm = normalize_ws_outside_quotes(slice);
    let actual_pipes = expected_stages.map(|s| s.saturating_sub(1)).unwrap_or_else(|| count_unquoted_pipes(&norm));
    for item in reg.all() {
        if item.has_factory_default || item.spec.read.is_some() || item.spec.id == "script" || item.spec.id == "command" {
            continue;
        }
        let Some(run) = &item.spec.bash.run else {
            continue;
        };
        let norm_tpl = normalize_ws_outside_quotes(run);
        if count_unquoted_pipes(&norm_tpl) != actual_pipes {
            continue;
        }
        if let Some(extracted) = match_single_slot_template(
            &norm_tpl,
            &norm,
            &item.spec.ui.controls,
            item.spec.bash.end_of_options.as_deref(),
        ) {
            let mut fields = reg.default_fields(&item.spec.id);
            for (k, v) in extracted {
                fields.insert(k, v);
            }
            return Some((item.spec.id.clone(), fields));
        }
    }
    None
}

/// Collapse runs of ASCII whitespace ONLY outside single/double quotes so literal spaces inside
/// strings (e.g. `grep 'a  b'`) are preserved faithfully.
fn normalize_ws_outside_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_s = false;
    let mut in_d = false;
    let mut esc = false;
    let mut prev_sp = false;
    for ch in s.trim().chars() {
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
        if !in_s && !in_d && ch.is_whitespace() {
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

fn match_single_slot_template(
    tpl: &str,
    text: &str,
    controls: &[crate::nodes::ControlSpec],
    end_of_options: Option<&str>,
) -> Option<HashMap<String, Value>> {
    let mut out = HashMap::new();
    // Collect exact `{field}` placeholders declared in `controls` (ignoring bash/awk braces like `{print $3}`).
    let mut found: Vec<(&crate::nodes::ControlSpec, usize, usize)> = Vec::new();
    for c in controls {
        let token = format!("{{{}}}", c.field);
        let count = tpl.matches(&token).count();
        if count > 1 {
            return None;
        }
        if let Some(pos) = tpl.find(&token) {
            found.push((c, pos, pos + token.len()));
        }
    }
    if found.is_empty() {
        return (tpl == text).then_some(out);
    }
    if found.len() > 1 {
        return None;
    }
    let (ctrl, open, close) = found[0];
    let prefix = &tpl[..open];
    let suffix = &tpl[close..];
    let raw_middle = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
    let middle = if let Some(eoo) = end_of_options {
        let trimmed = raw_middle.trim();
        trimmed
            .strip_prefix(&format!("{eoo} "))
            .unwrap_or(trimmed)
    } else {
        raw_middle.trim()
    };
    match ctrl.widget.as_str() {
        "stepper" => {
            let n: i64 = middle.parse().ok()?;
            out.insert(ctrl.field.clone(), Value::Number(n.into()));
            Some(out)
        }
        "switch" => {
            let flag = ctrl.flag.as_deref().unwrap_or("").trim();
            if middle.is_empty() {
                out.insert(ctrl.field.clone(), Value::Bool(false));
                Some(out)
            } else if !flag.is_empty() && middle == flag {
                out.insert(ctrl.field.clone(), Value::Bool(true));
                Some(out)
            } else {
                None
            }
        }
        _ => {
            if !is_single_shell_word(middle) {
                return None;
            }
            let unq = if let Some(inner) = middle.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
                inner.replace("'\\''", "'")
            } else {
                middle.to_string()
            };
            out.insert(ctrl.field.clone(), Value::String(unq));
            Some(out)
        }
    }
}
