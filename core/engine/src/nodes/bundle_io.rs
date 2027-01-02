//! Atomic KDL node bundle creation, AST rewrites, copying, import, materialization, and deletion.
use super::categories::{
    disambiguated_slug, is_category_locked, matrix_config_dir, normalize_family, user_nodes_dir,
};
use super::codegen::{is_reserved_control_env, parse_run_sh, RunShParsed};
use super::{
    canonical_node_type, is_factory_node_id, is_internal_node_id, NodeFileSpec, NodeRegistry,
    RegisteredNode,
};
use crate::kdl_nodes::{parse_kdl_doc, parse_kdl_node_spec, render_matrix_env_stub};
use crate::protocol::BundlePathsView;
use crate::quoting::{has_control_chars, is_valid_ident, sanitize_slug};
use crate::session::write_atomic_private;
use kdl::{KdlEntry, KdlValue};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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
        if is_reserved_control_env(&c.field) {
            return Err(format!(
                "control field '{}' is a reserved shell/environment variable name",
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

pub(super) fn write_atomic_file(dir: &Path, name: &str, content: &str, executable: bool) -> Result<PathBuf, String> {
    let target = dir.join(name);
    let mode = if executable { 0o755 } else { 0o644 };
    write_atomic_private(&target, content.as_bytes(), mode)?;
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

    let declared_fields: HashSet<String> =
        spec.ui.controls.iter().map(|c| c.field.clone()).collect();
    let parsed_sh = parse_run_sh(&spec.id, run_sh_raw, &declared_fields);
    match &parsed_sh {
        RunShParsed::Inline { template, end_of_options } => {
            let mut tmp_spec = spec.clone();
            tmp_spec.bash.run = Some(template.clone());
            tmp_spec.bash.end_of_options = end_of_options.clone();
            // Validate on a lightweight single-node registry (zero disk scan!)
            let mut tmp_reg = NodeRegistry::empty();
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

/// AST-based rewrite of `family="..."` (replacing any legacy `category="..."`) on the root `node`.
pub(super) fn rewrite_kdl_family(kdl_raw: &str, new_family: &str) -> Result<String, String> {
    let mut doc = parse_kdl_doc(kdl_raw)?;
    let root = doc
        .nodes_mut()
        .iter_mut()
        .find(|n| n.name().value() == "node")
        .ok_or("KDL node file missing top-level `node` block")?;
    root.entries_mut()
        .retain(|e| e.name().map(|k| k.value()) != Some("category"));
    if let Some(entry) = root
        .entries_mut()
        .iter_mut()
        .find(|e| e.name().map(|k| k.value()) == Some("family"))
    {
        entry.set_value(KdlValue::String(new_family.to_string()));
        entry.clear_format();
    } else {
        root.entries_mut()
            .push(KdlEntry::new_prop("family", new_family.to_string()));
    }
    let out = doc.to_string();
    parse_and_validate_spec(&out)?;
    Ok(out)
}

/// AST-based rewrite of the root `node "<name>"` identifier (removing legacy `id`/`name` properties).
pub(super) fn rewrite_kdl_node_name(kdl_raw: &str, new_name: &str) -> Result<String, String> {
    let mut doc = parse_kdl_doc(kdl_raw)?;
    let root = doc
        .nodes_mut()
        .iter_mut()
        .find(|n| n.name().value() == "node")
        .ok_or("KDL node file missing top-level `node` block")?;
    root.entries_mut()
        .retain(|e| !matches!(e.name().map(|k| k.value()), Some("name") | Some("id")));
    if let Some(arg0) = root.entries_mut().iter_mut().find(|e| e.name().is_none()) {
        arg0.set_value(KdlValue::String(new_name.to_string()));
        arg0.clear_format();
    } else {
        root.entries_mut()
            .insert(0, KdlEntry::new(new_name.to_string()));
    }
    let out = doc.to_string();
    parse_and_validate_spec(&out)?;
    Ok(out)
}

fn json_to_kdl_value(v: &Value) -> Option<KdlValue> {
    match v {
        Value::String(s) => Some(KdlValue::String(s.clone())),
        Value::Bool(b) => Some(KdlValue::Bool(*b)),
        Value::Number(n) => n
            .as_i64()
            .map(|i| KdlValue::Integer(i as i128))
            .or_else(|| n.as_f64().map(KdlValue::Float)),
        _ => None,
    }
}

fn apply_fields_to_kdl_children(doc: &mut kdl::KdlDocument, fields: &HashMap<String, Value>) {
    const WIDGET_TAGS: &[&str] = &[
        "text", "text-input", "glob-input", "path", "file-input", "code", "code-input", "list",
        "toggle", "number", "stepper", "dropdown", "select",
    ];
    for node in doc.nodes_mut().iter_mut() {
        let tag = node.name().value();
        if WIDGET_TAGS.contains(&tag) {
            let field_name = node
                .entries()
                .iter()
                .find(|e| e.name().is_none())
                .and_then(|e| e.value().as_string())
                .or_else(|| node.get("field").and_then(|v| v.as_string()))
                .map(|s| s.to_string());
            if let Some(fname) = field_name {
                if let Some(val) = fields.get(&fname).and_then(json_to_kdl_value) {
                    if let Some(def_e) = node
                        .entries_mut()
                        .iter_mut()
                        .find(|e| e.name().map(|k| k.value()) == Some("default"))
                    {
                        def_e.set_value(val);
                        def_e.clear_format();
                    } else {
                        node.entries_mut().push(KdlEntry::new_prop("default", val));
                    }
                }
            }
        }
        if let Some(ch) = node.children_mut().as_mut() {
            apply_fields_to_kdl_children(ch, fields);
        }
    }
}

/// AST rewrite for copying a configured grid node into a clean user bundle:
/// sets name & family, strips built-in `read` blocks (preventing conflict warnings),
/// and bakes configured instance `fields` as updated `default=` properties!
pub(super) fn prepare_copied_node_kdl(
    kdl_raw: &str,
    new_name: &str,
    new_family: &str,
    instance_fields: Option<&HashMap<String, Value>>,
) -> Result<String, String> {
    let mut doc = parse_kdl_doc(kdl_raw)?;
    let root = doc
        .nodes_mut()
        .iter_mut()
        .find(|n| n.name().value() == "node")
        .ok_or("KDL node file missing top-level `node` block")?;
    root.entries_mut()
        .retain(|e| !matches!(e.name().map(|k| k.value()), Some("name") | Some("id") | Some("category")));
    if let Some(arg0) = root.entries_mut().iter_mut().find(|e| e.name().is_none()) {
        arg0.set_value(KdlValue::String(new_name.to_string()));
        arg0.clear_format();
    } else {
        root.entries_mut().insert(0, KdlEntry::new(new_name.to_string()));
    }
    if let Some(fam_e) = root
        .entries_mut()
        .iter_mut()
        .find(|e| e.name().map(|k| k.value()) == Some("family"))
    {
        fam_e.set_value(KdlValue::String(new_family.to_string()));
        fam_e.clear_format();
    } else {
        root.entries_mut()
            .push(KdlEntry::new_prop("family", new_family.to_string()));
    }
    if let Some(children) = root.children_mut().as_mut() {
        // Strip built-in `read` block so copied user nodes never trigger Read rule conflicts
        children.nodes_mut().retain(|c| c.name().value() != "read");
        if let Some(fields) = instance_fields {
            if let Some(layout_node) = children.nodes_mut().iter_mut().find(|c| c.name().value() == "layout") {
                if let Some(ldoc) = layout_node.children_mut().as_mut() {
                    apply_fields_to_kdl_children(ldoc, fields);
                }
            }
        }
    }
    let out = doc.to_string();
    parse_and_validate_spec(&out)?;
    Ok(out)
}

/// Move a node bundle from its current category into another unlocked category (Mods Browser drag -> Category tile).
pub fn move_node_to_category(
    node_type: &str,
    target_category: &str,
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
    if reg.is_category_locked_cached(src_cat) {
        return Err(format!(
            "Category '{src_cat}' is locked — right-click to unlock it before moving nodes out"
        ));
    }
    if reg.is_category_locked_cached(&dst_cat) {
        return Err(format!(
            "Category '{dst_cat}' is locked — right-click to unlock it before moving nodes in"
        ));
    }

    let updated_kdl = rewrite_kdl_family(&item.source, &dst_cat)?;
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

/// Copy a configured grid node instance into an unlocked category as a new reusable node bundle
/// (Grid node drag -> Category tile). Strips built-in `read` rules and preserves configured fields.
pub fn copy_node_to_category(
    source_node_type: &str,
    target_category: &str,
    instance_fields: Option<&HashMap<String, Value>>,
    project_cwd: Option<&str>,
    reg: &NodeRegistry,
) -> Result<(NodeFileSpec, PathBuf), String> {
    let canon = canonical_node_type(source_node_type);
    let item = reg
        .get(canon)
        .ok_or_else(|| format!("node '{source_node_type}' not found"))?;
    if is_internal_node_id(&item.spec.id) {
        return Err("Use Save as Node in the Inspector to turn internal nodes into reusable bundles".into());
    }
    let dst_cat = normalize_family(target_category);
    if dst_cat == "all" || dst_cat == "blocks" || dst_cat == "shell" {
        return Err("Drop onto a real category to save a copy".into());
    }
    if reg.is_category_locked_cached(&dst_cat) {
        return Err(format!(
            "Category '{dst_cat}' is locked — right-click to unlock it before saving nodes there"
        ));
    }

    let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;
    let base = sanitize_slug(&item.spec.id, "node");
    let mut candidate = disambiguated_slug(&base, "-copy", 48);
    let mut n = 2usize;
    while reg.get(&candidate).is_some() || root.join(&candidate).exists() {
        candidate = disambiguated_slug(&base, &format!("-{n}"), 48);
        n += 1;
    }

    let new_kdl = prepare_copied_node_kdl(&item.source, &candidate, &dst_cat, instance_fields)?;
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
    if let Some(it) = item {
        if is_internal_node_id(&it.spec.id) {
            return Err(format!(
                "'{}' is an internal node and cannot be edited as a bundle — use Save as Node instead",
                it.spec.id
            ));
        }
    } else if is_internal_node_id(canonical_node_type(node_type)) {
        return Err(format!(
            "'{node_type}' is a reserved internal node name — choose another name"
        ));
    }
    let root = user_nodes_dir().ok_or("cannot locate ~/.config/matrix/nodes")?;

    let mut was_disambiguated = false;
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
        let _ = ensure_nvim_embed_lua();
        return Ok(BundlePathsView {
            node_type: bb.folder.clone(),
            dir: bb.dir.clone(),
            run_sh: bb.run_sh_path.clone(),
            node_kdl: bb.kdl_path.clone(),
            readme_md: if dir.join("README.md").is_file() {
                bb.readme_path.clone()
            } else {
                let _ = write_atomic_file(&dir, "README.md", &format!("# {}\n", bb.folder), false);
                bb.readme_path.clone()
            },
        });
    } else {
        let parsed_id = draft_kdl
            .and_then(|raw| parse_kdl_node_spec(raw).ok())
            .map(|sp| sp.id)
            .unwrap_or_else(|| sanitize_slug(node_type, "my-node"));
        let base = sanitize_slug(&parsed_id, "my-node");
        if base.is_empty() || base.len() > 48 || has_control_chars(&base) || is_internal_node_id(&base) {
            return Err("invalid or reserved node name".to_string());
        }
        // Never overwrite an unrelated existing folder on disk (e.g., `my-node/` holding `bat`!)
        let mut s = base.clone();
        let mut idx = 2usize;
        while root.join(&s).exists() || reg.get(&s).is_some() {
            s = disambiguated_slug(&base, &format!("-{idx}"), 48);
            was_disambiguated = true;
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
    if item.is_none() {
        // Align root node name with `slug` whenever disambiguated OR when using starter template with a different slug,
        // without clobbering user's display capitalization ("My Cool Tool") if slug already matches!
        let parsed_cur_id = parse_kdl_node_spec(&kdl_text).ok().map(|sp| sp.id);
        if was_disambiguated || parsed_cur_id.as_deref() != Some(slug.as_str()) {
            if let Ok(rewritten) = rewrite_kdl_node_name(&kdl_text, &slug) {
                kdl_text = rewritten;
            }
        }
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
    const LUA: &str = include_str!("nvim_embed.lua");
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
    if std::fs::metadata(&kdl_p).map(|m| m.len() > 64 * 1024).unwrap_or(true) {
        return Err("node.kdl exceeds 64 KiB limit".to_string());
    }
    if std::fs::metadata(&sh_p).map(|m| m.len() > 64 * 1024).unwrap_or(true) {
        return Err("run.sh exceeds 64 KiB limit".to_string());
    }
    let raw_kdl = std::fs::read_to_string(&kdl_p).map_err(|e| format!("read node.kdl: {e}"))?;
    let raw_sh = std::fs::read_to_string(&sh_p).map_err(|e| format!("read run.sh: {e}"))?;
    let spec = parse_and_validate_spec(&raw_kdl)?;
    let reg = NodeRegistry::load(project_cwd);
    if reg.get(&spec.id).is_some() {
        return Err(format!(
            "node '{}' already exists — rename `node \"...\"` before importing",
            spec.id
        ));
    }
    let md_p = src.join("README.md");
    let raw_md = if std::fs::metadata(&md_p).map(|m| m.len() <= 64 * 1024).unwrap_or(false) {
        std::fs::read_to_string(&md_p).ok()
    } else {
        None
    };
    write_user_node_bundle(&raw_kdl, &raw_sh, raw_md.as_deref(), project_cwd, false)
}

/// Remove any user/project bundle directory override for a built-in factory node
/// (including any legacy pre-rename folder names like `read-file/` for `cat`).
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
    let mut candidates = vec![canon.to_string()];
    match canon {
        "cat" => candidates.push("read-file".to_string()),
        "grep" => candidates.push("keep-lines".to_string()),
        "tap" => candidates.push("probe".to_string()),
        "in" => candidates.push("start".to_string()),
        _ => {}
    }
    for root in roots {
        for cname in &candidates {
            let bdir = root.join(cname);
            if bdir.is_dir() && !bdir.is_symlink() {
                let _ = std::fs::remove_dir_all(&bdir);
            }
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

