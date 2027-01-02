//! Node bundle CRUD, category management, and ambiguous `read` match swapping.
use super::layout::resolve_collisions;
use super::wiring::infer_wire_role;
use crate::graph::{GraphNode, GraphState};
use crate::kdl_nodes::render_saved_bundle;
use crate::nodes::{
    canonical_node_type, copy_node_to_category, create_custom_category, delete_broken_bundle,
    delete_custom_category, delete_user_node, import_node_folder_with_reg, is_factory_node_id,
    move_node_to_category, normalize_family_in, rename_custom_category, reset_factory_node,
    toggle_category_lock, write_user_node_bundle, NodeRegistry,
};
use crate::protocol::{Diagnostic, MatrixCommand, NodeEffect, PortKind, WireRole};
use crate::quoting::sanitize_slug;
use crate::session::SessionData;
use std::collections::{HashMap, HashSet};

pub(super) fn apply_bundle_cmd(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::SaveAsNode {
            node_ids,
            script_node_id,
            name,
            family,
            project_only,
        } => {
            let slug = sanitize_slug(&name, "custom-node");
            if is_factory_node_id(&slug) {
                return Err(format!("'{slug}' is a built-in node name — choose another name"));
            }
            let fam = normalize_family_in(
                &reg.categories,
                family.as_deref().unwrap_or(""),
            );
            if reg.is_category_locked_cached(&fam) {
                return Err(format!("Category '{fam}' is locked — unlock it or choose another category"));
            }
            let (bash_body, effect_str) = if let Some(sid) = script_node_id {
                let n = sess.graph.node(sid).ok_or("script node not found")?;
                let code = n
                    .fields
                    .get("code")
                    .or_else(|| n.fields.get("raw"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let is_pure = n
                    .fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    && crate::preview::is_safe_pure_bash(&code);
                (code, if is_pure { "pure" } else { "unknown" })
            } else {
                let nset: HashSet<u32> = node_ids.iter().copied().collect();
                let mut sub = GraphState::new();
                let mut all_pure = true;
                for n in &sess.graph.nodes {
                    if nset.contains(&n.id) {
                        if reg.get(&n.node_type).map(|r| r.spec.effect) != Some(NodeEffect::Pure) {
                            all_pure = false;
                        }
                        sub.nodes.push(n.clone());
                    }
                }
                for w in &sess.graph.wires {
                    if nset.contains(&w.from_node) && nset.contains(&w.to_node) {
                        sub.wires.push(w.clone());
                    }
                }
                sub.dirty_topology = true;
                (
                    sub.emit_bash(reg),
                    if all_pure && !sub.nodes.is_empty() {
                        "pure"
                    } else {
                        "unknown"
                    },
                )
            };
            if bash_body.trim().is_empty() {
                return Err("cannot save empty bash as a node".into());
            }
            let (raw_kdl, raw_sh, raw_md) =
                render_saved_bundle(&slug, &name, &fam, effect_str, &bash_body);
            write_user_node_bundle(
                &raw_kdl,
                &raw_sh,
                Some(&raw_md),
                Some(&sess.cwd),
                project_only,
            )?;
            *reg = NodeRegistry::load(Some(&sess.cwd));
        }

        MatrixCommand::SaveNodeBundle {
            node_type,
            kdl_source,
            run_sh,
            readme_md,
            project_only,
        } => {
            let canon_target = canonical_node_type(&node_type);
            let err_node_id = sess
                .graph
                .nodes
                .iter()
                .find(|n| n.node_type == canon_target)
                .map(|n| n.id);
            let existing_readme = if readme_md.is_none() {
                reg.get(canon_target)
                    .filter(|r| r.has_custom_readme)
                    .map(|r| r.readme_md.clone())
            } else {
                None
            };
            let effective_readme = readme_md.as_deref().or(existing_readme.as_deref());
            match write_user_node_bundle(
                &kdl_source,
                &run_sh,
                effective_readme,
                Some(&sess.cwd),
                project_only,
            ) {
                Ok((spec, _dir)) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    sync_and_prune_all_graphs(sess, reg, Some(&spec.id));
                    sess.graph.dirty_topology = true;
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: err_node_id,
                        help: Some(
                            "Fix the node.kdl or run.sh syntax and save again — previous valid card kept intact".into(),
                        ),
                    });
                }
            }
        }

        MatrixCommand::ReloadNodeBundles => {
            reg.validate_and_refresh_bundles();
            sync_and_prune_all_graphs(sess, reg, None);
        }

        MatrixCommand::ImportNodeFolder {
            folder_path,
            gx,
            gy,
        } => match import_node_folder_with_reg(&folder_path, Some(&sess.cwd), reg) {
            Ok((spec, _dir)) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
                sess.push_undo();
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: spec.id.clone(),
                    gx: gx.clamp(-10000, 10000),
                    gy: gy.clamp(-10000, 10000),
                    gw: None,
                    gh: None,
                    fields: reg.default_fields(&spec.id),
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                resolve_collisions(&mut sess.graph, &[nid], reg);
                sess.graph.dirty_topology = true;
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Drop a folder containing both node.kdl and run.sh".into()),
                });
            }
        },

        MatrixCommand::MoveNodeToCategory {
            node_type,
            target_category,
        } => match move_node_to_category(&node_type, &target_category, reg) {
            Ok(_id) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Right-click a category to lock or unlock it".into()),
                });
            }
        },

        MatrixCommand::CopyNodeToCategory {
            node_id,
            target_category,
        } => {
            let Some(src_node) = sess.graph.node(node_id).cloned() else {
                return Err(format!("node {node_id} not found"));
            };
            if matches!(src_node.node_type.as_str(), "container" | "block" | "script" | "command") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Use 'Save as Node' for raw script/block nodes".into(),
                    node_id: Some(node_id),
                    help: None,
                });
                return Ok(());
            }
            match copy_node_to_category(
                &src_node.node_type,
                &target_category,
                Some(&src_node.fields),
                Some(&sess.cwd),
                reg,
            ) {
                Ok(_) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: msg,
                        node_id: Some(node_id),
                        help: Some("Drop onto an unlocked category to save a copy".into()),
                    });
                }
            }
        }

        MatrixCommand::ResetFactoryNode { node_type } => {
            match reset_factory_node(&node_type, Some(&sess.cwd)) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    sync_and_prune_all_graphs(sess, reg, None);
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only built-in nodes support Reset to Default".into()),
                    });
                }
            }
        }

        MatrixCommand::DeleteUserNode { node_type } => {
            match delete_user_node(&node_type, Some(&sess.cwd), reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    sync_and_prune_all_graphs(sess, reg, None);
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only custom nodes in unlocked categories can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::DeleteBrokenBundle { folder } => {
            match delete_broken_bundle(&folder, reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only broken folders inside ~/.config/matrix/nodes/ can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::CreateCategory { name } => match create_custom_category(&name) {
            Ok(_) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Choose a unique non-reserved category name".into()),
                });
            }
        },

        MatrixCommand::RenameCategory { id, name } => match rename_custom_category(&id, &name) {
            Ok(_) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: Some("Only custom categories can be renamed".into()),
                });
            }
        },

        MatrixCommand::DeleteCategory { id, delete_nodes } => {
            match delete_custom_category(&id, delete_nodes, Some(&sess.cwd), reg) {
                Ok(()) => {
                    *reg = NodeRegistry::load(Some(&sess.cwd));
                    if delete_nodes {
                        sync_and_prune_all_graphs(sess, reg, None);
                    }
                }
                Err(msg) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: msg,
                        node_id: None,
                        help: Some("Only custom categories can be deleted".into()),
                    });
                }
            }
        }

        MatrixCommand::ToggleCategoryLock { id, locked } => match toggle_category_lock(&id, locked) {
            Ok(_) => {
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
            Err(msg) => {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: msg,
                    node_id: None,
                    help: None,
                });
            }
        },

        MatrixCommand::SwapMatchedNode { node_id, target_type } => {
            let target_canon = canonical_node_type(&target_type).to_string();
            let src_protected = sess
                .graph
                .node(node_id)
                .map(|n| matches!(n.node_type.as_str(), "in" | "out" | "container"))
                .unwrap_or(false);
            if src_protected || matches!(target_canon.as_str(), "in" | "out" | "container") {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Cannot swap protected node or swap into '{target_canon}'"),
                    node_id: Some(node_id),
                    help: None,
                });
            } else if reg.get(&target_canon).is_none() {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Unknown target node type '{target_type}'"),
                    node_id: Some(node_id),
                    help: None,
                });
            } else if let Some(idx) = sess.graph.nodes.iter().position(|n| n.id == node_id) {
                let raw_cmd = sess.graph.nodes[idx]
                    .raw_cmd
                    .clone()
                    .unwrap_or_else(|| {
                        let cur = &sess.graph.nodes[idx];
                        reg.render_bash(&cur.node_type, &cur.fields, &HashMap::new())
                    });
                let new_fields = crate::shfmt::reparse_single_command_as(&raw_cmd, &target_canon, reg)
                    .unwrap_or_else(|| reg.default_fields(&target_canon));
                sess.push_undo();
                {
                    let n = &mut sess.graph.nodes[idx];
                    n.node_type = target_canon.clone();
                    n.fields = new_fields;
                    n.gw = None;
                    n.gh = None;
                    if n.raw_cmd.is_none() {
                        n.raw_cmd = Some(raw_cmd);
                    }
                    if !n.alt_matches.contains(&target_canon) && target_canon != "script" {
                        n.alt_matches.push(target_canon.clone());
                    }
                }
                if let Some(target_reg) = reg.get(&target_canon) {
                    let valid_in: HashSet<String> = target_reg
                        .spec
                        .ports
                        .inputs
                        .iter()
                        .map(|p| p.id.clone())
                        .chain(
                            target_reg
                                .spec
                                .ui
                                .controls
                                .iter()
                                .filter(|c| c.port)
                                .map(|c| format!("arg:{}", c.field)),
                        )
                        .collect();
                    let valid_out: HashSet<String> = target_reg
                        .spec
                        .ports
                        .outputs
                        .iter()
                        .map(|p| p.id.clone())
                        .collect();
                    sess.graph.wires.retain(|w| {
                        if w.to_node == node_id && !valid_in.contains(&w.to_port) {
                            return false;
                        }
                        if w.from_node == node_id && !valid_out.contains(&w.from_port) {
                            return false;
                        }
                        true
                    });
                    let updated: Vec<(usize, PortKind, WireRole)> = sess
                        .graph
                        .wires
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| w.from_node == node_id || w.to_node == node_id)
                        .map(|(i, w)| {
                            let (k, r) = infer_wire_role(
                                &sess.graph,
                                w.from_node,
                                &w.from_port,
                                w.to_node,
                                &w.to_port,
                                reg,
                            );
                            (i, k, r)
                        })
                        .collect();
                    for (i, k, r) in updated {
                        sess.graph.wires[i].kind = k;
                        sess.graph.wires[i].role = r;
                    }
                }
                if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(node_id) {
                    sess.pinned_node_id = None;
                }
                resolve_collisions(&mut sess.graph, &[node_id], reg);
                sess.graph.dirty_topology = true;
            }
        }

        _ => {}
    }
    Ok(())
}

fn sync_and_prune_all_graphs(sess: &mut SessionData, reg: &NodeRegistry, only_type: Option<&str>) {
    let sync_one = |graph: &mut GraphState| {
        for n in &mut graph.nodes {
            if only_type.is_some_and(|t| n.node_type != t) {
                continue;
            }
            let defs = reg.default_fields(&n.node_type);
            for (k, v) in defs {
                n.fields.entry(k).or_insert(v);
            }
        }
        prune_dangling_wires(graph, reg);
    };
    sync_one(&mut sess.graph);
    for fr in &mut sess.subgrid_stack {
        sync_one(&mut fr.parent_graph);
    }
}

fn prune_dangling_wires(graph: &mut GraphState, reg: &NodeRegistry) {
    let mut valid_in_by_node: HashMap<u32, HashSet<String>> = HashMap::new();
    let mut valid_out_by_node: HashMap<u32, HashSet<String>> = HashMap::new();
    for n in &graph.nodes {
        if let Some(r) = reg.get(&n.node_type) {
            let ins: HashSet<String> = r
                .spec
                .ports
                .inputs
                .iter()
                .map(|p| p.id.clone())
                .chain(
                    r.spec
                        .ui
                        .controls
                        .iter()
                        .filter(|c| c.port)
                        .map(|c| format!("arg:{}", c.field)),
                )
                .collect();
            let outs: HashSet<String> = r
                .spec
                .ports
                .outputs
                .iter()
                .map(|p| p.id.clone())
                .collect();
            valid_in_by_node.insert(n.id, ins);
            valid_out_by_node.insert(n.id, outs);
        }
    }
    graph.wires.retain(|w| {
        let out_ok = valid_out_by_node
            .get(&w.from_node)
            .map(|s| s.contains(&w.from_port))
            .unwrap_or(true);
        let in_ok = valid_in_by_node
            .get(&w.to_node)
            .map(|s| s.contains(&w.to_port))
            .unwrap_or(true);
        out_ok && in_ok
    });
}
