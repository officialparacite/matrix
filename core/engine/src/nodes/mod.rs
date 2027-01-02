//! Declarative `.kdl` directory-per-node registry for Matrix.
//!
//! Embeds 5 visible starter primitives (`in`, `cat`, `grep`, `tap`, `out`) plus 4 internal
//! Law-1/container nodes (`command`, `script`, `block`, `container`).
//! Zero Bash lives inside `node.kdl` — all Bash lives in `run.sh`. Hard-bounded to 256 nodes.
mod bundle_io;
mod categories;
mod codegen;
mod layout;

pub use bundle_io::{
    copy_node_to_category, delete_broken_bundle, delete_user_node, ensure_nvim_embed_lua,
    import_node_folder, import_node_folder_with_reg, materialize_node_bundle,
    materialize_node_bundle_with_reg, move_node_to_category, parse_and_validate_spec,
    reset_factory_node, write_user_node_bundle,
};
pub use categories::{
    create_custom_category, delete_custom_category, is_category_locked_in,
    load_categories_store, rename_custom_category, toggle_category_lock, CategoriesStore,
    CustomCategoryEntry,
};
pub(crate) use categories::{
    is_builtin_family, normalize_family_in, title_case_slug, user_nodes_dir, BUILTIN_CATEGORIES,
};
use categories::load_categories_store_result;
#[cfg(test)]
pub(crate) use categories::TestConfigGuard;
pub use codegen::{parse_run_sh, RunShParsed};
pub use layout::compute_default_grid_size;

use bundle_io::write_atomic_file;
use codegen::{
    collapse_spaces, extra_flags_str, format_run_sh_env_value,
    inject_extra_flags_after_cmd, quote_glob_list, sanitize_int_operand,
};
use crate::kdl_nodes::{generate_fallback_readme, parse_kdl_node_spec, render_matrix_env_stub};
use crate::protocol::{
    BrokenBundleView, ControlView, Diagnostic, LayoutItemView, NodeEffect,
    PaletteCategory, PaletteNodeView, PortKind, PortMode, PortSide, PortView,
};
use crate::quoting::{needs_end_of_options, quote_arg, split_extra_flags};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const MAX_REGISTRY_NODES: usize = 256;
pub(super) const MAX_CUSTOM_CATEGORIES: usize = 64;

/// Self-contained factory node bundles: `(id, node.kdl, run.sh, README.md)`.
const FACTORY_BUNDLES: &[(&str, &str, &str, &str)] = &[
    // Visible starter primitives
    (
        "in",
        include_str!("../../../../nodes/kdl/in/node.kdl"),
        include_str!("../../../../nodes/kdl/in/run.sh"),
        include_str!("../../../../nodes/kdl/in/README.md"),
    ),
    (
        "cat",
        include_str!("../../../../nodes/kdl/cat/node.kdl"),
        include_str!("../../../../nodes/kdl/cat/run.sh"),
        include_str!("../../../../nodes/kdl/cat/README.md"),
    ),
    (
        "grep",
        include_str!("../../../../nodes/kdl/grep/node.kdl"),
        include_str!("../../../../nodes/kdl/grep/run.sh"),
        include_str!("../../../../nodes/kdl/grep/README.md"),
    ),
    (
        "tap",
        include_str!("../../../../nodes/kdl/tap/node.kdl"),
        include_str!("../../../../nodes/kdl/tap/run.sh"),
        include_str!("../../../../nodes/kdl/tap/README.md"),
    ),
    (
        "out",
        include_str!("../../../../nodes/kdl/out/node.kdl"),
        include_str!("../../../../nodes/kdl/out/run.sh"),
        include_str!("../../../../nodes/kdl/out/README.md"),
    ),
    // Internal Law-1 lossless fallback & terminal containers (`visible=#false`)
    (
        "command",
        include_str!("../../../../nodes/kdl/command/node.kdl"),
        include_str!("../../../../nodes/kdl/command/run.sh"),
        include_str!("../../../../nodes/kdl/command/README.md"),
    ),
    (
        "script",
        include_str!("../../../../nodes/kdl/script/node.kdl"),
        include_str!("../../../../nodes/kdl/script/run.sh"),
        include_str!("../../../../nodes/kdl/script/README.md"),
    ),
    (
        "block",
        include_str!("../../../../nodes/kdl/block/node.kdl"),
        include_str!("../../../../nodes/kdl/block/run.sh"),
        include_str!("../../../../nodes/kdl/block/README.md"),
    ),
    (
        "container",
        include_str!("../../../../nodes/kdl/container/node.kdl"),
        include_str!("../../../../nodes/kdl/container/run.sh"),
        include_str!("../../../../nodes/kdl/container/README.md"),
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

pub(super) fn factory_bundle_for(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    FACTORY_BUNDLES
        .iter()
        .find(|&&(fid, _, _, _)| fid == id)
        .map(|&(_, kdl, sh, md)| (kdl, sh, md))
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

#[derive(Debug, Clone)]
pub struct PortSpec {
    pub id: String,
    pub kind: PortKind,
    pub mode: Option<PortMode>,
    pub help: String,
}

#[derive(Debug, Clone, Default)]
pub struct PortsSpec {
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
}

#[derive(Debug, Clone, Default)]
pub struct BashSpec {
    pub run: Option<String>,
    pub end_of_options: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ReadSpec {
    pub command: String,
    pub priority: i32,
    pub flags: HashMap<String, String>,
    pub required_flags: Vec<String>,
    pub positional: Vec<String>,
    pub end_of_options: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ControlSpec {
    pub field: String,
    pub label: String,
    pub widget: String, // text | glob | switch | stepper | select | file | code | list
    pub flag: Option<String>,
    pub default: Option<Value>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub step: Option<i64>,
    pub options: Vec<String>,
    pub option_labels: Vec<String>,
    pub port: bool,
    pub mode: Option<PortMode>,
    pub required: bool,
    pub secret: bool,
    pub visible_when: Option<String>,
    pub help: String,
}

#[derive(Debug, Clone, Default)]
pub struct UiSpec {
    pub badge: Option<String>,
    pub resizable: bool,
    pub gw: Option<i32>,
    pub gh: Option<i32>,
    pub layout: Vec<LayoutItemView>,
    pub controls: Vec<ControlSpec>,
}

#[derive(Debug, Clone)]
pub struct ExitSpec {
    pub means: String,
    pub failed: bool,
}

#[derive(Debug, Clone)]
pub struct NodeFileSpec {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub family: String,
    pub effect: NodeEffect,
    pub summary: String,
    pub visible: bool,
    pub words: Vec<String>,
    pub requires: Vec<String>,
    pub ports: PortsSpec,
    pub bash: BashSpec,
    pub read: Option<ReadSpec>,
    pub ui: UiSpec,
    pub exit: BTreeMap<String, ExitSpec>,
}

impl NodeFileSpec {
    /// Look up the declared `exit` spec for `code`, matching exact codes (`"1"`) first,
    /// inclusive ranges (`"2..255"`, `"2..=255"`, `"2-255"`) second, and wildcards (`"*"`/`"default"`) last.
    pub fn exit_info(&self, code: i32) -> Option<&ExitSpec> {
        if let Some(exact) = self.exit.get(&code.to_string()) {
            return Some(exact);
        }
        let mut fallback: Option<&ExitSpec> = None;
        for (k, spec) in &self.exit {
            let t = k.trim();
            if t == "*" || t.eq_ignore_ascii_case("default") {
                fallback = Some(spec);
                continue;
            }
            if let Some((lo_s, hi_s)) = t
                .split_once("..=")
                .or_else(|| t.split_once(".."))
                .or_else(|| t.split_once('-'))
            {
                if let (Ok(lo), Ok(hi)) = (lo_s.trim().parse::<i32>(), hi_s.trim().parse::<i32>()) {
                    if code >= lo && code <= hi {
                        return Some(spec);
                    }
                }
            }
        }
        fallback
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
    pub bundle_dir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct NodeRegistry {
    nodes: BTreeMap<String, RegisteredNode>,
    order: Vec<String>,
    pub categories: CategoriesStore,
    pub load_problems: Vec<Diagnostic>,
    pub broken_bundles: Vec<BrokenBundleView>,
}

fn factory_registered_nodes() -> &'static Vec<RegisteredNode> {
    static CACHE: OnceLock<Vec<RegisteredNode>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let empty_store = CategoriesStore::default();
        let mut list = Vec::with_capacity(FACTORY_BUNDLES.len());
        for &(_id, raw_kdl, raw_sh, raw_md) in FACTORY_BUNDLES {
            if let Ok(mut spec) = parse_kdl_node_spec(raw_kdl) {
                spec.family = normalize_family_in(&empty_store, &spec.family);
                let fields: HashSet<String> = spec.ui.controls.iter().map(|c| c.field.clone()).collect();
                let parsed_sh = parse_run_sh(&spec.id, raw_sh, &fields);
                if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                    spec.bash.run = Some(template.clone());
                    spec.bash.end_of_options = end_of_options.clone();
                }
                let readme = if raw_md.trim().is_empty() {
                    generate_fallback_readme(&spec)
                } else {
                    raw_md.to_string()
                };
                list.push(RegisteredNode {
                    spec,
                    source: raw_kdl.to_string(),
                    run_sh: raw_sh.to_string(),
                    run_parsed: Some(parsed_sh),
                    readme_md: readme,
                    has_custom_readme: !raw_md.trim().is_empty(),
                    is_user: false,
                    has_factory_default: true,
                    is_factory_override: false,
                    bundle_dir: None,
                });
            }
        }
        list
    })
}

impl NodeRegistry {
    pub(super) fn empty() -> Self {
        Self {
            nodes: BTreeMap::new(),
            order: Vec::new(),
            categories: CategoriesStore::default(),
            load_problems: Vec::new(),
            broken_bundles: Vec::new(),
        }
    }

    pub fn is_category_locked_cached(&self, id: &str) -> bool {
        is_category_locked_in(&self.categories, id)
    }

    pub fn load(project_cwd: Option<&str>) -> Self {
        let mut load_problems = Vec::new();
        let categories = match load_categories_store_result() {
            Ok(s) => s,
            Err(err) => {
                load_problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Categories config could not be loaded: {err}"),
                    node_id: None,
                    help: Some("Fix or remove ~/.config/matrix/categories.json".into()),
                });
                CategoriesStore::default()
            }
        };
        let mut reg = Self {
            nodes: BTreeMap::new(),
            order: Vec::new(),
            categories,
            load_problems,
            broken_bundles: Vec::new(),
        };
        for item in factory_registered_nodes() {
            reg.insert(item.clone());
        }
        if let Some(dir) = user_nodes_dir() {
            reg.load_dir(&dir, false);
        }
        if let Some(cwd) = project_cwd {
            let dot_matrix = Path::new(cwd).join(".matrix");
            let proj = dot_matrix.join("nodes");
            let safe_proj_dir = std::fs::symlink_metadata(&dot_matrix)
                .map(|m| m.file_type().is_dir())
                .unwrap_or(false)
                && std::fs::symlink_metadata(&proj)
                    .map(|m| m.file_type().is_dir())
                    .unwrap_or(false);
            if safe_proj_dir {
                reg.load_dir(&proj, true);
            }
        }
        reg.detect_read_conflicts();
        reg
    }

    fn detect_read_conflicts(&mut self) {
        let mut read_groups: BTreeMap<(String, i32, Vec<String>, usize), Vec<String>> = BTreeMap::new();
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
                    .entry((rs.command.clone(), rs.priority, req, rs.positional.len()))
                    .or_default()
                    .push(item.spec.id.clone());
            }
        }
        for ((cmd, prio, _req, _pos_len), mut matched_ids) in read_groups {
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

    pub(super) fn insert(&mut self, item: RegisteredNode) {
        if self.nodes.len() >= MAX_REGISTRY_NODES && !self.nodes.contains_key(&item.spec.id) {
            self.load_problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!(
                    "Node registry cap ({MAX_REGISTRY_NODES}) reached; skipping '{}'",
                    item.spec.id
                ),
                node_id: None,
                help: None,
            });
            return;
        }
        let id = item.spec.id.clone();
        if !self.nodes.contains_key(&id) {
            self.order.push(id.clone());
        }
        self.nodes.insert(id, item);
    }

    fn load_dir(&mut self, dir: &Path, is_project: bool) {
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
            let is_dir = std::fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_dir())
                .unwrap_or(false);
            let kdl_ok = std::fs::symlink_metadata(p.join("node.kdl"))
                .map(|m| m.file_type().is_file())
                .unwrap_or(false);
            if is_dir && kdl_ok {
                bundle_dirs.push(p);
            }
        }
        bundle_dirs.sort();
        if bundle_dirs.len() > MAX_REGISTRY_NODES {
            self.load_problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!(
                    "Found {} node bundles in {}; only loading the first {MAX_REGISTRY_NODES}",
                    bundle_dirs.len(),
                    dir.display()
                ),
                node_id: None,
                help: None,
            });
        }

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
            if std::fs::symlink_metadata(&kdl_path)
                .map(|m| !m.file_type().is_file() || m.len() > 64 * 1024)
                .unwrap_or(true)
            {
                let msg = format!("{folder_name}/node.kdl is not a regular file or exceeds 64 KiB limit");
                self.broken_bundles.push(make_broken(msg.clone()));
                self.load_problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some(kdl_path.to_string_lossy().to_string()),
                });
                continue;
            }
            let raw_kdl = match std::fs::read_to_string(&kdl_path) {
                Ok(s) => s,
                Err(err) => {
                    let msg = format!("{folder_name}/node.kdl could not be read: {err}");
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
            spec.family = normalize_family_in(&self.categories, &spec.family);

            let run_sh = match std::fs::symlink_metadata(&sh_path) {
                Ok(m) if !m.file_type().is_file() || m.len() > 64 * 1024 => {
                    let msg = format!("{folder_name}/run.sh is not a regular file or exceeds 64 KiB limit");
                    self.broken_bundles.push(make_broken(msg.clone()));
                    self.load_problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some(sh_path.to_string_lossy().to_string()),
                    });
                    continue;
                }
                Ok(_) => match std::fs::read_to_string(&sh_path) {
                    Ok(s) => s,
                    Err(err) => {
                        let msg = format!("{folder_name}/run.sh could not be read: {err}");
                        self.broken_bundles.push(make_broken(msg.clone()));
                        self.load_problems.push(Diagnostic {
                            severity: "error".into(),
                            message: msg,
                            node_id: None,
                            help: Some(sh_path.to_string_lossy().to_string()),
                        });
                        continue;
                    }
                },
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
                // Untrusted repo-local `.matrix/nodes/` may NEVER silently hijack built-in factory nodes
                // or override personal user nodes in `~/.config/matrix/nodes/`!
                let is_matching_factory_override = !is_project
                    && existing.has_factory_default
                    && existing.bundle_dir.is_none()
                    && (folder_name == spec.id || canonical_node_type(&folder_name) == spec.id);
                if !is_matching_factory_override {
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

            let declared_fields: HashSet<String> =
                spec.ui.controls.iter().map(|c| c.field.clone()).collect();
            let parsed_sh = parse_run_sh(&spec.id, &run_sh, &declared_fields);
            if let RunShParsed::Inline { ref template, ref end_of_options } = parsed_sh {
                spec.bash.run = Some(template.clone());
                spec.bash.end_of_options = end_of_options.clone();
            }
            let custom_md = if std::fs::symlink_metadata(bdir.join("README.md"))
                .map(|m| m.file_type().is_file() && m.len() <= 64 * 1024)
                .unwrap_or(false)
            {
                std::fs::read_to_string(bdir.join("README.md"))
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            } else {
                None
            };
            let has_custom_readme = custom_md.is_some();
            let readme_md = custom_md.unwrap_or_else(|| generate_fallback_readme(&spec));
            let is_fac = is_factory_node_id(&spec.id);
            let is_override = if let Some((fkdl, fsh, fmd)) = factory_bundle_for(&spec.id) {
                raw_kdl.trim() != fkdl.trim()
                    || run_sh.trim() != fsh.trim()
                    || (has_custom_readme && readme_md.trim() != fmd.trim())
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

    /// Refresh `.matrix_env.sh` & validate `run.sh` syntax via `shfmt` for all loaded disk bundles,
    /// caching `shfmt` syntax results by `(path, len, mtime)` so unmodified bundles skip subprocess forks.
    pub fn validate_and_refresh_bundles(&mut self) {
        type ShfmtKey = (PathBuf, u64, i64, i64, u64, i64, i64);
        static SHFMT_CACHE: OnceLock<Mutex<HashMap<ShfmtKey, Result<(), String>>>> = OnceLock::new();
        let cache = SHFMT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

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
            // Refresh `.matrix_env.sh` only inside `~/.config/matrix/nodes/` (never dirty project git repos!)
            let in_user_dir = user_nodes_dir()
                .map(|ud| bdir.parent() == Some(ud.as_path()))
                .unwrap_or(false);
            if in_user_dir {
                let env_stub = render_matrix_env_stub(&item.spec);
                let env_path = bdir.join(".matrix_env.sh");
                if std::fs::read_to_string(&env_path).ok().as_deref() != Some(env_stub.as_str()) {
                    let _ = write_atomic_file(bdir, ".matrix_env.sh", &env_stub, false);
                }
            }
            // Key validation cache on run.sh (plus node.kdl len+sec+nsec for inline templates)
            let sh_path = bdir.join("run.sh");
            let kdl_path = bdir.join("node.kdl");
            let cache_key = std::fs::symlink_metadata(&sh_path).ok().map(|sm| {
                let (klen, km_s, km_ns) = if matches!(item.run_parsed, Some(RunShParsed::Inline { .. })) {
                    std::fs::symlink_metadata(&kdl_path)
                        .map(|km| (km.len(), km.mtime(), km.mtime_nsec()))
                        .unwrap_or((0, 0, 0))
                } else {
                    (0, 0, 0)
                };
                (sh_path.clone(), sm.len(), sm.mtime(), sm.mtime_nsec(), klen, km_s, km_ns)
            });
            let cached = cache_key.as_ref().and_then(|k| {
                cache.lock().ok().and_then(|g| g.get(k).cloned())
            });
            let check_res = if let Some(res) = cached {
                res
            } else {
                let res = match &item.run_parsed {
                    Some(RunShParsed::Inline { .. }) => {
                        let defs = self.default_fields(&id);
                        let sample = self.render_bash(&id, &defs, &HashMap::new());
                        crate::shfmt::check_bash_syntax(&sample)
                    }
                    _ => crate::shfmt::check_bash_syntax(&item.run_sh),
                };
                if let Some(k) = cache_key {
                    if let Ok(mut g) = cache.lock() {
                        if g.len() >= 512 {
                            g.clear();
                        }
                        g.insert(k, res.clone());
                    }
                }
                res
            };
            if let Err(err) = check_res {
                self.load_problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("{folder_name}/run.sh syntax error: {err}"),
                    node_id: None,
                    help: Some(sh_path.to_string_lossy().to_string()),
                });
            }
        }
    }

    pub fn input_port_mode(&self, node_type: &str, port_id: &str) -> PortMode {
        let Some(r) = self.get(node_type) else {
            return if port_id.starts_with("arg:") { PortMode::Arg } else { PortMode::Stdin };
        };
        if let Some(p) = r.spec.ports.inputs.iter().find(|p| p.id == port_id) {
            return p.mode.unwrap_or(match p.kind {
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
                let v = if c.widget == "select" && !c.options.is_empty() {
                    let def_str = c.default.as_ref().and_then(|v| v.as_str());
                    match def_str {
                        Some(s) if c.options.iter().any(|o| o == s) => Value::String(s.to_string()),
                        _ => Value::String(c.options[0].clone()),
                    }
                } else {
                    match &c.default {
                        Some(v) => v.clone(),
                        None => match c.widget.as_str() {
                            "switch" => Value::Bool(false),
                            "stepper" => Value::Number(1.into()),
                            _ => Value::String(String::new()),
                        },
                    }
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
            let def = format!("{func_name}() (\n{body}\n)");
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
                // Inject `EXTRA_FLAGS=(...)` inside a subshell `( ... )` so EXTRA_FLAGS NEVER leaks
                // into subsequent sequential commands in multi-statement scripts!
                let extra_raw = fields
                    .get("extra_flags")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let call = if !extra_raw.is_empty() {
                    if let Ok(toks) = split_extra_flags(extra_raw) {
                        if !toks.is_empty() {
                            format!("( EXTRA_FLAGS=({}); {base_call} )", toks.join(" "))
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
                return format!("{func_name}() (\n{body}\n)\n{call}");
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
            let needs_nl = body.contains('\n') || body.contains('#');
            if wrap_cwd && !block_cwd.is_empty() {
                if needs_nl {
                    return format!("(\n  cd {} && {{\n{body}\n  }}\n)", quote_arg(block_cwd));
                }
                let clean = crate::graph::strip_unescaped_trailing_semicolon(body);
                return format!("( cd {} && {{ {clean}; }} )", quote_arg(block_cwd));
            }
            if scope_mode == "group" {
                let clean = crate::graph::strip_unescaped_trailing_semicolon(body);
                return if needs_nl {
                    format!("{{\n{clean}\n}}")
                } else {
                    format!("{{ {clean}; }}")
                };
            }
            if needs_nl {
                return format!("(\n{body}\n)");
            }
            if body.contains(';') || body.contains("&&") || body.contains("||") {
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
                        let allows_eoo = ctrl
                            .map(|c| {
                                !matches!(c.widget.as_str(), "switch" | "stepper")
                                    && c.mode != Some(PortMode::Int)
                            })
                            .unwrap_or(true);
                        if !inserted_eoo && allows_eoo {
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
                            let def = c.default.as_ref().and_then(|v| v.as_bool()).unwrap_or(false);
                            let on = fields.get(&c.field).and_then(|v| v.as_bool()).unwrap_or(def);
                            if on {
                                c.flag.clone().unwrap_or_default()
                            } else {
                                String::new()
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
                        "glob" => {
                            let def = c.default.as_ref().and_then(|v| v.as_str()).unwrap_or("");
                            let s = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or(def);
                            let (q, any_starts_dash) = quote_glob_list(s);
                            if let Some(eoo) = &spec.bash.end_of_options {
                                if !inserted_eoo && any_starts_dash {
                                    inserted_eoo = true;
                                    format!("{eoo} {q}")
                                } else {
                                    q
                                }
                            } else {
                                q
                            }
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
                            let s = fields.get(&c.field).and_then(|v| v.as_str()).unwrap_or(def);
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
        let store = &self.categories;
        let cat_locked = |cid: &str| -> bool { is_category_locked_in(store, cid) };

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

        let mut custom_entries = store.custom.clone();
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
                std::fs::metadata(Path::new(name))
                    .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
                    .unwrap_or(false)
            } else {
                let dlist = dirs.get_or_insert_with(|| {
                    let path_var = std::env::var_os("PATH").unwrap_or_default();
                    std::env::split_paths(&path_var).collect()
                });
                dlist.iter().any(|d| {
                    std::fs::metadata(d.join(name))
                        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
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


#[cfg(test)]
mod tests {
    use super::*;
    use super::bundle_io::rewrite_kdl_family;

    #[test]
    fn loads_clean_slate_kdl_primitives_and_renders_grep() {
        let _cfg = TestConfigGuard::new("primitives");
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

        // Multi-token globs & dash-prefixed files on `cat` MUST NOT double-quote and must insert `--`
        let mut cf = reg.default_fields("cat");
        cf.insert("paths".into(), Value::String("*.log *.txt".into()));
        assert_eq!(reg.render_bash("cat", &cf, &HashMap::new()), "cat *.log *.txt");
        cf.insert("paths".into(), Value::String("'my file.log' other.log".into()));
        assert_eq!(reg.render_bash("cat", &cf, &HashMap::new()), "cat 'my file.log' other.log");
        cf.insert("paths".into(), Value::String("-weird.log".into()));
        assert_eq!(reg.render_bash("cat", &cf, &HashMap::new()), "cat -- -weird.log");
    }

    #[test]
    fn inline_env_preserved_and_copy_strips_read_and_preserves_fields() {
        let _cfg = TestConfigGuard::new("copy_and_inline");
        let fields: HashSet<String> = ["paths".to_string()].into_iter().collect();
        let parsed = parse_run_sh(
            "demo",
            "#!/usr/bin/env bash\n# matrix: inline\ncat ${HOME}/${paths}\n",
            &fields,
        );
        if let RunShParsed::Inline { template, .. } = parsed {
            assert_eq!(template, "cat ${HOME}/{paths}");
        } else {
            panic!("expected inline");
        }
        // KDL AST family rewrite ignores `family="..."` inside summary string
        let kdl = "node \"x\" summary=\"a family=\\\"bar\\\" b\" family=\"yours\" {\n  ports { out \"out\" kind=\"stream\" }\n  layout { preview lines=1 }\n}\n";
        let rew = rewrite_kdl_family(kdl, "tools").expect("ast rewrite");
        let sp = parse_and_validate_spec(&rew).expect("valid rewritten kdl");
        assert_eq!(sp.family, "tools");
        assert_eq!(sp.summary, "a family=\"bar\" b");

        // Copying `cat` into unlocked `yours` strips `read` and preserves configured `paths`!
        let reg = NodeRegistry::load(None);
        let mut inst_fields = HashMap::new();
        inst_fields.insert("paths".into(), Value::String("custom/*.txt".into()));
        let (copied_spec, _dir) =
            copy_node_to_category("cat", "yours", Some(&inst_fields), None, &reg).expect("copy cat");
        assert!(copied_spec.read.is_none(), "copied node must strip built-in read block");
        let paths_ctrl = copied_spec.ui.controls.iter().find(|c| c.field == "paths").unwrap();
        assert_eq!(
            paths_ctrl.default.as_ref().and_then(|v| v.as_str()),
            Some("custom/*.txt")
        );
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
        let _cfg = TestConfigGuard::new("schema");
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

        let mut bin_cache = HashMap::new();
        let missing = find_missing_bins_cached(&spec.requires, &mut bin_cache);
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
