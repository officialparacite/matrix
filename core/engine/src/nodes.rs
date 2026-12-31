//! Versioned (`version = 1`) TOML node registry for factory and user bash nodes.
//!
//! Supports inline `[bash].run` templates and confined external `[bash].script`
//! files (`./file.sh` inside the node's own directory). Hard-bounded to 256 nodes.
use crate::protocol::{NodeEffect, PaletteCategory, PaletteNodeView, PalettePortHint, PortKind, PortMode};
use crate::quoting::{has_control_chars, is_valid_ident, needs_end_of_options, quote_arg, quote_glob, sanitize_slug, split_extra_flags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub const MAX_REGISTRY_NODES: usize = 256;

const FACTORY_TOMLS: &[(&str, &str)] = &[
    // I/O
    ("read-file", include_str!("../../../nodes/sources/read-file.toml")),
    ("print", include_str!("../../../nodes/sources/print.toml")),
    ("save-copy", include_str!("../../../nodes/files/save-copy.toml")),
    ("fzf", include_str!("../../../nodes/io/fzf.toml")),
    ("curl", include_str!("../../../nodes/io/curl.toml")),
    ("probe", include_str!("../../../nodes/sources/probe.toml")),
    // Text
    ("keep-lines", include_str!("../../../nodes/filters/keep-lines.toml")),
    ("replace-text", include_str!("../../../nodes/filters/replace-text.toml")),
    ("awk", include_str!("../../../nodes/text/awk.toml")),
    ("jq", include_str!("../../../nodes/text/jq.toml")),
    ("cut-cols", include_str!("../../../nodes/filters/cut-cols.toml")),
    ("sort-lines", include_str!("../../../nodes/filters/sort-lines.toml")),
    ("take-lines", include_str!("../../../nodes/filters/take-lines.toml")),
    ("tail-lines", include_str!("../../../nodes/filters/tail-lines.toml")),
    ("count-lines", include_str!("../../../nodes/math/count-lines.toml")),
    // Variables
    ("set-var", include_str!("../../../nodes/variables/set-var.toml")),
    ("math", include_str!("../../../nodes/math/math.toml")),
    // Conditions
    ("if-cond", include_str!("../../../nodes/logic/if-cond.toml")),
    ("compare", include_str!("../../../nodes/logic/compare.toml")),
    ("and-then", include_str!("../../../nodes/logic/and-then.toml")),
    ("or-else", include_str!("../../../nodes/logic/or-else.toml")),
    // Loops
    ("for-each", include_str!("../../../nodes/flow/for-each.toml")),
    ("while-lines", include_str!("../../../nodes/flow/while-lines.toml")),
    // Files
    ("find-files", include_str!("../../../nodes/files/find-files.toml")),
    ("write-file", include_str!("../../../nodes/files/write-file.toml")),
    ("make-dir", include_str!("../../../nodes/files/make-dir.toml")),
    // Shell
    ("script", include_str!("../../../nodes/structure/script.toml")),
    ("command", include_str!("../../../nodes/structure/command.toml")),
    ("func-def", include_str!("../../../nodes/structure/func-def.toml")),
    ("block", include_str!("../../../nodes/structure/block.toml")),
];

pub fn is_factory_node_id(id: &str) -> bool {
    FACTORY_TOMLS.iter().any(|&(fid, _)| fid == id)
}

pub fn normalize_family(fam: &str) -> &'static str {
    match fam {
        "io" | "sources" => "io",
        "text" | "filters" | "math" => "text",
        "variables" | "vars" => "variables",
        "conditions" | "logic" => "conditions",
        "loops" | "flow" => "loops",
        "files" => "files",
        "shell" | "structure" => "shell",
        "yours" => "yours",
        _ => "yours",
    }
}

const SAMPLE_USER_TOP_ERRORS: &str = include_str!("../../../nodes/samples/top-errors.toml");

pub fn port_display_label(id: &str) -> String {
    match id {
        "in" => "stdin".to_string(),
        "out" => "stdout".to_string(),
        "status" => "exit".to_string(),
        "stderr" => "stderr".to_string(),
        "trigger" => "when".to_string(),
        other => other.strip_prefix("arg:").unwrap_or(other).to_string(),
    }
}

pub const CATEGORY_GRID: &[(&str, &str)] = &[
    ("io", "I/O"),
    ("text", "Text"),
    ("variables", "Variables"),
    ("conditions", "Conditions"),
    ("loops", "Loops"),
    ("files", "Files"),
    ("shell", "Shell"),
    ("yours", "Yours"),
];

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PortSpec {
    pub id: String,
    pub kind: PortKind,
    #[serde(default)]
    pub mode: Option<PortMode>,
    #[serde(default)]
    pub help: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct PortsSpec {
    #[serde(default, rename = "in")]
    pub inputs: Vec<PortSpec>,
    #[serde(default, rename = "out")]
    pub outputs: Vec<PortSpec>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct BashSpec {
    #[serde(default)]
    pub run: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub pass: Option<String>, // "env" | "args"
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub end_of_options: Option<String>,
    #[serde(default)]
    pub arithmetic: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ReadSpec {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub flags: HashMap<String, String>,
    #[serde(default)]
    pub required_flags: Vec<String>,
    #[serde(default)]
    pub positional: Vec<String>,
    #[serde(default)]
    pub end_of_options: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ControlSpec {
    pub field: String,
    pub label: String,
    pub widget: String, // text | glob | switch | stepper | select | file
    #[serde(default)]
    pub flag: Option<String>,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub port: bool,
    #[serde(default)]
    pub mode: Option<PortMode>,
    #[serde(default)]
    pub help: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RecipeSpec {
    pub label: String,
    #[serde(default)]
    pub fields: HashMap<String, toml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct UiSpec {
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub frame: bool,
    #[serde(default, rename = "control")]
    pub controls: Vec<ControlSpec>,
    #[serde(default, rename = "recipe")]
    pub recipes: Vec<RecipeSpec>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExitSpec {
    pub means: String,
    #[serde(default)]
    pub failed: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NodeFileSpec {
    #[serde(default = "default_ver")]
    pub version: u32,
    pub id: String,
    pub name: String,
    pub family: String,
    pub effect: NodeEffect,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub ports: PortsSpec,
    #[serde(default)]
    pub bash: BashSpec,
    #[serde(default)]
    pub read: Option<ReadSpec>,
    #[serde(default)]
    pub ui: UiSpec,
    #[serde(default)]
    pub exit: BTreeMap<String, ExitSpec>,
}

fn default_ver() -> u32 {
    1
}

#[derive(Debug, Clone)]
pub struct RegisteredNode {
    pub spec: NodeFileSpec,
    pub toml_source: String,
    pub is_user: bool,
    pub has_factory_default: bool,
    pub is_factory_override: bool,
    pub base_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct NodeRegistry {
    nodes: BTreeMap<String, RegisteredNode>,
    order: Vec<String>,
}

impl NodeRegistry {
    pub fn load(project_cwd: Option<&str>) -> Self {
        let mut reg = Self {
            nodes: BTreeMap::new(),
            order: Vec::new(),
        };
        for &(_id, raw) in FACTORY_TOMLS {
            if let Ok(mut spec) = toml::from_str::<NodeFileSpec>(raw) {
                spec.family = normalize_family(&spec.family).to_string();
                reg.insert(RegisteredNode {
                    spec,
                    toml_source: raw.to_string(),
                    is_user: false,
                    has_factory_default: true,
                    is_factory_override: false,
                    base_dir: None,
                });
            }
        }
        // Built-in sample custom user node in Yours (overridden if user edits it in ~/.config/matrix/nodes)
        if let Ok(mut spec) = toml::from_str::<NodeFileSpec>(SAMPLE_USER_TOP_ERRORS) {
            spec.family = normalize_family(&spec.family).to_string();
            reg.insert(RegisteredNode {
                spec,
                toml_source: SAMPLE_USER_TOP_ERRORS.to_string(),
                is_user: true,
                has_factory_default: false,
                is_factory_override: false,
                base_dir: None,
            });
        }
        if let Some(dir) = user_nodes_dir() {
            reg.load_dir(&dir);
        }
        if let Some(cwd) = project_cwd {
            let proj = Path::new(cwd).join(".matrix").join("nodes");
            if proj.is_dir() {
                reg.load_dir(&proj);
            }
        }
        reg
    }

    fn insert(&mut self, item: RegisteredNode) {
        if self.nodes.len() >= MAX_REGISTRY_NODES && !self.nodes.contains_key(&item.spec.id) {
            return;
        }
        let id = item.spec.id.clone();
        if !self.nodes.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.nodes.insert(id, item);
    }

    fn load_dir(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("toml"))
            .collect();
        files.sort();
        for p in files.into_iter().take(MAX_REGISTRY_NODES) {
            let Ok(raw) = std::fs::read_to_string(&p) else {
                continue;
            };
            if raw.len() > 64 * 1024 {
                continue;
            }
            if let Ok(mut spec) = parse_and_validate_spec(&raw, Some(dir)) {
                spec.family = normalize_family(&spec.family).to_string();
                let is_fac = is_factory_node_id(&spec.id);
                self.insert(RegisteredNode {
                    spec,
                    toml_source: raw,
                    is_user: !is_fac,
                    has_factory_default: is_fac,
                    is_factory_override: is_fac,
                    base_dir: Some(dir.to_path_buf()),
                });
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<&RegisteredNode> {
        self.nodes.get(id)
    }

    pub fn all(&self) -> impl Iterator<Item = &RegisteredNode> {
        self.order.iter().filter_map(|id| self.nodes.get(id))
    }

    /// Resolve how a receiving input port consumes an incoming wire when compiling to Bash.
    /// Defaults cleanly by PortKind / control widget so every existing `.toml` remains compatible.
    pub fn input_port_mode(&self, node_type: &str, port_id: &str) -> PortMode {
        let Some(r) = self.get(node_type) else {
            return if port_id.starts_with("arg:") { PortMode::Arg } else { PortMode::Stdin };
        };
        if let Some(p) = r.spec.ports.inputs.iter().find(|p| p.id == port_id) {
            return p.mode.unwrap_or_else(|| match p.kind {
                PortKind::Stream | PortKind::Stderr | PortKind::Any => PortMode::Stdin,
                PortKind::Value => PortMode::Arg,
                PortKind::List => PortMode::EachLine,
                PortKind::Status | PortKind::Trigger => PortMode::Trigger,
            });
        }
        let field = port_id.strip_prefix("arg:").unwrap_or(port_id);
        if let Some(c) = r.spec.ui.controls.iter().find(|c| c.field == field) {
            return c.mode.unwrap_or_else(|| {
                if c.widget == "stepper" {
                    PortMode::Int
                } else {
                    PortMode::Arg
                }
            });
        }
        if port_id.starts_with("arg:") {
            PortMode::Arg
        } else {
            PortMode::Stdin
        }
    }

    /// True when a node's `[bash]` template already evaluates inside Bash `$(( ... ))` or `(( ... ))`.
    pub fn is_arithmetic_node(&self, node_type: &str) -> bool {
        self.get(node_type).map(|r| r.spec.bash.arithmetic).unwrap_or(false)
    }

    /// True when a node wraps a CLI command and exposes the universal `Extra flags` escape hatch.
    pub fn supports_extra_flags(&self, node_type: &str) -> bool {
        if matches!(
            node_type,
            "script"
                | "command"
                | "block"
                | "probe"
                | "set-var"
                | "math"
                | "compare"
                | "and-then"
                | "or-else"
                | "if-cond"
                | "for-each"
                | "while-lines"
                | "func-def"
                | "write-file"
        ) {
            return false;
        }
        self.get(node_type)
            .map(|r| r.spec.bash.run.is_some() && !r.spec.bash.arithmetic && !r.spec.ui.frame)
            .unwrap_or(false)
    }

    /// Primary CLI executable name for `--help` flag suggestions (strictly validated).
    pub fn primary_binary(&self, node_type: &str) -> Option<String> {
        let mapped = match node_type {
            "read-file" => Some("cat"),
            "print" => Some("echo"),
            "save-copy" => Some("tee"),
            "fzf" => Some("fzf"),
            "curl" => Some("curl"),
            "keep-lines" => Some("grep"),
            "replace-text" => Some("sed"),
            "awk" => Some("awk"),
            "jq" => Some("jq"),
            "cut-cols" => Some("cut"),
            "sort-lines" => Some("sort"),
            "take-lines" => Some("head"),
            "tail-lines" => Some("tail"),
            "count-lines" => Some("wc"),
            "find-files" => Some("find"),
            "make-dir" => Some("mkdir"),
            _ => None,
        };
        if let Some(b) = mapped {
            return Some(b.to_string());
        }
        let r = self.get(node_type)?;
        let run = r.spec.bash.run.as_deref()?;
        let first = run.split_whitespace().next()?;
        if !first.is_empty()
            && first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            Some(first.to_string())
        } else {
            None
        }
    }

    pub fn default_fields(&self, node_type: &str) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        if let Some(reg) = self.get(node_type) {
            for c in &reg.spec.ui.controls {
                let v = match &c.default {
                    Some(tv) => toml_to_json(tv),
                    None => match c.widget.as_str() {
                        "switch" => Value::Bool(false),
                        "stepper" => Value::Number(1.into()),
                        _ => Value::String(String::new()),
                    },
                };
                map.insert(c.field.clone(), v);
            }
        }
        map
    }

    /// Render a node's bash command given field values and any wired scalar arg substitutions.
    pub fn render_bash(
        &self,
        node_type: &str,
        fields: &HashMap<String, Value>,
        wired_args: &HashMap<String, String>,
    ) -> String {
        let Some(reg) = self.get(node_type) else {
            return fields
                .get("raw")
                .or_else(|| fields.get("code"))
                .and_then(|v| v.as_str())
                .unwrap_or("true")
                .to_string();
        };
        let spec = &reg.spec;

        if node_type == "script" {
            let code = fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
            return if code.is_empty() { ":".to_string() } else { code.to_string() };
        }
        if node_type == "command" {
            let raw = fields.get("raw").and_then(|v| v.as_str()).unwrap_or("").trim();
            return if raw.is_empty() { "true".to_string() } else { raw.to_string() };
        }
        if node_type == "block" {
            let code = fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
            let body = if code.is_empty() { ":" } else { code };
            let wrap_cwd = fields.get("wrap_cwd").and_then(|v| v.as_bool()).unwrap_or(false);
            let block_cwd = fields.get("block_cwd").and_then(|v| v.as_str()).unwrap_or("").trim();
            let scope_mode = fields.get("scope_mode").and_then(|v| v.as_str()).unwrap_or("subshell");
            if wrap_cwd && !block_cwd.is_empty() {
                return format!("( cd {} && {body} )", quote_arg(block_cwd));
            }
            if scope_mode == "group" {
                let clean = body.trim_end_matches(';').trim();
                return format!("{{ {clean}; }}");
            }
            // Isolated subshell (default for multi-statement blocks; clean bare command for simple pipelines)
            if body.contains('\n') || body.contains(';') || body.contains("&&") || body.contains("||") {
                return format!("( {body} )");
            }
            return body.to_string();
        }
        if node_type == "func-def" && !reg.is_factory_override {
            let name_raw = fields
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("process")
                .trim();
            let name = if is_valid_ident(name_raw) { name_raw } else { "process" };
            let body_raw = fields
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("echo \"$1\"")
                .trim();
            let body = if body_raw.is_empty() { ":" } else { body_raw };
            if body.contains('\n') {
                return format!("{name}() {{\n{}\n}}", indent_multiline(body));
            }
            let clean = body.trim_end_matches(';').trim();
            let clean = if clean.is_empty() { ":" } else { clean };
            return format!("{name}() {{ {clean}; }}");
        }
        if node_type == "print" && !reg.is_factory_override {
            let no_nl = fields.get("no_newline").and_then(|v| v.as_bool()).unwrap_or(false);
            let extra = extra_flags_str(fields);
            let text_expr = if let Some(w) = wired_args.get("text") {
                w.clone()
            } else {
                let raw_t = fields.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if raw_t.contains('$') {
                    double_quote_interpolated(raw_t)
                } else {
                    quote_arg(raw_t)
                }
            };
            let mut parts = vec!["echo".to_string()];
            if !extra.is_empty() {
                parts.push(extra);
            }
            if no_nl {
                parts.push("-n".to_string());
            }
            parts.push(text_expr);
            return parts.join(" ");
        }
        if node_type == "for-each" {
            let var = fields.get("var").and_then(|v| v.as_str()).unwrap_or("f");
            let var = if is_valid_ident(var) { var } else { "f" };
            let pat = fields.get("pattern").and_then(|v| v.as_str()).unwrap_or("*.log").trim();
            let body_raw = fields
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("echo \"$f\"")
                .trim();
            let body = if body_raw.is_empty() { ":" } else { body_raw };
            let is_glob = wired_args.contains_key("items")
                || pat.contains('*')
                || pat.contains('?')
                || pat.contains('[');
            let items_expr = if let Some(w) = wired_args.get("items") {
                w.clone()
            } else if is_glob {
                quote_glob(pat)
            } else {
                let words: Vec<String> = pat.split_whitespace().map(quote_arg).collect();
                if words.is_empty() {
                    "''".to_string()
                } else {
                    words.join(" ")
                }
            };
            if body.contains('\n') {
                let guard = if is_glob {
                    format!("  [ -e \"${var}\" ] || continue\n")
                } else {
                    String::new()
                };
                return format!(
                    "for {var} in {items_expr}; do\n{guard}{}\ndone",
                    indent_multiline(body)
                );
            }
            let clean = body.trim_end_matches(';').trim();
            let clean = if clean.is_empty() { ":" } else { clean };
            return if is_glob {
                format!("for {var} in {items_expr}; do [ -e \"${var}\" ] || continue; {clean}; done")
            } else {
                format!("for {var} in {items_expr}; do {clean}; done")
            };
        }
        if node_type == "while-lines" {
            let var = fields.get("var").and_then(|v| v.as_str()).unwrap_or("line");
            let var = if is_valid_ident(var) { var } else { "line" };
            let body_raw = fields
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("echo \"$line\"")
                .trim();
            let body = if body_raw.is_empty() { ":" } else { body_raw };
            if body.contains('\n') {
                return format!(
                    "while IFS= read -r {var}; do\n{}\ndone",
                    indent_multiline(body)
                );
            }
            let clean = body.trim_end_matches(';').trim();
            let clean = if clean.is_empty() { ":" } else { clean };
            return format!("while IFS= read -r {var}; do {clean}; done");
        }
        if node_type == "set-var" && !reg.is_factory_override {
            let name_raw = fields.get("name").and_then(|v| v.as_str()).unwrap_or("VAR").trim();
            let name = if is_valid_ident(name_raw) { name_raw } else { "VAR" };
            let exported = fields.get("exported").and_then(|v| v.as_bool()).unwrap_or(false);
            let literal = fields.get("literal").and_then(|v| v.as_bool()).unwrap_or(false);
            let val_expr = if let Some(w) = wired_args.get("value") {
                w.clone()
            } else {
                let raw_val = fields.get("value").and_then(|v| v.as_str()).unwrap_or("");
                if literal {
                    quote_arg(raw_val)
                } else if raw_val.starts_with("$(")
                    || (raw_val.starts_with('"') && raw_val.ends_with('"') && raw_val.len() >= 2 && raw_val.contains('$'))
                {
                    raw_val.to_string()
                } else if raw_val.contains('$') {
                    // Formatted / interpolated Bash string: auto-double-quote so `$VAR`, `${VAR}`, `$(cmd)` expand cleanly!
                    let mut escaped = String::with_capacity(raw_val.len() + 4);
                    let mut prev_bs = false;
                    for ch in raw_val.chars() {
                        if ch == '"' && !prev_bs {
                            escaped.push('\\');
                        }
                        escaped.push(ch);
                        prev_bs = ch == '\\' && !prev_bs;
                    }
                    format!("\"{escaped}\"")
                } else {
                    quote_arg(raw_val)
                }
            };
            return if exported {
                format!("export {name}={val_expr}")
            } else {
                format!("{name}={val_expr}")
            };
        }
        if node_type == "if-cond" && !reg.is_factory_override {
            let cond = fields.get("cond").and_then(|v| v.as_str()).unwrap_or("[ -f app.log ]").trim();
            let cond = if cond.is_empty() { "true" } else { cond };
            let then_raw = fields.get("then_body").and_then(|v| v.as_str()).unwrap_or("true").trim();
            let then_b = if then_raw.is_empty() { ":" } else { then_raw };
            let else_b = fields.get("else_body").and_then(|v| v.as_str()).unwrap_or("").trim();
            if then_b.contains('\n') || else_b.contains('\n') {
                return if else_b.is_empty() {
                    format!("if {cond}; then\n{}\nfi", indent_multiline(then_b))
                } else {
                    format!(
                        "if {cond}; then\n{}\nelse\n{}\nfi",
                        indent_multiline(then_b),
                        indent_multiline(else_b)
                    )
                };
            }
            let then_one = then_b.trim_end_matches(';').trim();
            let then_one = if then_one.is_empty() { ":" } else { then_one };
            let else_one = else_b.trim_end_matches(';').trim();
            return if else_one.is_empty() {
                format!("if {cond}; then {then_one}; fi")
            } else {
                format!("if {cond}; then {then_one}; else {else_one}; fi")
            };
        }
        if node_type == "replace-text" && !reg.is_factory_override {
            let find = wired_args
                .get("find")
                .cloned()
                .unwrap_or_else(|| fields.get("find").and_then(|v| v.as_str()).unwrap_or("").to_string());
            let repl = wired_args
                .get("replace")
                .cloned()
                .unwrap_or_else(|| fields.get("replace").and_then(|v| v.as_str()).unwrap_or("").to_string());
            let all = fields.get("all").and_then(|v| v.as_bool()).unwrap_or(true);
            let delim = if find.contains('/') || repl.contains('/') { '|' } else { '/' };
            let gflag = if all { "g" } else { "" };
            let expr = format!("s{delim}{find}{delim}{repl}{delim}{gflag}");
            let extra = extra_flags_str(fields);
            return if extra.is_empty() {
                format!("sed {}", quote_arg(&expr))
            } else {
                format!("sed {extra} {}", quote_arg(&expr))
            };
        }
        if node_type == "find-files" && !reg.is_factory_override {
            let dir = wired_args
                .get("dir")
                .cloned()
                .unwrap_or_else(|| {
                    let d = fields.get("dir").and_then(|v| v.as_str()).unwrap_or(".").trim();
                    quote_arg(if d.is_empty() { "." } else { d })
                });
            let pat = wired_args
                .get("pattern")
                .cloned()
                .unwrap_or_else(|| {
                    let p = fields.get("pattern").and_then(|v| v.as_str()).unwrap_or("*");
                    quote_arg(p)
                });
            let files_only = fields.get("files_only").and_then(|v| v.as_bool()).unwrap_or(false);
            let extra = extra_flags_str(fields);
            let mut parts = vec![format!("find {dir}")];
            if !extra.is_empty() {
                parts.push(extra);
            }
            if files_only {
                parts.push("-type f".to_string());
            }
            parts.push(format!("-name {pat}"));
            return parts.join(" ");
        }
        if node_type == "awk" && !reg.is_factory_override {
            let prog = fields
                .get("program")
                .and_then(|v| v.as_str())
                .unwrap_or("{ print $1 }");
            let sep = wired_args
                .get("sep")
                .cloned()
                .unwrap_or_else(|| {
                    let s = fields.get("sep").and_then(|v| v.as_str()).unwrap_or("");
                    if s.is_empty() { String::new() } else { quote_arg(s) }
                });
            let extra = extra_flags_str(fields);
            let mut parts = vec!["awk".to_string()];
            if !extra.is_empty() {
                parts.push(extra);
            }
            if !sep.is_empty() {
                parts.push(format!("-F {sep}"));
            }
            parts.push(quote_arg(prog));
            return parts.join(" ");
        }
        if node_type == "fzf" && !reg.is_factory_override {
            let multi = fields.get("multi").and_then(|v| v.as_bool()).unwrap_or(false);
            let prompt = wired_args
                .get("prompt")
                .cloned()
                .unwrap_or_else(|| {
                    let p = fields.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
                    if p.is_empty() { String::new() } else { quote_arg(p) }
                });
            let preview_cmd = fields
                .get("preview_cmd")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let extra = extra_flags_str(fields);
            let mut parts = vec!["fzf".to_string()];
            if !extra.is_empty() {
                parts.push(extra);
            }
            if multi {
                parts.push("-m".to_string());
            }
            if !prompt.is_empty() {
                parts.push(format!("--prompt {prompt}"));
            }
            if !preview_cmd.is_empty() {
                parts.push(format!("--preview {}", quote_arg(preview_cmd)));
            }
            return parts.join(" ");
        }
        if node_type == "curl" && !reg.is_factory_override {
            let silent = fields.get("silent").and_then(|v| v.as_bool()).unwrap_or(true);
            let method = fields
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or("GET")
                .trim();
            let url = wired_args
                .get("url")
                .cloned()
                .unwrap_or_else(|| {
                    let u = fields.get("url").and_then(|v| v.as_str()).unwrap_or("https://httpbin.org/get").trim();
                    if u.contains('$') {
                        format!("\"{}\"", u.replace('"', "\\\""))
                    } else {
                        quote_arg(u)
                    }
                });
            let extra = extra_flags_str(fields);
            let mut parts = vec!["curl".to_string()];
            if !extra.is_empty() {
                parts.push(extra);
            }
            if silent {
                parts.push("-sS".to_string());
            }
            if matches!(method, "POST" | "PUT" | "DELETE") {
                parts.push(format!("-X {method}"));
            }
            parts.push(url);
            return parts.join(" ");
        }
        if node_type == "write-file" && !reg.is_factory_override {
            let append = fields.get("append").and_then(|v| v.as_bool()).unwrap_or(false);
            let file = wired_args
                .get("file")
                .cloned()
                .unwrap_or_else(|| {
                    let f = fields.get("file").and_then(|v| v.as_str()).unwrap_or("out.txt").trim();
                    if f.contains('$') {
                        format!("\"{}\"", f.replace('"', "\\\""))
                    } else {
                        quote_arg(f)
                    }
                });
            let op = if append { ">>" } else { ">" };
            return format!(": {op} {file}");
        }

        // External confined script = "./foo.sh"
        if let Some(script_rel) = &spec.bash.script {
            if let Some(dir) = &reg.base_dir {
                if let Ok(abs) = resolve_confined_script(dir, script_rel) {
                    let pass = spec.bash.pass.as_deref().unwrap_or("env");
                    let path_q = quote_arg(&abs.to_string_lossy());
                    if pass == "args" {
                        let mut parts = vec![path_q];
                        for fname in &spec.bash.args {
                            parts.push(format_control_value(spec, fname, fields, wired_args));
                        }
                        return parts.join(" ");
                    } else {
                        let mut env_parts = Vec::new();
                        for c in &spec.ui.controls {
                            let env_k = format!("MATRIX_{}", c.field.to_ascii_uppercase());
                            let raw_val = format_control_value(spec, &c.field, fields, wired_args);
                            env_parts.push(format!("{env_k}={raw_val}"));
                        }
                        env_parts.push(path_q);
                        return env_parts.join(" ");
                    }
                }
            }
        }

        let template = spec.bash.run.as_deref().unwrap_or("true");
        let mut rendered = String::with_capacity(template.len() + 24);
        let mut rest = template;
        let mut inserted_eoo = false;
        while let Some(open) = rest.find('{') {
            rendered.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                let slot = &after[..close];
                let ctrl = spec.ui.controls.iter().find(|c| c.field == slot);
                let val_str = if let Some(wired) = wired_args.get(slot) {
                    if let Some(eoo) = &spec.bash.end_of_options {
                        if !inserted_eoo && ctrl.map(|c| c.widget != "switch").unwrap_or(true) {
                            inserted_eoo = true;
                            format!("{eoo} {wired}")
                        } else {
                            wired.clone()
                        }
                    } else {
                        wired.clone()
                    }
                } else if let Some(c) = ctrl {
                    match c.widget.as_str() {
                        "switch" => {
                            let on = fields.get(&c.field).and_then(|v| v.as_bool()).unwrap_or(false);
                            if on {
                                c.flag.clone().unwrap_or_default()
                            } else {
                                String::new()
                            }
                        }
                        "stepper" => {
                            let n = fields.get(&c.field).and_then(|v| v.as_i64()).unwrap_or(5);
                            let n = n.clamp(c.min.unwrap_or(i64::MIN), c.max.unwrap_or(i64::MAX));
                            n.to_string()
                        }
                        "glob" => {
                            let s = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
                            quote_glob_or_var(s)
                        }
                        "select" => {
                            let raw = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
                            let chosen = if c.options.iter().any(|o| o == raw) {
                                raw
                            } else {
                                c.options.first().map(|s| s.as_str()).unwrap_or(raw)
                            };
                            if spec.bash.arithmetic {
                                chosen.to_string()
                            } else {
                                quote_arg(chosen)
                            }
                        }
                        _ => {
                            let s = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
                            if spec.bash.arithmetic || c.mode == Some(PortMode::Int) {
                                sanitize_arith_operand(s)
                            } else {
                                let q = quote_arg(s);
                                if let Some(eoo) = &spec.bash.end_of_options {
                                    if !inserted_eoo && needs_end_of_options(s) {
                                        inserted_eoo = true;
                                        format!("{eoo} {q}")
                                    } else {
                                        q
                                    }
                                } else {
                                    q
                                }
                            }
                        }
                    }
                } else {
                    // Not a declared control field — preserve literal `{...}` (e.g. awk `{print $3}` or `${var}`)!
                    format!("{{{slot}}}")
                };
                rendered.push_str(&val_str);
                rest = &after[close + 1..];
            } else {
                rendered.push('{');
                rest = after;
            }
        }
        rendered.push_str(rest);
        let collapsed = collapse_spaces(&rendered);
        if self.supports_extra_flags(node_type) {
            let extra = extra_flags_str(fields);
            if !extra.is_empty() {
                return inject_extra_flags_after_cmd(&collapsed, &extra);
            }
        }
        collapsed
    }

    pub fn to_palette_views(&self) -> Vec<PaletteCategory> {
        CATEGORY_GRID
            .iter()
            .map(|&(cid, label)| {
                let nodes = self
                    .all()
                    .filter(|r| r.spec.family == cid && r.spec.id != "block")
                    .map(|r| {
                        let mini_widget = if r.spec.ui.frame {
                            "frame"
                        } else if r.spec.ui.display.as_deref() == Some("scope") {
                            "scope"
                        } else if r.spec.ui.display.as_deref() == Some("big_num") {
                            "big_num"
                        } else if r.spec.ui.controls.iter().any(|c| c.widget == "stepper") {
                            "stepper"
                        } else if r.spec.ui.controls.iter().any(|c| c.widget == "switch") {
                            "text_toggle"
                        } else if r.spec.ui.controls.iter().any(|c| c.widget == "file" || c.widget == "glob") {
                            "file"
                        } else {
                            "code"
                        };
                        let defaults = self.default_fields(&r.spec.id);
                        let cmd_hint = if r.spec.id == "script" {
                            "bash".to_string()
                        } else if r.spec.id == "probe" {
                            "live scope".to_string()
                        } else if r.spec.id == "for-each" {
                            "for f in".to_string()
                        } else if r.spec.id == "func-def" {
                            "fn() { ... }".to_string()
                        } else if r.spec.id == "top-errors" {
                            "awk|uniq|head".to_string()
                        } else {
                            self.render_bash(&r.spec.id, &defaults, &HashMap::new())
                        };
                        let sample = match mini_widget {
                            "big_num" => "42".to_string(),
                            "stepper" => format!(
                                "- {} +",
                                r.spec
                                    .ui
                                    .controls
                                    .iter()
                                    .find(|c| c.widget == "stepper")
                                    .and_then(|c| c.default.as_ref())
                                    .and_then(|v| v.as_integer())
                                    .unwrap_or(5)
                            ),
                            "frame" => match r.spec.id.as_str() {
                                "if-cond" => "if / else".to_string(),
                                "while-lines" => "while read".to_string(),
                                "func-def" => "fn() { }".to_string(),
                                "block" => "sub-grid".to_string(),
                                _ => "for f".to_string(),
                            },
                            _ => r
                                .spec
                                .ui
                                .controls
                                .first()
                                .and_then(|c| c.default.as_ref())
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .unwrap_or("…")
                                .to_string(),
                        };
                        let mut ins_info: Vec<PalettePortHint> = r
                            .spec
                            .ports
                            .inputs
                            .iter()
                            .map(|p| PalettePortHint {
                                kind: p.kind,
                                label: port_display_label(&p.id),
                            })
                            .collect();
                        for c in &r.spec.ui.controls {
                            if c.port {
                                ins_info.push(PalettePortHint {
                                    kind: PortKind::Value,
                                    label: c.label.clone(),
                                });
                            }
                        }
                        let outs_info: Vec<PalettePortHint> = r
                            .spec
                            .ports
                            .outputs
                            .iter()
                            .map(|p| PalettePortHint {
                                kind: p.kind,
                                label: port_display_label(&p.id),
                            })
                            .collect();
                        let ins: Vec<PortKind> = ins_info.iter().map(|p| p.kind).collect();
                        let outs: Vec<PortKind> = outs_info.iter().map(|p| p.kind).collect();
                        PaletteNodeView {
                            node_type: r.spec.id.clone(),
                            name: r.spec.name.clone(),
                            family: r.spec.family.clone(),
                            effect: r.spec.effect,
                            summary: r.spec.summary.clone(),
                            words: r.spec.words.clone(),
                            cmd_hint,
                            ports_in: ins,
                            ports_out: outs,
                            ports_in_info: ins_info,
                            ports_out_info: outs_info,
                            mini_widget: mini_widget.to_string(),
                            sample,
                            is_user_node: r.is_user,
                            can_delete: r.base_dir.is_some() && !r.has_factory_default,
                            has_factory_default: r.has_factory_default,
                            is_factory_override: r.is_factory_override,
                            toml_source: r.toml_source.clone(),
                        }
                    })
                    .collect();
                PaletteCategory {
                    id: cid.to_string(),
                    label: label.to_string(),
                    nodes,
                }
            })
            .collect()
    }
}

fn quote_glob_or_var(raw: &str) -> String {
    let t = raw.trim().trim_matches('"');
    let var_inner = t
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| t.strip_prefix('$'));
    if let Some(v) = var_inner {
        if is_valid_ident(v) || (v.len() == 1 && v.as_bytes()[0].is_ascii_digit()) {
            return format!("\"${v}\"");
        }
    }
    quote_glob(raw)
}

fn indent_multiline(body: &str) -> String {
    if body.contains("<<") {
        return body.to_string();
    }
    body.lines()
        .map(|l| if l.trim().is_empty() { String::new() } else { format!("  {l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

fn double_quote_interpolated(raw: &str) -> String {
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        return raw.to_string();
    }
    let mut escaped = String::with_capacity(raw.len() + 4);
    let mut prev_bs = false;
    for ch in raw.chars() {
        if ch == '"' && !prev_bs {
            escaped.push('\\');
        }
        escaped.push(ch);
        prev_bs = ch == '\\' && !prev_bs;
    }
    format!("\"{escaped}\"")
}

fn extra_flags_str(fields: &HashMap<String, Value>) -> String {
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

fn inject_extra_flags_after_cmd(cmd: &str, extra: &str) -> String {
    let trimmed = cmd.trim();
    if let Some(sp) = trimmed.find(char::is_whitespace) {
        format!("{} {extra}{}", &trimmed[..sp], &trimmed[sp..])
    } else {
        format!("{trimmed} {extra}")
    }
}

fn sanitize_arith_operand(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "0".to_string();
    }
    if t.parse::<i64>().is_ok() {
        return t.to_string();
    }
    // Accept `$VAR`, `${VAR}`, or bare `VAR` safely as `${VAR:-0}` inside Bash arithmetic!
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

fn format_control_value(
    spec: &NodeFileSpec,
    field: &str,
    fields: &HashMap<String, Value>,
    wired_args: &HashMap<String, String>,
) -> String {
    if let Some(w) = wired_args.get(field) {
        return w.clone();
    }
    let ctrl = spec.ui.controls.iter().find(|c| c.field == field);
    match ctrl.map(|c| c.widget.as_str()) {
        Some("stepper") => fields.get(field).and_then(|v| v.as_i64()).unwrap_or(1).to_string(),
        Some("switch") => {
            if fields.get(field).and_then(|v| v.as_bool()).unwrap_or(false) {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Some("glob") => {
            let raw = fields.get(field).and_then(|v| v.as_str()).unwrap_or("");
            quote_glob_or_var(raw)
        }
        _ => quote_arg(fields.get(field).and_then(|v| v.as_str()).unwrap_or("")),
    }
}

fn collapse_spaces(s: &str) -> String {
    // Collapse double spaces outside single/double quotes (from omitted off-switches)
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

pub fn toml_to_json_pub(v: &toml::Value) -> Value {
    toml_to_json(v)
}

fn toml_to_json(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(n) => Value::Number((*n).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f).map(Value::Number).unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_to_json).collect()),
        _ => Value::Null,
    }
}

pub fn user_nodes_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("matrix").join("nodes"));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".config").join("matrix").join("nodes"))
}

/// Ensure external `script = "./foo.sh"` stays strictly inside `base_dir` (no `..` or symlink escape).
pub fn resolve_confined_script(base_dir: &Path, script_rel: &str) -> Result<PathBuf, String> {
    if has_control_chars(script_rel) || script_rel.is_empty() {
        return Err("script path contains invalid characters".to_string());
    }
    let rel = Path::new(script_rel);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("script path must be relative to the node directory without '..'".to_string());
    }
    let canon_dir = std::fs::canonicalize(base_dir)
        .map_err(|e| format!("node directory unreadable: {e}"))?;
    let joined = canon_dir.join(rel);
    let canon_script = std::fs::canonicalize(&joined)
        .map_err(|e| format!("external script not found ({script_rel}): {e}"))?;
    if !canon_script.starts_with(&canon_dir) {
        return Err("external script symlink escapes node directory".to_string());
    }
    Ok(canon_script)
}

/// Parse & validate a node `.toml` (schema version, id, control widgets, script confinement).
pub fn parse_and_validate_spec(raw: &str, base_dir: Option<&Path>) -> Result<NodeFileSpec, String> {
    let spec: NodeFileSpec = toml::from_str(raw).map_err(|e| format!("TOML syntax error: {e}"))?;
    if spec.version != 1 {
        return Err(format!("unsupported node schema version {} (expected 1)", spec.version));
    }
    if spec.id.is_empty() || spec.id.len() > 64 || has_control_chars(&spec.id) || sanitize_slug(&spec.id, "") != spec.id {
        return Err("node id must be lowercase [a-z0-9_-]".to_string());
    }
    if spec.name.trim().is_empty() || has_control_chars(&spec.name) {
        return Err("node name must be non-empty plain text".to_string());
    }
    if spec.bash.run.is_none() && spec.bash.script.is_none() {
        return Err("node [bash] must define either `run` or `script`".to_string());
    }
    if spec.bash.run.is_some() && spec.bash.script.is_some() {
        return Err("node [bash] cannot define both `run` and `script`".to_string());
    }
    if let Some(script_rel) = &spec.bash.script {
        if let Some(dir) = base_dir {
            resolve_confined_script(dir, script_rel)?;
        } else if script_rel.contains("..") || Path::new(script_rel).is_absolute() || has_control_chars(script_rel) {
            return Err("script path must be relative to the node directory without '..'".to_string());
        }
    }
    for c in &spec.ui.controls {
        if !matches!(c.widget.as_str(), "text" | "glob" | "switch" | "stepper" | "select" | "file") {
            return Err(format!("unknown widget '{}' on control '{}'", c.widget, c.field));
        }
    }
    Ok(spec)
}

/// Save a validated custom node `.toml` atomically to user or project node directory.
pub fn write_user_node_toml(
    raw: &str,
    project_cwd: Option<&str>,
    project_only: bool,
) -> Result<(NodeFileSpec, PathBuf), String> {
    let dir = if project_only {
        let cwd = project_cwd.ok_or("no project directory")?;
        PathBuf::from(cwd).join(".matrix").join("nodes")
    } else {
        user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create nodes dir: {e}"))?;
    let spec = parse_and_validate_spec(raw, Some(&dir))?;

    // Render default bash and verify bash syntax via shfmt!
    let mut temp_reg = NodeRegistry::load(project_cwd);
    let is_fac = is_factory_node_id(&spec.id);
    temp_reg.insert(RegisteredNode {
        spec: spec.clone(),
        toml_source: raw.to_string(),
        is_user: !is_fac,
        has_factory_default: is_fac,
        is_factory_override: is_fac,
        base_dir: Some(dir.clone()),
    });
    let defaults = temp_reg.default_fields(&spec.id);
    let sample_bash = temp_reg.render_bash(&spec.id, &defaults, &HashMap::new());
    crate::shfmt::check_bash_syntax(&sample_bash)
        .map_err(|e| format!("rendered bash failed shfmt syntax check: {e}"))?;

    let target = dir.join(format!("{}.toml", spec.id));
    let tmp = dir.join(format!(".{}.toml.tmp.{}", spec.id, std::process::id()));
    std::fs::write(&tmp, raw).map_err(|e| format!("write failed: {e}"))?;
    std::fs::rename(&tmp, &target).map_err(|e| format!("rename failed: {e}"))?;
    Ok((spec, target))
}

/// Remove any user/project `.toml` override for a built-in factory node, restoring pristine defaults.
pub fn reset_factory_node(node_type: &str, project_cwd: Option<&str>) -> Result<(), String> {
    if node_type.is_empty()
        || node_type.len() > 64
        || has_control_chars(node_type)
        || sanitize_slug(node_type, "") != node_type
    {
        return Err("invalid node id".to_string());
    }
    if !is_factory_node_id(node_type) {
        return Err(format!("'{node_type}' is not a built-in factory node"));
    }
    let filename = format!("{node_type}.toml");
    if let Some(cwd) = project_cwd {
        let p = PathBuf::from(cwd).join(".matrix").join("nodes").join(&filename);
        if p.is_file() {
            let _ = std::fs::remove_file(&p);
        }
    }
    if let Some(dir) = user_nodes_dir() {
        let p = dir.join(&filename);
        if p.is_file() {
            let _ = std::fs::remove_file(&p);
        }
    }
    Ok(())
}

/// Safely delete a custom `.toml` node file from project `.matrix/nodes/` or `~/.config/matrix/nodes/`.
/// Refuses embedded factory nodes and any non-slug / traversal IDs.
pub fn delete_user_node(node_type: &str, project_cwd: Option<&str>) -> Result<(), String> {
    if node_type.is_empty()
        || node_type.len() > 64
        || has_control_chars(node_type)
        || sanitize_slug(node_type, "") != node_type
    {
        return Err("invalid node id".to_string());
    }
    if is_factory_node_id(node_type) {
        return Err(format!("'{node_type}' is a built-in factory node — use Factory Reset to revert edits"));
    }
    let filename = format!("{node_type}.toml");
    let mut removed = false;
    if let Some(cwd) = project_cwd {
        let p = PathBuf::from(cwd).join(".matrix").join("nodes").join(&filename);
        if p.is_file() {
            std::fs::remove_file(&p).map_err(|e| format!("failed to delete {}: {e}", p.display()))?;
            removed = true;
        }
    }
    if let Some(dir) = user_nodes_dir() {
        let p = dir.join(&filename);
        if p.is_file() {
            std::fs::remove_file(&p).map_err(|e| format!("failed to delete {}: {e}", p.display()))?;
            removed = true;
        }
    }
    if !removed {
        return Err(format!("no custom node file '{filename}' found on disk"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_starter_pack_and_renders_keep_lines() {
        let reg = NodeRegistry::load(None);
        for id in ["read-file", "keep-lines", "count-lines", "for-each", "save-copy", "script", "command", "top-errors"] {
            assert!(reg.get(id).is_some(), "missing starter node {id}");
        }
        let mut f = reg.default_fields("keep-lines");
        f.insert("text".into(), Value::String("-bad pattern".into()));
        f.insert("ignore_case".into(), Value::Bool(true));
        let cmd = reg.render_bash("keep-lines", &f, &HashMap::new());
        assert_eq!(cmd, "grep -i -- '-bad pattern'");
    }

    #[test]
    fn rejects_script_traversal() {
        let raw = r#"
version = 1
id = "evil"
name = "Evil"
family = "yours"
effect = "pure"
[bash]
script = "../../etc/passwd"
"#;
        assert!(parse_and_validate_spec(raw, None).is_err());
    }
}
