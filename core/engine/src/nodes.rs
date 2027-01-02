//! Declarative `.kdl` directory-per-node registry for Matrix.
//!
//! Embeds 5 visible starter primitives (`in`, `cat`, `grep`, `tap`, `out`) plus 4 internal
//! Law-1/container nodes (`command`, `script`, `block`, `container`).
//! Zero Bash lives inside `node.kdl` — all Bash lives in `run.sh`. Hard-bounded to 256 nodes.
use crate::kdl_nodes::{generate_fallback_readme, parse_kdl_node_spec, render_matrix_env_stub};
use crate::protocol::{
    BrokenBundleView, BundlePathsView, ControlView, Diagnostic, LayoutItemView, NodeEffect,
    PaletteCategory, PaletteNodeView, PortKind, PortMode, PortSide, PortView,
};
use crate::quoting::{
    has_control_chars, is_valid_ident, needs_end_of_options, quote_arg, quote_glob, sanitize_slug,
    split_extra_flags,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const MAX_REGISTRY_NODES: usize = 256;
const MAX_CUSTOM_CATEGORIES: usize = 64;

/// Self-contained factory node bundles: `(id, node.kdl, run.sh, README.md)`.
const FACTORY_BUNDLES: &[(&str, &str, &str, &str)] = &[
    // Visible starter primitives
    (
        "in",
        include_str!("../../../nodes/kdl/in/node.kdl"),
        include_str!("../../../nodes/kdl/in/run.sh"),
        include_str!("../../../nodes/kdl/in/README.md"),
    ),
    (
        "cat",
        include_str!("../../../nodes/kdl/cat/node.kdl"),
        include_str!("../../../nodes/kdl/cat/run.sh"),
        include_str!("../../../nodes/kdl/cat/README.md"),
    ),
    (
        "grep",
        include_str!("../../../nodes/kdl/grep/node.kdl"),
        include_str!("../../../nodes/kdl/grep/run.sh"),
        include_str!("../../../nodes/kdl/grep/README.md"),
    ),
    (
        "tap",
        include_str!("../../../nodes/kdl/tap/node.kdl"),
        include_str!("../../../nodes/kdl/tap/run.sh"),
        include_str!("../../../nodes/kdl/tap/README.md"),
    ),
    (
        "out",
        include_str!("../../../nodes/kdl/out/node.kdl"),
        include_str!("../../../nodes/kdl/out/run.sh"),
        include_str!("../../../nodes/kdl/out/README.md"),
    ),
    // Internal Law-1 lossless fallback & terminal containers (`visible=#false`)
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

/// Migrate old built-in IDs from pre-cleanup sessions seamlessly to their real names.
pub fn canonical_node_type(raw: &str) -> &str {
    match raw {
        "read-file" => "cat",
        "keep-lines" => "grep",
        "probe" => "tap",
        "start" => "in",
        other => other,
    }
}

pub fn is_factory_node_id(id: &str) -> bool {
    FACTORY_BUNDLES.iter().any(|&(fid, _, _, _)| fid == id)
}

pub fn is_internal_node_id(id: &str) -> bool {
    matches!(id, "command" | "script" | "block" | "container")
}

fn factory_bundle_for(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    FACTORY_BUNDLES
        .iter()
        .find(|&&(fid, _, _, _)| fid == id)
        .map(|&(_, kdl, sh, md)| (kdl, sh, md))
}

pub const BUILTIN_CATEGORIES: &[(&str, &str)] = &[("io", "I/O"), ("text", "Text")];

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

/// Pick the first unlocked custom category from `categories.json`, or `"uncategorized"`
/// (never resurrecting `"yours"` if the user renamed or deleted it).
pub fn default_unlocked_category() -> String {
    let store = load_categories_store();
    for c in &store.custom {
        let locked = store.locks.get(&c.id).copied().unwrap_or(false);
        if !locked && !c.id.is_empty() && !is_builtin_family(&c.id) {
            return c.id.clone();
        }
    }
    "uncategorized".to_string()
}

pub fn normalize_family(fam: &str) -> String {
    let low = fam.trim().to_ascii_lowercase();
    match low.as_str() {
        "io" => "io".to_string(),
        "text" => "text".to_string(),
        "shell" => "shell".to_string(),
        _ => {
            let clean = sanitize_category_id(&low);
            if clean.is_empty() || clean == "all" || clean == "blocks" {
                default_unlocked_category()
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

pub fn matrix_config_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("matrix"));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(".config").join("matrix"))
}

pub fn user_nodes_dir() -> Option<PathBuf> {
    matrix_config_dir().map(|d| d.join("nodes"))
}

pub fn user_categories_path() -> Option<PathBuf> {
    matrix_config_dir().map(|d| d.join("categories.json"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomCategoryEntry {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CategoriesStore {
    #[serde(default)]
    pub custom: Vec<CustomCategoryEntry>,
    #[serde(default)]
    pub locks: HashMap<String, bool>,
}

pub fn load_categories_store() -> CategoriesStore {
    let default_custom = || {
        vec![CustomCategoryEntry {
            id: "yours".into(),
            label: "Yours".into(),
        }]
    };
    let Some(path) = user_categories_path() else {
        return CategoriesStore {
            custom: default_custom(),
            locks: HashMap::new(),
        };
    };
    if !path.exists() {
        return CategoriesStore {
            custom: default_custom(),
            locks: HashMap::new(),
        };
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return CategoriesStore::default();
    };
    // Support both v2 `{ custom, locks }` and v1 `[ { id, label } ]` seamlessly!
    let mut store = if let Ok(v2) = serde_json::from_str::<CategoriesStore>(&raw) {
        v2
    } else if let Ok(v1) = serde_json::from_str::<Vec<CustomCategoryEntry>>(&raw) {
        CategoriesStore {
            custom: v1,
            locks: HashMap::new(),
        }
    } else {
        CategoriesStore::default()
    };

    let mut seen = HashSet::new();
    let mut clean_custom = Vec::new();
    for e in store.custom.into_iter().take(MAX_CUSTOM_CATEGORIES) {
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
        clean_custom.push(CustomCategoryEntry { id, label });
    }
    store.custom = clean_custom;
    store
}

pub fn save_categories_store(store: &CategoriesStore) -> Result<(), String> {
    let path = user_categories_path().ok_or("cannot locate ~/.config/matrix/categories.json")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let bounded = CategoriesStore {
        custom: store.custom.iter().take(MAX_CUSTOM_CATEGORIES).cloned().collect(),
        locks: store.locks.clone(),
    };
    let json = serde_json::to_string_pretty(&bounded).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("write categories failed: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename categories failed: {e}"))?;
    Ok(())
}

/// Built-in categories (`io`, `text`) default to locked; custom categories default to unlocked.
pub fn is_category_locked(id: &str) -> bool {
    let cid = sanitize_category_id(id);
    if cid == "all" || cid == "blocks" {
        return true;
    }
    let store = load_categories_store();
    if let Some(&locked) = store.locks.get(&cid) {
        return locked;
    }
    is_builtin_family(&cid)
}

pub fn toggle_category_lock(id: &str, locked: bool) -> Result<bool, String> {
    let cid = sanitize_category_id(id);
    if cid.is_empty() || cid == "all" || cid == "blocks" {
        return Err("Cannot change lock on virtual view categories".into());
    }
    let mut store = load_categories_store();
    store.locks.insert(cid, locked);
    save_categories_store(&store)?;
    Ok(locked)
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
    let mut store = load_categories_store();
    if store.custom.len() >= MAX_CUSTOM_CATEGORIES {
        return Err(format!("Maximum {MAX_CUSTOM_CATEGORIES} custom categories reached"));
    }
    let mut id = base_id.clone();
    let mut suffix = 2usize;
    while store.custom.iter().any(|c| c.id == id) {
        id = format!("{base_id}-{suffix}");
        suffix += 1;
    }
    let entry = CustomCategoryEntry { id, label };
    store.custom.push(entry.clone());
    save_categories_store(&store)?;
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
    let mut store = load_categories_store();
    if let Some(existing) = store.custom.iter_mut().find(|c| c.id == cid) {
        existing.label = label.clone();
    } else {
        if store.custom.len() >= MAX_CUSTOM_CATEGORIES {
            return Err(format!("Maximum {MAX_CUSTOM_CATEGORIES} custom categories reached"));
        }
        store.custom.push(CustomCategoryEntry {
            id: cid.clone(),
            label: label.clone(),
        });
    }
    save_categories_store(&store)?;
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
    if is_category_locked(&cid) {
        return Err(format!("Category '{cid}' is locked — unlock it first to delete"));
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
        delete_user_node(&mid, project_cwd, reg)?;
    }
    let mut store = load_categories_store();
    store.custom.retain(|c| c.id != cid);
    store.locks.remove(&cid);
    save_categories_store(&store)?;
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
    pub end_of_options: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ReadSpec {
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub priority: i32,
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
    pub default: Option<Value>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    #[serde(default)]
    pub step: Option<i64>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub option_labels: Vec<String>,
    #[serde(default)]
    pub port: bool,
    #[serde(default)]
    pub mode: Option<PortMode>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub visible_when: Option<String>,
    #[serde(default)]
    pub help: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct UiSpec {
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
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

impl NodeFileSpec {
    /// Look up the declared `exit` spec for `code`, matching exact codes (`"1"`) first
    /// and inclusive ranges (`"2..255"`, `"2..=255"`) second.
    pub fn exit_info(&self, code: i32) -> Option<&ExitSpec> {
        if let Some(exact) = self.exit.get(&code.to_string()) {
            return Some(exact);
        }
        for (k, spec) in &self.exit {
            if let Some((lo_s, hi_s)) = k.split_once("..=").or_else(|| k.split_once("..")) {
                if let (Ok(lo), Ok(hi)) = (lo_s.trim().parse::<i32>(), hi_s.trim().parse::<i32>()) {
                    if code >= lo && code <= hi {
                        return Some(spec);
                    }
                }
            }
        }
        None
    }

    /// Data-driven failure predicate: uses `node.kdl`'s `exit ... failed=#false/#true` when declared,
    /// falling back to standard Unix `code != 0`.
    pub fn is_exit_failed(&self, code: i32) -> bool {
        self.exit_info(code).map(|e| e.failed).unwrap_or(code != 0)
    }

    /// Human-readable exit meaning from `node.kdl`, or `"exit N"` by default.
    pub fn exit_meaning(&self, code: i32) -> String {
        self.exit_info(code)
            .map(|e| e.means.clone())
            .unwrap_or_else(|| format!("exit {code}"))
    }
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
    Script { func_name: String, body: String },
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

#[derive(Debug, Clone)]
pub struct RegisteredNode {
    pub spec: NodeFileSpec,
    pub source: String,
    pub run_sh: String,
    pub run_parsed: Option<RunShParsed>,
    pub readme_md: String,
    pub has_custom_readme: bool,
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
    pub load_problems: Vec<Diagnostic>,
    pub broken_bundles: Vec<BrokenBundleView>,
}

impl NodeRegistry {
    pub fn load(project_cwd: Option<&str>) -> Self {
        let mut reg = Self {
            nodes: BTreeMap::new(),
            order: Vec::new(),
            load_problems: Vec::new(),
            broken_bundles: Vec::new(),
        };
        for &(_id, raw_kdl, raw_sh, raw_md) in FACTORY_BUNDLES {
            if let Ok(mut spec) = parse_kdl_node_spec(raw_kdl) {
                spec.family = normalize_family(&spec.family);
                let parsed_sh = parse_run_sh(&spec.id, raw_sh);
                if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                    spec.bash.run = Some(template.clone());
                    spec.bash.end_of_options = end_of_options.clone();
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
        reg.detect_read_conflicts();
        reg
    }

    fn detect_read_conflicts(&mut self) {
        let mut read_groups: BTreeMap<(String, i32, Vec<String>), Vec<String>> = BTreeMap::new();
        for item in self.all() {
            if !item.spec.visible || is_internal_node_id(&item.spec.id) {
                continue;
            }
            if let Some(ref rs) = item.spec.read {
                if rs.command.trim().is_empty() {
                    continue;
                }
                let mut req = rs.required_flags.clone();
                req.sort();
                read_groups
                    .entry((rs.command.clone(), rs.priority, req))
                    .or_default()
                    .push(item.spec.id.clone());
            }
        }
        for ((cmd, prio, _req), mut matched_ids) in read_groups {
            if matched_ids.len() >= 2 {
                matched_ids.sort();
                self.load_problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!(
                        "Read rule conflict: nodes [{}] all match `read command=\"{cmd}\"` (priority={prio})",
                        matched_ids.join(", ")
                    ),
                    node_id: None,
                    help: Some(
                        "Set a unique `read command=\"...\"`, add `priority=10` to prefer one, or remove the copied `read` block".into(),
                    ),
                });
            }
        }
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
            if p.is_dir() && p.join("node.kdl").is_file() {
                bundle_dirs.push(p);
            }
        }
        bundle_dirs.sort();

        let user_root = user_nodes_dir();
        for bdir in bundle_dirs.into_iter().take(MAX_REGISTRY_NODES) {
            let folder_name = bdir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("node")
                .to_string();
            let kdl_path = bdir.join("node.kdl");
            let sh_path = bdir.join("run.sh");
            let readme_path = bdir.join("README.md");
            let is_user_deletable = user_root
                .as_ref()
                .map(|r| bdir.parent() == Some(r.as_path()))
                .unwrap_or(false);
            let make_broken = |err_msg: String| BrokenBundleView {
                folder: folder_name.clone(),
                dir: bdir.to_string_lossy().to_string(),
                kdl_path: kdl_path.to_string_lossy().to_string(),
                run_sh_path: sh_path.to_string_lossy().to_string(),
                readme_path: readme_path.to_string_lossy().to_string(),
                error: err_msg,
                deletable: is_user_deletable,
            };
            let Ok(raw_kdl) = std::fs::read_to_string(&kdl_path) else {
                continue;
            };
            if raw_kdl.len() > 64 * 1024 {
                let msg = format!("{folder_name}/node.kdl exceeds 64 KiB limit");
                self.broken_bundles.push(make_broken(msg.clone()));
                self.load_problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some(kdl_path.to_string_lossy().to_string()),
                });
                continue;
            }
            let mut spec = match parse_and_validate_spec(&raw_kdl) {
                Ok(sp) => sp,
                Err(err) => {
                    let msg = format!("{folder_name}/node.kdl: {err}");
                    self.broken_bundles.push(make_broken(msg.clone()));
                    self.load_problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some(kdl_path.to_string_lossy().to_string()),
                    });
                    continue;
                }
            };
            spec.family = normalize_family(&spec.family);

            let run_sh = match std::fs::read_to_string(&sh_path) {
                Ok(s) if s.len() <= 64 * 1024 => s,
                Ok(_) => {
                    let msg = format!("{folder_name}/run.sh exceeds 64 KiB limit");
                    self.broken_bundles.push(make_broken(msg.clone()));
                    self.load_problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some(sh_path.to_string_lossy().to_string()),
                    });
                    continue;
                }
                Err(_) => {
                    "#!/usr/bin/env bash\n# shellcheck source=.matrix_env.sh\nset -euo pipefail\ncat\n"
                        .to_string()
                }
            };

            // Canonicalize legacy pre-rename built-in IDs (`read-file` -> `cat`, etc.) so old
            // materialized folders never create duplicate cards in I/O or Text!
            let raw_id = spec.id.clone();
            let canon_id = canonical_node_type(&raw_id).to_string();
            if canon_id != raw_id {
                if folder_name == raw_id {
                    if let Some((_, fsh, _)) = factory_bundle_for(&canon_id) {
                        if run_sh.trim() == fsh.trim() {
                            // Unmodified legacy auto-materialized copy from pre-rename build — skip cleanly!
                            continue;
                        }
                    }
                }
                spec.id = canon_id;
            }

            // Prevent silent duplicate-ID hijacking!
            // A disk folder may override a built-in factory node ONLY when its folder name matches that built-in ID
            // (e.g., `~/.config/matrix/nodes/cat/node.kdl` declaring `node "cat"`).
            // Any other duplicate ID (two user folders declaring the same ID, or `my-node/` declaring `node "cat"`)
            // is rejected with a clear warning instead of silently hijacking the existing node!
            if let Some(existing) = self.nodes.get(&spec.id) {
                let is_matching_factory_override = existing.has_factory_default
                    && existing.bundle_dir.is_none()
                    && (folder_name == spec.id || canonical_node_type(&folder_name) == spec.id);
                let is_project_override_of_user = existing
                    .bundle_dir
                    .as_ref()
                    .map(|p| p.parent() != Some(dir))
                    .unwrap_or(false)
                    && folder_name == spec.id;
                if !is_matching_factory_override && !is_project_override_of_user {
                    let owner_hint = existing
                        .bundle_dir
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .map(|f| format!("folder '{f}'"))
                        .unwrap_or_else(|| format!("category '{}'", existing.spec.family));
                    let msg = format!(
                        "Duplicate node '{}' in {folder_name}/node.kdl (already defined in {owner_hint}) — rename `node \"...\"` to a unique name",
                        spec.id
                    );
                    self.broken_bundles.push(make_broken(msg.clone()));
                    self.load_problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: msg,
                        node_id: None,
                        help: Some(kdl_path.to_string_lossy().to_string()),
                    });
                    continue;
                }
            }

            if is_internal_node_id(&spec.id) {
                let msg = format!(
                    "Reserved internal node ID '{}' in {folder_name}/node.kdl — choose another name",
                    spec.id
                );
                self.broken_bundles.push(make_broken(msg.clone()));
                self.load_problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: msg,
                    node_id: None,
                    help: Some(kdl_path.to_string_lossy().to_string()),
                });
                continue;
            }

            let parsed_sh = parse_run_sh(&spec.id, &run_sh);
            if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                spec.bash.run = Some(template.clone());
                spec.bash.end_of_options = end_of_options.clone();
            }
            let custom_md = std::fs::read_to_string(bdir.join("README.md"))
                .ok()
                .filter(|s| !s.trim().is_empty() && s.len() <= 64 * 1024);
            let has_custom_readme = custom_md.is_some();
            let readme_md = custom_md.unwrap_or_else(|| generate_fallback_readme(&spec));
            let is_fac = is_factory_node_id(&spec.id);
            let is_override = if let Some((fkdl, fsh, _)) = factory_bundle_for(&spec.id) {
                raw_kdl.trim() != fkdl.trim() || run_sh.trim() != fsh.trim()
            } else {
                false
            };

            self.insert(RegisteredNode {
                spec,
                source: raw_kdl,
                run_sh,
                run_parsed: Some(parsed_sh),
                readme_md,
                has_custom_readme,
                is_user: !is_fac,
                has_factory_default: is_fac,
                is_factory_override: is_override,
                base_dir: Some(dir.to_path_buf()),
                bundle_dir: Some(bdir),
            });
        }
    }

    pub fn get(&self, id: &str) -> Option<&RegisteredNode> {
        self.nodes.get(canonical_node_type(id))
    }

    pub fn all(&self) -> impl Iterator<Item = &RegisteredNode> {
        self.order.iter().filter_map(|id| self.nodes.get(id))
    }

    /// Refresh `.matrix_env.sh` & validate `run.sh` syntax via `shfmt` for all loaded disk bundles.
    pub fn validate_and_refresh_bundles(&mut self) {
        let ids: Vec<String> = self.order.clone();
        for id in ids {
            let Some(item) = self.nodes.get(&id).cloned() else {
                continue;
            };
            let Some(ref bdir) = item.bundle_dir else {
                continue;
            };
            let folder_name = bdir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&id)
                .to_string();
            // Refresh `.matrix_env.sh` whenever controls changed in `node.kdl`
            let env_stub = render_matrix_env_stub(&item.spec);
            let env_path = bdir.join(".matrix_env.sh");
            if std::fs::read_to_string(&env_path).ok().as_deref() != Some(env_stub.as_str()) {
                let _ = write_atomic_file(bdir, ".matrix_env.sh", &env_stub, false);
            }
            // Validate `run.sh` syntax via `shfmt` so broken Bash reports immediately!
            let check_res = match &item.run_parsed {
                Some(RunShParsed::Inline { .. }) => {
                    let defs = self.default_fields(&id);
                    let sample = self.render_bash(&id, &defs, &HashMap::new());
                    crate::shfmt::check_bash_syntax(&sample)
                }
                _ => crate::shfmt::check_bash_syntax(&item.run_sh),
            };
            if let Err(err) = check_res {
                self.load_problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("{folder_name}/run.sh syntax error: {err}"),
                    node_id: None,
                    help: Some(bdir.join("run.sh").to_string_lossy().to_string()),
                });
            }
        }
    }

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

    pub fn supports_extra_flags(&self, node_type: &str) -> bool {
        let canon = canonical_node_type(node_type);
        if matches!(canon, "in" | "out" | "tap" | "script" | "command" | "block" | "container") {
            return false;
        }
        self.get(canon).is_some()
    }

    /// Primary CLI executable name for `--help` flag suggestions (strictly validated).
    pub fn primary_binary(&self, node_type: &str) -> Option<String> {
        let r = self.get(node_type)?;
        let valid_bin = |s: &str| -> Option<String> {
            let t = s.trim();
            if !t.is_empty()
                && t.len() <= 64
                && t.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && !matches!(t, "set" | "export" | "local" | "if" | "for" | "while" | "case" | "echo" | "true" | "false")
            {
                Some(t.to_string())
            } else {
                None
            }
        };
        if let Some(ref rd) = r.spec.read {
            if let Some(b) = valid_bin(&rd.command) {
                return Some(b);
            }
        }
        if let Some(req0) = r.spec.requires.first() {
            if let Some(b) = valid_bin(req0) {
                return Some(b);
            }
        }
        if let Some(run) = r.spec.bash.run.as_deref() {
            if let Some(first) = run.split_whitespace().next() {
                if let Some(b) = valid_bin(first) {
                    return Some(b);
                }
            }
        }
        if let Some(RunShParsed::Script { ref body, .. }) = r.run_parsed {
            for line in body.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || t.starts_with("set ") {
                    continue;
                }
                if let Some(first) = t.split_whitespace().next() {
                    if let Some(b) = valid_bin(first) {
                        return Some(b);
                    }
                }
            }
        }
        valid_bin(&r.spec.id)
    }

    pub fn default_fields(&self, node_type: &str) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        if let Some(reg) = self.get(node_type) {
            for c in &reg.spec.ui.controls {
                let v = match &c.default {
                    Some(v) => v.clone(),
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
    /// returns `(func_name, subshell_fn_definition)` so `BashEmitter` can hoist it ONCE at top.
    pub fn script_func_def(&self, node_type: &str) -> Option<(String, String)> {
        let reg = self.get(node_type)?;
        if let Some(RunShParsed::Script { ref func_name, ref body }) = reg.run_parsed {
            let def = format!("{func_name}() (\n{}\n)", indent_multiline(body));
            return Some((func_name.clone(), def));
        }
        None
    }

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
                let base_call = if env_parts.is_empty() {
                    func_name.clone()
                } else {
                    format!("{} {func_name}", env_parts.join(" "))
                };
                // Inject `EXTRA_FLAGS=(...)` as a quoted Bash array for multi-line `run.sh` nodes (omitted when empty!).
                let extra_raw = fields
                    .get("extra_flags")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let call = if !extra_raw.is_empty() {
                    if let Ok(toks) = split_extra_flags(extra_raw) {
                        if !toks.is_empty() {
                            format!("{{ EXTRA_FLAGS=({}); {base_call}; }}", toks.join(" "))
                        } else {
                            base_call
                        }
                    } else {
                        base_call
                    }
                } else {
                    base_call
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
        let canon = canonical_node_type(node_type);
        let Some(reg) = self.get(canon) else {
            return fields
                .get("raw")
                .or_else(|| fields.get("code"))
                .and_then(|v| v.as_str())
                .unwrap_or("true")
                .to_string();
        };
        let spec = &reg.spec;

        if canon == "script" {
            let code = fields.get("code").and_then(|v| v.as_str()).unwrap_or("").trim();
            return if code.is_empty() { ":".to_string() } else { code.to_string() };
        }
        if canon == "command" {
            let raw = fields.get("raw").and_then(|v| v.as_str()).unwrap_or("").trim();
            return if raw.is_empty() { "true".to_string() } else { raw.to_string() };
        }
        if canon == "block" {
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
            if body.contains('\n') || body.contains(';') || body.contains("&&") || body.contains("||") {
                return format!("( {body} )");
            }
            return body.to_string();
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
                            quote_glob_list(s)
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
                        _ => {
                            let s = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("");
                            if c.mode == Some(PortMode::Int) {
                                sanitize_int_operand(s)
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
        if self.supports_extra_flags(canon) {
            let extra = extra_flags_str(fields);
            if !extra.is_empty() {
                return inject_extra_flags_after_cmd(&collapsed, &extra);
            }
        }
        collapsed
    }

    pub fn to_palette_views(&self) -> Vec<PaletteCategory> {
        let store = load_categories_store();
        let cat_locked = |cid: &str| -> bool {
            store
                .locks
                .get(cid)
                .copied()
                .unwrap_or_else(|| is_builtin_family(cid))
        };

        let mut bin_cache: HashMap<String, bool> = HashMap::new();
        let mut build_nodes = |cid: &str| -> Vec<PaletteNodeView> {
            let locked_cat = cat_locked(cid);
            self.all()
                .filter(|r| {
                    r.spec.visible
                        && r.spec.family == cid
                        && !is_internal_node_id(&r.spec.id)
                })
                .map(|r| {
                    let defaults = self.default_fields(&r.spec.id);
                    let cmd_hint = if r.spec.id == "tap" {
                        "live tap".to_string()
                    } else if let Some(RunShParsed::Script { body, .. }) = &r.run_parsed {
                        body.lines()
                            .map(|l| l.trim())
                            .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("set "))
                            .unwrap_or("run.sh")
                            .to_string()
                    } else {
                        self.render_bash(&r.spec.id, &defaults, &HashMap::new())
                    };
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
                            field: None,
                        })
                        .collect();
                    let ports_in: Vec<PortKind> = ports_in_view.iter().map(|p| p.kind).collect();
                    let ports_out: Vec<PortKind> = ports_out_view.iter().map(|p| p.kind).collect();
                    let controls: Vec<ControlView> = r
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
                            option_labels: c.option_labels.clone(),
                            has_port: c.port,
                            wired: false,
                            required: c.required,
                            secret: c.secret,
                            visible_when: c.visible_when.clone(),
                            help: c.help.clone(),
                        })
                        .collect();
                    let missing_bins = find_missing_bins_cached(&r.spec.requires, &mut bin_cache);
                    let (default_gw, default_gh) = compute_default_grid_size(&r.spec);
                    PaletteNodeView {
                        node_type: r.spec.id.clone(),
                        name: r.spec.name.clone(),
                        family: r.spec.family.clone(),
                        effect: r.spec.effect,
                        summary: r.spec.summary.clone(),
                        words: r.spec.words.clone(),
                        cmd_hint,
                        ports_in,
                        ports_out,
                        ports_in_view,
                        ports_out_view,
                        controls,
                        layout: r.spec.ui.layout.clone(),
                        missing_bins,
                        resizable: r.spec.ui.resizable,
                        default_gw,
                        default_gh,
                        is_user_node: r.is_user,
                        can_delete: r.bundle_dir.is_some() && !r.has_factory_default && !locked_cat,
                        has_factory_default: r.has_factory_default,
                        is_factory_override: r.is_factory_override,
                        kdl_source: r.source.clone(),
                        run_sh: r.run_sh.clone(),
                        readme_md: r.readme_md.clone(),
                        bundle_dir: r.bundle_dir.as_ref().map(|p| p.to_string_lossy().to_string()),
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
                    locked: cat_locked(cid),
                    nodes,
                });
            }
        }

        let mut custom_entries = store.custom;
        let mut seen_custom: HashSet<String> = custom_entries.iter().map(|c| c.id.clone()).collect();
        for r in self.all() {
            if !r.spec.visible || is_internal_node_id(&r.spec.id) {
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
            let locked = cat_locked(&ce.id);
            let nodes = build_nodes(&ce.id);
            out.push(PaletteCategory {
                id: ce.id,
                label: ce.label,
                is_custom: true,
                locked,
                nodes,
            });
        }
        out
    }
}

/// Check `requires "jq" "rg"` binaries against `PATH` with zero subprocesses, deduplicated across a cache.
pub fn find_missing_bins_cached(requires: &[String], cache: &mut HashMap<String, bool>) -> Vec<String> {
    if requires.is_empty() {
        return Vec::new();
    }
    let mut dirs: Option<Vec<PathBuf>> = None;
    let mut missing = Vec::new();
    for bin in requires {
        let name = bin.trim();
        if name.is_empty() {
            continue;
        }
        let found = if let Some(&cached) = cache.get(name) {
            cached
        } else {
            let ok = if name.contains('/') {
                let p = Path::new(name);
                p.is_file()
                    && std::fs::metadata(p)
                        .map(|m| m.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false)
            } else {
                let dlist = dirs.get_or_insert_with(|| {
                    let path_var = std::env::var_os("PATH").unwrap_or_default();
                    std::env::split_paths(&path_var).collect()
                });
                dlist.iter().any(|d| {
                    let p = d.join(name);
                    p.is_file()
                        && std::fs::metadata(p)
                            .map(|m| m.permissions().mode() & 0o111 != 0)
                            .unwrap_or(false)
                })
            };
            cache.insert(name.to_string(), ok);
            ok
        };
        if !found {
            missing.push(name.to_string());
        }
    }
    missing
}

/// Check `requires "jq" "rg"` binaries against `PATH` with zero subprocesses.
pub fn find_missing_bins(requires: &[String]) -> Vec<String> {
    let mut cache = HashMap::new();
    find_missing_bins_cached(requires, &mut cache)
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
        LayoutItemView::Tap => 160.0,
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

fn round_even_up(n: i32) -> i32 {
    if n % 2 == 0 {
        n
    } else {
        n + 1
    }
}

/// Single-source auto-sizing for BOTH `CanvasView` and `PaletteView`:
/// Always returns EVEN grid-unit widths & heights (1 unit = 20px) so cards align 100% flush
/// on all 4 sides (left, right, top, AND bottom) against the 2-unit / 4-unit grid!
pub fn compute_default_grid_size(spec: &NodeFileSpec) -> (i32, i32) {
    let layout = &spec.ui.layout;
    let is_tap = spec.id == "tap" || layout_has_widget(layout, "tap");
    let has_code = layout_has_widget(layout, "code") || layout_has_widget(layout, "list");

    let raw_gw = spec
        .ui
        .gw
        .unwrap_or(if is_tap {
            22
        } else if has_code || matches!(spec.id.as_str(), "script" | "block") {
            18
        } else {
            16
        })
        .clamp(14, 48);
    let gw = round_even_up(raw_gw).clamp(14, 48);

    let raw_gh = if let Some(explicit_h) = spec.ui.gh {
        explicit_h.clamp(8, 42)
    } else if is_tap {
        12
    } else {
        let layout_px: f32 = if layout.is_empty() {
            56.0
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
        let total_px = 76.0 + body_px;
        let units = (total_px / 20.0).ceil() as i32;
        let floor_h = if has_code || matches!(spec.id.as_str(), "script" | "block") {
            10
        } else {
            8
        };
        units.max(floor_h).clamp(8, 32)
    };
    let gh = round_even_up(raw_gh).clamp(8, 42);
    (gw, gh)
}

/// Quote a glob / multi-path input cleanly:
/// preserves shell variable references (`$VAR`), single paths with spaces (`my log.txt`),
/// and multi-token path lists (`a.log b.log`) without mangling two files into `'a.log b.log'`!
fn quote_glob_list(raw: &str) -> String {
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
    // If the user explicitly quoted paths or passed multiple whitespace-separated tokens without
    // quotes (and none of them looks like a single existing path with spaces), quote each token!
    if t.contains(' ') && !Path::new(t).exists() {
        if let Ok(toks) = split_extra_flags(t) {
            if toks.len() > 1 {
                return toks.iter().map(|tok| quote_glob(tok)).collect::<Vec<_>>().join(" ");
            }
        }
    }
    quote_glob(t)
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

fn sanitize_int_operand(raw: &str) -> String {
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
        _ => quote_arg(fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or("")),
    }
}

fn collapse_spaces(s: &str) -> String {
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

/// Parse & validate `node.kdl` (single-name schema, valid shell identifiers for controls).
pub fn parse_and_validate_spec(raw: &str) -> Result<NodeFileSpec, String> {
    let spec = parse_kdl_node_spec(raw)?;
    if spec.version != 1 {
        return Err(format!(
            "unsupported node schema version {} (expected 1)",
            spec.version
        ));
    }
    if spec.id.is_empty()
        || spec.id.len() > 64
        || has_control_chars(&spec.id)
        || sanitize_slug(&spec.id, "") != spec.id
    {
        return Err("node name must produce a valid lowercase slug [a-z0-9_-]".to_string());
    }
    if spec.name.trim().is_empty() || has_control_chars(&spec.name) {
        return Err("node name must be non-empty plain text".to_string());
    }
    for c in &spec.ui.controls {
        if !is_valid_ident(&c.field) {
            return Err(format!(
                "control field '{}' must be a valid Bash identifier [A-Za-z_][A-Za-z0-9_]*",
                c.field
            ));
        }
        if !matches!(
            c.widget.as_str(),
            "text" | "glob" | "switch" | "stepper" | "select" | "file" | "code" | "list"
        ) {
            return Err(format!(
                "unknown widget '{}' on control '{}'",
                c.widget, c.field
            ));
        }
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
/// Validates `node.kdl` (exact `line:col`) and `run.sh` (`shfmt`) BEFORE touching disk so invalid edits never break existing nodes.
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
    let mut spec = parse_and_validate_spec(kdl_raw)?;
    spec.family = normalize_family(&spec.family);
    if run_sh_raw.len() > 64 * 1024 || kdl_raw.len() > 64 * 1024 {
        return Err("node file exceeds 64 KiB limit".to_string());
    }
    if is_internal_node_id(&spec.id) {
        return Err(format!("'{}' is a reserved internal node name", spec.id));
    }

    let parsed_sh = parse_run_sh(&spec.id, run_sh_raw);
    match &parsed_sh {
        RunShParsed::Inline { template, end_of_options } => {
            let mut tmp_spec = spec.clone();
            tmp_spec.bash.run = Some(template.clone());
            tmp_spec.bash.end_of_options = end_of_options.clone();
            let mut tmp_reg = NodeRegistry::load(project_cwd);
            tmp_reg.insert(RegisteredNode {
                spec: tmp_spec,
                source: kdl_raw.to_string(),
                run_sh: run_sh_raw.to_string(),
                run_parsed: Some(parsed_sh.clone()),
                readme_md: String::new(),
                has_custom_readme: false,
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
    Ok((spec, bdir))
}

/// Rewrite `family="..."` (or `category="..."`) on the root `node` declaration line in `node.kdl`.
fn rewrite_kdl_family(kdl_raw: &str, new_family: &str) -> String {
    let mut out = Vec::new();
    let mut replaced = false;
    for line in kdl_raw.lines() {
        let trimmed = line.trim_start();
        if !replaced && (trimmed.starts_with("node ") || trimmed.starts_with("node\t")) {
            replaced = true;
            if let Some(pos) = line.find("family=\"").or_else(|| line.find("category=\"")) {
                let key_len = if line[pos..].starts_with("family=\"") { 8 } else { 10 };
                let after = &line[pos + key_len..];
                if let Some(end_q) = after.find('"') {
                    let updated = format!(
                        "{}family=\"{new_family}\"{}",
                        &line[..pos],
                        &after[end_q + 1..]
                    );
                    out.push(updated);
                    continue;
                }
            }
            if let Some(brace) = line.rfind('{') {
                let updated = format!(
                    "{} family=\"{new_family}\" {}",
                    line[..brace].trim_end(),
                    &line[brace..]
                );
                out.push(updated);
                continue;
            }
        }
        out.push(line.to_string());
    }
    let mut joined = out.join("\n");
    if kdl_raw.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Rewrite the first quoted label `node "<old>"` (and remove any redundant `name="..."`) on the root `node` line.
fn rewrite_kdl_node_name(kdl_raw: &str, new_name: &str) -> String {
    let mut out = Vec::new();
    let mut replaced = false;
    for line in kdl_raw.lines() {
        let trimmed = line.trim_start();
        if !replaced && (trimmed.starts_with("node ") || trimmed.starts_with("node\t")) {
            replaced = true;
            if let Some(q1) = line.find('"') {
                if let Some(q2_rel) = line[q1 + 1..].find('"') {
                    let q2 = q1 + 1 + q2_rel;
                    let mut rest = line[q2 + 1..].to_string();
                    // Strip legacy duplicate `name="..."` if present
                    if let Some(np) = rest.find("name=\"") {
                        if let Some(nq) = rest[np + 6..].find('"') {
                            let before = rest[..np].trim_end();
                            let after = &rest[np + 6 + nq + 1..];
                            rest = format!("{before}{after}");
                        }
                    }
                    out.push(format!("{}\"{new_name}\"{rest}", &line[..q1]));
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    let mut joined = out.join("\n");
    if kdl_raw.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Move a node bundle from its current category into another unlocked category (Mods Browser drag -> Category tile).
pub fn move_node_to_category(
    node_type: &str,
    target_category: &str,
    _project_cwd: Option<&str>,
    reg: &NodeRegistry,
) -> Result<String, String> {
    let canon = canonical_node_type(node_type);
    let item = reg
        .get(canon)
        .ok_or_else(|| format!("node '{node_type}' not found"))?;
    if is_internal_node_id(&item.spec.id) {
        return Err("Internal nodes cannot be moved across categories".into());
    }
    let src_cat = item.spec.family.as_str();
    let dst_cat = normalize_family(target_category);
    if dst_cat == "all" || dst_cat == "blocks" || dst_cat == "shell" {
        return Err("Drop onto a real category to move a node".into());
    }
    if src_cat == dst_cat {
        return Ok(item.spec.id.clone());
    }
    if is_category_locked(src_cat) {
        return Err(format!(
            "Category '{src_cat}' is locked — right-click to unlock it before moving nodes out"
        ));
    }
    if is_category_locked(&dst_cat) {
        return Err(format!(
            "Category '{dst_cat}' is locked — right-click to unlock it before moving nodes in"
        ));
    }

    let updated_kdl = rewrite_kdl_family(&item.source, &dst_cat);
    let bdir = if let Some(existing) = &item.bundle_dir {
        existing.clone()
    } else {
        let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;
        let d = root.join(&item.spec.id);
        std::fs::create_dir_all(&d).map_err(|e| format!("mkdir failed: {e}"))?;
        d
    };
    write_atomic_file(&bdir, "node.kdl", &updated_kdl, false)?;
    if !bdir.join("run.sh").is_file() {
        write_atomic_file(&bdir, "run.sh", &item.run_sh, true)?;
    }
    if !bdir.join("README.md").is_file() {
        write_atomic_file(&bdir, "README.md", &item.readme_md, false)?;
    }
    Ok(item.spec.id.clone())
}

/// Copy a grid node instance into an unlocked category as a new reusable node bundle
/// (Grid node drag -> Category tile).
pub fn copy_node_to_category(
    source_node_type: &str,
    target_category: &str,
    project_cwd: Option<&str>,
    reg: &NodeRegistry,
) -> Result<(NodeFileSpec, PathBuf), String> {
    let canon = canonical_node_type(source_node_type);
    let item = reg
        .get(canon)
        .ok_or_else(|| format!("node '{source_node_type}' not found"))?;
    let dst_cat = normalize_family(target_category);
    if dst_cat == "all" || dst_cat == "blocks" || dst_cat == "shell" {
        return Err("Drop onto a real category to save a copy".into());
    }
    if is_category_locked(&dst_cat) {
        return Err(format!(
            "Category '{dst_cat}' is locked — right-click to unlock it before saving nodes there"
        ));
    }

    let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;
    let base = sanitize_slug(&item.spec.id, "node");
    let mut candidate = format!("{base}-copy");
    let mut n = 2usize;
    while reg.get(&candidate).is_some() || root.join(&candidate).exists() {
        candidate = format!("{base}-{n}");
        n += 1;
    }

    let mut new_kdl = rewrite_kdl_node_name(&item.source, &candidate);
    new_kdl = rewrite_kdl_family(&new_kdl, &dst_cat);
    // Built-in `read command="..."` parser rules belong only to the original primitive;
    // keep copies clean user nodes unless explicitly edited.
    write_user_node_bundle(
        &new_kdl,
        &item.run_sh,
        Some(&item.readme_md),
        project_cwd,
        false,
    )
}

/// Copy-on-write materialize a node bundle on disk (generating `.matrix_env.sh` for LSP/shellcheck)
/// so embedded Neovim can edit real files. Never overwrites a different existing node's folder!
pub fn materialize_node_bundle(
    node_type: &str,
    project_cwd: Option<&str>,
    draft_kdl: Option<&str>,
    draft_sh: Option<&str>,
    draft_md: Option<&str>,
) -> Result<BundlePathsView, String> {
    let reg = NodeRegistry::load(project_cwd);
    let item = reg.get(node_type);
    let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;

    let (slug, bdir) = if let Some(it) = item {
        let dir = if let Some(existing) = &it.bundle_dir {
            existing.clone()
        } else {
            let d = root.join(&it.spec.id);
            std::fs::create_dir_all(&d).map_err(|e| format!("failed to create node folder: {e}"))?;
            d
        };
        (it.spec.id.clone(), dir)
    } else if let Some(bb) = reg.broken_bundles.iter().find(|b| b.folder == node_type && Path::new(&b.dir).is_dir()) {
        // Opening a broken bundle for `[ ✎ Fix ]` edits that exact folder in-place!
        let dir = PathBuf::from(&bb.dir);
        return Ok(BundlePathsView {
            node_type: bb.folder.clone(),
            dir: bb.dir.clone(),
            run_sh: bb.run_sh_path.clone(),
            node_kdl: bb.kdl_path.clone(),
            readme_md: if dir.join("README.md").is_file() {
                bb.readme_path.clone()
            } else {
                let _ = std::fs::write(&bb.readme_path, format!("# {}\n", bb.folder));
                bb.readme_path.clone()
            },
        });
    } else {
        let parsed_id = draft_kdl
            .and_then(|raw| parse_kdl_node_spec(raw).ok())
            .map(|sp| sp.id)
            .unwrap_or_else(|| sanitize_slug(node_type, "my-node"));
        let base = sanitize_slug(&parsed_id, "my-node");
        if base.is_empty() || base.len() > 64 || has_control_chars(&base) {
            return Err("invalid node name".to_string());
        }
        // Never overwrite an unrelated existing folder on disk (e.g., `my-node/` holding `bat`!)
        let mut s = base.clone();
        let mut idx = 2usize;
        while root.join(&s).exists() || reg.get(&s).is_some() {
            s = format!("{base}-{idx}");
            idx += 1;
        }
        let d = root.join(&s);
        std::fs::create_dir_all(&d).map_err(|e| format!("failed to create node folder: {e}"))?;
        (s, d)
    };

    let has_nonempty_kdl = draft_kdl
        .map(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .unwrap_or(false);
    let has_nonempty_sh = draft_sh
        .map(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .unwrap_or(false);
    let has_nonempty_md = draft_md
        .map(|s| !s.trim().is_empty() && s.len() <= 64 * 1024)
        .unwrap_or(false);

    let mut kdl_text = if has_nonempty_kdl {
        draft_kdl.unwrap().to_string()
    } else {
        item.map(|it| it.source.clone())
            .unwrap_or_else(|| crate::kdl_nodes::STARTER_KDL_TEMPLATE.to_string())
    };
    if item.is_none() && has_nonempty_kdl {
        // Keep the root node name aligned with the unique folder slug if we had to disambiguate!
        kdl_text = rewrite_kdl_node_name(&kdl_text, &slug);
    }
    let sh_text = if has_nonempty_sh {
        draft_sh.unwrap().to_string()
    } else {
        item.map(|it| it.run_sh.clone())
            .unwrap_or_else(|| crate::kdl_nodes::STARTER_RUN_SH.to_string())
    };
    let md_text = if has_nonempty_md {
        draft_md.unwrap().to_string()
    } else {
        item.map(|it| it.readme_md.clone())
            .unwrap_or_else(|| crate::kdl_nodes::STARTER_README_MD.to_string())
    };

    if has_nonempty_kdl || !bdir.join("node.kdl").is_file() {
        write_atomic_file(&bdir, "node.kdl", &kdl_text, false)?;
    }
    if has_nonempty_sh || !bdir.join("run.sh").is_file() {
        write_atomic_file(&bdir, "run.sh", &sh_text, true)?;
    }
    if has_nonempty_md || !bdir.join("README.md").is_file() {
        write_atomic_file(&bdir, "README.md", &md_text, false)?;
    }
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

/// Write/update `~/.config/matrix/nvim_embed.lua` for embedded chromeless Neovim.
/// Explicit-save-only (`:w` to save and hot-reload Matrix; `set hidden` keeps unsaved buffers in memory).
pub fn ensure_nvim_embed_lua() -> Result<PathBuf, String> {
    let base = matrix_config_dir().ok_or("cannot locate ~/.config/matrix")?;
    std::fs::create_dir_all(&base).map_err(|e| format!("mkdir failed: {e}"))?;
    const LUA: &str = r#"-- Auto-managed by Matrix for embedded chromeless Neovim editing.
-- Loads your real Neovim config (LazyVim, Tree-sitter, LSP, keybinds) while letting
-- Matrix's floating window chrome act as the tabbar & live micro-output bar.
-- Explicit save only (`:w` saves and hot-reloads Matrix; no background auto-save).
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
  vim.opt.hidden = true
  vim.opt.swapfile = false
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

local state_file = vim.env.MATRIX_NVIM_STATE_FILE
local function write_matrix_state(did_save) end
if state_file and state_file ~= "" then
  local save_seq = 0
  write_matrix_state = function(did_save)
    if did_save then
      save_seq = save_seq + 1
    end
    local dirty = 0
    for _, b in ipairs(vim.fn.getbufinfo({ buflisted = 1 })) do
      if b.changed == 1 then
        dirty = 1
        break
      end
    end
    local f = io.open(state_file, "w")
    if f then
      f:write(tostring(dirty) .. " " .. tostring(save_seq) .. "\n")
      f:close()
    end
  end
  vim.api.nvim_create_autocmd(
    { "VimEnter", "BufEnter", "BufModifiedSet", "TextChanged", "TextChangedI", "TextChangedP" },
    {
      group = grp,
      callback = function()
        write_matrix_state(false)
      end,
    }
  )
  vim.api.nvim_create_autocmd("BufWritePost", {
    group = grp,
    callback = function()
      write_matrix_state(true)
    end,
  })
end

function _G.MatrixSwitchTab(path)
  vim.opt.hidden = true
  pcall(vim.cmd, "silent! only")
  local cur = vim.fn.fnamemodify(vim.api.nvim_buf_get_name(0), ":p")
  local tgt = vim.fn.fnamemodify(path, ":p")
  if cur ~= tgt then
    pcall(vim.cmd, "silent! hide edit " .. vim.fn.fnameescape(tgt))
  end
  write_matrix_state(false)
end

function _G.MatrixOpenSplit(sh_path, kdl_path)
  vim.opt.hidden = true
  pcall(vim.cmd, "silent! only")
  local sh = vim.fn.fnamemodify(sh_path, ":p")
  local kdl = vim.fn.fnamemodify(kdl_path, ":p")
  local cur = vim.fn.fnamemodify(vim.api.nvim_buf_get_name(0), ":p")
  if cur ~= sh then
    pcall(vim.cmd, "silent! hide edit " .. vim.fn.fnameescape(sh))
  end
  pcall(vim.cmd, "silent! rightbelow vsplit " .. vim.fn.fnameescape(kdl))
  pcall(vim.cmd, "wincmd =")
  pcall(vim.cmd, "wincmd h")
  write_matrix_state(false)
end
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

/// Remove any user/project bundle directory override for a built-in factory node.
pub fn reset_factory_node(node_type: &str, project_cwd: Option<&str>) -> Result<(), String> {
    let canon = canonical_node_type(node_type);
    if canon.is_empty()
        || canon.len() > 64
        || has_control_chars(canon)
        || sanitize_slug(canon, "") != canon
    {
        return Err("invalid node id".to_string());
    }
    if !is_factory_node_id(canon) {
        return Err(format!("'{canon}' is not a built-in node"));
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(cwd) = project_cwd {
        roots.push(PathBuf::from(cwd).join(".matrix").join("nodes"));
    }
    if let Some(dir) = user_nodes_dir() {
        roots.push(dir);
    }
    for root in roots {
        let bdir = root.join(canon);
        if bdir.is_dir() && !bdir.is_symlink() {
            let _ = std::fs::remove_dir_all(&bdir);
        }
    }
    Ok(())
}

/// Safely delete a custom node bundle directory from disk (resolving actual `bundle_dir`,
/// so folders whose name differs from `node "<id>"` delete cleanly!).
pub fn delete_user_node(
    node_type: &str,
    project_cwd: Option<&str>,
    reg: &NodeRegistry,
) -> Result<(), String> {
    let canon = canonical_node_type(node_type);
    if canon.is_empty()
        || canon.len() > 64
        || has_control_chars(canon)
        || sanitize_slug(canon, "") != canon
    {
        return Err("invalid node id".to_string());
    }
    if is_factory_node_id(canon) {
        return Err(format!(
            "'{canon}' is a built-in node — use Reset to Default to revert edits"
        ));
    }
    if let Some(it) = reg.get(canon) {
        if is_category_locked(&it.spec.family) {
            return Err(format!(
                "Category '{}' is locked — unlock it first to delete nodes",
                it.spec.family
            ));
        }
    }
    let mut removed = false;
    if let Some(bdir) = reg.get(canon).and_then(|r| r.bundle_dir.as_ref()) {
        if bdir.is_dir() && !bdir.is_symlink() {
            std::fs::remove_dir_all(bdir)
                .map_err(|e| format!("failed to delete {}: {e}", bdir.display()))?;
            removed = true;
        }
    }
    if !removed {
        let mut roots: Vec<PathBuf> = Vec::new();
        if let Some(cwd) = project_cwd {
            roots.push(PathBuf::from(cwd).join(".matrix").join("nodes"));
        }
        if let Some(dir) = user_nodes_dir() {
            roots.push(dir);
        }
        for root in roots {
            let bdir = root.join(canon);
            if bdir.is_dir() && !bdir.is_symlink() {
                std::fs::remove_dir_all(&bdir)
                    .map_err(|e| format!("failed to delete {}: {e}", bdir.display()))?;
                removed = true;
            }
        }
    }
    if !removed {
        return Err(format!("no custom node '{canon}' found on disk"));
    }
    Ok(())
}

/// Safely delete an unloaded/broken user bundle folder inside `~/.config/matrix/nodes/<folder>`.
/// Strictly refuses path traversal, symlinks, or folders not listed as deletable in `reg.broken_bundles`.
pub fn delete_broken_bundle(folder: &str, reg: &NodeRegistry) -> Result<(), String> {
    if folder.is_empty()
        || folder.len() > 96
        || folder == "."
        || folder == ".."
        || folder.contains('/')
        || folder.contains('\\')
        || has_control_chars(folder)
    {
        return Err("invalid broken bundle folder name".to_string());
    }
    let Some(bb) = reg
        .broken_bundles
        .iter()
        .find(|b| b.folder == folder && b.deletable)
    else {
        return Err(format!("no deletable broken bundle '{folder}' found"));
    };
    let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;
    let expected = root.join(folder);
    let actual = PathBuf::from(&bb.dir);
    if actual != expected || !expected.is_dir() || expected.is_symlink() {
        return Err(format!("refusing to delete unexpected path {}", actual.display()));
    }
    std::fs::remove_dir_all(&expected)
        .map_err(|e| format!("failed to delete broken bundle '{folder}': {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_clean_slate_kdl_primitives_and_renders_grep() {
        let reg = NodeRegistry::load(None);
        for id in ["in", "cat", "grep", "tap", "out", "command", "script", "block", "container"] {
            assert!(reg.get(id).is_some(), "missing built-in KDL node {id}");
        }
        let pal = reg.to_palette_views();
        let vis_factory: Vec<&str> = pal
            .iter()
            .flat_map(|c| {
                c.nodes
                    .iter()
                    .filter(|n| n.has_factory_default)
                    .map(|n| n.node_type.as_str())
            })
            .collect();
        assert_eq!(vis_factory, vec!["in", "cat", "tap", "out", "grep"]);

        let mut f = reg.default_fields("grep");
        f.insert("text".into(), Value::String("-bad pattern".into()));
        f.insert("ignore_case".into(), Value::Bool(true));
        let cmd = reg.render_bash("grep", &f, &HashMap::new());
        assert_eq!(cmd, "grep -i -- '-bad pattern'");
    }

    #[test]
    fn kdl_error_reports_exact_line_and_col() {
        let bad = "node \"broken\" {\n  layout {\n    row {\n      text-input \"a\" label=\"unterminated\n    }\n  }\n}\n";
        let err = parse_and_validate_spec(bad).unwrap_err();
        assert!(err.contains("line 4"), "expected line 4 diagnostic, got: {err}");
    }

    #[test]
    fn kdl_v1_booleans_and_utf8_preserved() {
        let raw = r#"
node "Top errors" family="yours" effect="pure" summary="Print col 1" {
  ports {
    in "in" kind="stream"
    out "out" kind="stream"
  }
  layout {
    row {
      text "query" label="Query" default="" placeholder="text or regex…" flex=1
      toggle "flag" label="demo" default=true width="half"
    }
    preview lines=2
  }
}
"#;
        let spec = parse_and_validate_spec(raw).expect("single-name + v1 bool + utf8");
        assert_eq!(spec.id, "top-errors");
        assert_eq!(spec.name, "Top errors");
        assert_eq!(spec.ui.controls.len(), 2);
        // Ensure UTF-8 ellipsis wasn't corrupted by normalize_bare_kdl_keywords!
        if let LayoutItemView::Row { children } = &spec.ui.layout[0] {
            if let LayoutItemView::Control { placeholder, .. } = &children[0] {
                assert_eq!(placeholder, "text or regex…");
            }
        }
    }

    #[test]
    fn rejects_invalid_control_identifier_and_bash_in_kdl() {
        let bad_field = r#"
node "bad-ctrl" family="yours" effect="pure" {
  layout {
    row { text "my-arg" label="Bad" }
  }
}
"#;
        assert!(parse_and_validate_spec(bad_field).is_err());

        let bad_bash = r#"
node "no-bash" family="yours" effect="pure" {
  bash run="echo hi"
}
"#;
        assert!(parse_and_validate_spec(bad_bash).is_err());
    }

    #[test]
    fn kdl_schema_even_autosize_requires_and_duplicate_id_warning() {
        let raw = r#"
node "rg-demo" category="text" effect="pure" {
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
}
"#;
        let spec = parse_and_validate_spec(raw).expect("upgraded kdl schema");
        assert_eq!(spec.summary, "Fast regex filter");
        assert_eq!(spec.ui.controls.len(), 5);
        assert_eq!(spec.ui.controls[2].step, Some(5));
        assert_eq!(spec.ui.controls[3].options, vec!["lines", "count"]);
        assert_eq!(spec.ui.controls[4].visible_when.as_deref(), Some("mode != 'count'"));

        let missing = find_missing_bins(&spec.requires);
        assert_eq!(missing, vec!["definitely_missing_matrix_bin_xyz_999"]);

        let (gw, gh) = compute_default_grid_size(&spec);
        assert_eq!(gw % 2, 0, "gw must be even for flush grid snapping (got {gw})");
        assert_eq!(gh % 2, 0, "gh must be even for flush bottom snapping (got {gh})");
        assert!(gw >= 16 && gh >= 12);

        // Verify duplicate ID in a different folder emits a warning instead of hijacking `cat`!
        let tmp = format!("/tmp/mx_dup_id_test_{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        let hijack = PathBuf::from(&tmp).join(".matrix/nodes/my-hijack");
        std::fs::create_dir_all(&hijack).unwrap();
        std::fs::write(
            hijack.join("node.kdl"),
            "node \"cat\" family=\"yours\" effect=\"reads\" summary=\"HIJACKED\" {\n  ports { out \"out\" kind=\"stream\" }\n  layout { preview lines=1 }\n}\n",
        )
        .unwrap();
        std::fs::write(hijack.join("run.sh"), "#!/usr/bin/env bash\necho hijacked\n").unwrap();
        let reg = NodeRegistry::load(Some(&tmp));
        assert_eq!(reg.get("cat").unwrap().spec.summary, "Read files", "built-in cat must NOT be hijacked");
        assert!(
            reg.load_problems.iter().any(|d| d.message.contains("Duplicate node 'cat'")),
            "expected duplicate ID diagnostic, got: {:?}",
            reg.load_problems
        );
        let _ = std::fs::remove_dir_all(&tmp);

        // Verify ensure_nvim_embed_lua writes explicit-save state hooks + safe tab/split helpers (no auto-save).
        let lua_path = ensure_nvim_embed_lua().expect("ensure_nvim_embed_lua");
        let lua_src = std::fs::read_to_string(&lua_path).expect("read nvim_embed.lua");
        assert!(lua_src.contains("MATRIX_NVIM_STATE_FILE"));
        assert!(lua_src.contains("BufWritePost"));
        assert!(lua_src.contains("MatrixSwitchTab"));
        assert!(lua_src.contains("MatrixOpenSplit"));
        assert!(lua_src.contains("vim.opt.hidden = true"));
        assert!(lua_src.contains("vim.opt.swapfile = false"));
        assert!(!lua_src.contains(":wa"), "nvim_embed.lua must never auto-save");
    }
}
