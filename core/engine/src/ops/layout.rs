//! Grid geometry sizing and collision resolution.
use crate::graph::{GraphNode, GraphState};
use crate::nodes::{canonical_node_type, NodeRegistry};
use std::collections::HashSet;

pub(super) fn round_even_clamp(n: i32, min_v: i32, max_v: i32) -> i32 {
    let clamped = n.clamp(min_v, max_v);
    let rounded = if clamped % 2 == 0 { clamped } else { clamped + 1 };
    rounded.clamp(min_v, max_v)
}


pub(super) fn node_type_default_size(node_type: &str, reg: &NodeRegistry) -> (i32, i32) {
    if let Some(r) = reg.get(node_type) {
        return crate::nodes::compute_default_grid_size(&r.spec);
    }
    match canonical_node_type(node_type) {
        "tap" => (22, 12),
        "script" | "block" => (18, 10),
        _ => (16, 8),
    }
}

pub(super) fn node_grid_size(node: &GraphNode, reg: &NodeRegistry) -> (i32, i32) {
    let (def_w, def_h) = node_type_default_size(&node.node_type, reg);
    (
        round_even_clamp(node.gw.unwrap_or(def_w), 14, 48),
        round_even_clamp(node.gh.unwrap_or(def_h), 8, 42),
    )
}

/// Zero-padding auto-push overlap prevention (precomputes node sizes in O(N)):
pub(super) fn resolve_collisions(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let len = graph.nodes.len();
    if len <= 1 {
        return;
    }
    let mut anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
    let mut sizes: Vec<(i32, i32)> = Vec::with_capacity(len);
    for n in &graph.nodes {
        if n.node_type == "container" {
            anchors.insert(n.id);
        }
        sizes.push(node_grid_size(n, reg));
    }
    for _iter in 0..48 {
        let mut pushed_any = false;
        for (i, &(aw, ah)) in sizes.iter().enumerate() {
            let (aid, ax, ay) = (graph.nodes[i].id, graph.nodes[i].gx, graph.nodes[i].gy);
            for (j, &(bw, bh)) in sizes.iter().enumerate() {
                if i == j {
                    continue;
                }
                let (bid, bx, by) = (graph.nodes[j].id, graph.nodes[j].gx, graph.nodes[j].gy);
                if anchors.contains(&bid) {
                    continue;
                }
                if !anchors.contains(&aid) && (ax, ay, aid) > (bx, by, bid) {
                    continue;
                }
                let overlap_x = ax < bx + bw && ax + aw > bx;
                let overlap_y = ay < by + bh && ay + ah > by;
                if overlap_x && overlap_y {
                    let ov_x = (ax + aw).min(bx + bw) - ax.max(bx);
                    let ov_y = (ay + ah).min(by + bh) - ay.max(by);
                    let push_right = (ax + aw) - bx;
                    let push_left = (bx + bw) - ax;
                    let push_down = (ay + ah) - by;
                    let push_up = (by + bh) - ay;
                    let (mut next_x, mut next_y) = (bx, by);
                    if ov_y <= 2 && ov_x >= 3 {
                        if push_down <= push_up {
                            next_y = (ay + ah).clamp(-10000, 10000);
                        } else {
                            next_y = (ay - bh).clamp(-10000, 10000);
                        }
                    } else {
                        let min_x = push_right.min(push_left);
                        let min_y = push_down.min(push_up);
                        if min_x <= min_y + 4 {
                            if push_right <= push_left {
                                next_x = (ax + aw).clamp(-10000, 10000);
                            } else {
                                next_x = (ax - bw).clamp(-10000, 10000);
                            }
                        } else if push_down <= push_up {
                            next_y = (ay + ah).clamp(-10000, 10000);
                        } else {
                            next_y = (ay - bh).clamp(-10000, 10000);
                        }
                    }
                    if next_x != bx || next_y != by {
                        graph.nodes[j].gx = next_x;
                        graph.nodes[j].gy = next_y;
                        pushed_any = true;
                    }
                }
            }
        }
        if !pushed_any {
            break;
        }
    }
}

/// 1D rightward collision solver for flush horizontal docking (precomputes node sizes in O(N)):
pub(super) fn resolve_collisions_rightward(graph: &mut GraphState, anchor_ids: &[u32], reg: &NodeRegistry) {
    let len = graph.nodes.len();
    if len <= 1 {
        return;
    }
    let mut anchors: HashSet<u32> = anchor_ids.iter().copied().collect();
    let mut sizes: Vec<(i32, i32)> = Vec::with_capacity(len);
    for n in &graph.nodes {
        if n.node_type == "container" {
            anchors.insert(n.id);
        }
        sizes.push(node_grid_size(n, reg));
    }
    for _iter in 0..48 {
        let mut pushed_any = false;
        for (i, &(aw, ah)) in sizes.iter().enumerate() {
            let (aid, ax, ay) = (graph.nodes[i].id, graph.nodes[i].gx, graph.nodes[i].gy);
            for (j, &(bw, bh)) in sizes.iter().enumerate() {
                if i == j {
                    continue;
                }
                let (bid, bx, by) = (graph.nodes[j].id, graph.nodes[j].gx, graph.nodes[j].gy);
                if anchors.contains(&bid) {
                    continue;
                }
                if !anchors.contains(&aid) && (ax, ay, aid) > (bx, by, bid) {
                    continue;
                }
                let overlap_x = ax < bx + bw && ax + aw > bx;
                let overlap_y = ay < by + bh && ay + ah > by;
                if overlap_x && overlap_y {
                    let next_x = (ax + aw).clamp(-10000, 10000);
                    if graph.nodes[j].gx != next_x {
                        graph.nodes[j].gx = next_x;
                        pushed_any = true;
                    }
                }
            }
        }
        if !pushed_any {
            break;
        }
    }
}
