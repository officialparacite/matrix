//! Semantic canvas patching gestures: drop, dock, splice, replace, wire, split, collapse, undo/redo.
use super::layout::{
    node_grid_size, node_type_default_size, resolve_collisions, resolve_collisions_rightward,
    round_even_clamp,
};
use super::wiring::{
    add_wire_checked, best_compatible_in_port, best_compatible_out_port,
    bridge_and_detach_node, can_connect_ports, cleanup_removed_node_refs, default_in_port,
    default_out_port, find_auto_wire_pairs, find_left_splice_wire, find_right_splice_wire,
    node_in_ports, node_out_ports, port_kinds_compatible, port_pair_priority, rewire_port_insertion,
};
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use crate::session::SessionData;
use crate::shfmt::{parse_bash_to_graph, split_script_one_level};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) fn apply_patch_cmd(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::DropNodeOnCanvas { node_type, gx, gy } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            if canon == "container" {
                return Err("container nodes cannot be spawned manually".into());
            }
            if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Only one IN node is allowed per canvas — every node inherits its cwd/env automatically.".into(),
                    node_id: None,
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            let nid = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: nid,
                node_type: canon.clone(),
                gx: gx.clamp(-10000, 10000),
                gy: gy.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });
            resolve_collisions(&mut sess.graph, &[nid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DropTerminalBlock {
            block_id,
            cmd,
            cwd,
            spool_path,
            gx,
            gy,
        } => {
            sess.push_undo();
            let nid = sess.graph.alloc_node_id();
            let mut fields = reg.default_fields("block");
            let trimmed = cmd.trim().to_string();
            fields.insert("code".into(), Value::String(trimmed));
            fields.insert("label".into(), Value::String(format!("Block #{block_id}")));
            fields.insert("block_id".into(), Value::Number(block_id.into()));
            fields.insert("block_cwd".into(), Value::String(cwd));
            let has_sp = spool_path.as_ref().map(|s| !s.is_empty()).unwrap_or(false);
            if let Some(sp) = spool_path {
                if !sp.is_empty() {
                    fields.insert("spool_path".into(), Value::String(sp));
                }
            }
            fields.insert(
                "source_mode".into(),
                Value::String(if has_sp { "pinned" } else { "live" }.into()),
            );
            fields.insert("scope_mode".into(), Value::String("subshell".into()));
            fields.insert("wrap_cwd".into(), Value::Bool(false));
            sess.graph.nodes.push(GraphNode {
                id: nid,
                node_type: "block".into(),
                gx: gx.clamp(-10000, 10000),
                gy: gy.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields,
                span: None,
                bypassed: false,
                ..Default::default()
            });
            resolve_collisions(&mut sess.graph, &[nid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DropNodeOnPort {
            node_type,
            target_node,
            target_port,
            target_side,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            if canon == "container" {
                return Err("container nodes cannot be spawned manually".into());
            }
            if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: "Only one IN node is allowed per canvas.".into(),
                    node_id: None,
                    help: None,
                });
                return Ok(());
            }
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            sess.push_undo();

            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, _bh) = node_type_default_size(&canon, reg);
            let (gx, gy) = match (drop_gx, drop_gy) {
                (Some(x), Some(y)) => (x.clamp(-10000, 10000), y.clamp(-10000, 10000)),
                _ => {
                    let (ax, ay) = match target_side {
                        PortSide::Out => (target.gx + tw + 2, target.gy),
                        PortSide::In => (target.gx - bw - 2, target.gy),
                    };
                    (ax.clamp(-10000, 10000), ay.clamp(-10000, 10000))
                }
            };

            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: canon.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });

            let target_kind = match target_side {
                PortSide::Out => node_out_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
                PortSide::In => node_in_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
            };
            let new_in = best_compatible_in_port(&canon, target_kind, &target_port, reg);
            let new_out = best_compatible_out_port(&canon, target_kind, &target_port, reg);

            rewire_port_insertion(
                &mut sess.graph,
                new_id,
                &canon,
                target_node,
                &target_port,
                target_side,
                new_in,
                new_out,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[new_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNode { node_id, gx, gy } => {
            let cx = gx.clamp(-10000, 10000);
            let cy = gy.clamp(-10000, 10000);
            if let Some(n) = sess.graph.node(node_id) {
                if n.node_type == "container" {
                    return Ok(());
                }
                if n.gx != cx || n.gy != cy {
                    sess.push_undo();
                    if let Some(n2) = sess.graph.node_mut(node_id) {
                        n2.gx = cx;
                        n2.gy = cy;
                    }
                    resolve_collisions(&mut sess.graph, &[node_id], reg);
                }
            }
        }

        MatrixCommand::MoveNodes { moves } => {
            if moves.is_empty() {
                return Ok(());
            }
            let movable: Vec<(u32, i32, i32)> = moves
                .into_iter()
                .filter_map(|(nid, gx, gy)| {
                    let n = sess.graph.node(nid)?;
                    if n.node_type == "container" {
                        return None;
                    }
                    let cgx = gx.clamp(-10000, 10000);
                    let cgy = gy.clamp(-10000, 10000);
                    if n.gx != cgx || n.gy != cgy {
                        Some((nid, cgx, cgy))
                    } else {
                        None
                    }
                })
                .collect();
            if movable.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let mut moved_ids = Vec::new();
            for (nid, cgx, cgy) in movable {
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = cgx;
                    n.gy = cgy;
                    moved_ids.push(nid);
                }
            }
            if !moved_ids.is_empty() {
                resolve_collisions(&mut sess.graph, &moved_ids, reg);
            }
        }

        MatrixCommand::ResizeNode { node_id, gw, gh } => {
            let cw = round_even_clamp(gw, 14, 48);
            let ch = round_even_clamp(gh, 8, 42);
            if let Some(n) = sess.graph.node(node_id) {
                if n.node_type == "container" {
                    return Ok(());
                }
                let (cur_w, cur_h) = node_grid_size(n, reg);
                if cur_w != cw || cur_h != ch {
                    sess.push_undo();
                    if let Some(n2) = sess.graph.node_mut(node_id) {
                        n2.gw = Some(cw);
                        n2.gh = Some(ch);
                    }
                    resolve_collisions(&mut sess.graph, &[node_id], reg);
                }
            }
        }

        MatrixCommand::InsertNodeOnWire {
            node_type,
            wire_id,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(item) = reg.get(&node_type) else {
                return Err(format!("unknown node type '{node_type}'"));
            };
            let canon = item.spec.id.clone();
            if canon == "container" {
                return Err("container nodes cannot be spliced manually".into());
            }
            let Some(wire) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            let ni = best_compatible_in_port(&canon, wire.kind, &wire.from_port, reg)
                .ok_or_else(|| format!("'{canon}' has no compatible input port for this wire"))?;
            let dst_kind = sess
                .graph
                .node(wire.to_node)
                .and_then(|dn| {
                    node_in_ports(&dn.node_type, reg)
                        .into_iter()
                        .find(|(id, _)| id == &wire.to_port)
                        .map(|(_, k)| k)
                })
                .unwrap_or(wire.kind);
            let no = best_compatible_out_port(&canon, dst_kind, &wire.to_port, reg)
                .ok_or_else(|| format!("'{canon}' has no compatible output port for this wire"))?;
            let in_kind = node_in_ports(&canon, reg)
                .into_iter()
                .find(|(id, _)| id == &ni)
                .map(|(_, k)| k)
                .unwrap_or(PortKind::Stream);
            let out_kind = node_out_ports(&canon, reg)
                .into_iter()
                .find(|(id, _)| id == &no)
                .map(|(_, k)| k)
                .unwrap_or(PortKind::Stream);
            if !port_kinds_compatible(wire.kind, in_kind) || !port_kinds_compatible(out_kind, dst_kind) {
                return Err(format!("'{canon}' ports are incompatible with this wire"));
            }

            let from_pos = sess
                .graph
                .node(wire.from_node)
                .map(|n| (n.gx, n.gy))
                .unwrap_or((2, 2));
            let to_pos = sess
                .graph
                .node(wire.to_node)
                .map(|n| (n.gx, n.gy))
                .unwrap_or((24, 2));
            let gx = drop_gx
                .unwrap_or((from_pos.0 + to_pos.0) / 2)
                .clamp(-10000, 10000);
            let gy = drop_gy
                .unwrap_or((from_pos.1 + to_pos.1) / 2)
                .clamp(-10000, 10000);

            sess.push_undo();
            let new_id = sess.graph.alloc_node_id();
            sess.graph.nodes.push(GraphNode {
                id: new_id,
                node_type: canon.clone(),
                gx,
                gy,
                gw: None,
                gh: None,
                fields: reg.default_fields(&canon),
                span: None,
                bypassed: false,
                ..Default::default()
            });
            sess.graph.wires.retain(|w| w.id != wire_id);
            add_wire_checked(
                &mut sess.graph,
                wire.from_node,
                &wire.from_port,
                new_id,
                &ni,
                reg,
                problems,
            );
            add_wire_checked(
                &mut sess.graph,
                new_id,
                &no,
                wire.to_node,
                &wire.to_port,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[new_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNodeOntoWire {
            node_id,
            wire_id,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            let Some(wire) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            if wire.from_node == node_id || wire.to_node == node_id {
                return Ok(());
            }
            let ntype = sess
                .graph
                .node(node_id)
                .map(|n| n.node_type.clone())
                .ok_or("node not found")?;
            if ntype == "container" {
                return Ok(());
            }
            let Some(ni) = best_compatible_in_port(&ntype, wire.kind, &wire.from_port, reg) else {
                return Ok(());
            };
            let dst_kind = sess
                .graph
                .node(wire.to_node)
                .and_then(|dn| {
                    node_in_ports(&dn.node_type, reg)
                        .into_iter()
                        .find(|(id, _)| id == &wire.to_port)
                        .map(|(_, k)| k)
                })
                .unwrap_or(wire.kind);
            let Some(no) = best_compatible_out_port(&ntype, dst_kind, &wire.to_port, reg) else {
                return Ok(());
            };
            let in_kind = node_in_ports(&ntype, reg)
                .into_iter()
                .find(|(id, _)| id == &ni)
                .map(|(_, k)| k)
                .unwrap_or(PortKind::Stream);
            let out_kind = node_out_ports(&ntype, reg)
                .into_iter()
                .find(|(id, _)| id == &no)
                .map(|(_, k)| k)
                .unwrap_or(PortKind::Stream);
            if !port_kinds_compatible(wire.kind, in_kind) || !port_kinds_compatible(out_kind, dst_kind) {
                return Ok(());
            }
            sess.push_undo();
            bridge_and_detach_node(&mut sess.graph, node_id, reg);
            if let Some(n) = sess.graph.node_mut(node_id) {
                if let (Some(x), Some(y)) = (drop_gx, drop_gy) {
                    n.gx = x.clamp(-10000, 10000);
                    n.gy = y.clamp(-10000, 10000);
                }
            }
            sess.graph.wires.retain(|w| w.id != wire_id);
            add_wire_checked(
                &mut sess.graph,
                wire.from_node,
                &wire.from_port,
                node_id,
                &ni,
                reg,
                problems,
            );
            add_wire_checked(
                &mut sess.graph,
                node_id,
                &no,
                wire.to_node,
                &wire.to_port,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[node_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DockModule {
            node_id,
            node_type,
            target_node,
            side,
            auto_wire,
        } => {
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            let is_left = side.eq_ignore_ascii_case("left");
            if is_left && target.node_type == "container" {
                return Ok(());
            }

            let (b_type, existing_id, existing_has_wires) = if let Some(nid) = node_id {
                if nid == target_node {
                    return Ok(());
                }
                let nt = sess
                    .graph
                    .node(nid)
                    .map(|n| n.node_type.clone())
                    .ok_or_else(|| format!("node {nid} not found"))?;
                if nt == "container" {
                    return Ok(());
                }
                let wired = sess
                    .graph
                    .wires
                    .iter()
                    .any(|w| w.from_node == nid || w.to_node == nid);
                (nt, Some(nid), wired)
            } else if let Some(nt) = node_type {
                let Some(item) = reg.get(&nt) else {
                    return Err(format!("unknown node type '{nt}'"));
                };
                let canon = item.spec.id.clone();
                if canon == "container" {
                    return Err("container nodes cannot be docked manually".into());
                }
                if canon == "in" && sess.graph.nodes.iter().any(|n| n.node_type == "in") {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: "Only one IN node is allowed per canvas.".into(),
                        node_id: None,
                        help: None,
                    });
                    return Ok(());
                }
                (canon, None, false)
            } else {
                return Err("dock_module requires node_id or node_type".into());
            };

            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, bh) = if let Some(nid) = existing_id {
                sess.graph
                    .node(nid)
                    .map(|n| node_grid_size(n, reg))
                    .unwrap_or_else(|| node_type_default_size(&b_type, reg))
            } else {
                node_type_default_size(&b_type, reg)
            };

            sess.push_undo();

            // Place flush on left (`target.gx - bw`) or right (`target.gx + tw`),
            // keeping `target` anchored unless left-docking overlaps an upstream node.
            let (b_gx, b_gy) = if is_left {
                let left_x = (target.gx - bw).clamp(-10000, 10000);
                // If left_x is clear of other nodes, keep `target` anchored in place; otherwise
                // slide `target` right so `b` occupies `target.gx` cleanly.
                let left_blocked = sess.graph.nodes.iter().any(|other| {
                    if other.id == target_node || Some(other.id) == existing_id {
                        return false;
                    }
                    let (ow, oh) = node_grid_size(other, reg);
                    left_x < other.gx + ow
                        && left_x + bw > other.gx
                        && target.gy < other.gy + oh
                        && target.gy + bh > other.gy
                });
                if left_blocked {
                    (target.gx.clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
                } else {
                    (left_x, target.gy.clamp(-10000, 10000))
                }
            } else {
                ((target.gx + tw).clamp(-10000, 10000), target.gy.clamp(-10000, 10000))
            };

            let pushed_target = is_left && b_gx == target.gx;

            let b_id = if let Some(nid) = existing_id {
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = b_gx;
                    n.gy = b_gy;
                }
                nid
            } else {
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: b_type.clone(),
                    gx: b_gx,
                    gy: b_gy,
                    gw: None,
                    gh: None,
                    fields: reg.default_fields(&b_type),
                    span: None,
                    bypassed: false,
                    ..Default::default()
                });
                nid
            };

            if pushed_target {
                if let Some(t) = sess.graph.node_mut(target_node) {
                    t.gx = (b_gx + bw).clamp(-10000, 10000);
                    t.gy = b_gy;
                }
                resolve_collisions_rightward(&mut sess.graph, &[b_id, target_node], reg);
            } else if is_left {
                resolve_collisions(&mut sess.graph, &[b_id, target_node], reg);
            } else {
                resolve_collisions_rightward(&mut sess.graph, &[target_node, b_id], reg);
            }

            // Smart flush auto-wire:
            // - Unwired `b` splices into an existing wire on `target` when applicable.
            // - Even if `b` ALREADY has wires on its OTHER side (e.g., `cat -> grep` docked left
            //   of `OUT`), auto-wire its open facing side (`grep.out -> OUT.stdout`)!
            let facing_already_wired = if is_left {
                sess.graph.wires.iter().any(|w| w.from_node == b_id)
            } else {
                sess.graph.wires.iter().any(|w| w.to_node == b_id)
            };

            if auto_wire && !facing_already_wired {
                let mut wired = false;
                if !existing_has_wires {
                    if is_left {
                        if let Some((wid, src_node, src_port, b_in, b_out, dst_port)) =
                            find_left_splice_wire(
                                &sess.graph,
                                b_id,
                                &b_type,
                                target_node,
                                &target.node_type,
                                reg,
                            )
                        {
                            sess.graph.wires.retain(|w| w.id != wid);
                            add_wire_checked(
                                &mut sess.graph,
                                src_node,
                                &src_port,
                                b_id,
                                &b_in,
                                reg,
                                problems,
                            );
                            add_wire_checked(
                                &mut sess.graph,
                                b_id,
                                &b_out,
                                target_node,
                                &dst_port,
                                reg,
                                problems,
                            );
                            wired = true;
                        }
                    } else if let Some((wid, src_port, dst_node, dst_port, b_in, b_out)) =
                        find_right_splice_wire(&sess.graph, target_node, b_id, &b_type, reg)
                    {
                        sess.graph.wires.retain(|w| w.id != wid);
                        add_wire_checked(
                            &mut sess.graph,
                            target_node,
                            &src_port,
                            b_id,
                            &b_in,
                            reg,
                            problems,
                        );
                        add_wire_checked(
                            &mut sess.graph,
                            b_id,
                            &b_out,
                            dst_node,
                            &dst_port,
                            reg,
                            problems,
                        );
                        wired = true;
                    }
                }
                if !wired {
                    let (left_id, left_type, right_id, right_type) = if is_left {
                        (b_id, b_type.as_str(), target_node, target.node_type.as_str())
                    } else {
                        (target_node, target.node_type.as_str(), b_id, b_type.as_str())
                    };
                    for (out_port, in_port) in find_auto_wire_pairs(
                        &sess.graph,
                        left_id,
                        left_type,
                        right_id,
                        right_type,
                        reg,
                    ) {
                        add_wire_checked(
                            &mut sess.graph,
                            left_id,
                            &out_port,
                            right_id,
                            &in_port,
                            reg,
                            problems,
                        );
                    }
                }
            }

            sess.graph.dirty_topology = true;
        }

        MatrixCommand::ReplaceNode {
            node_id,
            node_type,
            target_node,
        } => {
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or_else(|| format!("target node {target_node} not found"))?;
            if matches!(target.node_type.as_str(), "in" | "out" | "container") {
                return Ok(());
            }

            let (rep_id, rep_type) = if let Some(nid) = node_id {
                if nid == target_node {
                    return Ok(());
                }
                let src = sess
                    .graph
                    .node(nid)
                    .cloned()
                    .ok_or_else(|| format!("node {nid} not found"))?;
                if matches!(src.node_type.as_str(), "in" | "out" | "container") {
                    return Ok(());
                }
                sess.push_undo();
                bridge_and_detach_node(&mut sess.graph, nid, reg);
                if let Some(n) = sess.graph.node_mut(nid) {
                    n.gx = target.gx;
                    n.gy = target.gy;
                }
                (nid, src.node_type)
            } else if let Some(nt) = node_type {
                let Some(item) = reg.get(&nt) else {
                    return Err(format!("unknown node type '{nt}'"));
                };
                let canon = item.spec.id.clone();
                if matches!(canon.as_str(), "in" | "out" | "container") {
                    return Ok(());
                }
                sess.push_undo();
                let mut fields = reg.default_fields(&canon);
                // Preserve matching user-configured fields with compatible JSON types (e.g. `paths` cat -> bat)
                for c in &item.spec.ui.controls {
                    if let Some(old_val) = target.fields.get(&c.field) {
                        if let Some(def_val) = fields.get(&c.field) {
                            let same_kind = (old_val.is_string() && def_val.is_string())
                                || (old_val.is_boolean() && def_val.is_boolean())
                                || (old_val.is_number() && def_val.is_number());
                            if same_kind {
                                fields.insert(c.field.clone(), old_val.clone());
                            }
                        }
                    }
                }
                if let Some(old_ef) = target.fields.get("extra_flags").filter(|v| v.is_string()) {
                    if reg.supports_extra_flags(&canon) {
                        fields.insert("extra_flags".into(), old_ef.clone());
                    }
                }
                let nid = sess.graph.alloc_node_id();
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: canon.clone(),
                    gx: target.gx,
                    gy: target.gy,
                    gw: None,
                    gh: None,
                    fields,
                    span: None,
                    bypassed: target.bypassed,
                    ..Default::default()
                });
                (nid, canon)
            } else {
                return Err("replace_node requires node_id or node_type".into());
            };

            let incoming: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == target_node && w.from_node != rep_id)
                .cloned()
                .collect();
            let outgoing: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.from_node == target_node && w.to_node != rep_id)
                .cloned()
                .collect();

            sess.graph.nodes.retain(|n| n.id != target_node);
            sess.graph
                .wires
                .retain(|w| w.from_node != target_node && w.to_node != target_node);

            cleanup_removed_node_refs(sess, &[target_node], Some(rep_id));
            let replacing_with_existing = node_id.is_some();
            if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(target_node) {
                sess.pinned_node_id = if !replacing_with_existing && rep_type == target.node_type {
                    Some(rep_id)
                } else {
                    None
                };
            }

            let rep_ins = node_in_ports(&rep_type, reg);
            let rep_outs = node_out_ports(&rep_type, reg);
            let mut used_in: HashSet<String> = HashSet::new();
            for iw in incoming {
                let chosen = rep_ins
                    .iter()
                    .find(|(id, k)| id == &iw.to_port && !used_in.contains(id) && port_kinds_compatible(iw.kind, *k))
                    .or_else(|| {
                        rep_ins
                            .iter()
                            .filter(|(id, k)| !used_in.contains(id) && port_kinds_compatible(iw.kind, *k))
                            .max_by_key(|(id, k)| port_pair_priority(iw.kind, *k, &iw.from_port, id))
                    })
                    .map(|(id, _)| id.clone());
                if let Some(in_port) = chosen {
                    used_in.insert(in_port.clone());
                    add_wire_checked(
                        &mut sess.graph,
                        iw.from_node,
                        &iw.from_port,
                        rep_id,
                        &in_port,
                        reg,
                        problems,
                    );
                }
            }
            for ow in outgoing {
                let dst_kind = sess
                    .graph
                    .node(ow.to_node)
                    .and_then(|dn| {
                        node_in_ports(&dn.node_type, reg)
                            .into_iter()
                            .find(|(id, _)| id == &ow.to_port)
                            .map(|(_, k)| k)
                    })
                    .unwrap_or(ow.kind);
                let chosen = rep_outs
                    .iter()
                    .find(|(id, k)| id == &ow.from_port && port_kinds_compatible(*k, dst_kind))
                    .or_else(|| {
                        rep_outs
                            .iter()
                            .filter(|(_, k)| port_kinds_compatible(*k, dst_kind))
                            .max_by_key(|(id, k)| port_pair_priority(*k, dst_kind, id, &ow.to_port))
                    })
                    .map(|(id, _)| id.clone());
                if let Some(out_port) = chosen {
                    add_wire_checked(
                        &mut sess.graph,
                        rep_id,
                        &out_port,
                        ow.to_node,
                        &ow.to_port,
                        reg,
                        problems,
                    );
                }
            }
            resolve_collisions(&mut sess.graph, &[rep_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DuplicateSelection { node_ids } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.iter().copied().collect();
            let origs: Vec<GraphNode> = sess
                .graph
                .nodes
                .iter()
                .filter(|n| nset.contains(&n.id) && !matches!(n.node_type.as_str(), "in" | "container"))
                .cloned()
                .collect();
            if origs.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let mut id_map = HashMap::new();
            let mut new_ids = Vec::new();
            for n in &origs {
                let nid = sess.graph.alloc_node_id();
                id_map.insert(n.id, nid);
                new_ids.push(nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: n.node_type.clone(),
                    gx: (n.gx + 4).clamp(-10000, 10000),
                    gy: (n.gy + 12).clamp(-10000, 10000),
                    gw: n.gw,
                    gh: n.gh,
                    fields: n.fields.clone(),
                    span: None,
                    bypassed: n.bypassed,
                    ..Default::default()
                });
            }
            let internal_wires: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| nset.contains(&w.from_node) && nset.contains(&w.to_node))
                .cloned()
                .collect();
            for w in internal_wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&w.from_node), id_map.get(&w.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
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
            resolve_collisions(&mut sess.graph, &new_ids, reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveNodeOntoPort {
            node_id,
            target_node,
            target_port,
            target_side,
            gx: drop_gx,
            gy: drop_gy,
        } => {
            if node_id == target_node {
                return Ok(());
            }
            let ntype = sess
                .graph
                .node(node_id)
                .map(|n| n.node_type.clone())
                .ok_or("node not found")?;
            if ntype == "container" {
                return Ok(());
            }
            let target = sess
                .graph
                .node(target_node)
                .cloned()
                .ok_or("target not found")?;
            let (tw, _th) = node_grid_size(&target, reg);
            let (bw, _bh) = sess
                .graph
                .node(node_id)
                .map(|n| node_grid_size(n, reg))
                .unwrap_or_else(|| node_type_default_size(&ntype, reg));
            sess.push_undo();
            bridge_and_detach_node(&mut sess.graph, node_id, reg);
            if let Some(n) = sess.graph.node_mut(node_id) {
                match (drop_gx, drop_gy) {
                    (Some(x), Some(y)) => {
                        n.gx = x.clamp(-10000, 10000);
                        n.gy = y.clamp(-10000, 10000);
                    }
                    _ => {
                        n.gx = match target_side {
                            PortSide::Out => (target.gx + tw + 2).clamp(-10000, 10000),
                            PortSide::In => (target.gx - bw - 2).clamp(-10000, 10000),
                        };
                        n.gy = target.gy;
                    }
                }
            }
            let target_kind = match target_side {
                PortSide::Out => node_out_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
                PortSide::In => node_in_ports(&target.node_type, reg)
                    .into_iter()
                    .find(|(id, _)| id == &target_port)
                    .map(|(_, k)| k)
                    .unwrap_or(PortKind::Stream),
            };
            let ni = best_compatible_in_port(&ntype, target_kind, &target_port, reg);
            let no = best_compatible_out_port(&ntype, target_kind, &target_port, reg);
            rewire_port_insertion(
                &mut sess.graph,
                node_id,
                &ntype,
                target_node,
                &target_port,
                target_side,
                ni,
                no,
                reg,
                problems,
            );
            resolve_collisions(&mut sess.graph, &[node_id], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::Connect {
            from_node,
            from_port,
            to_node,
            to_port,
        } => {
            if !can_connect_ports(&sess.graph, from_node, &from_port, to_node, &to_port, reg) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Incompatible or unknown ports '{from_port}' -> '{to_port}'"),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            if sess.graph.would_cycle(from_node, to_node) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: "Cannot connect a cycle — pipelines must flow forward.".into(),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            sess.graph
                .wires
                .retain(|w| !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(
                &mut sess.graph,
                from_node,
                &from_port,
                to_node,
                &to_port,
                reg,
                problems,
            );
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::MoveWire {
            wire_id,
            to_node,
            to_port,
        } => {
            let Some(orig) = sess.graph.wires.iter().find(|w| w.id == wire_id).cloned() else {
                return Err(format!("wire {wire_id} not found"));
            };
            if !can_connect_ports(&sess.graph, orig.from_node, &orig.from_port, to_node, &to_port, reg) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Cannot replug '{}' onto incompatible port '{to_port}'", orig.from_port),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            if sess
                .graph
                .would_cycle_ignoring(orig.from_node, to_node, Some(wire_id))
            {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: "Replugging here would create a cycle".into(),
                    node_id: Some(to_node),
                    help: None,
                });
                return Ok(());
            }
            sess.push_undo();
            sess.graph
                .wires
                .retain(|w| w.id != wire_id && !(w.to_node == to_node && w.to_port == to_port));
            add_wire_checked(
                &mut sess.graph,
                orig.from_node,
                &orig.from_port,
                to_node,
                &to_port,
                reg,
                problems,
            );
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::DisconnectWire { wire_id } => {
            if sess.graph.wires.iter().any(|w| w.id == wire_id) {
                sess.push_undo();
                sess.graph.wires.retain(|w| w.id != wire_id);
                sess.graph.dirty_topology = true;
            }
        }

        MatrixCommand::DeleteSelection { node_ids, wire_ids } => {
            let node_ids: Vec<u32> = node_ids
                .into_iter()
                .filter(|nid| {
                    sess.graph
                        .node(*nid)
                        .map(|n| n.node_type != "container")
                        .unwrap_or(false)
                })
                .collect();
            if node_ids.is_empty() && wire_ids.is_empty() {
                return Ok(());
            }
            sess.push_undo();

            if node_ids.is_empty() {
                let wset: HashSet<u32> = wire_ids.into_iter().collect();
                sess.graph.wires.retain(|w| !wset.contains(&w.id));
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            if node_ids.len() == 1 && wire_ids.is_empty() {
                let nid = node_ids[0];
                bridge_and_detach_node(&mut sess.graph, nid, reg);
                sess.graph.nodes.retain(|n| n.id != nid);
                cleanup_removed_node_refs(sess, &[nid], None);
                if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(nid) {
                    sess.pinned_node_id = None;
                }
                sess.graph.dirty_topology = true;
                return Ok(());
            }

            let nset: HashSet<u32> = node_ids.iter().copied().collect();
            let wset: HashSet<u32> = wire_ids.into_iter().collect();
            sess.graph.nodes.retain(|n| !nset.contains(&n.id));
            sess.graph.wires.retain(|w| {
                !wset.contains(&w.id)
                    && !nset.contains(&w.from_node)
                    && !nset.contains(&w.to_node)
            });
            cleanup_removed_node_refs(sess, &node_ids, None);
            if sess.subgrid_stack.is_empty() {
                if let Some(pid) = sess.pinned_node_id {
                    if nset.contains(&pid) {
                        sess.pinned_node_id = None;
                    }
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetField {
            node_id,
            field,
            value,
        } => {
            let Some(existing) = sess.graph.node(node_id) else {
                return Err(format!("node {node_id} not found"));
            };
            if existing.node_type == "container" {
                return Ok(());
            }
            if existing.node_type == "block" && field == "spool_path" {
                return Err("spool_path is managed by the runtime and cannot be edited".into());
            }
            if existing.fields.get(&field) == Some(&value) {
                return Ok(());
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                n.fields.insert(field, value);
                if !sess.graph.dirty_nodes.contains(&node_id) {
                    sess.graph.dirty_nodes.push(node_id);
                }
            }
            if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(node_id) {
                sess.pinned_node_id = None;
            }
        }

        MatrixCommand::SetFields { node_id, fields } => {
            let Some(existing) = sess.graph.node(node_id) else {
                return Err(format!("node {node_id} not found"));
            };
            if existing.node_type == "container" || fields.is_empty() {
                return Ok(());
            }
            if existing.node_type == "block" && fields.contains_key("spool_path") {
                return Err("spool_path is managed by the runtime and cannot be edited".into());
            }
            let any_diff = fields.iter().any(|(k, v)| existing.fields.get(k) != Some(v));
            if !any_diff {
                return Ok(());
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                for (k, v) in fields {
                    n.fields.insert(k, v);
                }
                if !sess.graph.dirty_nodes.contains(&node_id) {
                    sess.graph.dirty_nodes.push(node_id);
                }
            }
            if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(node_id) {
                sess.pinned_node_id = None;
            }
        }

        MatrixCommand::ToggleBypass { node_id } => {
            let Some(existing) = sess.graph.node(node_id) else {
                return Err(format!("node {node_id} not found"));
            };
            if matches!(existing.node_type.as_str(), "tap" | "in" | "out" | "container") {
                return Ok(());
            }
            sess.push_undo();
            if let Some(n) = sess.graph.node_mut(node_id) {
                n.bypassed = !n.bypassed;
            }
            if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(node_id) {
                sess.pinned_node_id = None;
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetBypass { node_ids, bypassed } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.into_iter().collect();
            let any_change = sess.graph.nodes.iter().any(|n| {
                nset.contains(&n.id)
                    && !matches!(n.node_type.as_str(), "tap" | "in" | "out" | "container")
                    && n.bypassed != bypassed
            });
            if !any_change {
                return Ok(());
            }
            sess.push_undo();
            for n in &mut sess.graph.nodes {
                if nset.contains(&n.id)
                    && !matches!(n.node_type.as_str(), "tap" | "in" | "out" | "container")
                {
                    n.bypassed = bypassed;
                    if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(n.id) {
                        sess.pinned_node_id = None;
                    }
                }
            }
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetGate { node_id } => {
            let next = match node_id {
                Some(nid) if sess.graph.gate_node_id == Some(nid) => None,
                Some(nid)
                    if sess
                        .graph
                        .node(nid)
                        .map(|n| !matches!(n.node_type.as_str(), "in" | "container"))
                        .unwrap_or(false) =>
                {
                    Some(nid)
                }
                _ => None,
            };
            if sess.graph.gate_node_id != next {
                sess.push_undo();
                sess.graph.gate_node_id = next;
            }
        }

        MatrixCommand::SplitScript { node_id } => {
            let Some(n) = sess.graph.node(node_id).cloned() else {
                return Err(format!("node {node_id} not found"));
            };
            let code = if n.node_type == "script" || n.node_type == "block" {
                n.fields
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else if n.node_type == "command" {
                n.fields
                    .get("raw")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                return Err("only Script / Command / Block nodes can be split".into());
            };
            let incoming_empty = !sess.graph.wires.iter().any(|w| w.to_node == node_id);
            let block_spool = if n.node_type == "block"
                && incoming_empty
                && n.fields
                    .get("source_mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("pinned")
                    == "pinned"
            {
                n.fields
                    .get("spool_path")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            };
            let sub = split_script_one_level(&code, reg, n.gx, n.gy)?;
            if sub.nodes.is_empty() {
                return Err("nothing to split".into());
            }
            sess.push_undo();
            let incoming: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == node_id)
                .cloned()
                .collect();
            let outgoing: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| w.from_node == node_id)
                .cloned()
                .collect();
            sess.graph.nodes.retain(|x| x.id != node_id);
            sess.graph
                .wires
                .retain(|w| w.from_node != node_id && w.to_node != node_id);

            let entry_local_id = sub
                .nodes
                .get(sub.first_pipeline_entry_idx())
                .map(|sn| sn.id);

            let sink_local_id = sub
                .nodes
                .iter()
                .filter(|sn| !sub.wires.iter().any(|w| w.from_node == sn.id))
                .max_by_key(|sn| (sn.gx, sn.id))
                .or_else(|| sub.nodes.last())
                .map(|sn| sn.id);

            let mut id_map = HashMap::new();
            let mut added_ids = Vec::new();
            let mut first_new = None;
            let mut last_new = None;
            for sn in sub.nodes {
                let old = sn.id;
                let nid = sess.graph.alloc_node_id();
                if entry_local_id == Some(old) || first_new.is_none() {
                    first_new = Some(nid);
                }
                if sink_local_id == Some(old) {
                    last_new = Some(nid);
                }
                added_ids.push(nid);
                id_map.insert(old, nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: sn.node_type,
                    gx: sn.gx,
                    gy: sn.gy,
                    gw: sn.gw,
                    gh: sn.gh,
                    fields: sn.fields,
                    span: None,
                    bypassed: false,
                    raw_cmd: sn.raw_cmd,
                    alt_matches: sn.alt_matches,
                });
            }
            if last_new.is_none() {
                last_new = added_ids.last().copied();
            }
            for sw in sub.wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&sw.from_node), id_map.get(&sw.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: f,
                        from_port: sw.from_port,
                        to_node: t,
                        to_port: sw.to_port,
                        kind: sw.kind,
                        role: sw.role,
                    });
                }
            }
            if let Some(first_id) = first_new {
                let first_type = sess.graph.node(first_id).map(|n| n.node_type.clone()).unwrap_or_default();
                for iw in incoming {
                    let target_p = if can_connect_ports(&sess.graph, iw.from_node, &iw.from_port, first_id, &iw.to_port, reg) {
                        iw.to_port.clone()
                    } else {
                        best_compatible_in_port(&first_type, iw.kind, &iw.from_port, reg)
                            .unwrap_or_else(|| iw.to_port.clone())
                    };
                    add_wire_checked(
                        &mut sess.graph,
                        iw.from_node,
                        &iw.from_port,
                        first_id,
                        &target_p,
                        reg,
                        problems,
                    );
                }
            }
            if let Some(last_id) = last_new {
                let last_type = sess.graph.node(last_id).map(|n| n.node_type.clone()).unwrap_or_default();
                for ow in outgoing {
                    let src_p = if can_connect_ports(&sess.graph, last_id, &ow.from_port, ow.to_node, &ow.to_port, reg) {
                        ow.from_port.clone()
                    } else {
                        best_compatible_out_port(&last_type, ow.kind, &ow.to_port, reg)
                            .unwrap_or_else(|| ow.from_port.clone())
                    };
                    add_wire_checked(
                        &mut sess.graph,
                        last_id,
                        &src_p,
                        ow.to_node,
                        &ow.to_port,
                        reg,
                        problems,
                    );
                }
                if sess.subgrid_stack.is_empty() {
                    if sess.pinned_node_id == Some(node_id) {
                        sess.pinned_node_id = Some(last_id);
                    } else if sess.spool_path.is_none() {
                        if let Some(sp) = block_spool {
                            sess.spool_path = Some(sp);
                            sess.pinned_node_id = Some(last_id);
                        }
                    }
                }
            }
            cleanup_removed_node_refs(sess, &[node_id], last_new);
            resolve_collisions(&mut sess.graph, &added_ids, reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::CollapseToScript { node_ids } => {
            if node_ids.is_empty() {
                return Ok(());
            }
            let nset: HashSet<u32> = node_ids.iter().copied().collect();
            let mut sub = GraphState::new();
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            for n in &sess.graph.nodes {
                if nset.contains(&n.id) && !matches!(n.node_type.as_str(), "container" | "in" | "out") {
                    min_x = min_x.min(n.gx);
                    min_y = min_y.min(n.gy);
                    sub.nodes.push(n.clone());
                }
            }
            if sub.nodes.is_empty() {
                return Ok(());
            }
            let sub_ids: HashSet<u32> = sub.nodes.iter().map(|n| n.id).collect();
            for w in &sess.graph.wires {
                if sub_ids.contains(&w.from_node) && sub_ids.contains(&w.to_node) {
                    sub.wires.push(w.clone());
                }
            }
            sub.dirty_topology = true;
            let combined_bash = sub.emit_bash(reg);

            sess.push_undo();
            let ext_in: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| !sub_ids.contains(&w.from_node) && sub_ids.contains(&w.to_node))
                .cloned()
                .collect();
            let ext_out: Vec<GraphWire> = sess
                .graph
                .wires
                .iter()
                .filter(|w| sub_ids.contains(&w.from_node) && !sub_ids.contains(&w.to_node))
                .cloned()
                .collect();

            sess.graph.nodes.retain(|n| !sub_ids.contains(&n.id));
            sess.graph
                .wires
                .retain(|w| !sub_ids.contains(&w.from_node) && !sub_ids.contains(&w.to_node));

            let sid = sess.graph.alloc_node_id();
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), Value::String(combined_bash));
            sess.graph.nodes.push(GraphNode {
                id: sid,
                node_type: "script".into(),
                gx: min_x.clamp(-10000, 10000),
                gy: min_y.clamp(-10000, 10000),
                gw: None,
                gh: None,
                fields,
                span: None,
                bypassed: false,
                ..Default::default()
            });
            for iw in ext_in {
                let dst_p = best_compatible_in_port("script", iw.kind, &iw.from_port, reg)
                    .unwrap_or_else(|| "in".to_string());
                add_wire_checked(
                    &mut sess.graph,
                    iw.from_node,
                    &iw.from_port,
                    sid,
                    &dst_p,
                    reg,
                    problems,
                );
            }
            for ow in ext_out {
                let src_p = best_compatible_out_port("script", ow.kind, &ow.to_port, reg)
                    .unwrap_or_else(|| "out".to_string());
                add_wire_checked(
                    &mut sess.graph,
                    sid,
                    &src_p,
                    ow.to_node,
                    &ow.to_port,
                    reg,
                    problems,
                );
            }
            let removed_vec: Vec<u32> = sub_ids.into_iter().collect();
            cleanup_removed_node_refs(sess, &removed_vec, Some(sid));
            if sess.subgrid_stack.is_empty() {
                if let Some(pid) = sess.pinned_node_id {
                    if removed_vec.contains(&pid) {
                        sess.pinned_node_id = None;
                    }
                }
            }
            resolve_collisions(&mut sess.graph, &[sid], reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::ParseBashLine { text, commit } => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            let (append_pipe, snippet) = if let Some(rest) = trimmed.strip_prefix('|') {
                (true, rest.trim())
            } else {
                (false, trimmed)
            };
            let parsed = match parse_bash_to_graph(snippet, reg, false) {
                Ok(g) => g,
                Err(e) => {
                    problems.push(Diagnostic {
                        severity: "error".into(),
                        message: e,
                        node_id: None,
                        help: Some("Fix bash syntax or finish typing the command".into()),
                    });
                    return Ok(());
                }
            };
            if !commit || parsed.nodes.is_empty() {
                return Ok(());
            }
            sess.push_undo();
            let tail = sess
                .graph
                .nodes
                .iter()
                .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap"))
                .filter(|n| {
                    !sess.graph.wires.iter().any(|w| {
                        w.from_node == n.id
                            && w.role == WireRole::Pipe
                            && sess
                                .graph
                                .node(w.to_node)
                                .map(|dn| dn.node_type != "out" && dn.node_type != "tap")
                                .unwrap_or(false)
                    })
                })
                .max_by_key(|n| (n.gx, n.id))
                .or_else(|| {
                    sess.graph
                        .nodes
                        .iter()
                        .filter(|n| !matches!(n.node_type.as_str(), "in" | "out" | "tap"))
                        .max_by_key(|n| (n.gx, n.id))
                })
                .cloned();
            let (base_x, base_y) = if append_pipe {
                tail.as_ref().map(|t| (t.gx + 20, t.gy)).unwrap_or((2, 2))
            } else {
                let max_y = sess
                    .graph
                    .nodes
                    .iter()
                    .map(|n| n.gy)
                    .max()
                    .map(|y| y + 12)
                    .unwrap_or(2);
                (2, max_y)
            };

            let mut id_map = HashMap::new();
            let entry_local_id = parsed
                .nodes
                .get(parsed.first_pipeline_entry_idx())
                .map(|pn| pn.id);
            let mut first_new = None;
            let mut last_new = None;
            let mut added_ids = Vec::new();
            let sink_local_id = parsed
                .nodes
                .iter()
                .filter(|pn| !parsed.wires.iter().any(|w| w.from_node == pn.id))
                .max_by_key(|pn| (pn.gx, pn.id))
                .or_else(|| parsed.nodes.last())
                .map(|pn| pn.id);
            for pn in parsed.nodes {
                let old = pn.id;
                let nid = sess.graph.alloc_node_id();
                if entry_local_id == Some(old) || (entry_local_id.is_none() && first_new.is_none()) {
                    first_new = Some(nid);
                }
                if sink_local_id == Some(old) {
                    last_new = Some(nid);
                }
                id_map.insert(old, nid);
                added_ids.push(nid);
                sess.graph.nodes.push(GraphNode {
                    id: nid,
                    node_type: pn.node_type,
                    gx: (pn.gx - 2 + base_x).clamp(-10000, 10000),
                    gy: (pn.gy - 2 + base_y).clamp(-10000, 10000),
                    gw: pn.gw,
                    gh: pn.gh,
                    fields: pn.fields,
                    span: None,
                    bypassed: false,
                    raw_cmd: pn.raw_cmd,
                    alt_matches: pn.alt_matches,
                });
            }
            for pw in parsed.wires {
                if let (Some(&f), Some(&t)) = (id_map.get(&pw.from_node), id_map.get(&pw.to_node)) {
                    let wid = sess.graph.alloc_wire_id();
                    sess.graph.wires.push(GraphWire {
                        id: wid,
                        from_node: f,
                        from_port: pw.from_port,
                        to_node: t,
                        to_port: pw.to_port,
                        kind: pw.kind,
                        role: pw.role,
                    });
                }
            }
            if append_pipe {
                if let (Some(t), Some(first_id)) = (tail, first_new) {
                    let first_type = sess
                        .graph
                        .node(first_id)
                        .map(|n| n.node_type.clone())
                        .unwrap_or_default();
                    let t_out_port = best_compatible_out_port(&t.node_type, PortKind::Stream, "in", reg)
                        .or_else(|| default_out_port(&t.node_type, reg));
                    let f_in_port = best_compatible_in_port(&first_type, PortKind::Stream, "out", reg)
                        .or_else(|| default_in_port(&first_type, reg));
                    if let (Some(from_p), Some(to_p)) = (t_out_port, f_in_port) {
                        let out_wires: Vec<GraphWire> = sess
                            .graph
                            .wires
                            .iter()
                            .filter(|w| {
                                w.from_node == t.id
                                    && w.role == WireRole::Pipe
                                    && sess
                                        .graph
                                        .node(w.to_node)
                                        .map(|n| n.node_type == "out")
                                        .unwrap_or(false)
                            })
                            .cloned()
                            .collect();
                        if !out_wires.is_empty() {
                            let ow_ids: HashSet<u32> = out_wires.iter().map(|w| w.id).collect();
                            sess.graph.wires.retain(|w| !ow_ids.contains(&w.id));
                            if let Some(last_id) = last_new {
                                let last_type = sess
                                    .graph
                                    .node(last_id)
                                    .map(|n| n.node_type.clone())
                                    .unwrap_or_default();
                                let l_out_port = best_compatible_out_port(&last_type, PortKind::Stream, "stdout", reg)
                                    .or_else(|| default_out_port(&last_type, reg))
                                    .unwrap_or_else(|| "out".to_string());
                                for ow in out_wires {
                                    add_wire_checked(
                                        &mut sess.graph,
                                        last_id,
                                        &l_out_port,
                                        ow.to_node,
                                        &ow.to_port,
                                        reg,
                                        problems,
                                    );
                                }
                            }
                        }
                        add_wire_checked(&mut sess.graph, t.id, &from_p, first_id, &to_p, reg, problems);
                    }
                }
            }
            resolve_collisions(&mut sess.graph, &added_ids, reg);
            sess.graph.dirty_topology = true;
        }

        MatrixCommand::SetSessionCwd { cwd: raw_cwd } => {
            if sess.orig_cwd.is_empty() {
                sess.orig_cwd = sess.cwd.clone();
            }
            let trimmed = raw_cwd.trim();
            let resolved = if trimmed.is_empty() {
                sess.orig_cwd.clone()
            } else {
                let expanded = if trimmed == "~" {
                    std::env::var("HOME").unwrap_or_else(|_| trimmed.to_string())
                } else if let Some(rest) = trimmed.strip_prefix("~/") {
                    if let Ok(home) = std::env::var("HOME") {
                        format!("{home}/{rest}")
                    } else {
                        trimmed.to_string()
                    }
                } else if trimmed.starts_with('/') {
                    trimmed.to_string()
                } else {
                    std::path::Path::new(&sess.cwd)
                        .join(trimmed)
                        .to_string_lossy()
                        .to_string()
                };
                match std::fs::canonicalize(&expanded) {
                    Ok(p) => p.to_string_lossy().to_string(),
                    Err(_) => expanded,
                }
            };
            let p_raw = std::path::Path::new(&resolved);
            let final_dir = if p_raw.is_file() {
                p_raw
                    .parent()
                    .map(|pp| pp.to_string_lossy().to_string())
                    .unwrap_or_else(|| resolved.clone())
            } else {
                resolved.clone()
            };
            let p = std::path::Path::new(&final_dir);
            if !p.is_dir() {
                let in_id = sess.graph.nodes.iter().find(|n| n.node_type == "in").map(|n| n.id);
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Directory not found: {resolved}"),
                    node_id: in_id,
                    help: Some("Enter an existing folder path or drop a folder from the Files sidebar".into()),
                });
            } else if final_dir != sess.cwd {
                sess.cwd = final_dir;
                *reg = NodeRegistry::load(Some(&sess.cwd));
            }
        }

        MatrixCommand::Undo => {
            if let Some(prev) = sess.undo.pop() {
                sess.redo.push(sess.snapshot());
                sess.graph = prev.graph;
                if sess.subgrid_stack.is_empty() {
                    sess.pinned_node_id = prev
                        .pinned_node_id
                        .filter(|&pid| sess.graph.node(pid).is_some());
                    sess.spool_path = prev.spool_path;
                }
            }
        }

        MatrixCommand::Redo => {
            if let Some(next) = sess.redo.pop() {
                sess.undo.push(sess.snapshot());
                sess.graph = next.graph;
                if sess.subgrid_stack.is_empty() {
                    sess.pinned_node_id = next
                        .pinned_node_id
                        .filter(|&pid| sess.graph.node(pid).is_some());
                    sess.spool_path = next.spool_path;
                }
            }
        }

        _ => {}
    }
    Ok(())
}
