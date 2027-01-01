//! Declarative `.kdl` (plus legacy `.toml` fallback) node registry for Matrix.
//!
//! Clean-slate starter workshop embeds 3 visible `.kdl` primitives (`cat`, `grep`, `Tap`)
//! plus 3 internal Law-1 fallback `.kdl` nodes (`command`, `script`, `block`).
//! Supports nested `layout { row { ... } }` UI Maker trees, inline `bash run=...`
//! templates, and confined external `bash script="./file.sh"`. Hard-bounded to 256 nodes.
use crate::kdl_nodes::{
    generate_fallback_readme, parse_kdl_node_spec, render_matrix_env_stub, synthesize_default_layout,
};
use crate::protocol::{
    BundlePathsView, ControlView, LayoutItemView, NodeEffect, PaletteCategory, PaletteNodeView,
    PalettePortHint, PortKind, PortMode, PortSide, PortView,
};
use crate::quoting::{has_control_chars, is_valid_ident, needs_end_of_options, quote_arg, quote_glob, sanitize_slug, split_extra_flags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const MAX_REGISTRY_NODES: usize = 256;

/// Self-contained factory node bundles: `(id, node.kdl, run.sh, README.md)`.
/// Zero Bash lives inside `node.kdl` — all Bash lives in `run.sh`!
const FACTORY_BUNDLES: &[(&str, &str, &str, &str)] = &[
    // Visible starter primitives (clean-slate workshop + IN/OUT bookends)
    (
        "start",
        include_str!("../../../nodes/kdl/start/node.kdl"),
        include_str!("../../../nodes/kdl/start/run.sh"),
        include_str!("../../../nodes/kdl/start/README.md"),
    ),
    (
        "read-file",
        include_str!("../../../nodes/kdl/read-file/node.kdl"),
        include_str!("../../../nodes/kdl/read-file/run.sh"),
        include_str!("../../../nodes/kdl/read-file/README.md"),
    ),
    (
        "keep-lines",
        include_str!("../../../nodes/kdl/keep-lines/node.kdl"),
        include_str!("../../../nodes/kdl/keep-lines/run.sh"),
        include_str!("../../../nodes/kdl/keep-lines/README.md"),
    ),
    (
        "probe",
        include_str!("../../../nodes/kdl/probe/node.kdl"),
        include_str!("../../../nodes/kdl/probe/run.sh"),
        include_str!("../../../nodes/kdl/probe/README.md"),
    ),
    (
        "out",
        include_str!("../../../nodes/kdl/out/node.kdl"),
        include_str!("../../../nodes/kdl/out/run.sh"),
        include_str!("../../../nodes/kdl/out/README.md"),
    ),
    // Internal Law-1 lossless fallback & terminal block containers (`visible=#false`)
    (
        "command",
        include_str!("../../../nodes/kdl/command/node.kdl"),
        include_str!("../../../nodes/kdl/command/run.sh"),
        include_str!("../../../nodes/kdl/command/README.md"),
    ),
    (
        "script",
        include_str!("../../../nodes/kdl/script/node.kdl"),
        include_str!("../../../nodes/kdl/script/run.sh"),
        include_str!("../../../nodes/kdl/script/README.md"),
    ),
    (
        "block",
        include_str!("../../../nodes/kdl/block/node.kdl"),
        include_str!("../../../nodes/kdl/block/run.sh"),
        include_str!("../../../nodes/kdl/block/README.md"),
    ),
    (
        "container",
        include_str!("../../../nodes/kdl/container/node.kdl"),
        include_str!("../../../nodes/kdl/container/run.sh"),
        include_str!("../../../nodes/kdl/container/README.md"),
    ),
];

pub fn is_factory_node_id(id: &str) -> bool {
    FACTORY_BUNDLES.iter().any(|&(fid, _, _, _)| fid == id)
}

pub const BUILTIN_CATEGORIES: &[(&str, &str)] = &[
    ("io", "I/O"),
    ("text", "Text"),
    ("variables", "Variables"),
    ("conditions", "Conditions"),
    ("loops", "Loops"),
    ("files", "Files"),
    ("shell", "Shell"),
];

pub fn is_builtin_family(id: &str) -> bool {
    BUILTIN_CATEGORIES.iter().any(|&(cid, _)| cid == id)
}

pub fn sanitize_category_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch == ' ') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn normalize_family(fam: &str) -> String {
    let low = fam.trim().to_ascii_lowercase();
    match low.as_str() {
        "io" | "sources" => "io".to_string(),
        "text" | "filters" | "math" => "text".to_string(),
        "variables" | "vars" => "variables".to_string(),
        "conditions" | "logic" => "conditions".to_string(),
        "loops" | "flow" => "loops".to_string(),
        "files" => "files".to_string(),
        "shell" | "structure" => "shell".to_string(),
        _ => {
            let clean = sanitize_category_id(&low);
            if clean.is_empty() || clean == "all" || clean == "blocks" {
                "yours".to_string()
            } else {
                clean
            }
        }
    }
}

pub fn title_case_slug(slug: &str) -> String {
    slug.split('-')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomCategoryEntry {
    pub id: String,
    pub label: String,
}

const MAX_CUSTOM_CATEGORIES: usize = 64;

pub fn user_categories_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("matrix").join("categories.json"));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".config").join("matrix").join("categories.json"))
}

pub fn load_custom_categories() -> Vec<CustomCategoryEntry> {
    let Some(path) = user_categories_path() else {
        return vec![CustomCategoryEntry {
            id: "yours".into(),
            label: "Yours".into(),
        }];
    };
    if !path.exists() {
        return vec![CustomCategoryEntry {
            id: "yours".into(),
            label: "Yours".into(),
        }];
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(entries) = serde_json::from_str::<Vec<CustomCategoryEntry>>(&raw) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in entries.into_iter().take(MAX_CUSTOM_CATEGORIES) {
        let id = sanitize_category_id(&e.id);
        let label = e.label.trim().chars().take(40).collect::<String>();
        if id.is_empty()
            || id == "all"
            || id == "blocks"
            || is_builtin_family(&id)
            || label.is_empty()
            || !seen.insert(id.clone())
        {
            continue;
        }
        out.push(CustomCategoryEntry { id, label });
    }
    out
}

pub fn save_custom_categories(entries: &[CustomCategoryEntry]) -> Result<(), String> {
    let path = user_categories_path().ok_or("cannot locate ~/.config/matrix/categories.json")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let bounded: Vec<&CustomCategoryEntry> = entries.iter().take(MAX_CUSTOM_CATEGORIES).collect();
    let json = serde_json::to_string_pretty(&bounded).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("write categories failed: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename categories failed: {e}"))?;
    Ok(())
}

pub fn create_custom_category(name: &str) -> Result<CustomCategoryEntry, String> {
    let label: String = name.trim().chars().take(40).collect();
    if label.is_empty() {
        return Err("Category name cannot be empty".into());
    }
    let base_id = sanitize_category_id(&label);
    if base_id.is_empty()
        || base_id == "all"
        || base_id == "blocks"
        || is_builtin_family(&base_id)
    {
        return Err(format!("'{label}' is reserved for a built-in category"));
    }
    let mut cats = load_custom_categories();
    if cats.len() >= MAX_CUSTOM_CATEGORIES {
        return Err(format!("Maximum {MAX_CUSTOM_CATEGORIES} custom categories reached"));
    }
    let mut id = base_id.clone();
    let mut suffix = 2usize;
    while cats.iter().any(|c| c.id == id) {
        id = format!("{base_id}-{suffix}");
        suffix += 1;
    }
    let entry = CustomCategoryEntry { id, label };
    cats.push(entry.clone());
    save_custom_categories(&cats)?;
    Ok(entry)
}

pub fn rename_custom_category(id: &str, new_name: &str) -> Result<CustomCategoryEntry, String> {
    let cid = sanitize_category_id(id);
    if cid.is_empty() || is_builtin_family(&cid) || cid == "all" || cid == "blocks" {
        return Err("Only custom categories can be renamed".into());
    }
    let label: String = new_name.trim().chars().take(40).collect();
    if label.is_empty() {
        return Err("Category name cannot be empty".into());
    }
    let mut cats = load_custom_categories();
    if let Some(existing) = cats.iter_mut().find(|c| c.id == cid) {
        existing.label = label.clone();
    } else {
        if cats.len() >= MAX_CUSTOM_CATEGORIES {
            return Err(format!("Maximum {MAX_CUSTOM_CATEGORIES} custom categories reached"));
        }
        cats.push(CustomCategoryEntry {
            id: cid.clone(),
            label: label.clone(),
        });
    }
    save_custom_categories(&cats)?;
    Ok(CustomCategoryEntry { id: cid, label })
}

pub fn delete_custom_category(
    id: &str,
    delete_nodes: bool,
    project_cwd: Option<&str>,
    reg: &NodeRegistry,
) -> Result<(), String> {
    let cid = sanitize_category_id(id);
    if cid.is_empty() || is_builtin_family(&cid) || cid == "all" || cid == "blocks" {
        return Err("Only custom categories can be deleted".into());
    }
    let members: Vec<String> = reg
        .all()
        .filter(|r| r.spec.visible && r.spec.family == cid && !r.has_factory_default)
        .map(|r| r.spec.id.clone())
        .collect();
    if !members.is_empty() && !delete_nodes {
        return Err(format!(
            "Category '{cid}' still contains {} node(s); confirm deletion to remove them",
            members.len()
        ));
    }
    for mid in members {
        let _ = delete_user_node(&mid, project_cwd);
    }
    let mut cats = load_custom_categories();
    cats.retain(|c| c.id != cid);
    save_custom_categories(&cats)?;
    Ok(())
}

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

pub const CATEGORY_GRID: &[(&str, &str)] = BUILTIN_CATEGORIES;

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
    pub widget: String, // text | glob | switch | stepper | select | file | code | list
    #[serde(default)]
    pub flag: Option<String>,
    #[serde(default)]
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub step: Option<i64>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub port: bool,
    #[serde(default)]
    pub mode: Option<PortMode>,
    #[serde(default)]
    pub visible_when: Option<String>,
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
    #[serde(default)]
    pub resizable: bool,
    #[serde(default)]
    pub gw: Option<i32>,
    #[serde(default)]
    pub gh: Option<i32>,
    #[serde(default)]
    pub layout: Vec<LayoutItemView>,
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
    #[serde(default = "default_true_visible")]
    pub visible: bool,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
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

fn default_true_visible() -> bool {
    true
}

#[derive(Debug, Clone)]
pub enum RunShParsed {
    /// Built-in / `# matrix: inline` single-command template -> emits crisp 1-liner!
    Inline {
        template: String,
        end_of_options: Option<String>,
    },
    /// Arbitrary custom Bash script -> compiles to subshell-isolated `_mx_<slug>() ( ... )`!
    Script {
        func_name: String,
        body: String,
    },
}

/// Parse a bundle's `run.sh` into either an inline 1-liner template or a scoped subshell function body.
pub fn parse_run_sh(node_id: &str, raw: &str) -> RunShParsed {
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
        // Normalize `${field}` -> `{field}` for our safe quoting template renderer.
        let mut normalized = String::with_capacity(tmpl.len());
        let bytes = tmpl.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                if let Some(rel_close) = tmpl[i + 2..].find('}') {
                    let inner = &tmpl[i + 2..i + 2 + rel_close];
                    if is_valid_ident(inner) {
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

    // Trim leading/trailing blank lines for clean function body output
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
    let fn_slug = sanitize_slug(node_id, "node").replace('-', "_");
    let func_name = format!("_mx_{fn_slug}");
    RunShParsed::Script { func_name, body }
}

/// Synthesize a clean `run.sh` representation for legacy flat `.kdl`/`.toml` files that used inline `bash run=...`.
fn synthesize_run_sh_from_spec(spec: &NodeFileSpec) -> String {
    if let Some(ref run) = spec.bash.run {
        let mut out = String::from("#!/usr/bin/env bash\n# shellcheck source=.matrix_env.sh\n# matrix: inline\n");
        if let Some(ref eoo) = spec.bash.end_of_options {
            out.push_str(&format!("# matrix: end-of-options={eoo}\n"));
        }
        // Turn `{field}` -> `${field}` for valid Bash!
        let mut bash_line = String::with_capacity(run.len() + 16);
        let mut rest = run.as_str();
        while let Some(o) = rest.find('{') {
            bash_line.push_str(&rest[..o]);
            let after = &rest[o + 1..];
            if let Some(cl) = after.find('}') {
                let slot = &after[..cl];
                if spec.ui.controls.iter().any(|c| c.field == slot) {
                    bash_line.push_str(&format!("${{{slot}}}"));
                } else {
                    bash_line.push('{');
                    bash_line.push_str(slot);
                    bash_line.push('}');
                }
                rest = &after[cl + 1..];
            } else {
                bash_line.push('{');
                rest = after;
            }
        }
        bash_line.push_str(rest);
        out.push_str(&bash_line);
        out.push('\n');
        return out;
    }
    "#!/usr/bin/env bash\n# shellcheck source=.matrix_env.sh\nset -euo pipefail\ncat\n".to_string()
}

#[derive(Debug, Clone)]
pub struct RegisteredNode {
    pub spec: NodeFileSpec,
    pub source: String,
    pub run_sh: String,
    pub run_parsed: Option<RunShParsed>,
    pub readme_md: String,
    pub has_custom_readme: bool,
    pub is_kdl: bool,
    pub is_user: bool,
    pub has_factory_default: bool,
    pub is_factory_override: bool,
    pub base_dir: Option<PathBuf>,
    pub bundle_dir: Option<PathBuf>,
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
        for &(_id, raw_kdl, raw_sh, raw_md) in FACTORY_BUNDLES {
            if let Ok(mut spec) = parse_kdl_node_spec(raw_kdl) {
                spec.family = normalize_family(&spec.family).to_string();
                if spec.ui.layout.is_empty() {
                    spec.ui.layout = synthesize_default_layout(&spec);
                }
                let parsed_sh = parse_run_sh(&spec.id, raw_sh);
                if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                    if spec.bash.run.is_none() {
                        spec.bash.run = Some(template.clone());
                    }
                    if spec.bash.end_of_options.is_none() {
                        spec.bash.end_of_options = end_of_options.clone();
                    }
                }
                let readme = if raw_md.trim().is_empty() {
                    generate_fallback_readme(&spec)
                } else {
                    raw_md.to_string()
                };
                reg.insert(RegisteredNode {
                    spec,
                    source: raw_kdl.to_string(),
                    run_sh: raw_sh.to_string(),
                    run_parsed: Some(parsed_sh),
                    readme_md: readme,
                    has_custom_readme: !raw_md.trim().is_empty(),
                    is_kdl: true,
                    is_user: false,
                    has_factory_default: true,
                    is_factory_override: false,
                    base_dir: None,
                    bundle_dir: None,
                });
            }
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
        let mut toml_files: Vec<PathBuf> = Vec::new();
        let mut kdl_files: Vec<PathBuf> = Vec::new();
        let mut bundle_dirs: Vec<PathBuf> = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.starts_with('.'))
                .unwrap_or(true)
            {
                continue;
            }
            if p.is_dir() {
                if p.join("node.kdl").is_file() {
                    bundle_dirs.push(p);
                }
                continue;
            }
            match p.extension().and_then(|s| s.to_str()) {
                Some("kdl") => kdl_files.push(p),
                Some("toml") => toml_files.push(p),
                _ => {}
            }
        }
        toml_files.sort();
        kdl_files.sort();
        bundle_dirs.sort();
        // 1. Legacy flat `.toml` and `.kdl` files first
        for (p, is_kdl) in toml_files
            .into_iter()
            .map(|p| (p, false))
            .chain(kdl_files.into_iter().map(|p| (p, true)))
            .take(MAX_REGISTRY_NODES)
        {
            let Ok(raw) = std::fs::read_to_string(&p) else {
                continue;
            };
            if raw.len() > 64 * 1024 {
                continue;
            }
            if let Ok(mut spec) = parse_and_validate_spec(&raw, Some(dir)) {
                spec.family = normalize_family(&spec.family).to_string();
                if spec.ui.layout.is_empty() {
                    spec.ui.layout = synthesize_default_layout(&spec);
                }
                let run_sh = synthesize_run_sh_from_spec(&spec);
                let parsed_sh = parse_run_sh(&spec.id, &run_sh);
                let readme = generate_fallback_readme(&spec);
                let is_fac = is_factory_node_id(&spec.id);
                self.insert(RegisteredNode {
                    spec,
                    source: raw,
                    run_sh,
                    run_parsed: Some(parsed_sh),
                    readme_md: readme,
                    has_custom_readme: false,
                    is_kdl,
                    is_user: !is_fac,
                    has_factory_default: is_fac,
                    is_factory_override: is_fac,
                    base_dir: Some(dir.to_path_buf()),
                    bundle_dir: None,
                });
            }
        }
        // 2. Directory-per-node bundles (`<id>/node.kdl` + `run.sh` + optional `README.md`) always win!
        for bdir in bundle_dirs.into_iter().take(MAX_REGISTRY_NODES) {
            let kdl_path = bdir.join("node.kdl");
            let sh_path = bdir.join("run.sh");
            let Ok(raw_kdl) = std::fs::read_to_string(&kdl_path) else {
                continue;
            };
            if raw_kdl.len() > 64 * 1024 {
                continue;
            }
            let raw_sh = std::fs::read_to_string(&sh_path).ok().filter(|s| s.len() <= 64 * 1024);
            let has_run_sh = raw_sh.is_some();
            let Ok(mut spec) = parse_and_validate_spec_ext(&raw_kdl, Some(&bdir), has_run_sh) else {
                continue;
            };
            spec.family = normalize_family(&spec.family).to_string();
            if spec.ui.layout.is_empty() {
                spec.ui.layout = synthesize_default_layout(&spec);
            }
            let run_sh = raw_sh.unwrap_or_else(|| synthesize_run_sh_from_spec(&spec));
            let parsed_sh = parse_run_sh(&spec.id, &run_sh);
            if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                if spec.bash.run.is_none() {
                    spec.bash.run = Some(template.clone());
                }
                if spec.bash.end_of_options.is_none() {
                    spec.bash.end_of_options = end_of_options.clone();
                }
            }
            let custom_md = std::fs::read_to_string(bdir.join("README.md"))
                .ok()
                .filter(|s| !s.trim().is_empty() && s.len() <= 64 * 1024);
            let has_custom_readme = custom_md.is_some();
            let readme_md = custom_md.unwrap_or_else(|| generate_fallback_readme(&spec));
            let is_fac = is_factory_node_id(&spec.id);
            self.insert(RegisteredNode {
                spec,
                source: raw_kdl,
                run_sh,
                run_parsed: Some(parsed_sh),
                readme_md,
                has_custom_readme,
                is_kdl: true,
                is_user: !is_fac,
                has_factory_default: is_fac,
                is_factory_override: is_fac,
                base_dir: Some(dir.to_path_buf()),
                bundle_dir: Some(bdir),
            });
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
            "start"
                | "out"
                | "script"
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

    /// If a node is backed by a multi-line / custom `run.sh` script (not `# matrix: inline`),
    /// returns `(func_name, subshell_fn_definition)` so `BashEmitter` can hoist it ONCE at top!
    pub fn script_func_def(&self, node_type: &str) -> Option<(String, String)> {
        let reg = self.get(node_type)?;
        if let Some(RunShParsed::Script { ref func_name, ref body }) = reg.run_parsed {
            let def = format!("{func_name}() (\n{}\n)", indent_multiline(body));
            return Some((func_name.clone(), def));
        }
        None
    }

    /// Render a node's bash command given field values and any wired scalar arg substitutions.
    /// When `hoisted_script` is true, custom `run.sh` nodes emit only `VAR='val' _mx_<slug>`
    /// (assuming the caller hoisted `_mx_<slug>() ( ... )` once at script top).
    pub fn render_bash_with_mode(
        &self,
        node_type: &str,
        fields: &HashMap<String, Value>,
        wired_args: &HashMap<String, String>,
        hoisted_script: bool,
    ) -> String {
        if let Some(reg) = self.get(node_type) {
            if let Some(RunShParsed::Script { ref func_name, ref body }) = reg.run_parsed {
                let mut env_parts: Vec<String> = Vec::new();
                for c in &reg.spec.ui.controls {
                    let val_expr = format_run_sh_env_value(c, fields, wired_args);
                    env_parts.push(format!("{}={}", c.field, val_expr));
                }
                let call = if env_parts.is_empty() {
                    func_name.clone()
                } else {
                    format!("{} {func_name}", env_parts.join(" "))
                };
                if hoisted_script {
                    return call;
                }
                return format!("{func_name}() (\n{}\n)\n{call}", indent_multiline(body));
            }
        }
        self.render_bash_inner(node_type, fields, wired_args)
    }

    pub fn render_bash(
        &self,
        node_type: &str,
        fields: &HashMap<String, Value>,
        wired_args: &HashMap<String, String>,
    ) -> String {
        self.render_bash_with_mode(node_type, fields, wired_args, false)
    }

    fn render_bash_inner(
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
        let build_nodes = |cid: &str| -> Vec<PaletteNodeView> {
            self.all()
                .filter(|r| r.spec.visible && r.spec.family == cid && !matches!(r.spec.id.as_str(), "block" | "container"))
                .map(|r| {
                        let mini_widget = if r.spec.ui.frame {
                            "frame"
                        } else if matches!(r.spec.ui.display.as_deref(), Some("tap") | Some("scope")) {
                            "tap"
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
                            "live tap".to_string()
                        } else if r.spec.id == "for-each" {
                            "for f in".to_string()
                        } else if r.spec.id == "func-def" {
                            "fn() { ... }".to_string()
                        } else if let Some(RunShParsed::Script { body, .. }) = &r.run_parsed {
                            body.lines()
                                .map(|l| l.trim())
                                .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("set "))
                                .unwrap_or("run.sh")
                                .to_string()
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
                        let mut ports_in_view: Vec<PortView> = r
                            .spec
                            .ports
                            .inputs
                            .iter()
                            .map(|p| PortView {
                                id: p.id.clone(),
                                side: PortSide::In,
                                kind: p.kind,
                                label: port_display_label(&p.id),
                                help: p.help.clone(),
                                connected: false,
                                visible_default: true,
                                field: None,
                            })
                            .collect();
                        for c in &r.spec.ui.controls {
                            if c.port {
                                ports_in_view.push(PortView {
                                    id: format!("arg:{}", c.field),
                                    side: PortSide::In,
                                    kind: PortKind::Value,
                                    label: c.label.clone(),
                                    help: if c.help.is_empty() {
                                        format!("wire value into {}", c.label)
                                    } else {
                                        c.help.clone()
                                    },
                                    connected: false,
                                    visible_default: true,
                                    field: Some(c.field.clone()),
                                });
                            }
                        }
                        let ports_out_view: Vec<PortView> = r
                            .spec
                            .ports
                            .outputs
                            .iter()
                            .map(|p| PortView {
                                id: p.id.clone(),
                                side: PortSide::Out,
                                kind: p.kind,
                                label: port_display_label(&p.id),
                                help: p.help.clone(),
                                connected: false,
                                visible_default: true,
                                field: None,
                            })
                            .collect();
                        let controls_view: Vec<ControlView> = r
                            .spec
                            .ui
                            .controls
                            .iter()
                            .map(|c| ControlView {
                                field: c.field.clone(),
                                label: c.label.clone(),
                                widget: c.widget.clone(),
                                value: defaults
                                    .get(&c.field)
                                    .cloned()
                                    .unwrap_or_else(|| Value::String(String::new())),
                                min: c.min,
                                max: c.max,
                                step: c.step,
                                options: c.options.clone(),
                                has_port: c.port,
                                wired: false,
                                visible_when: c.visible_when.clone(),
                                help: c.help.clone(),
                            })
                            .collect();
                        let layout_view = if !r.spec.ui.layout.is_empty() {
                            r.spec.ui.layout.clone()
                        } else {
                            synthesize_default_layout(&r.spec)
                        };
                        let missing_bins = find_missing_bins(&r.spec.requires);
                        let (default_gw, default_gh) = compute_default_grid_size(&r.spec);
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
                            ports_in_view,
                            ports_out_view,
                            controls: controls_view,
                            layout: layout_view,
                            missing_bins,
                            mini_widget: mini_widget.to_string(),
                            sample,
                            resizable: r.spec.ui.resizable,
                            default_gw,
                            default_gh,
                            is_user_node: r.is_user,
                            can_delete: r.base_dir.is_some() && !r.has_factory_default,
                            has_factory_default: r.has_factory_default,
                            is_factory_override: r.is_factory_override,
                            kdl_source: r.source.clone(),
                            run_sh: r.run_sh.clone(),
                            readme_md: r.readme_md.clone(),
                            bundle_dir: r.bundle_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
                            toml_source: r.source.clone(),
                        }
                    })
                    .collect()
        };

        let mut out: Vec<PaletteCategory> = Vec::new();
        for &(cid, label) in BUILTIN_CATEGORIES {
            let nodes = build_nodes(cid);
            if !nodes.is_empty() {
                out.push(PaletteCategory {
                    id: cid.to_string(),
                    label: label.to_string(),
                    is_custom: false,
                    nodes,
                });
            }
        }

        let mut custom_entries = load_custom_categories();
        let mut seen_custom: std::collections::HashSet<String> =
            custom_entries.iter().map(|c| c.id.clone()).collect();
        // Auto-discover any custom `family="..."` declared in user `node.kdl` files!
        for r in self.all() {
            if !r.spec.visible || r.spec.id == "block" {
                continue;
            }
            let fam = r.spec.family.as_str();
            if !is_builtin_family(fam) && seen_custom.insert(fam.to_string()) {
                custom_entries.push(CustomCategoryEntry {
                    id: fam.to_string(),
                    label: title_case_slug(fam),
                });
            }
        }

        for ce in custom_entries.into_iter().take(MAX_CUSTOM_CATEGORIES) {
            let nodes = build_nodes(&ce.id);
            out.push(PaletteCategory {
                id: ce.id,
                label: ce.label,
                is_custom: true,
                nodes,
            });
        }
        out
    }
}

/// Check `requires "jq" "rg"` binaries against `PATH` with zero subprocesses.
pub fn find_missing_bins(requires: &[String]) -> Vec<String> {
    if requires.is_empty() {
        return Vec::new();
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    let mut missing = Vec::new();
    for bin in requires {
        let name = bin.trim();
        if name.is_empty() {
            continue;
        }
        let found = if name.contains('/') {
            let p = Path::new(name);
            p.is_file()
                && std::fs::metadata(p)
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
        } else {
            dirs.iter().any(|d| {
                let p = d.join(name);
                p.is_file()
                    && std::fs::metadata(&p)
                        .map(|m| m.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false)
            })
        };
        if !found {
            missing.push(name.to_string());
        }
    }
    missing
}

fn layout_item_height_px(item: &LayoutItemView) -> f32 {
    match item {
        LayoutItemView::Row { children } => children
            .iter()
            .map(layout_item_height_px)
            .fold(28.0_f32, f32::max),
        LayoutItemView::Column { children } => {
            if children.is_empty() {
                0.0
            } else {
                children.iter().map(layout_item_height_px).sum::<f32>()
                    + (children.len().saturating_sub(1) as f32) * 5.0
            }
        }
        LayoutItemView::Section { collapsed, children, .. } => {
            if *collapsed {
                26.0
            } else {
                26.0 + children.iter().map(layout_item_height_px).sum::<f32>()
                    + (children.len() as f32) * 5.0
            }
        }
        LayoutItemView::Control { widget, lines, .. } => match widget.as_str() {
            "code" | "list" => (lines.unwrap_or(3) as f32) * 16.0 + 18.0,
            "switch" => 28.0,
            _ => 32.0,
        },
        LayoutItemView::Preview { lines } => (*lines as f32) * 16.0 + 14.0,
        LayoutItemView::Tap => 180.0,
        LayoutItemView::Label { .. } => 18.0,
        LayoutItemView::Divider => 8.0,
    }
}

fn layout_has_widget(items: &[LayoutItemView], want: &str) -> bool {
    items.iter().any(|it| match it {
        LayoutItemView::Row { children }
        | LayoutItemView::Column { children }
        | LayoutItemView::Section { children, .. } => layout_has_widget(children, want),
        LayoutItemView::Control { widget, .. } => widget == want,
        LayoutItemView::Tap => want == "tap",
        _ => false,
    })
}

/// Single-source auto-sizing for BOTH `CanvasView` and `PaletteView`:
/// Computes `(default_gw, default_gh)` in grid units (1 unit = 20px) from the node's KDL layout
/// and port counts so custom nodes NEVER clip or squish their widgets or ports!
pub fn compute_default_grid_size(spec: &NodeFileSpec) -> (i32, i32) {
    let layout = if !spec.ui.layout.is_empty() {
        spec.ui.layout.clone()
    } else {
        synthesize_default_layout(spec)
    };
    let is_tap = spec.id == "probe" || layout_has_widget(&layout, "tap");
    let has_code = layout_has_widget(&layout, "code") || layout_has_widget(&layout, "list");

    let gw = spec.ui.gw.unwrap_or(if is_tap {
        22
    } else if spec.ui.frame || has_code || matches!(spec.id.as_str(), "script" | "awk" | "jq") {
        18
    } else {
        16
    }).clamp(14, 48);

    let gh = if let Some(explicit_h) = spec.ui.gh {
        explicit_h.clamp(8, 42)
    } else if is_tap {
        13
    } else {
        let layout_px: f32 = if layout.is_empty() {
            64.0
        } else {
            layout.iter().map(layout_item_height_px).sum::<f32>()
                + (layout.len().saturating_sub(1) as f32) * 5.0
        };
        let in_count = spec.ports.inputs.len()
            + spec.ui.controls.iter().filter(|c| c.port).count();
        let out_count = spec.ports.outputs.len();
        let max_ports = in_count.max(out_count).max(1) as f32;
        let port_px = max_ports * 28.0;
        let body_px = layout_px.max(port_px);
        // Header (34) + Footer (24) + borders/padding (18) = 76px fixed chrome
        let total_px = 76.0 + body_px;
        let units = (total_px / 20.0).ceil() as i32;
        let floor_h = if spec.ui.frame || matches!(spec.id.as_str(), "script" | "awk" | "jq") {
            10
        } else {
            9
        };
        units.max(floor_h).clamp(8, 32)
    };
    (gw, gh)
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

fn format_run_sh_env_value(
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
            let n = fields.get(&c.field).and_then(|v| v.as_i64()).unwrap_or(1);
            let n = n.clamp(c.min.unwrap_or(i64::MIN), c.max.unwrap_or(i64::MAX));
            n.to_string()
        }
        "glob" => {
            let raw = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
            quote_arg(raw)
        }
        _ => quote_arg(fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("")),
    }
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

/// Detect whether raw node config text is legacy TOML (starts with `[` or `version =` / `id =`).
pub fn looks_like_toml(raw: &str) -> bool {
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t.starts_with("//") || t.starts_with("node ") || t.starts_with("node\t") {
            return false;
        }
        return t.starts_with('[') || t.starts_with("version") || t.starts_with("id ") || t.starts_with("id=");
    }
    false
}

/// Parse & validate a node `.kdl` (or legacy `.toml`) file (schema version, id, widgets, script confinement).
pub fn parse_and_validate_spec(raw: &str, base_dir: Option<&Path>) -> Result<NodeFileSpec, String> {
    parse_and_validate_spec_ext(raw, base_dir, false)
}

/// Parse & validate `node.kdl`; when `has_external_run_sh` is true, `node.kdl` needs ZERO `bash` section!
pub fn parse_and_validate_spec_ext(
    raw: &str,
    base_dir: Option<&Path>,
    has_external_run_sh: bool,
) -> Result<NodeFileSpec, String> {
    let mut spec: NodeFileSpec = if looks_like_toml(raw) {
        toml::from_str(raw).map_err(|e| format!("TOML syntax error: {e}"))?
    } else {
        parse_kdl_node_spec(raw)?
    };
    if spec.version != 1 {
        return Err(format!("unsupported node schema version {} (expected 1)", spec.version));
    }
    if spec.id.is_empty() || spec.id.len() > 64 || has_control_chars(&spec.id) || sanitize_slug(&spec.id, "") != spec.id {
        return Err("node id must be lowercase [a-z0-9_-]".to_string());
    }
    if spec.name.trim().is_empty() || has_control_chars(&spec.name) {
        return Err("node name must be non-empty plain text".to_string());
    }
    if !has_external_run_sh && spec.bash.run.is_none() && spec.bash.script.is_none() {
        return Err("node `bash` must define either `run` or `script`".to_string());
    }
    if spec.bash.run.is_some() && spec.bash.script.is_some() {
        return Err("node `bash` cannot define both `run` and `script`".to_string());
    }
    if let Some(script_rel) = &spec.bash.script {
        if let Some(dir) = base_dir {
            resolve_confined_script(dir, script_rel)?;
        } else if script_rel.contains("..") || Path::new(script_rel).is_absolute() || has_control_chars(script_rel) {
            return Err("script path must be relative to the node directory without '..'".to_string());
        }
    }
    for c in &spec.ui.controls {
        if !matches!(c.widget.as_str(), "text" | "glob" | "switch" | "stepper" | "select" | "file" | "code" | "list") {
            return Err(format!("unknown widget '{}' on control '{}'", c.widget, c.field));
        }
    }
    if spec.ui.layout.is_empty() {
        spec.ui.layout = synthesize_default_layout(&spec);
    }
    Ok(spec)
}

fn write_atomic_file(dir: &Path, name: &str, content: &str, executable: bool) -> Result<PathBuf, String> {
    let target = dir.join(name);
    let tmp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
    std::fs::write(&tmp, content).map_err(|e| format!("write {name} failed: {e}"))?;
    if executable {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, &target).map_err(|e| format!("rename {name} failed: {e}"))?;
    Ok(target)
}

/// Save a self-contained directory-per-node bundle (`node.kdl` + `run.sh` + auto `.matrix_env.sh` + optional `README.md`).
/// Validates `node.kdl` (exact `line:col`) and `run.sh` (`shfmt`) BEFORE touching disk so invalid edits never break existing nodes!
pub fn write_user_node_bundle(
    kdl_raw: &str,
    run_sh_raw: &str,
    readme_raw: Option<&str>,
    project_cwd: Option<&str>,
    project_only: bool,
) -> Result<(NodeFileSpec, PathBuf), String> {
    let root = if project_only {
        let cwd = project_cwd.ok_or("no project directory")?;
        PathBuf::from(cwd).join(".matrix").join("nodes")
    } else {
        user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?
    };
    let spec = parse_and_validate_spec_ext(kdl_raw, None, true)?;
    if run_sh_raw.len() > 64 * 1024 || kdl_raw.len() > 64 * 1024 {
        return Err("node file exceeds 64 KiB limit".to_string());
    }
    // Validate `run.sh` syntax via `shfmt`!
    let parsed_sh = parse_run_sh(&spec.id, run_sh_raw);
    match &parsed_sh {
        RunShParsed::Inline { template, end_of_options } => {
            let mut tmp_spec = spec.clone();
            tmp_spec.bash.run = Some(template.clone());
            tmp_spec.bash.end_of_options = end_of_options.clone();
            let mut tmp_reg = NodeRegistry::load(project_cwd);
            tmp_reg.insert(RegisteredNode {
                spec: tmp_spec.clone(),
                source: kdl_raw.to_string(),
                run_sh: run_sh_raw.to_string(),
                run_parsed: Some(parsed_sh.clone()),
                readme_md: String::new(),
                has_custom_readme: false,
                is_kdl: true,
                is_user: !is_factory_node_id(&spec.id),
                has_factory_default: is_factory_node_id(&spec.id),
                is_factory_override: is_factory_node_id(&spec.id),
                base_dir: Some(root.clone()),
                bundle_dir: None,
            });
            let defs = tmp_reg.default_fields(&spec.id);
            let sample = tmp_reg.render_bash(&spec.id, &defs, &HashMap::new());
            crate::shfmt::check_bash_syntax(&sample)
                .map_err(|e| format!("run.sh syntax error: {e}"))?;
        }
        RunShParsed::Script { .. } => {
            crate::shfmt::check_bash_syntax(run_sh_raw)
                .map_err(|e| format!("run.sh syntax error: {e}"))?;
        }
    }

    let bdir = root.join(&spec.id);
    std::fs::create_dir_all(&bdir).map_err(|e| format!("failed to create node folder: {e}"))?;
    write_atomic_file(&bdir, "node.kdl", kdl_raw, false)?;
    write_atomic_file(&bdir, "run.sh", run_sh_raw, true)?;
    let env_stub = render_matrix_env_stub(&spec);
    write_atomic_file(&bdir, ".matrix_env.sh", &env_stub, false)?;
    if let Some(md) = readme_raw {
        if !md.trim().is_empty() && md.len() <= 64 * 1024 {
            write_atomic_file(&bdir, "README.md", md, false)?;
        }
    }
    // Remove stale legacy flat `.kdl` / `.toml` for this id if any
    for ext in ["kdl", "toml"] {
        let stale = root.join(format!("{}.{ext}", spec.id));
        if stale.is_file() {
            let _ = std::fs::remove_file(&stale);
        }
    }
    Ok((spec, bdir))
}

/// Copy-on-write materialize a node bundle on disk (generating `.matrix_env.sh` for LSP/shellcheck)
/// so `$EDITOR` (Neovim) can edit real files with zero risk to built-in factory presets.
/// Optional drafts (`draft_kdl` / `draft_sh` / `draft_md`) are written verbatim even when partially
/// edited so `$EDITOR` never refuses to open on a typo!
pub fn materialize_node_bundle(
    node_type: &str,
    project_cwd: Option<&str>,
    draft_kdl: Option<&str>,
    draft_sh: Option<&str>,
    draft_md: Option<&str>,
) -> Result<BundlePathsView, String> {
    let reg = NodeRegistry::load(project_cwd);
    let item = reg.get(node_type);
    let slug = if let Some(it) = item {
        it.spec.id.clone()
    } else {
        // Brand-new unsaved node draft: extract `node "<id>"` from draft_kdl or sanitize node_type
        let parsed_id = draft_kdl
            .and_then(|raw| parse_kdl_node_spec(raw).ok())
            .map(|sp| sp.id)
            .unwrap_or_else(|| sanitize_slug(node_type, "my-node"));
        let s = sanitize_slug(&parsed_id, "my-node");
        if s.is_empty() || s.len() > 64 || has_control_chars(&s) {
            return Err("invalid node id".to_string());
        }
        s
    };

    let bdir = if let Some(existing) = item.and_then(|it| it.bundle_dir.as_ref()) {
        existing.clone()
    } else {
        let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;
        let dir = root.join(&slug);
        std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create node folder: {e}"))?;
        dir
    };

    let kdl_text = draft_kdl
        .filter(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .map(|s| s.to_string())
        .or_else(|| item.map(|it| it.source.clone()))
        .unwrap_or_else(|| crate::kdl_nodes::STARTER_KDL_TEMPLATE.to_string());
    let sh_text = draft_sh
        .filter(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .map(|s| s.to_string())
        .or_else(|| item.map(|it| it.run_sh.clone()))
        .unwrap_or_else(|| crate::kdl_nodes::STARTER_RUN_SH.to_string());
    let md_text = draft_md
        .filter(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .map(|s| s.to_string())
        .or_else(|| item.map(|it| it.readme_md.clone()))
        .unwrap_or_else(|| crate::kdl_nodes::STARTER_README_MD.to_string());

    if draft_kdl.is_some() || !bdir.join("node.kdl").is_file() {
        write_atomic_file(&bdir, "node.kdl", &kdl_text, false)?;
    }
    if draft_sh.is_some() || !bdir.join("run.sh").is_file() {
        write_atomic_file(&bdir, "run.sh", &sh_text, true)?;
    }
    if draft_md.is_some() || !bdir.join("README.md").is_file() {
        write_atomic_file(&bdir, "README.md", &md_text, false)?;
    }
    // Always refresh `.matrix_env.sh` from best-effort parsed KDL (or existing spec)
    let env_spec = parse_kdl_node_spec(&kdl_text)
        .ok()
        .or_else(|| item.map(|it| it.spec.clone()));
    if let Some(ref sp) = env_spec {
        let env_stub = render_matrix_env_stub(sp);
        let _ = write_atomic_file(&bdir, ".matrix_env.sh", &env_stub, false);
    }
    let _ = ensure_nvim_embed_lua();

    Ok(BundlePathsView {
        node_type: slug,
        dir: bdir.to_string_lossy().to_string(),
        run_sh: bdir.join("run.sh").to_string_lossy().to_string(),
        node_kdl: bdir.join("node.kdl").to_string_lossy().to_string(),
        readme_md: bdir.join("README.md").to_string_lossy().to_string(),
    })
}

/// Write/update `~/.config/matrix/nvim_embed.lua` so Matrix's embedded chromeless Neovim
/// keeps the user's real Neovim/LazyVim config + LSP while stripping outer chrome and
/// auto-saving edits to trigger live canvas preview.
pub fn ensure_nvim_embed_lua() -> Result<PathBuf, String> {
    let base = user_nodes_dir()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .ok_or("cannot locate ~/.config/matrix")?;
    std::fs::create_dir_all(&base).map_err(|e| format!("mkdir failed: {e}"))?;
    const LUA: &str = r#"-- Auto-managed by Matrix for embedded chromeless Neovim editing.
-- Loads your real Neovim config (LazyVim, Tree-sitter, LSP, keybinds) while letting
-- Matrix's floating window chrome act as the tabbar & live micro-output bar.
local user_init = vim.fn.stdpath("config") .. "/init.lua"
if vim.fn.filereadable(user_init) == 1 then
  pcall(dofile, user_init)
end

local function apply_matrix_chrome()
  vim.opt.laststatus = 0
  vim.opt.showtabline = 0
  vim.opt.cmdheight = 0
  vim.opt.statusline = ""
  vim.opt.tabline = ""
  vim.opt.ruler = false
  vim.opt.showcmd = false
  vim.opt.number = true
  vim.opt.relativenumber = false
  vim.opt.signcolumn = "yes:1"
  vim.opt.mouse = "a"
  vim.opt.wrap = false
  vim.opt.updatetime = 200
  vim.opt.autoread = true
  vim.opt.winbar = ""
  vim.opt.equalalways = true
  vim.opt.splitright = true
  vim.opt.fillchars:append({ vert = "│" })
  pcall(function()
    require("lualine").hide({ unhide = false })
  end)
end

apply_matrix_chrome()
local grp = vim.api.nvim_create_augroup("MatrixEmbedChrome", { clear = true })
vim.api.nvim_create_autocmd({ "VimEnter", "UIEnter", "BufEnter" }, {
  group = grp,
  callback = function()
    vim.schedule(apply_matrix_chrome)
  end,
})
vim.api.nvim_create_autocmd("User", {
  group = grp,
  pattern = { "VeryLazy", "LazyLoad", "LazyDone" },
  callback = function()
    vim.schedule(apply_matrix_chrome)
    vim.defer_fn(apply_matrix_chrome, 80)
  end,
})

-- Auto-write bundle files on InsertLeave / CursorHold so Matrix live preview updates immediately
vim.api.nvim_create_autocmd({ "InsertLeave", "CursorHold" }, {
  group = grp,
  pattern = { "run.sh", "node.kdl", "README.md" },
  callback = function()
    if vim.bo.modified and not vim.bo.readonly and vim.bo.buftype == "" then
      pcall(vim.cmd, "silent! write")
    end
  end,
})

-- Ready for Pillar 4 live execution trace sign highlight
pcall(vim.fn.sign_define, "MatrixActiveLine", {
  text = "▶",
  texthl = "DiagnosticInfo",
  linehl = "CursorLine",
})
"#;
    let target = base.join("nvim_embed.lua");
    if std::fs::read_to_string(&target).ok().as_deref() != Some(LUA) {
        write_atomic_file(&base, "nvim_embed.lua", LUA, false)?;
    }
    Ok(target)
}

/// Import an external directory containing `node.kdl` + `run.sh` (optional `README.md`) into user nodes.
pub fn import_node_folder(
    src_folder: &str,
    project_cwd: Option<&str>,
) -> Result<(NodeFileSpec, PathBuf), String> {
    if has_control_chars(src_folder) || src_folder.trim().is_empty() {
        return Err("invalid folder path".to_string());
    }
    let src = Path::new(src_folder);
    if !src.is_dir() {
        return Err(format!("not a directory: {src_folder}"));
    }
    let kdl_p = src.join("node.kdl");
    let sh_p = src.join("run.sh");
    if !kdl_p.is_file() || !sh_p.is_file() {
        return Err("folder must contain both node.kdl and run.sh".to_string());
    }
    let raw_kdl = std::fs::read_to_string(&kdl_p).map_err(|e| format!("read node.kdl: {e}"))?;
    let raw_sh = std::fs::read_to_string(&sh_p).map_err(|e| format!("read run.sh: {e}"))?;
    let raw_md = std::fs::read_to_string(src.join("README.md")).ok();
    write_user_node_bundle(&raw_kdl, &raw_sh, raw_md.as_deref(), project_cwd, false)
}

/// Save a validated custom node `.kdl` (or legacy `.toml`) atomically to user or project node directory.
pub fn write_user_node_config(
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
    let is_kdl = !looks_like_toml(raw);

    // Render default bash and verify bash syntax via shfmt!
    let mut temp_reg = NodeRegistry::load(project_cwd);
    let is_fac = is_factory_node_id(&spec.id);
    let run_sh = synthesize_run_sh_from_spec(&spec);
    let parsed_sh = parse_run_sh(&spec.id, &run_sh);
    let readme = generate_fallback_readme(&spec);
    temp_reg.insert(RegisteredNode {
        spec: spec.clone(),
        source: raw.to_string(),
        run_sh,
        run_parsed: Some(parsed_sh),
        readme_md: readme,
        has_custom_readme: false,
        is_kdl,
        is_user: !is_fac,
        has_factory_default: is_fac,
        is_factory_override: is_fac,
        base_dir: Some(dir.clone()),
        bundle_dir: None,
    });
    let defaults = temp_reg.default_fields(&spec.id);
    let sample_bash = temp_reg.render_bash(&spec.id, &defaults, &HashMap::new());
    crate::shfmt::check_bash_syntax(&sample_bash)
        .map_err(|e| format!("rendered bash failed shfmt syntax check: {e}"))?;

    let ext = if is_kdl { "kdl" } else { "toml" };
    let other_ext = if is_kdl { "toml" } else { "kdl" };
    let target = dir.join(format!("{}.{ext}", spec.id));
    let stale = dir.join(format!("{}.{other_ext}", spec.id));
    let tmp = dir.join(format!(".{}.{ext}.tmp.{}", spec.id, std::process::id()));
    std::fs::write(&tmp, raw).map_err(|e| format!("write failed: {e}"))?;
    std::fs::rename(&tmp, &target).map_err(|e| format!("rename failed: {e}"))?;
    if stale.is_file() {
        let _ = std::fs::remove_file(&stale);
    }
    Ok((spec, target))
}

/// Backwards-compatible alias for `write_user_node_config`.
pub fn write_user_node_toml(
    raw: &str,
    project_cwd: Option<&str>,
    project_only: bool,
) -> Result<(NodeFileSpec, PathBuf), String> {
    write_user_node_config(raw, project_cwd, project_only)
}

/// Remove any user/project bundle directory or flat `.kdl` / `.toml` override for a built-in factory node.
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
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(cwd) = project_cwd {
        roots.push(PathBuf::from(cwd).join(".matrix").join("nodes"));
    }
    if let Some(dir) = user_nodes_dir() {
        roots.push(dir);
    }
    for root in roots {
        let bdir = root.join(node_type);
        if bdir.is_dir() && !bdir.is_symlink() {
            let _ = std::fs::remove_dir_all(&bdir);
        }
        for ext in ["kdl", "toml"] {
            let p = root.join(format!("{node_type}.{ext}"));
            if p.is_file() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    Ok(())
}

/// Safely delete a custom node bundle directory (or legacy flat `.kdl`/`.toml`) from disk.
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
    let mut removed = false;
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(cwd) = project_cwd {
        roots.push(PathBuf::from(cwd).join(".matrix").join("nodes"));
    }
    if let Some(dir) = user_nodes_dir() {
        roots.push(dir);
    }
    for root in roots {
        let bdir = root.join(node_type);
        if bdir.is_dir() && !bdir.is_symlink() {
            std::fs::remove_dir_all(&bdir).map_err(|e| format!("failed to delete {}: {e}", bdir.display()))?;
            removed = true;
        }
        for ext in ["kdl", "toml"] {
            let p = root.join(format!("{node_type}.{ext}"));
            if p.is_file() {
                std::fs::remove_file(&p).map_err(|e| format!("failed to delete {}: {e}", p.display()))?;
                removed = true;
            }
        }
    }
    if !removed {
        return Err(format!("no custom node '{node_type}' found on disk"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_clean_slate_kdl_primitives_and_renders_keep_lines() {
        let reg = NodeRegistry::load(None);
        for id in ["read-file", "keep-lines", "probe", "command", "script", "block"] {
            assert!(reg.get(id).is_some(), "missing built-in KDL node {id}");
        }
        let pal = reg.to_palette_views();
        let vis_factory: Vec<&str> = pal
            .iter()
            .flat_map(|c| c.nodes.iter().filter(|n| n.has_factory_default).map(|n| n.node_type.as_str()))
            .collect();
        assert_eq!(vis_factory, vec!["start", "read-file", "probe", "out", "keep-lines"]);

        let mut f = reg.default_fields("keep-lines");
        f.insert("text".into(), Value::String("-bad pattern".into()));
        f.insert("ignore_case".into(), Value::Bool(true));
        let cmd = reg.render_bash("keep-lines", &f, &HashMap::new());
        assert_eq!(cmd, "grep -i -- '-bad pattern'");
    }

    #[test]
    fn kdl_error_reports_exact_line_and_col() {
        let bad = "node \"broken\" name=\"Broken\" {\n  layout {\n    row {\n      text-input \"a\" label=\"unterminated\n    }\n  }\n}\n";
        let err = parse_and_validate_spec(bad, None).unwrap_err();
        assert!(err.contains("line 4"), "expected line 4 diagnostic, got: {err}");
    }

    #[test]
    fn kdl_v1_booleans_and_raw_strings_work() {
        let raw = r##"
node "awk-demo" name="awk" family="yours" effect="pure" summary="Print col 1" {
  ports {
    in "in" kind="stream"
    out "out" kind="stream"
  }
  bash run=#"awk '{ print $1 }'"#
  layout {
    row {
      toggle "flag" label="demo" default=true width="half"
    }
    preview lines=2
  }
}
"##;
        let spec = parse_and_validate_spec(raw, None).expect("kdl v1 bool + raw string");
        assert_eq!(spec.id, "awk-demo");
        assert_eq!(spec.bash.run.as_deref(), Some("awk '{ print $1 }'"));
        assert_eq!(spec.ui.controls.len(), 1);
        assert_eq!(spec.ui.layout.len(), 2);
    }

    #[test]
    fn rejects_script_traversal() {
        let raw = r#"
node "evil" name="Evil" family="yours" effect="pure" {
  bash script="../../etc/passwd"
}
"#;
        assert!(parse_and_validate_spec(raw, None).is_err());
    }

    #[test]
    fn kdl_foundation_schema_autosize_requires_and_palette_wysiwyg() {
        let raw = r#"
node "rg-demo" name="rg" category="text" effect="pure" {
  description "Fast regex filter"
  requires "bash" "definitely_missing_matrix_bin_xyz_999"
  ports {
    in "stdin" type="stream"
    out "stdout" type="stream"
    out "status" type="status"
  }
  layout {
    text "pattern" label="Pattern" placeholder="ERROR" port=#true flex=1
    row {
      toggle "ignore_case" label="-i" default=#true
      number "max_count" label="Max" default=10 min=0 max=500 step=5
    }
    dropdown "mode" label="Mode" default="lines" {
      option "lines" label="Lines"
      option "count" label="Count"
    }
    section "Advanced" collapsed=#true {
      path "dir" label="Dir" kind="dir" default="." visible_when="mode != 'count'"
    }
    scope "preview" lines=3
  }
  presets {
    preset "TODOs" {
      pattern "TODO|FIXME"
      ignore_case #true
    }
  }
}
"#;
        let spec = parse_kdl_node_spec(raw).expect("upgraded kdl schema");
        assert_eq!(spec.summary, "Fast regex filter");
        assert_eq!(spec.ui.controls.len(), 5);
        assert_eq!(spec.ui.controls[2].step, Some(5));
        assert_eq!(spec.ui.controls[3].options, vec!["lines", "count"]);
        assert_eq!(spec.ui.controls[4].visible_when.as_deref(), Some("mode != 'count'"));
        assert_eq!(spec.ui.recipes.len(), 1);
        assert_eq!(spec.ui.recipes[0].label, "TODOs");

        let missing = find_missing_bins(&spec.requires);
        assert_eq!(missing, vec!["definitely_missing_matrix_bin_xyz_999"]);

        let (gw, gh) = compute_default_grid_size(&spec);
        assert!(gw >= 16 && gh >= 12, "multi-row layout must auto-grow height (got {gw}x{gh})");

        let reg = NodeRegistry::load(None);
        let pal = reg.to_palette_views();
        let grep = pal
            .iter()
            .flat_map(|c| c.nodes.iter())
            .find(|n| n.node_type == "keep-lines")
            .expect("grep in palette");
        assert!(!grep.layout.is_empty(), "PaletteNodeView must include full KDL layout for WYSIWYG");
        assert!(!grep.controls.is_empty(), "PaletteNodeView must include controls for WYSIWYG");
        assert_eq!(grep.ports_in_view.len(), 2, "grep has stdin + Pattern input ports");
        assert_eq!(grep.ports_out_view.len(), 2, "grep has stdout + exit output ports");
    }
}
