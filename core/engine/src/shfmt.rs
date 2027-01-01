//! `shfmt v3.14.x` JSON AST bridge and bidirectional `Code -> Graph` parser.
//!
//! Recognizes:
//!   - Pipelines (`|`), logical triggers (`&&`, `||`)
//!   - Scalar argument substitutions (`"$(cmd)"`) & variable fan-out (`_vN=$(cmd); ... "$_vN"`)
//!   - List `For each` loops (`for f in ...; do [ -e "$f" ] || continue; ...; done`)
//!   - Canonical deterministic stream fan-out subshells (`( _m1=$(mktemp); trap ... )`)
//!   - Stderr redirects (`2> file`, `2>&1`)
//!   - Factory node `[read]` patterns + custom `.toml` template patterns (e.g. `Top errors`)
//!   - Lossless `Command` / `Script` fallback for anything unrecognized
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::nodes::NodeRegistry;
use crate::protocol::{PortKind, WireRole};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};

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
pub fn parse_to_json(src: &str) -> Result<Value, String> {
    let mut child = Command::new("shfmt")
        .args(["-ln", "bash", "--to-json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to launch shfmt: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(src.as_bytes());
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("shfmt wait failed: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "bash syntax error".to_string()
        } else {
            err
        });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid shfmt JSON: {e}"))
}

/// Validate bash syntax using `shfmt`.
pub fn check_bash_syntax(src: &str) -> Result<(), String> {
    parse_to_json(src).map(|_| ())
}

fn max_end_offset(node: &Value, cur: usize) -> usize {
    let mut best = cur;
    match node {
        Value::Object(map) => {
            if let Some(end_off) = map.get("End").and_then(|e| e.get("Offset")).and_then(|o| o.as_u64()) {
                best = best.max(end_off as usize);
            }
            for (k, v) in map {
                if k != "Pos" && k != "End" {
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
    let end = max_end_offset(node, base_end);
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

/// Extract plain unquoted text of a shfmt `Word`, or `None` if it contains dynamic parts
/// (such as `$(...)` or `$var`).
fn word_literal(word: &Value) -> Option<String> {
    let parts = word.get("Parts")?.as_array()?;
    let mut out = String::new();
    for p in parts {
        match p.get("Type")?.as_str()? {
            "Lit" | "SglQuoted" => out.push_str(p.get("Value")?.as_str()?),
            "DblQuoted" => {
                for inner in p.get("Parts")?.as_array()? {
                    if inner.get("Type").and_then(|t| t.as_str()) == Some("Lit") {
                        out.push_str(inner.get("Value")?.as_str()?);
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

/// If `word` is `"$(...)"` or `$(...)`, return the inner command slice.
fn word_cmd_subst<'a>(src: &'a str, word: &Value) -> Option<&'a str> {
    let parts = word.get("Parts")?.as_array()?;
    if parts.len() != 1 {
        return None;
    }
    let p = &parts[0];
    let cs = match p.get("Type")?.as_str()? {
        "CmdSubst" => p,
        "DblQuoted" => {
            let inner = p.get("Parts")?.as_array()?;
            if inner.len() == 1 && inner[0].get("Type").and_then(|t| t.as_str()) == Some("CmdSubst") {
                &inner[0]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let stmts = cs.get("Stmts")?.as_array()?;
    let first = stmts.first()?;
    let last = stmts.last()?;
    let s = first.get("Pos")?.get("Offset")?.as_u64()? as usize;
    let e = last.get("End")?.get("Offset")?.as_u64()? as usize;
    if s <= e && e <= src.len() {
        Some(src[s..e].trim())
    } else {
        None
    }
}

/// If `word` is `"$var"` or `$var`, return the variable name.
fn word_param_ref(word: &Value) -> Option<String> {
    let parts = word.get("Parts")?.as_array()?;
    if parts.len() != 1 {
        return None;
    }
    let p = &parts[0];
    let pe = match p.get("Type")?.as_str()? {
        "ParamExp" => p,
        "DblQuoted" => {
            let inner = p.get("Parts")?.as_array()?;
            if inner.len() == 1 && inner[0].get("Type").and_then(|t| t.as_str()) == Some("ParamExp") {
                &inner[0]
            } else {
                return None;
            }
        }
        _ => return None,
    };
    // Exclude `"${arr[@]}"` (has Index)
    if pe.get("Index").is_some() {
        return None;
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
    };
    parser.parse_stmt_list(&stmts, 2, 2);
    g.dirty_topology = false;
    Ok(g)
}

/// Check if a Script node's bash can be split one level further (either >1 statements,
/// or a single pipeline/trigger/for-each/recognized command).
pub fn script_can_split(code: &str, reg: &NodeRegistry) -> bool {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return false;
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
    let Some(cmd) = first.get("Cmd") else {
        return false;
    };
    match cmd.get("Type").and_then(|t| t.as_str()).unwrap_or("") {
        "BinaryCmd" => {
            let op = cmd.get("Op").and_then(|o| o.as_str()).unwrap_or("");
            op == "|"
                || (op == "&&" && reg.get("and-then").is_some())
                || (op == "||" && reg.get("or-else").is_some())
        }
        "ForClause" => reg.get("for-each").is_some(),
        "WhileClause" => reg.get("while-lines").is_some(),
        "IfClause" => reg.get("if-cond").is_some(),
        "Subshell" => true,
        "CallExpr" => {
            (reg.get("set-var").is_some() && is_simple_var_assign(trimmed, first).is_some())
                || match_call_expr(trimmed, first, reg).is_some()
        }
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

fn is_simple_var_assign(src: &str, st: &Value) -> Option<(String, String, bool)> {
    if let Some((name, val_word)) = is_matrix_var_assign(st) {
        if !is_matrix_fanout_var(&name) && crate::quoting::is_valid_ident(&name) {
            let val = word_literal(&val_word).unwrap_or_else(|| slice_span(src, &val_word).trim().to_string());
            if !val.contains('\n') {
                return Some((name, val, false));
            }
        }
    }
    // Also recognize `export NAME=value` (single assignment arg)
    if st.get("Negated").and_then(|v| v.as_bool()) == Some(true)
        || st.get("Background").and_then(|v| v.as_bool()) == Some(true)
        || st.get("Redirs").and_then(|r| r.as_array()).map(|a| !a.is_empty()).unwrap_or(false)
    {
        return None;
    }
    let cmd = st.get("Cmd")?;
    if cmd.get("Type")?.as_str()? == "DeclClause" && cmd.get("Variant")?.get("Value")?.as_str() == Some("export") {
        let args = cmd.get("Args")?.as_array()?;
        if args.len() == 1 {
            let a = &args[0];
            if a.get("Append").and_then(|v| v.as_bool()) != Some(true)
                && a.get("Naked").and_then(|v| v.as_bool()) != Some(true)
                && a.get("Array").is_none()
                && a.get("Index").is_none()
            {
                let name = a.get("Name")?.get("Value")?.as_str()?.to_string();
                let val_word = a.get("Value")?;
                if crate::quoting::is_valid_ident(&name) {
                    let val = word_literal(val_word).unwrap_or_else(|| slice_span(src, val_word).trim().to_string());
                    if !val.contains('\n') {
                        return Some((name, val, true));
                    }
                }
            }
        }
    }
    None
}

struct AstToGraph<'a> {
    src: &'a str,
    reg: &'a NodeRegistry,
    graph: &'a mut GraphState,
    var_producers: HashMap<String, u32>,
}

impl<'a> AstToGraph<'a> {
    fn parse_stmt_list(&mut self, stmts: &[Value], start_gx: i32, start_gy: i32) {
        let mut row_y = start_gy;
        for st in stmts {
            let before_len = self.graph.nodes.len();
            // Internal Matrix variable fan-out `_v1=$(...)` -> register producer node, wired on use!
            if let Some((var_name, val_word)) = is_matrix_var_assign(st) {
                if is_matrix_fanout_var(&var_name) {
                    if let Some(inner_cmd) = word_cmd_subst(self.src, &val_word) {
                        if let Ok(inner_g) = parse_bash_to_graph(inner_cmd, self.reg, false) {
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
            });
        }
        for w in sub.wires {
            if let (Some(&f), Some(&t)) = (id_map.get(&w.from_node), id_map.get(&w.to_node)) {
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

        // First-class Variables primitive (`NAME=value` / `export NAME=value`) when `set-var` is registered
        if self.reg.get("set-var").is_some() {
            if let Some((vname, vval, exported)) = is_simple_var_assign(self.src, st) {
                let mut fields = self.reg.default_fields("set-var");
                fields.insert("name".into(), Value::String(vname));
                fields.insert("value".into(), Value::String(vval));
                fields.insert("exported".into(), Value::Bool(exported));
                let nid = self.graph.alloc_node_id();
                self.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: "set-var".to_string(),
                    gx,
                    gy,
                    fields,
                    span: span_of(st),
                    ..Default::default()
                });
                return Some((nid, nid, gx + 20));
            }
        }

        let cmd = st.get("Cmd")?;
        let ctype = cmd.get("Type")?.as_str()?;

        if has_redirs && ctype != "Subshell" {
            return self.make_script_node(st, gx, gy);
        }

        match ctype {
            "BinaryCmd" => {
                let op = cmd.get("Op")?.as_str()?;
                if op == "|" {
                    // Flatten pipeline stages left-to-right so we can also match multi-stage user macros!
                    let mut stages = Vec::new();
                    flatten_pipe(st, &mut stages);
                    return self.parse_pipe_stages(&stages, gx, gy);
                }
                if (op == "&&" && self.reg.get("and-then").is_some())
                    || (op == "||" && self.reg.get("or-else").is_some())
                {
                    let x = cmd.get("X")?;
                    let y = cmd.get("Y")?;
                    let before_x = self.graph.nodes.len();
                    let (_x_first, x_last, next_x) = self.parse_stmt(x, gx, gy)?;
                    let x_max_y = self.graph.nodes[before_x..]
                        .iter()
                        .map(|n| n.gy + 10)
                        .max()
                        .unwrap_or(gy + 10);
                    let y_gy = x_max_y + 3;
                    let (_y_first, y_last, next_y) = self.parse_stmt(y, gx, y_gy)?;
                    let logic_type = if op == "&&" { "and-then" } else { "or-else" };
                    let second_port = if op == "&&" { "then" } else { "else" };
                    let role = if op == "&&" {
                        WireRole::TriggerOk
                    } else {
                        WireRole::TriggerFail
                    };
                    let logic_x = next_x.max(next_y);
                    let logic_y = (gy + y_gy) / 2;
                    let lid = self.graph.alloc_node_id();
                    self.graph.nodes.push(GraphNode {
                        id: lid,
                        node_type: logic_type.to_string(),
                        gx: logic_x,
                        gy: logic_y,
                        fields: self.reg.default_fields(logic_type),
                        span: span_of(st),
                        ..Default::default()
                    });
                    let w1 = self.graph.alloc_wire_id();
                    self.graph.wires.push(GraphWire {
                        id: w1,
                        from_node: x_last,
                        from_port: "status".to_string(),
                        to_node: lid,
                        to_port: "first".to_string(),
                        kind: PortKind::Status,
                        role,
                    });
                    let w2 = self.graph.alloc_wire_id();
                    self.graph.wires.push(GraphWire {
                        id: w2,
                        from_node: y_last,
                        from_port: "status".to_string(),
                        to_node: lid,
                        to_port: second_port.to_string(),
                        kind: PortKind::Status,
                        role,
                    });
                    return Some((lid, lid, logic_x + 20));
                }
                self.make_script_node(st, gx, gy)
            }
            "Subshell" => {
                // Law 2: recognize Matrix's canonical deterministic stream fan-out subshell!
                if !has_redirs {
                    if let Some(res) = self.try_parse_fanout_subshell(cmd, gx, gy) {
                        return Some(res);
                    }
                }
                self.make_script_node(st, gx, gy)
            }
            "ForClause" => {
                if self.reg.get("for-each").is_some() {
                    if let Some(res) = self.try_parse_for_each(st, cmd, gx, gy) {
                        return Some(res);
                    }
                }
                self.make_script_node(st, gx, gy)
            }
            "WhileClause" => {
                if self.reg.get("while-lines").is_some() {
                    if let Some(res) = self.try_parse_while_lines(st, cmd, gx, gy) {
                        return Some(res);
                    }
                }
                self.make_script_node(st, gx, gy)
            }
            "IfClause" => {
                if self.reg.get("if-cond").is_some() {
                    if let Some(res) = self.try_parse_if_cond(st, cmd, gx, gy) {
                        return Some(res);
                    }
                }
                self.make_script_node(st, gx, gy)
            }
            "FuncDecl" => {
                if self.reg.get("func-def").is_some() {
                    if let Some(res) = self.try_parse_func_decl(st, cmd, gx, gy) {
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
                        if e1 <= self.src.len() {
                            let slice = self.src[s0..e1].trim();
                            if let Some((ntype, fields)) = match_custom_pipeline_node(slice, self.reg) {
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
        // Expected: [ _m1=$(mktemp), trap 'rm -f "$_m1"' EXIT, producer > "$_m1", consumer1 < "$_m1", ... ]
        if stmts.len() < 4 {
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
        if !trap_txt.starts_with("trap ") || !trap_txt.contains(&var_name) {
            return None;
        }
        // Statement 2 must redirect `>` into `"$_mN"`
        let prod_stmt = &stmts[2];
        if !stmt_has_redir_to_var(prod_stmt, ">", &var_name) {
            return None;
        }
        // Strip the trailing `> "$_mN"` from producer text and parse it cleanly
        let prod_raw = strip_redir_span(self.src, prod_stmt, ">", &var_name)?;
        let prod_sub = parse_bash_to_graph(&prod_raw, self.reg, false).ok()?;
        let prod_out_id = self.merge_subgraph(prod_sub, gx, gy)?;
        let prod_first_id = self.graph.nodes.iter().rev().take(8).last().map(|n| n.id).unwrap_or(prod_out_id);
        let branch_x = self
            .graph
            .nodes
            .iter()
            .find(|n| n.id == prod_out_id)
            .map(|n| n.gx + 20)
            .unwrap_or(gx + 20);

        let mut last_branch_out = prod_out_id;
        let mut cur_branch_y = gy;
        for cons_st in &stmts[3..] {
            let cons_raw = strip_redir_span(self.src, cons_st, "<", &var_name)?;
            let cons_sub = parse_bash_to_graph(&cons_raw, self.reg, false).ok()?;
            let first_idx_before = self.graph.nodes.len();
            let cons_out = self.merge_subgraph(cons_sub, branch_x, cur_branch_y)?;
            let cons_in = self.graph.nodes.get(first_idx_before)?.id;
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

    fn try_parse_while_lines(&mut self, st: &Value, wc: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        if wc.get("Until").and_then(|v| v.as_bool()) == Some(true) {
            return None;
        }
        let cond_stmts = wc.get("Cond")?.as_array()?;
        if cond_stmts.len() != 1 {
            return None;
        }
        let cond_txt = slice_span(self.src, &cond_stmts[0]).trim().trim_end_matches(';').trim();
        let var = cond_txt
            .strip_prefix("IFS= read -r ")
            .or_else(|| cond_txt.strip_prefix("read -r "))?
            .trim();
        if !crate::quoting::is_valid_ident(var) {
            return None;
        }
        let do_stmts = wc.get("Do")?.as_array()?;
        if do_stmts.is_empty() || do_stmts.len() > 24 {
            return None;
        }
        let raw_span = slice_span(self.src, st);
        let is_multiline = raw_span.contains('\n');
        let mut body_parts = Vec::new();
        for ds in do_stmts {
            let txt = slice_span(self.src, ds).trim().trim_end_matches(';').trim();
            if txt.is_empty() {
                continue;
            }
            body_parts.push(dedent_block(txt));
        }
        let sep = if is_multiline || body_parts.iter().any(|p| p.contains('\n')) { "\n" } else { "; " };
        let mut fields = self.reg.default_fields("while-lines");
        fields.insert("var".into(), Value::String(var.to_string()));
        fields.insert("body".into(), Value::String(body_parts.join(sep)));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "while-lines".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 22))
    }

    fn try_parse_if_cond(&mut self, st: &Value, ic: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        let cond_stmts = ic.get("Cond")?.as_array()?;
        let then_stmts = ic.get("Then")?.as_array()?;
        if cond_stmts.len() != 1 || then_stmts.is_empty() || then_stmts.len() > 24 {
            return None;
        }
        let cond = slice_span(self.src, &cond_stmts[0]).trim().trim_end_matches(';').trim();
        if cond.is_empty() || cond.contains('\n') {
            return None;
        }
        let raw_span = slice_span(self.src, st);
        let is_multiline = raw_span.contains('\n');
        let mut then_parts = Vec::new();
        for ts in then_stmts {
            let txt = slice_span(self.src, ts).trim().trim_end_matches(';').trim();
            if txt.is_empty() {
                continue;
            }
            then_parts.push(dedent_block(txt));
        }
        let mut else_parts = Vec::new();
        if let Some(el) = ic.get("Else") {
            if !el.is_null() {
                // If `Else` has its own `Cond` (i.e. `elif`), preserve verbatim in a Script node!
                let has_elif = el
                    .get("Cond")
                    .and_then(|c| c.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                if has_elif {
                    return None;
                }
                let el_then = el.get("Then")?.as_array()?;
                if el_then.len() > 24 {
                    return None;
                }
                for es in el_then {
                    let txt = slice_span(self.src, es).trim().trim_end_matches(';').trim();
                    if txt.is_empty() {
                        continue;
                    }
                    else_parts.push(dedent_block(txt));
                }
            }
        }
        let then_sep = if is_multiline || then_parts.iter().any(|p| p.contains('\n')) { "\n" } else { "; " };
        let else_sep = if is_multiline || else_parts.iter().any(|p| p.contains('\n')) { "\n" } else { "; " };
        let mut fields = self.reg.default_fields("if-cond");
        fields.insert("cond".into(), Value::String(cond.to_string()));
        fields.insert("then_body".into(), Value::String(then_parts.join(then_sep)));
        fields.insert("else_body".into(), Value::String(else_parts.join(else_sep)));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "if-cond".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 22))
    }

    fn try_parse_for_each(&mut self, st: &Value, fc: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        let lp = fc.get("Loop")?;
        if lp.get("Type")?.as_str()? != "WordIter" {
            return None;
        }
        let var = lp.get("Name")?.get("Value")?.as_str()?.to_string();
        let items = lp.get("Items")?.as_array()?;
        let mut pat_items = Vec::with_capacity(items.len());
        for w in items {
            let raw_w = slice_span(self.src, w);
            // Keep dynamic variable/array expansions (`"${ARR[@]}"`, `$(...)`) verbatim in a Script node
            if raw_w.contains('$') || raw_w.contains('`') {
                return None;
            }
            pat_items.push(word_literal(w).unwrap_or_else(|| raw_w.to_string()));
        }
        let pat_raw = pat_items.join(" ");
        let do_stmts = fc.get("Do")?.as_array()?;
        if do_stmts.len() > 24 {
            return None;
        }
        let raw_span = slice_span(self.src, st);
        let is_multiline = raw_span.contains('\n');
        let mut body_parts = Vec::new();
        for ds in do_stmts {
            let txt = slice_span(self.src, ds).trim().trim_end_matches(';').trim();
            if txt.is_empty() {
                continue;
            }
            // Skip Matrix's empty-glob guard `[ -e "$f" ] || continue`
            if txt == format!("[ -e \"${var}\" ] || continue") || txt == format!("[[ -e \"${var}\" ]] || continue") {
                continue;
            }
            body_parts.push(dedent_block(txt));
        }
        let sep = if is_multiline || body_parts.iter().any(|p| p.contains('\n')) { "\n" } else { "; " };
        let mut fields = self.reg.default_fields("for-each");
        fields.insert("var".into(), Value::String(var));
        fields.insert("pattern".into(), Value::String(pat_raw));
        fields.insert("body".into(), Value::String(body_parts.join(sep)));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "for-each".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 22))
    }

    fn try_parse_func_decl(&mut self, st: &Value, fd: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        let name = fd.get("Name")?.get("Value")?.as_str()?.trim();
        if !crate::quoting::is_valid_ident(name) {
            return None;
        }
        let body_st = fd.get("Body")?;
        let has_body_redirs = body_st
            .get("Redirs")
            .and_then(|r| r.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if has_body_redirs {
            return None;
        }
        let body_cmd = body_st.get("Cmd")?;
        if body_cmd.get("Type")?.as_str()? != "Block" {
            return None;
        }
        let lb = body_cmd.get("Lbrace")?.get("Offset")?.as_u64()? as usize;
        let rb = body_cmd.get("Rbrace")?.get("Offset")?.as_u64()? as usize;
        if lb + 1 > rb || rb > self.src.len() {
            return None;
        }
        let inner_raw = &self.src[lb + 1..rb];
        let body = dedent_block(inner_raw.trim_matches(|c| c == '\r' || c == '\n'));
        let body = if !body.contains('\n') {
            body.trim().trim_end_matches(';').trim().to_string()
        } else {
            body
        };
        let mut fields = self.reg.default_fields("func-def");
        fields.insert("name".into(), Value::String(name.to_string()));
        fields.insert("body".into(), Value::String(body));
        let nid = self.graph.alloc_node_id();
        self.graph.nodes.push(GraphNode {
            id: nid,
            node_type: "func-def".to_string(),
            gx,
            gy,
            fields,
            span: span_of(st),
            ..Default::default()
        });
        Some((nid, nid, gx + 22))
    }

    fn parse_call_expr(&mut self, st: &Value, gx: i32, gy: i32) -> Option<(u32, u32, i32)> {
        // Check for recognized factory node (including wired scalar arg `"$(...)"` or `"$_vN"`)
        if let Some(matched) = match_call_expr(self.src, st, self.reg) {
            let mut node_gx = gx;
            let mut wired_sources: Vec<(String, u32)> = Vec::new();
            for (field_name, arg_src) in matched.wired_fields {
                match arg_src {
                    WiredArgSource::CmdSubst(inner_cmd) => {
                        if let Ok(sub) = parse_bash_to_graph(&inner_cmd, self.reg, false) {
                            if let Some(prod_id) = self.merge_subgraph(sub, gx, gy + 12) {
                                wired_sources.push((field_name, prod_id));
                                node_gx = node_gx.max(gx + 20);
                            }
                        }
                    }
                    WiredArgSource::VarRef(vname) => {
                        if let Some(&prod_id) = self.var_producers.get(&vname) {
                            wired_sources.push((field_name, prod_id));
                        }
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

fn find_matching_redir<'a>(st: &'a Value, op: &str, var_name: &str) -> Option<&'a Value> {
    if let Some(redirs) = st.get("Redirs").and_then(|r| r.as_array()) {
        if let Some(r) = redirs.iter().find(|r| {
            r.get("Op").and_then(|o| o.as_str()) == Some(op)
                && r.get("Word").and_then(word_param_ref).as_deref() == Some(var_name)
        }) {
            return Some(r);
        }
    }
    if let Some(cmd) = st.get("Cmd") {
        if cmd.get("Type").and_then(|t| t.as_str()) == Some("BinaryCmd")
            && cmd.get("Op").and_then(|o| o.as_str()) == Some("|")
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

fn strip_redir_span(src: &str, st: &Value, op: &str, var_name: &str) -> Option<String> {
    let (st_s, st_e) = span_of(st)?;
    let target_r = find_matching_redir(st, op, var_name)?;
    let (rs, re) = span_of(target_r)?;
    if rs < st_s || re > st_e || st_e > src.len() {
        return None;
    }
    let before = src[st_s..rs].trim();
    let after = src[re..st_e].trim();
    let combined = format!("{before} {after}").trim().to_string();
    // Unwrap `{ inner; }` group emitted for multi-stage fan-out branches
    if st
        .get("Cmd")
        .and_then(|c| c.get("Type"))
        .and_then(|t| t.as_str())
        == Some("Block")
    {
        if let Some(inner) = combined.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            return Some(inner.trim().trim_end_matches(';').trim().to_string());
        }
    }
    Some(combined)
}

enum WiredArgSource {
    CmdSubst(String),
    VarRef(String),
}

struct MatchedCall {
    node_type: String,
    fields: HashMap<String, Value>,
    wired_fields: Vec<(String, WiredArgSource)>,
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

    // Structured matchers for primitives with key/value flags (only active when registered in `reg`!)
    if (cmd_name == "head" || cmd_name == "tail") && args.len() == 3 {
        let ntype = if cmd_name == "head" { "take-lines" } else { "tail-lines" };
        if reg.get(ntype).is_some() && word_literal(&args[1]).as_deref() == Some("-n") {
            if let Some(n_str) = word_literal(&args[2]) {
                if let Ok(n) = n_str.parse::<i64>() {
                    let mut fields = reg.default_fields(ntype);
                    fields.insert("count".into(), Value::Number(n.into()));
                    return Some(MatchedCall {
                        node_type: ntype.into(),
                        fields,
                        wired_fields: Vec::new(),
                    });
                }
            }
        }
    }
    if cmd_name == "awk" && reg.get("awk").is_some() && (args.len() == 2 || args.len() == 4) {
        if args.len() == 2 {
            if let Some(prog) = word_literal(&args[1]) {
                let mut fields = reg.default_fields("awk");
                fields.insert("program".into(), Value::String(prog));
                fields.insert("sep".into(), Value::String(String::new()));
                return Some(MatchedCall {
                    node_type: "awk".into(),
                    fields,
                    wired_fields: Vec::new(),
                });
            }
        } else if args.len() == 4 && word_literal(&args[1]).as_deref() == Some("-F") {
            if let (Some(sep), Some(prog)) = (word_literal(&args[2]), word_literal(&args[3])) {
                let mut fields = reg.default_fields("awk");
                fields.insert("sep".into(), Value::String(sep));
                fields.insert("program".into(), Value::String(prog));
                return Some(MatchedCall {
                    node_type: "awk".into(),
                    fields,
                    wired_fields: Vec::new(),
                });
            }
        }
    }
    if cmd_name == "jq" && reg.get("jq").is_some() && args.len() >= 2 && args.len() <= 4 {
        let mut raw = false;
        let mut compact = false;
        let mut filter = None;
        let mut ok_jq = true;
        for a in &args[1..] {
            let Some(lit) = word_literal(a) else {
                ok_jq = false;
                break;
            };
            if lit == "-r" || lit == "--raw-output" {
                raw = true;
            } else if lit == "-c" || lit == "--compact-output" {
                compact = true;
            } else if lit == "-rc" || lit == "-cr" {
                raw = true;
                compact = true;
            } else if !lit.starts_with('-') && filter.is_none() {
                filter = Some(lit);
            } else {
                ok_jq = false;
                break;
            }
        }
        if ok_jq {
            if let Some(flt) = filter {
                let mut fields = reg.default_fields("jq");
                fields.insert("filter".into(), Value::String(flt));
                fields.insert("raw".into(), Value::Bool(raw));
                fields.insert("compact".into(), Value::Bool(compact));
                return Some(MatchedCall {
                    node_type: "jq".into(),
                    fields,
                    wired_fields: Vec::new(),
                });
            }
        }
    }
    if cmd_name == "cut" && reg.get("cut-cols").is_some() && args.len() == 5
        && word_literal(&args[1]).as_deref() == Some("-d")
        && word_literal(&args[3]).as_deref() == Some("-f")
    {
        if let (Some(d), Some(f)) = (word_literal(&args[2]), word_literal(&args[4])) {
            let mut fields = reg.default_fields("cut-cols");
            fields.insert("delim".into(), Value::String(d));
            fields.insert("fields".into(), Value::String(f));
            return Some(MatchedCall {
                node_type: "cut-cols".into(),
                fields,
                wired_fields: Vec::new(),
            });
        }
    }
    if cmd_name == "fzf" && reg.get("fzf").is_some() {
        let mut multi = false;
        let mut prompt = String::new();
        let mut preview_cmd = String::new();
        let mut ok_fzf = true;
        let mut idx = 1;
        while idx < args.len() {
            let Some(lit) = word_literal(&args[idx]) else {
                ok_fzf = false;
                break;
            };
            if lit == "-m" || lit == "--multi" {
                multi = true;
                idx += 1;
            } else if lit == "--prompt" && idx + 1 < args.len() {
                if let Some(v) = word_literal(&args[idx + 1]) {
                    prompt = v;
                    idx += 2;
                } else {
                    ok_fzf = false;
                    break;
                }
            } else if lit == "--preview" && idx + 1 < args.len() {
                if let Some(v) = word_literal(&args[idx + 1]) {
                    preview_cmd = v;
                    idx += 2;
                } else {
                    ok_fzf = false;
                    break;
                }
            } else {
                ok_fzf = false;
                break;
            }
        }
        if ok_fzf {
            let mut fields = reg.default_fields("fzf");
            fields.insert("multi".into(), Value::Bool(multi));
            fields.insert("prompt".into(), Value::String(prompt));
            fields.insert("preview_cmd".into(), Value::String(preview_cmd));
            return Some(MatchedCall {
                node_type: "fzf".into(),
                fields,
                wired_fields: Vec::new(),
            });
        }
    }
    if cmd_name == "curl" && reg.get("curl").is_some() && args.len() >= 2 && args.len() <= 5 {
        let mut silent = false;
        let mut method = "GET".to_string();
        let mut url = None;
        let mut ok_curl = true;
        let mut idx = 1;
        while idx < args.len() {
            let Some(lit) = word_literal(&args[idx]) else {
                ok_curl = false;
                break;
            };
            if lit == "-sS" || lit == "-s" {
                silent = true;
                idx += 1;
            } else if lit == "-X" && idx + 1 < args.len() {
                if let Some(m) = word_literal(&args[idx + 1]) {
                    if matches!(m.as_str(), "GET" | "POST" | "PUT" | "DELETE") {
                        method = m;
                        idx += 2;
                        continue;
                    }
                }
                ok_curl = false;
                break;
            } else if !lit.starts_with('-') && url.is_none() {
                url = Some(lit);
                idx += 1;
            } else {
                ok_curl = false;
                break;
            }
        }
        if ok_curl {
            if let Some(u) = url {
                let mut fields = reg.default_fields("curl");
                fields.insert("silent".into(), Value::Bool(silent));
                fields.insert("method".into(), Value::String(method));
                fields.insert("url".into(), Value::String(u));
                return Some(MatchedCall {
                    node_type: "curl".into(),
                    fields,
                    wired_fields: Vec::new(),
                });
            }
        }
    }
    if cmd_name == "sed" && reg.get("replace-text").is_some() && args.len() == 2 {
        if let Some(expr) = word_literal(&args[1]) {
            if let Some((find, repl, all)) = parse_sed_subst(&expr) {
                let mut fields = reg.default_fields("replace-text");
                fields.insert("find".into(), Value::String(find));
                fields.insert("replace".into(), Value::String(repl));
                fields.insert("all".into(), Value::Bool(all));
                return Some(MatchedCall {
                    node_type: "replace-text".into(),
                    fields,
                    wired_fields: Vec::new(),
                });
            }
        }
    }
    if cmd_name == "find" && reg.get("find-files").is_some() && (args.len() == 4 || args.len() == 6) {
        if let Some(dir) = word_literal(&args[1]) {
            if args.len() == 4 && word_literal(&args[2]).as_deref() == Some("-name") {
                if let Some(pat) = word_literal(&args[3]) {
                    let mut fields = reg.default_fields("find-files");
                    fields.insert("dir".into(), Value::String(dir));
                    fields.insert("pattern".into(), Value::String(pat));
                    fields.insert("files_only".into(), Value::Bool(false));
                    return Some(MatchedCall {
                        node_type: "find-files".into(),
                        fields,
                        wired_fields: Vec::new(),
                    });
                }
            } else if args.len() == 6
                && word_literal(&args[2]).as_deref() == Some("-type")
                && word_literal(&args[3]).as_deref() == Some("f")
                && word_literal(&args[4]).as_deref() == Some("-name")
            {
                if let Some(pat) = word_literal(&args[5]) {
                    let mut fields = reg.default_fields("find-files");
                    fields.insert("dir".into(), Value::String(dir));
                    fields.insert("pattern".into(), Value::String(pat));
                    fields.insert("files_only".into(), Value::Bool(true));
                    return Some(MatchedCall {
                        node_type: "find-files".into(),
                        fields,
                        wired_fields: Vec::new(),
                    });
                }
            }
        }
    }

    for item in reg.all() {
        let Some(read) = &item.spec.read else {
            continue;
        };
        if read.command != cmd_name {
            continue;
        }
        let mut fields = reg.default_fields(&item.spec.id);
        // Reset switch flags to false before parsing actual flags present
        for c in &item.spec.ui.controls {
            if c.widget == "switch" {
                fields.insert(c.field.clone(), Value::Bool(false));
            }
        }
        let mut seen_required: Vec<String> = Vec::new();
        let mut positionals: Vec<&Value> = Vec::new();
        let mut after_eoo = false;
        let mut ok = true;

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
                            continue;
                        }
                        if read.required_flags.contains(&lit) {
                            seen_required.push(lit);
                            continue;
                        }
                        // Unknown flag (e.g. `grep -P`) -> fall back to plain Command node!
                        ok = false;
                        break;
                    }
                }
            }
            positionals.push(arg);
        }
        if !ok {
            continue;
        }
        if !read.required_flags.iter().all(|rf| seen_required.contains(rf)) {
            continue;
        }
        if positionals.len() != read.positional.len() {
            // Allow `cat` with multiple file args joined cleanly
            if !(item.spec.id == "read-file" && !positionals.is_empty()) {
                continue;
            }
        }

        let mut wired_fields = Vec::new();
        if item.spec.id == "read-file" && positionals.len() > 1 {
            let mut lits = Vec::new();
            for w in &positionals {
                if let Some(lit) = word_literal(w) {
                    lits.push(lit);
                } else {
                    return None;
                }
            }
            fields.insert("paths".into(), Value::String(lits.join(" ")));
        } else {
            for (pos_w, fname) in positionals.iter().zip(read.positional.iter()) {
                if let Some(inner) = word_cmd_subst(src, pos_w) {
                    wired_fields.push((fname.clone(), WiredArgSource::CmdSubst(inner.to_string())));
                    fields.insert(fname.clone(), Value::String(String::new()));
                } else if let Some(vref) = word_param_ref(pos_w) {
                    if is_matrix_fanout_var(&vref) {
                        wired_fields.push((fname.clone(), WiredArgSource::VarRef(vref)));
                        fields.insert(fname.clone(), Value::String(String::new()));
                    } else if item.spec.id == "read-file" && fname == "paths" {
                        fields.insert(fname.clone(), Value::String(format!("${vref}")));
                    } else {
                        // Preserve dynamic `$VAR` args losslessly via Command node so quoting never turns `$VAR` literal!
                        return None;
                    }
                } else if let Some(lit) = word_literal(pos_w) {
                    fields.insert(fname.clone(), Value::String(lit));
                } else {
                    return None;
                }
            }
        }

        return Some(MatchedCall {
            node_type: item.spec.id.clone(),
            fields,
            wired_fields,
        });
    }
    None
}

fn parse_sed_subst(expr: &str) -> Option<(String, String, bool)> {
    let rest = expr.strip_prefix('s')?;
    let mut chars = rest.chars();
    let delim = chars.next()?;
    if delim != '/' && delim != '|' {
        return None;
    }
    let parts: Vec<&str> = chars.as_str().split(delim).collect();
    if parts.len() != 3 {
        return None;
    }
    let all = match parts[2] {
        "g" => true,
        "" => false,
        _ => return None,
    };
    Some((parts[0].to_string(), parts[1].to_string(), all))
}

/// Match multi-stage custom `.toml` nodes (like `top-errors`) against a bash slice via template extraction.
/// Only matches non-factory custom nodes so built-in control/logic nodes (e.g. `and-then` whose dummy run is `"true"`)
/// NEVER falsely match plain bash commands like `|| true`!
fn match_custom_pipeline_node(slice: &str, reg: &NodeRegistry) -> Option<(String, HashMap<String, Value>)> {
    let norm = normalize_ws(slice);
    for item in reg.all() {
        if item.has_factory_default || item.spec.read.is_some() || item.spec.id == "script" || item.spec.id == "command" {
            continue;
        }
        let Some(run) = &item.spec.bash.run else {
            continue;
        };
        let norm_tpl = normalize_ws(run);
        if let Some(extracted) = match_single_slot_template(&norm_tpl, &norm, &item.spec.ui.controls) {
            let mut fields = reg.default_fields(&item.spec.id);
            for (k, v) in extracted {
                fields.insert(k, v);
            }
            return Some((item.spec.id.clone(), fields));
        }
    }
    None
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn dedent_block(s: &str) -> String {
    if !s.contains('\n') {
        return s.trim().to_string();
    }
    let min_indent = s
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ' || b == b'\t').count())
        .min()
        .unwrap_or(0);
    s.lines()
        .map(|l| {
            if l.trim().is_empty() {
                ""
            } else if l.len() >= min_indent {
                &l[min_indent..]
            } else {
                l.trim_start()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn match_single_slot_template(
    tpl: &str,
    text: &str,
    controls: &[crate::nodes::ControlSpec],
) -> Option<HashMap<String, Value>> {
    let mut out = HashMap::new();
    // Collect exact `{field}` placeholders declared in `controls` (ignoring bash/awk braces like `{print $3}`).
    let mut found: Vec<(&crate::nodes::ControlSpec, usize, usize)> = Vec::new();
    for c in controls {
        let token = format!("{{{}}}", c.field);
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
    let middle = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
    match ctrl.widget.as_str() {
        "stepper" => {
            let n: i64 = middle.trim().parse().ok()?;
            out.insert(ctrl.field.clone(), Value::Number(n.into()));
            Some(out)
        }
        _ => {
            let unq = middle.trim().trim_matches('\'').to_string();
            out.insert(ctrl.field.clone(), Value::String(unq));
            Some(out)
        }
    }
}
