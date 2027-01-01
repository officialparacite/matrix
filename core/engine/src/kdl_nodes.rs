//! Declarative `.kdl` node & UI layout parser with exact `line:col` diagnostics.
//!
//! Supports KDL v2 (`#true`/`#false`, `#"..."#` raw strings) with automatic KDL v1
//! ergonomic fallback (`true`/`false`) so hand-editing node faceplates feels effortless.
use crate::nodes::{
    BashSpec, ControlSpec, ExitSpec, NodeFileSpec, PortSpec, PortsSpec, ReadSpec, RecipeSpec,
    UiSpec,
};
use crate::protocol::{LayoutItemView, NodeEffect, PortKind, PortMode};
use kdl::{KdlDocument, KdlNode, KdlValue};
use std::collections::{BTreeMap, HashMap};

/// Clean starter `.kdl` template shown when clicking `+ New (.kdl)` in the UI Maker.
pub const STARTER_KDL_TEMPLATE: &str = r#"// Custom Matrix node — edit layout & bash, then press Ctrl+S to save!
node "my-node" name="my-node" family="yours" effect="pure" summary="Custom bash node" {
  words "custom"

  ports {
    in "in" kind="stream" help="stdin"
    out "out" kind="stream" help="stdout"
    out "status" kind="status" help="exit status"
  }

  bash run="grep {ignore_case} {pattern}" end_of_options="--"

  layout {
    row {
      text-input "pattern" label="Pattern" default="" placeholder="type text…" port=#true flex=1 help="text to match"
    }
    row {
      toggle "ignore_case" label="-i case" flag="-i" default=#true width="half" help="ignore letter case"
    }
    preview lines=1
  }
}
"#;

/// Convert a byte offset in `src` into 1-indexed `(line, col)`.
fn byte_offset_to_line_col(src: &str, offset: usize) -> (usize, usize) {
    let clamped = offset.min(src.len());
    let prefix = &src[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = prefix
        .rsplit_once('\n')
        .map(|(_, tail)| tail.chars().count() + 1)
        .unwrap_or_else(|| prefix.chars().count() + 1);
    (line, col)
}

fn format_kdl_error(src: &str, err: &kdl::KdlError) -> String {
    if let Some(diag) = err.diagnostics.first() {
        let (line, col) = byte_offset_to_line_col(src, diag.span.offset());
        let msg = diag
            .message
            .as_deref()
            .or(diag.label.as_deref())
            .unwrap_or("KDL syntax error");
        return format!("KDL syntax error at line {line}, col {col}: {msg}");
    }
    format!("KDL syntax error: {err}")
}

/// Rewrite bare `=true` / `=false` / `=null` property values (outside strings & `//` comments)
/// to KDL v2 `#true` / `#false` / `#null` so mixing v2 raw strings (`#"..."#`) with ergonomic
/// `default=true` / `port=true` always parses cleanly.
fn normalize_bare_kdl_keywords(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 16);
    let mut i = 0;
    let mut in_str = false;
    let mut raw_hashes: Option<usize> = None;
    let mut in_line_comment = false;

    while i < len {
        let b = bytes[i];
        if in_line_comment {
            out.push(b as char);
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if let Some(h) = raw_hashes {
            out.push(b as char);
            if b == b'"' && i + h < len && bytes[i + 1..i + 1 + h].iter().all(|&c| c == b'#') {
                for _ in 0..h {
                    out.push('#');
                }
                i += 1 + h;
                raw_hashes = None;
                continue;
            }
            i += 1;
            continue;
        }
        if in_str {
            out.push(b as char);
            if b == b'\\' && i + 1 < len {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            in_line_comment = true;
            out.push_str("//");
            i += 2;
            continue;
        }
        if b == b'#' {
            let mut h = 0;
            while i + h < len && bytes[i + h] == b'#' {
                h += 1;
            }
            if i + h < len && bytes[i + h] == b'"' {
                out.push_str(&raw[i..=i + h]);
                raw_hashes = Some(h);
                i += h + 1;
                continue;
            }
        }
        if b == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b == b'=' {
            out.push('=');
            i += 1;
            for kw in ["true", "false", "null"] {
                if raw[i..].starts_with(kw) {
                    let after = bytes.get(i + kw.len()).copied();
                    let boundary = after
                        .map(|c| c.is_ascii_whitespace() || matches!(c, b';' | b'{' | b'}' | b')'))
                        .unwrap_or(true);
                    if boundary {
                        out.push('#');
                        out.push_str(kw);
                        i += kw.len();
                        break;
                    }
                }
            }
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Parse KDL v2 first; then ergonomic mixed keywords (`=true` + `#"..."#`); then KDL v1.
pub fn parse_kdl_doc(raw: &str) -> Result<KdlDocument, String> {
    match KdlDocument::parse(raw) {
        Ok(doc) => Ok(doc),
        Err(v2_err) => {
            let norm = normalize_bare_kdl_keywords(raw);
            if norm != raw {
                if let Ok(doc) = KdlDocument::parse(&norm) {
                    return Ok(doc);
                }
            }
            match KdlDocument::parse_v1(raw) {
                Ok(doc) => Ok(doc),
                Err(_) => Err(format_kdl_error(raw, &v2_err)),
            }
        }
    }
}

fn prop_str<'a>(node: &'a KdlNode, key: &str) -> Option<&'a str> {
    node.get(key).and_then(|v| v.as_string())
}

fn prop_bool(node: &KdlNode, key: &str) -> Option<bool> {
    node.get(key).and_then(|v| v.as_bool())
}

fn prop_i64(node: &KdlNode, key: &str) -> Option<i64> {
    node.get(key).and_then(|v| v.as_integer()).and_then(|n| i64::try_from(n).ok())
}

fn arg_str<'a>(node: &'a KdlNode, idx: usize) -> Option<&'a str> {
    node.entries()
        .iter()
        .filter(|e| e.name().is_none())
        .nth(idx)
        .and_then(|e| e.value().as_string())
}

fn arg_i64(node: &KdlNode, idx: usize) -> Option<i64> {
    node.entries()
        .iter()
        .filter(|e| e.name().is_none())
        .nth(idx)
        .and_then(|e| e.value().as_integer())
        .and_then(|n| i64::try_from(n).ok())
}

fn kdl_val_to_toml(v: &KdlValue) -> toml::Value {
    if let Some(s) = v.as_string() {
        toml::Value::String(s.to_string())
    } else if let Some(b) = v.as_bool() {
        toml::Value::Boolean(b)
    } else if let Some(n) = v.as_integer() {
        toml::Value::Integer(i64::try_from(n).unwrap_or(0))
    } else if let Some(f) = v.as_float() {
        toml::Value::Float(f)
    } else {
        toml::Value::String(String::new())
    }
}

fn parse_effect(s: &str) -> Result<NodeEffect, String> {
    match s {
        "pure" => Ok(NodeEffect::Pure),
        "reads" => Ok(NodeEffect::Reads),
        "changes" => Ok(NodeEffect::Changes),
        "interactive" => Ok(NodeEffect::Interactive),
        "unknown" => Ok(NodeEffect::Unknown),
        other => Err(format!("unknown effect '{other}' (expected pure | reads | changes | interactive | unknown)")),
    }
}

fn parse_port_kind(s: &str) -> Result<PortKind, String> {
    match s {
        "stream" => Ok(PortKind::Stream),
        "value" => Ok(PortKind::Value),
        "list" => Ok(PortKind::List),
        "status" => Ok(PortKind::Status),
        "stderr" => Ok(PortKind::Stderr),
        "trigger" => Ok(PortKind::Trigger),
        "any" => Ok(PortKind::Any),
        other => Err(format!("unknown port kind '{other}' (expected stream | value | list | status | stderr | trigger | any)")),
    }
}

fn parse_port_mode(s: &str) -> Result<PortMode, String> {
    match s {
        "stdin" => Ok(PortMode::Stdin),
        "arg" => Ok(PortMode::Arg),
        "int" => Ok(PortMode::Int),
        "each_line" => Ok(PortMode::EachLine),
        "trigger" => Ok(PortMode::Trigger),
        other => Err(format!("unknown port mode '{other}' (expected stdin | arg | int | each_line | trigger)")),
    }
}

/// Parse a `.kdl` node file into our unified `NodeFileSpec` (including declarative `ui.layout` tree).
pub fn parse_kdl_node_spec(raw: &str) -> Result<NodeFileSpec, String> {
    let doc = parse_kdl_doc(raw)?;
    let root = doc
        .nodes()
        .iter()
        .find(|n| n.name().value() == "node")
        .ok_or_else(|| "KDL node file must declare a top-level `node \"id\" ... { ... }` block".to_string())?;

    let id = arg_str(root, 0)
        .or_else(|| prop_str(root, "id"))
        .ok_or_else(|| "top-level `node` is missing its string id (e.g. `node \"my-node\" ...`)".to_string())?
        .to_string();
    let name = prop_str(root, "name").unwrap_or(&id).to_string();
    let family = prop_str(root, "family").unwrap_or("yours").to_string();
    let effect = parse_effect(prop_str(root, "effect").unwrap_or("pure"))?;
    let summary = prop_str(root, "summary").unwrap_or("").to_string();
    let visible = prop_bool(root, "visible").unwrap_or(true);
    let resizable = prop_bool(root, "resizable").unwrap_or(false);
    let frame_top = prop_bool(root, "frame").unwrap_or(false);
    let gw_top = prop_i64(root, "gw").map(|n| n as i32);
    let gh_top = prop_i64(root, "gh").map(|n| n as i32);
    let version = prop_i64(root, "version").unwrap_or(1) as u32;

    let mut words: Vec<String> = Vec::new();
    let mut ports = PortsSpec::default();
    let mut bash = BashSpec::default();
    let mut read_spec: Option<ReadSpec> = None;
    let mut ui = UiSpec {
        frame: frame_top,
        resizable,
        gw: gw_top,
        gh: gh_top,
        ..Default::default()
    };
    let mut exit_map: BTreeMap<String, ExitSpec> = BTreeMap::new();

    if let Some(children) = root.children() {
        for child in children.nodes() {
            match child.name().value() {
                "words" => {
                    for e in child.entries() {
                        if e.name().is_none() {
                            if let Some(w) = e.value().as_string() {
                                words.push(w.to_string());
                            }
                        }
                    }
                }
                "ports" => {
                    if let Some(pdoc) = child.children() {
                        for pn in pdoc.nodes() {
                            let dir = pn.name().value();
                            if dir != "in" && dir != "out" {
                                return Err(format!("unknown ports child '{dir}' (expected `in` or `out`)"));
                            }
                            let pid = arg_str(pn, 0)
                                .or_else(|| prop_str(pn, "id"))
                                .ok_or_else(|| format!("port `{dir}` is missing an id"))?
                                .to_string();
                            let kind = parse_port_kind(prop_str(pn, "kind").unwrap_or("stream"))?;
                            let mode = match prop_str(pn, "mode") {
                                Some(m) => Some(parse_port_mode(m)?),
                                None => None,
                            };
                            let help = prop_str(pn, "help").unwrap_or("").to_string();
                            let pspec = PortSpec { id: pid, kind, mode, help };
                            if dir == "in" {
                                ports.inputs.push(pspec);
                            } else {
                                ports.outputs.push(pspec);
                            }
                        }
                    }
                }
                "bash" => {
                    if let Some(r) = prop_str(child, "run") {
                        bash.run = Some(r.to_string());
                    }
                    if let Some(s) = prop_str(child, "script") {
                        bash.script = Some(s.to_string());
                    }
                    if let Some(p) = prop_str(child, "pass") {
                        bash.pass = Some(p.to_string());
                    }
                    if let Some(eoo) = prop_str(child, "end_of_options") {
                        bash.end_of_options = Some(eoo.to_string());
                    }
                    if let Some(ar) = prop_bool(child, "arithmetic") {
                        bash.arithmetic = ar;
                    }
                    if let Some(bdoc) = child.children() {
                        for bn in bdoc.nodes() {
                            match bn.name().value() {
                                "run" => {
                                    if let Some(r) = arg_str(bn, 0) {
                                        bash.run = Some(r.to_string());
                                    }
                                }
                                "arg" | "args" => {
                                    for e in bn.entries() {
                                        if e.name().is_none() {
                                            if let Some(a) = e.value().as_string() {
                                                bash.args.push(a.to_string());
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                "read" => {
                    let mut rs = ReadSpec {
                        command: prop_str(child, "command").unwrap_or("").to_string(),
                        end_of_options: prop_str(child, "end_of_options").map(|s| s.to_string()),
                        ..Default::default()
                    };
                    if let Some(rdoc) = child.children() {
                        for rn in rdoc.nodes() {
                            match rn.name().value() {
                                "flag" => {
                                    if let (Some(fl), Some(field)) = (arg_str(rn, 0), prop_str(rn, "field")) {
                                        rs.flags.insert(fl.to_string(), field.to_string());
                                    }
                                }
                                "required-flag" | "required_flag" => {
                                    if let Some(fl) = arg_str(rn, 0) {
                                        rs.required_flags.push(fl.to_string());
                                    }
                                }
                                "positional" => {
                                    for e in rn.entries() {
                                        if e.name().is_none() {
                                            if let Some(f) = e.value().as_string() {
                                                rs.positional.push(f.to_string());
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if !rs.command.is_empty() {
                        read_spec = Some(rs);
                    }
                }
                "layout" => {
                    if let Some(b) = prop_str(child, "badge") {
                        ui.badge = Some(b.to_string());
                    }
                    if let Some(d) = prop_str(child, "display") {
                        ui.display = Some(d.to_string());
                    }
                    if let Some(fr) = prop_bool(child, "frame") {
                        ui.frame = fr;
                    }
                    if let Some(rz) = prop_bool(child, "resizable") {
                        ui.resizable = rz;
                    }
                    if let Some(w) = prop_i64(child, "gw") {
                        ui.gw = Some(w as i32);
                    }
                    if let Some(h) = prop_i64(child, "gh") {
                        ui.gh = Some(h as i32);
                    }
                    if let Some(ldoc) = child.children() {
                        ui.layout = parse_layout_children(ldoc, &mut ui.controls, 0)?;
                    }
                }
                "recipe" => {
                    let label = arg_str(child, 0)
                        .or_else(|| prop_str(child, "label"))
                        .unwrap_or("Preset")
                        .to_string();
                    let mut fields = HashMap::new();
                    for e in child.entries() {
                        if let Some(k) = e.name() {
                            let ks = k.value();
                            if ks != "label" {
                                fields.insert(ks.to_string(), kdl_val_to_toml(e.value()));
                            }
                        }
                    }
                    ui.recipes.push(RecipeSpec { label, fields });
                }
                "exit" => {
                    let code_str = arg_i64(child, 0)
                        .map(|n| n.to_string())
                        .or_else(|| arg_str(child, 0).map(|s| s.to_string()))
                        .unwrap_or_else(|| "0".to_string());
                    let means = prop_str(child, "means").unwrap_or("ok").to_string();
                    let failed = prop_bool(child, "failed").unwrap_or(code_str != "0");
                    exit_map.insert(code_str, ExitSpec { means, failed });
                }
                other => {
                    return Err(format!("unknown section '{other}' inside `node` (expected words | ports | bash | read | layout | recipe | exit)"));
                }
            }
        }
    }

    Ok(NodeFileSpec {
        version,
        id,
        name,
        family,
        effect,
        summary,
        visible,
        words,
        ports,
        bash,
        read: read_spec,
        ui,
        exit: exit_map,
    })
}

fn parse_layout_children(
    doc: &KdlDocument,
    controls: &mut Vec<ControlSpec>,
    depth: usize,
) -> Result<Vec<LayoutItemView>, String> {
    if depth > 6 {
        return Err("layout nesting depth exceeds maximum (6 levels)".to_string());
    }
    let mut items = Vec::new();
    for n in doc.nodes() {
        let tag = n.name().value();
        match tag {
            "row" => {
                let kids = match n.children() {
                    Some(cd) => parse_layout_children(cd, controls, depth + 1)?,
                    None => Vec::new(),
                };
                items.push(LayoutItemView::Row { children: kids });
            }
            "column" | "col" => {
                let kids = match n.children() {
                    Some(cd) => parse_layout_children(cd, controls, depth + 1)?,
                    None => Vec::new(),
                };
                items.push(LayoutItemView::Column { children: kids });
            }
            "preview" => {
                let lines = prop_i64(n, "lines")
                    .or_else(|| arg_i64(n, 0))
                    .unwrap_or(1)
                    .clamp(1, 6) as usize;
                items.push(LayoutItemView::Preview { lines });
            }
            "tap" | "scope" => {
                items.push(LayoutItemView::Tap);
            }
            "label" => {
                let text = arg_str(n, 0)
                    .or_else(|| prop_str(n, "text"))
                    .unwrap_or("")
                    .to_string();
                items.push(LayoutItemView::Label { text });
            }
            "divider" => {
                items.push(LayoutItemView::Divider);
            }
            "text-input" | "glob-input" | "file-input" | "code-input" | "toggle" | "stepper" | "select" => {
                let field = arg_str(n, 0)
                    .or_else(|| prop_str(n, "field"))
                    .ok_or_else(|| format!("layout widget `{tag}` is missing its field name"))?
                    .to_string();
                let widget = match tag {
                    "text-input" => "text",
                    "glob-input" => "glob",
                    "file-input" => "file",
                    "code-input" => "code",
                    "toggle" => "switch",
                    "stepper" => "stepper",
                    "select" => "select",
                    _ => "text",
                }
                .to_string();
                let label = prop_str(n, "label").unwrap_or(&field).to_string();
                let placeholder = prop_str(n, "placeholder").unwrap_or("").to_string();
                let width = prop_str(n, "width").map(|s| s.to_string());
                let flex = prop_i64(n, "flex").map(|v| v.clamp(1, 12) as u32);
                let language = prop_str(n, "language").map(|s| s.to_string());
                let lines = prop_i64(n, "lines").map(|v| v.clamp(1, 12) as usize);
                let flag = prop_str(n, "flag").map(|s| s.to_string());
                let default = n.get("default").map(kdl_val_to_toml);
                let min = prop_i64(n, "min");
                let max = prop_i64(n, "max");
                let port = prop_bool(n, "port").unwrap_or(false);
                let mode = match prop_str(n, "mode") {
                    Some(m) => Some(parse_port_mode(m)?),
                    None => None,
                };
                let help = prop_str(n, "help").unwrap_or("").to_string();
                let mut options: Vec<String> = Vec::new();
                if let Some(opts_str) = prop_str(n, "options") {
                    for part in opts_str.split(',') {
                        let t = part.trim();
                        if !t.is_empty() {
                            options.push(t.to_string());
                        }
                    }
                }
                if options.is_empty() {
                    if let Some(odoc) = n.children() {
                        for on in odoc.nodes() {
                            if on.name().value() == "option" {
                                if let Some(v) = arg_str(on, 0) {
                                    options.push(v.to_string());
                                }
                            }
                        }
                    }
                }

                if !controls.iter().any(|c| c.field == field) {
                    controls.push(ControlSpec {
                        field: field.clone(),
                        label: label.clone(),
                        widget: widget.clone(),
                        flag,
                        default,
                        min,
                        max,
                        options,
                        port,
                        mode,
                        help,
                    });
                }

                items.push(LayoutItemView::Control {
                    field,
                    widget,
                    label,
                    placeholder,
                    width,
                    flex,
                    language,
                    lines,
                });
            }
            other => {
                return Err(format!(
                    "unknown layout item '{other}' (expected row | column | text-input | glob-input | file-input | code-input | toggle | stepper | select | preview | tap | label | divider)"
                ));
            }
        }
    }
    Ok(items)
}

/// Synthesize a clean default `LayoutItemView` tree for legacy `.toml` user nodes.
pub fn synthesize_default_layout(spec: &NodeFileSpec) -> Vec<LayoutItemView> {
    if !spec.ui.layout.is_empty() {
        return spec.ui.layout.clone();
    }
    if spec.ui.display.as_deref() == Some("scope") || spec.ui.display.as_deref() == Some("tap") {
        return vec![LayoutItemView::Tap];
    }
    let mut out = Vec::new();
    let mut toggles = Vec::new();
    for c in &spec.ui.controls {
        if c.widget == "switch" || c.widget == "stepper" {
            toggles.push(LayoutItemView::Control {
                field: c.field.clone(),
                widget: c.widget.clone(),
                label: c.label.clone(),
                placeholder: String::new(),
                width: Some("auto".into()),
                flex: None,
                language: None,
                lines: None,
            });
        } else {
            out.push(LayoutItemView::Row {
                children: vec![LayoutItemView::Control {
                    field: c.field.clone(),
                    widget: c.widget.clone(),
                    label: c.label.clone(),
                    placeholder: c.help.clone(),
                    width: None,
                    flex: Some(1),
                    language: None,
                    lines: None,
                }],
            });
        }
    }
    if !toggles.is_empty() {
        out.push(LayoutItemView::Row { children: toggles });
    }
    out.push(LayoutItemView::Preview { lines: 1 });
    out
}

/// Format a newly-saved custom bash snippet as a clean `.kdl` node file.
pub fn render_saved_kdl(id: &str, name: &str, family: &str, effect: &str, bash_body: &str) -> String {
    let clean_name = name.replace('"', "");
    // Use KDL v2 raw string `#"..."#` when bash contains quotes or backslashes!
    let run_attr = if bash_body.contains('"') || bash_body.contains('\\') {
        format!("#\"{bash_body}\"#")
    } else {
        format!("\"{bash_body}\"")
    };
    format!(
        "// Custom Matrix node saved from canvas\nnode \"{id}\" name=\"{clean_name}\" family=\"{family}\" effect=\"{effect}\" summary=\"Custom bash node\" {{\n  words \"{id}\" \"custom\"\n\n  ports {{\n    in \"in\" kind=\"stream\" help=\"stdin\"\n    out \"out\" kind=\"stream\" help=\"stdout\"\n    out \"status\" kind=\"status\" help=\"exit status\"\n  }}\n\n  bash run={run_attr}\n\n  layout {{\n    preview lines=1\n  }}\n}}\n"
    )
}
