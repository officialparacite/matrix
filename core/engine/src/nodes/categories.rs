//! User config paths, category store persistence, category locks, and test isolation guard.
use super::bundle_io::{delete_user_node, rewrite_kdl_family, write_atomic_file};
use super::{factory_bundle_for, NodeRegistry, MAX_CUSTOM_CATEGORIES};
use crate::kdl_nodes::parse_kdl_node_spec;
#[cfg(test)]
use crate::quoting::sanitize_slug;
use crate::session::write_atomic_private;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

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

/// Pick the first unlocked custom category from a preloaded `CategoriesStore`, or `"uncategorized"`
/// (never resurrecting `"yours"` if the user renamed or deleted it).
pub(crate) fn default_unlocked_category_in(store: &CategoriesStore) -> String {
    for c in &store.custom {
        let locked = store.locks.get(&c.id).copied().unwrap_or(false);
        if !locked && !c.id.is_empty() && !is_builtin_family(&c.id) {
            return c.id.clone();
        }
    }
    "uncategorized".to_string()
}

pub(crate) fn normalize_family_in(store: &CategoriesStore, fam: &str) -> String {
    let low = fam.trim().to_ascii_lowercase();
    match low.as_str() {
        "io" => "io".to_string(),
        "text" => "text".to_string(),
        "shell" => "shell".to_string(),
        _ => {
            let clean = sanitize_category_id(&low);
            if clean.is_empty() || clean == "all" || clean == "blocks" {
                default_unlocked_category_in(store)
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

#[cfg(test)]
std::thread_local! {
    static TEST_CONFIG_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestConfigGuard {
    prev: Option<PathBuf>,
    prev_runtime: Option<PathBuf>,
    dir: PathBuf,
}

#[cfg(test)]
impl TestConfigGuard {
    pub(crate) fn new(label: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = PathBuf::from(format!(
            "/tmp/mx_test_cfg_{}_{}_{}",
            sanitize_slug(label, "t"),
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let runtime_dir = dir.join("runtime");
        let _ = std::fs::create_dir_all(&runtime_dir);
        let prev = TEST_CONFIG_DIR.with(|c| c.borrow_mut().replace(dir.clone()));
        let prev_runtime = crate::session::swap_test_runtime_dir(Some(runtime_dir));
        Self { prev, prev_runtime, dir }
    }
}

#[cfg(test)]
impl Drop for TestConfigGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        TEST_CONFIG_DIR.with(|c| *c.borrow_mut() = prev);
        let prev_rt = self.prev_runtime.take();
        crate::session::swap_test_runtime_dir(prev_rt);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn matrix_config_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(td) = TEST_CONFIG_DIR.with(|c| c.borrow().clone()) {
        return Some(td);
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("matrix"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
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

pub(super) fn load_categories_store_result() -> Result<CategoriesStore, String> {
    let default_custom = || {
        vec![CustomCategoryEntry {
            id: "yours".into(),
            label: "Yours".into(),
        }]
    };
    let Some(path) = user_categories_path() else {
        return Ok(CategoriesStore {
            custom: default_custom(),
            locks: HashMap::new(),
        });
    };
    if !path.exists() {
        return Ok(CategoriesStore {
            custom: default_custom(),
            locks: HashMap::new(),
        });
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut store = if let Ok(v2) = serde_json::from_str::<CategoriesStore>(&raw) {
        v2
    } else if let Ok(v1) = serde_json::from_str::<Vec<CustomCategoryEntry>>(&raw) {
        CategoriesStore {
            custom: v1,
            locks: HashMap::new(),
        }
    } else {
        return Err(format!("corrupt categories file {}", path.display()));
    };

    let mut seen = HashSet::new();
    let mut clean_custom = Vec::new();
    for e in store.custom.into_iter().take(MAX_CUSTOM_CATEGORIES) {
        let id = sanitize_category_id(&e.id);
        let label = e.label.trim().chars().take(40).collect::<String>();
        if id.is_empty()
            || id == "all"
            || id == "blocks"
            || id == "shell"
            || is_builtin_family(&id)
            || label.is_empty()
            || !seen.insert(id.clone())
        {
            continue;
        }
        clean_custom.push(CustomCategoryEntry { id, label });
    }
    store.custom = clean_custom;
    Ok(store)
}

pub fn load_categories_store() -> CategoriesStore {
    load_categories_store_result().unwrap_or_default()
}

fn lock_categories_store() -> Result<crate::session::SessionLock, String> {
    let path = user_categories_path().ok_or("cannot locate ~/.config/matrix/categories.json")?;
    let parent = path.parent().ok_or("invalid categories path")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    crate::session::acquire_flock_path(&parent.join(".categories.lock"))
}

pub(crate) fn save_categories_store(store: &CategoriesStore) -> Result<(), String> {
    let path = user_categories_path().ok_or("cannot locate ~/.config/matrix/categories.json")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let bounded = CategoriesStore {
        custom: store.custom.iter().take(MAX_CUSTOM_CATEGORIES).cloned().collect(),
        locks: store.locks.clone(),
    };
    let json = serde_json::to_string_pretty(&bounded).map_err(|e| e.to_string())?;
    write_atomic_private(&path, json.as_bytes(), 0o644)
}

/// Built-in categories (`io`, `text`) default to locked; custom categories default to unlocked.
pub fn is_category_locked_in(store: &CategoriesStore, id: &str) -> bool {
    let cid = sanitize_category_id(id);
    if cid == "all" || cid == "blocks" || cid == "shell" {
        return true;
    }
    if let Some(&locked) = store.locks.get(&cid) {
        return locked;
    }
    is_builtin_family(&cid)
}

pub fn toggle_category_lock(id: &str, locked: bool) -> Result<bool, String> {
    let cid = sanitize_category_id(id);
    if cid.is_empty() || cid == "all" || cid == "blocks" || cid == "shell" {
        return Err("Cannot change lock on virtual view categories".into());
    }
    let _lock = lock_categories_store()?;
    let mut store = load_categories_store_result()?;
    store.locks.insert(cid, locked);
    save_categories_store(&store)?;
    Ok(locked)
}

/// Append a disambiguating suffix (`-copy`, `-2`, ...) while preserving `<= max_len`
/// so reload sanitization never truncates the suffixed slug back onto the original ID!
pub(super) fn disambiguated_slug(base: &str, suffix: &str, max_len: usize) -> String {
    let keep = max_len.saturating_sub(suffix.len()).max(1);
    let stem: String = base.chars().take(keep).collect();
    let stem = stem.trim_end_matches('-');
    let stem = if stem.is_empty() { "n" } else { stem };
    format!("{stem}{suffix}")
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
        || base_id == "shell"
        || is_builtin_family(&base_id)
    {
        return Err(format!("'{label}' is reserved for a built-in category"));
    }
    let _lock = lock_categories_store()?;
    let mut store = load_categories_store_result()?;
    if store.custom.len() >= MAX_CUSTOM_CATEGORIES {
        return Err(format!("Maximum {MAX_CUSTOM_CATEGORIES} custom categories reached"));
    }
    let mut id = base_id.clone();
    let mut suffix = 2usize;
    while store.custom.iter().any(|c| c.id == id) {
        id = disambiguated_slug(&base_id, &format!("-{suffix}"), 32);
        suffix += 1;
    }
    let entry = CustomCategoryEntry { id, label };
    store.custom.push(entry.clone());
    save_categories_store(&store)?;
    Ok(entry)
}

pub fn rename_custom_category(id: &str, new_name: &str) -> Result<CustomCategoryEntry, String> {
    let cid = sanitize_category_id(id);
    if cid.is_empty() || is_builtin_family(&cid) || cid == "all" || cid == "blocks" || cid == "shell" {
        return Err("Only custom categories can be renamed".into());
    }
    let label: String = new_name.trim().chars().take(40).collect();
    if label.is_empty() {
        return Err("Category name cannot be empty".into());
    }
    let _lock = lock_categories_store()?;
    let mut store = load_categories_store_result()?;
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
    if cid.is_empty() || is_builtin_family(&cid) || cid == "all" || cid == "blocks" || cid == "shell" {
        return Err("Only custom categories can be deleted".into());
    }
    if reg.is_category_locked_cached(&cid) {
        return Err(format!("Category '{cid}' is locked — unlock it first to delete"));
    }
    let user_members: Vec<String> = reg
        .all()
        .filter(|r| r.spec.visible && r.spec.family == cid && !r.has_factory_default)
        .map(|r| r.spec.id.clone())
        .collect();
    let factory_members: Vec<String> = reg
        .all()
        .filter(|r| r.spec.visible && r.spec.family == cid && r.has_factory_default)
        .map(|r| r.spec.id.clone())
        .collect();
    if !user_members.is_empty() && !delete_nodes {
        return Err(format!(
            "Category '{cid}' still contains {} node(s); confirm deletion to remove them",
            user_members.len()
        ));
    }
    for mid in user_members {
        delete_user_node(&mid, project_cwd, reg)?;
    }
    // Restore any factory nodes that were moved into this deleted custom category back to their default category
    // so deleting the category doesn't immediately resurrect it on reload!
    for fid in factory_members {
        if let Some((fkdl, _, _)) = factory_bundle_for(&fid) {
            if let Ok(fspec) = parse_kdl_node_spec(fkdl) {
                let default_fam = normalize_family_in(&reg.categories, &fspec.family);
                if let Some(item) = reg.get(&fid) {
                    if let Some(ref bdir) = item.bundle_dir {
                        let updated = rewrite_kdl_family(&item.source, &default_fam)?;
                        write_atomic_file(bdir, "node.kdl", &updated, false)?;
                    }
                }
            }
        }
    }
    let _lock = lock_categories_store()?;
    let mut store = load_categories_store_result()?;
    store.custom.retain(|c| c.id != cid);
    store.locks.remove(&cid);
    save_categories_store(&store)?;
    Ok(())
}

