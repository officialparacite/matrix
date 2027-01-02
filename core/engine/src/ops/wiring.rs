//! Port compatibility matching, flush auto-wiring, wire insertion, and graph safety helpers.
use crate::graph::{GraphState, GraphWire};
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use crate::session::SessionData;
use std::collections::HashSet;

pub(super) fn auto_wire_compatible(out_kind: PortKind, in_kind: PortKind) -> bool {
    if matches!(out_kind, PortKind::Stderr) && !matches!(in_kind, PortKind::Stderr | PortKind::Any)
    {
        return false;
    }
    if matches!(in_kind, PortKind::Stderr) && !matches!(out_kind, PortKind::Stderr | PortKind::Any)
    {
        return false;
    }
    port_kinds_compatible(out_kind, in_kind)
}

pub(super) fn port_kinds_compatible(out_kind: PortKind, in_kind: PortKind) -> bool {
    if matches!(out_kind, PortKind::Any) || matches!(in_kind, PortKind::Any) {
        return true;
    }
    if out_kind == in_kind {
        return true;
    }
    matches!(
        (out_kind, in_kind),
        (PortKind::Stream, PortKind::Value | PortKind::List | PortKind::Stderr)
            | (PortKind::Value, PortKind::Stream)
            | (PortKind::Status, PortKind::Trigger)
            | (PortKind::Stderr, PortKind::Stream)
    )
}

pub(super) fn port_pair_priority(out_kind: PortKind, in_kind: PortKind, out_id: &str, in_id: &str) -> i32 {
    let base = match (out_kind, in_kind) {
        (PortKind::Stream, PortKind::Stream)
        | (PortKind::Stream, PortKind::Any)
        | (PortKind::Any, PortKind::Stream) => 100,
        (PortKind::Value, PortKind::Value)
        | (PortKind::List, PortKind::List)
        | (PortKind::Value, PortKind::Any)
        | (PortKind::List, PortKind::Any) => 85,
        (PortKind::Stream, PortKind::Value | PortKind::List)
        | (PortKind::Value, PortKind::Stream) => 70,
        (PortKind::Status, PortKind::Status | PortKind::Trigger | PortKind::Any)
        | (PortKind::Trigger, PortKind::Trigger | PortKind::Any) => 55,
        (PortKind::Stderr, PortKind::Stderr | PortKind::Any) => 40,
        (PortKind::Stderr, PortKind::Stream) | (PortKind::Stream, PortKind::Stderr) => 25,
        _ => 20,
    };
    let primary_bonus =
        if out_id == "out" { 4 } else { 0 } + if in_id == "in" || in_id == "stdout" { 4 } else { 0 };
    base + primary_bonus
}

pub(super) fn node_out_ports(node_type: &str, reg: &NodeRegistry) -> Vec<(String, PortKind)> {
    let Some(r) = reg.get(node_type) else {
        return Vec::new();
    };
    r.spec
        .ports
        .outputs
        .iter()
        .map(|p| (p.id.clone(), p.kind))
        .collect()
}

pub(super) fn node_in_ports(node_type: &str, reg: &NodeRegistry) -> Vec<(String, PortKind)> {
    let Some(r) = reg.get(node_type) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PortKind)> = r
        .spec
        .ports
        .inputs
        .iter()
        .map(|p| (p.id.clone(), p.kind))
        .collect();
    for c in &r.spec.ui.controls {
        if c.port {
            out.push((format!("arg:{}", c.field), PortKind::Value));
        }
    }
    out
}

pub(super) fn best_compatible_in_port(
    node_type: &str,
    src_kind: PortKind,
    src_port: &str,
    reg: &NodeRegistry,
) -> Option<String> {
    node_in_ports(node_type, reg)
        .into_iter()
        .filter(|(_, k)| auto_wire_compatible(src_kind, *k))
        .max_by_key(|(id, k)| port_pair_priority(src_kind, *k, src_port, id))
        .map(|(id, _)| id)
}

pub(super) fn best_compatible_out_port(
    node_type: &str,
    dst_kind: PortKind,
    dst_port: &str,
    reg: &NodeRegistry,
) -> Option<String> {
    node_out_ports(node_type, reg)
        .into_iter()
        .filter(|(_, k)| auto_wire_compatible(*k, dst_kind))
        .max_by_key(|(id, k)| port_pair_priority(*k, dst_kind, id, dst_port))
        .map(|(id, _)| id)
}

/// Parallel row-aligned multi-port auto-wire for flush docking:
/// - Pass 1: pair open compatible facing `(out, in)` ports sharing the same vertical row
///   (never cross-wiring `stderr <-> stream`).
/// - Pass 2: if Pass 1 finds 0 pairs, pick at most 1 best compatible pair.
pub(super) fn find_auto_wire_pairs(
    graph: &GraphState,
    left_id: u32,
    left_type: &str,
    right_id: u32,
    right_type: &str,
    reg: &NodeRegistry,
) -> Vec<(String, String)> {
    if left_id == right_id || graph.would_cycle(left_id, right_id) {
        return Vec::new();
    }
    let outs = node_out_ports(left_type, reg);
    let ins = node_in_ports(right_type, reg);
    if outs.is_empty() || ins.is_empty() {
        return Vec::new();
    }

    let mut aligned: Vec<(String, String)> = Vec::new();
    let mut used_in: HashSet<usize> = HashSet::new();
    let out_cnt = outs.len() as f32;
    let in_cnt = ins.len() as f32;
    for (oi, (oid, ok)) in outs.iter().enumerate() {
        let oy = (oi as f32 + 0.5) / out_cnt;
        let mut best_in: Option<(i32, usize)> = None;
        for (ii, (iid, ik)) in ins.iter().enumerate() {
            if used_in.contains(&ii) {
                continue;
            }
            if !auto_wire_compatible(*ok, *ik) {
                continue;
            }
            if graph
                .wires
                .iter()
                .any(|w| w.to_node == right_id && w.to_port == *iid)
            {
                continue;
            }
            let iy = (ii as f32 + 0.5) / in_cnt;
            if (oy - iy).abs() <= 0.14 {
                let exact_bonus = if ok == ik { 50 } else { 0 };
                let score = port_pair_priority(*ok, *ik, oid, iid) + exact_bonus;
                if best_in.map(|b| score > b.0).unwrap_or(true) {
                    best_in = Some((score, ii));
                }
            }
        }
        if let Some((_, ii)) = best_in {
            used_in.insert(ii);
            aligned.push((oid.clone(), ins[ii].0.clone()));
        }
    }
    if !aligned.is_empty() {
        return aligned;
    }

    let mut best: Option<(i32, String, String)> = None;
    for (oid, ok) in &outs {
        for (iid, ik) in &ins {
            if !auto_wire_compatible(*ok, *ik) {
                continue;
            }
            if graph
                .wires
                .iter()
                .any(|w| w.to_node == right_id && w.to_port == *iid)
            {
                continue;
            }
            let exact_bonus = if ok == ik { 40 } else { 0 };
            let score = port_pair_priority(*ok, *ik, oid, iid) + exact_bonus;
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, oid.clone(), iid.clone()));
            }
        }
    }
    best.into_iter().map(|(_, o, i)| (o, i)).collect()
}

pub(super) fn find_left_splice_wire(
    graph: &GraphState,
    b_id: u32,
    b_type: &str,
    target_id: u32,
    target_type: &str,
    reg: &NodeRegistry,
) -> Option<(u32, u32, String, String, String, String)> {
    let b_ins = node_in_ports(b_type, reg);
    let b_outs = node_out_ports(b_type, reg);
    let target_ins = node_in_ports(target_type, reg);
    if b_ins.is_empty() || b_outs.is_empty() {
        return None;
    }
    let mut best: Option<(i32, u32, u32, String, String, String, String)> = None;
    for w in &graph.wires {
        if w.to_node != target_id || w.from_node == b_id {
            continue;
        }
        let target_in_kind = target_ins
            .iter()
            .find(|(id, _)| id == &w.to_port)
            .map(|(_, k)| *k)
            .unwrap_or(w.kind);
        let Some((in_score, b_in_id)) = b_ins
            .iter()
            .filter(|(_, bk)| auto_wire_compatible(w.kind, *bk))
            .map(|(bid, bk)| {
                (
                    port_pair_priority(w.kind, *bk, &w.from_port, bid),
                    bid.clone(),
                )
            })
            .max_by_key(|(s, _)| *s)
        else {
            continue;
        };
        let Some((out_score, b_out_id)) = b_outs
            .iter()
            .filter(|(_, bk)| auto_wire_compatible(*bk, target_in_kind))
            .map(|(bid, bk)| {
                (
                    port_pair_priority(*bk, target_in_kind, bid, &w.to_port),
                    bid.clone(),
                )
            })
            .max_by_key(|(s, _)| *s)
        else {
            continue;
        };
        if graph.would_cycle(w.from_node, b_id) || graph.would_cycle(b_id, target_id) {
            continue;
        }
        let total = in_score + out_score;
        if best.as_ref().map(|x| total > x.0).unwrap_or(true) {
            best = Some((
                total,
                w.id,
                w.from_node,
                w.from_port.clone(),
                b_in_id,
                b_out_id,
                w.to_port.clone(),
            ));
        }
    }
    best.map(|(_, wid, src, sp, bi, bo, dp)| (wid, src, sp, bi, bo, dp))
}

pub(super) fn find_right_splice_wire(
    graph: &GraphState,
    target_id: u32,
    b_id: u32,
    b_type: &str,
    reg: &NodeRegistry,
) -> Option<(u32, String, u32, String, String, String)> {
    let b_ins = node_in_ports(b_type, reg);
    let b_outs = node_out_ports(b_type, reg);
    if b_ins.is_empty() || b_outs.is_empty() {
        return None;
    }
    let out_wires: Vec<&GraphWire> = graph
        .wires
        .iter()
        .filter(|w| w.from_node == target_id && w.to_node != b_id)
        .collect();
    if out_wires.len() != 1 {
        return None;
    }
    let w = out_wires[0];
    let dst_type = graph.node(w.to_node)?.node_type.as_str();
    let dst_ins = node_in_ports(dst_type, reg);
    let dst_in_kind = dst_ins
        .iter()
        .find(|(id, _)| id == &w.to_port)
        .map(|(_, k)| *k)
        .unwrap_or(w.kind);
    let b_in_id = b_ins
        .iter()
        .filter(|(_, bk)| auto_wire_compatible(w.kind, *bk))
        .max_by_key(|(bid, bk)| port_pair_priority(w.kind, *bk, &w.from_port, bid))
        .map(|(bid, _)| bid.clone())?;
    let b_out_id = b_outs
        .iter()
        .filter(|(_, bk)| auto_wire_compatible(*bk, dst_in_kind))
        .max_by_key(|(bid, bk)| port_pair_priority(*bk, dst_in_kind, bid, &w.to_port))
        .map(|(bid, _)| bid.clone())?;
    if graph.would_cycle(target_id, b_id) || graph.would_cycle(b_id, w.to_node) {
        return None;
    }
    Some((
        w.id,
        w.from_port.clone(),
        w.to_node,
        w.to_port.clone(),
        b_in_id,
        b_out_id,
    ))
}

pub(super) fn default_in_port(node_type: &str, reg: &NodeRegistry) -> Option<String> {
    let r = reg.get(node_type)?;
    r.spec
        .ports
        .inputs
        .first()
        .map(|p| p.id.clone())
        .or_else(|| {
            r.spec
                .ui
                .controls
                .iter()
                .find(|c| c.port)
                .map(|c| format!("arg:{}", c.field))
        })
}

pub(super) fn default_out_port(node_type: &str, reg: &NodeRegistry) -> Option<String> {
    let r = reg.get(node_type)?;
    r.spec.ports.outputs.first().map(|p| p.id.clone())
}

pub(super) fn cleanup_removed_node_refs(sess: &mut SessionData, removed: &[u32], replacement: Option<u32>) {
    if let Some(gid) = sess.graph.gate_node_id {
        if removed.contains(&gid) {
            sess.graph.gate_node_id = replacement;
        }
    }
    sess.graph.breakpoints.retain(|id| !removed.contains(id));
    sess.graph.dirty_nodes.retain(|id| !removed.contains(id));
}

pub(super) fn collect_risky_nodes_in_graph(graph: &GraphState, reg: &NodeRegistry, out: &mut Vec<String>) {
    let active_set = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let routed_set = graph.active_routed_nodes(reg);
    for n in &graph.nodes {
        if n.bypassed {
            continue;
        }
        if let Some(ref set) = active_set {
            if !set.contains(&n.id) {
                continue;
            }
        }
        if let Some(ref rset) = routed_set {
            if !rset.contains(&n.id) {
                continue;
            }
        }
        if crate::preview::is_node_risky(n, reg) {
            let name = reg
                .get(&n.node_type)
                .map(|r| r.spec.name.clone())
                .unwrap_or_else(|| n.node_type.clone());
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
}

pub(super) fn collect_risky_nodes_in_session(sess: &SessionData, reg: &NodeRegistry) -> Vec<String> {
    let mut risky = Vec::new();
    collect_risky_nodes_in_graph(&sess.graph, reg, &mut risky);
    for frame in &sess.subgrid_stack {
        collect_risky_nodes_in_graph(&frame.parent_graph, reg, &mut risky);
    }
    risky
}

#[allow(clippy::too_many_arguments)]
pub(super) fn rewire_port_insertion(
    graph: &mut GraphState,
    inserted_id: u32,
    _inserted_type: &str,
    target_node: u32,
    target_port: &str,
    target_side: PortSide,
    new_in: Option<String>,
    new_out: Option<String>,
    reg: &NodeRegistry,
    problems: &mut Vec<Diagnostic>,
) {
    match target_side {
        PortSide::Out => {
            if let (Some(ni), Some(no)) = (new_in.clone(), new_out) {
                if !can_connect_ports(graph, target_node, target_port, inserted_id, &ni, reg) {
                    return;
                }
                let existing: Vec<GraphWire> = graph
                    .wires
                    .iter()
                    .filter(|w| w.from_node == target_node && w.from_port == target_port)
                    .cloned()
                    .collect();
                graph
                    .wires
                    .retain(|w| !(w.from_node == target_node && w.from_port == target_port));
                add_wire_checked(graph, target_node, target_port, inserted_id, &ni, reg, problems);
                for ew in existing {
                    let prev_len = graph.wires.len();
                    add_wire_checked(graph, inserted_id, &no, ew.to_node, &ew.to_port, reg, problems);
                    if ew.role == WireRole::TriggerFail && graph.wires.len() > prev_len {
                        if let Some(last) = graph.wires.last_mut() {
                            if last.role == WireRole::TriggerOk {
                                last.role = WireRole::TriggerFail;
                            }
                        }
                    }
                }
            } else if let Some(ni) = new_in {
                add_wire_checked(graph, target_node, target_port, inserted_id, &ni, reg, problems);
            }
        }
        PortSide::In => {
            if let (Some(ni), Some(no)) = (new_in, new_out.clone()) {
                if !can_connect_ports(graph, inserted_id, &no, target_node, target_port, reg) {
                    return;
                }
                let existing: Vec<GraphWire> = graph
                    .wires
                    .iter()
                    .filter(|w| w.to_node == target_node && w.to_port == target_port)
                    .cloned()
                    .collect();
                graph
                    .wires
                    .retain(|w| !(w.to_node == target_node && w.to_port == target_port));
                for ew in existing {
                    let prev_len = graph.wires.len();
                    add_wire_checked(graph, ew.from_node, &ew.from_port, inserted_id, &ni, reg, problems);
                    if ew.role == WireRole::TriggerFail && graph.wires.len() > prev_len {
                        if let Some(last) = graph.wires.last_mut() {
                            if last.role == WireRole::TriggerOk {
                                last.role = WireRole::TriggerFail;
                            }
                        }
                    }
                }
                add_wire_checked(graph, inserted_id, &no, target_node, target_port, reg, problems);
            } else if let Some(no) = new_out {
                if !can_connect_ports(graph, inserted_id, &no, target_node, target_port, reg) {
                    return;
                }
                graph
                    .wires
                    .retain(|w| !(w.to_node == target_node && w.to_port == target_port));
                add_wire_checked(graph, inserted_id, &no, target_node, target_port, reg, problems);
            }
        }
    }
}

/// Validate that both nodes exist, both ports exist, and their `PortKind`s are compatible
/// BEFORE mutating the graph or deleting existing wires.
pub(super) fn can_connect_ports(
    graph: &GraphState,
    from_node: u32,
    from_port: &str,
    to_node: u32,
    to_port: &str,
    reg: &NodeRegistry,
) -> bool {
    let (Some(fn_node), Some(tn_node)) = (graph.node(from_node), graph.node(to_node)) else {
        return false;
    };
    let Some((_, out_kind)) = node_out_ports(&fn_node.node_type, reg)
        .into_iter()
        .find(|(id, _)| id == from_port)
    else {
        return false;
    };
    let Some((_, in_kind)) = node_in_ports(&tn_node.node_type, reg)
        .into_iter()
        .find(|(id, _)| id == to_port)
    else {
        return false;
    };
    port_kinds_compatible(out_kind, in_kind)
}

pub(super) fn add_wire_checked(
    graph: &mut GraphState,
    from_node: u32,
    from_port: &str,
    to_node: u32,
    to_port: &str,
    reg: &NodeRegistry,
    problems: &mut Vec<Diagnostic>,
) {
    if !can_connect_ports(graph, from_node, from_port, to_node, to_port, reg) {
        return;
    }
    if graph.wires.iter().any(|w| {
        w.from_node == from_node
            && w.from_port == from_port
            && w.to_node == to_node
            && w.to_port == to_port
    }) {
        return;
    }
    if graph.would_cycle(from_node, to_node) {
        problems.push(Diagnostic {
            severity: "error".into(),
            message: "Cycle refused".into(),
            node_id: Some(to_node),
            help: None,
        });
        return;
    }
    let (kind, role) = infer_wire_role(graph, from_node, from_port, to_node, to_port, reg);
    let wid = graph.alloc_wire_id();
    graph.wires.push(GraphWire {
        id: wid,
        from_node,
        from_port: from_port.to_string(),
        to_node,
        to_port: to_port.to_string(),
        kind,
        role,
    });
}

pub(super) fn infer_wire_role(
    graph: &GraphState,
    from_node: u32,
    from_port: &str,
    to_node: u32,
    to_port: &str,
    reg: &NodeRegistry,
) -> (PortKind, WireRole) {
    if from_port == "stderr" {
        return (PortKind::Stderr, WireRole::Stderr);
    }
    if let Some(fn_node) = graph.node(from_node) {
        if fn_node.node_type == "in" {
            if from_port == "args" {
                return (PortKind::Value, WireRole::Capture);
            }
            if from_port == "trigger" {
                return (PortKind::Trigger, WireRole::TriggerOk);
            }
        }
    }
    if let Some(tn) = graph.node(to_node) {
        if tn.node_type == "out" {
            if to_port == "exit" {
                return (PortKind::Status, WireRole::TriggerOk);
            }
            return (PortKind::Stream, WireRole::Pipe);
        }
        // Universal Tap adapts wire kind/role to whatever source port plugs into it!
        if tn.node_type == "tap" {
            if from_port == "status" {
                return (PortKind::Status, WireRole::TriggerOk);
            }
            if let Some(fn_node) = graph.node(from_node) {
                if let Some(r) = reg.get(&fn_node.node_type) {
                    if let Some(p) = r.spec.ports.outputs.iter().find(|p| p.id == from_port) {
                        return match p.kind {
                            PortKind::Value => (PortKind::Value, WireRole::Capture),
                            PortKind::List => (PortKind::List, WireRole::List),
                            PortKind::Status | PortKind::Trigger => {
                                (PortKind::Status, WireRole::TriggerOk)
                            }
                            PortKind::Stderr => (PortKind::Stderr, WireRole::Stderr),
                            _ => (PortKind::Stream, WireRole::Pipe),
                        };
                    }
                }
            }
            return (PortKind::Stream, WireRole::Pipe);
        }
        match reg.input_port_mode(&tn.node_type, to_port) {
            PortMode::Arg | PortMode::Int => return (PortKind::Value, WireRole::Capture),
            PortMode::EachLine => return (PortKind::List, WireRole::List),
            PortMode::Trigger => return (PortKind::Status, WireRole::TriggerOk),
            PortMode::Stdin => {}
        }
    }
    if from_port == "status" || to_port == "trigger" {
        return (PortKind::Status, WireRole::TriggerOk);
    }
    if to_port.starts_with("arg:") {
        return (PortKind::Value, WireRole::Capture);
    }
    (PortKind::Stream, WireRole::Pipe)
}

pub(super) fn bridge_and_detach_node(graph: &mut GraphState, nid: u32, reg: &NodeRegistry) {
    let is_tap = graph.node(nid).map(|n| n.node_type == "tap").unwrap_or(false);
    let in_stream = graph
        .wires
        .iter()
        .find(|w| w.to_node == nid && (is_tap || matches!(w.role, WireRole::Pipe | WireRole::Stderr)))
        .cloned();
    let out_streams: Vec<GraphWire> = graph
        .wires
        .iter()
        .filter(|w| w.from_node == nid && (is_tap || matches!(w.role, WireRole::Pipe | WireRole::Stderr)))
        .cloned()
        .collect();
    graph
        .wires
        .retain(|w| w.from_node != nid && w.to_node != nid);
    if let Some(iw) = in_stream {
        for ow in out_streams {
            let dup = graph.wires.iter().any(|w| {
                w.from_node == iw.from_node
                    && w.from_port == iw.from_port
                    && w.to_node == ow.to_node
                    && w.to_port == ow.to_port
            });
            if !dup
                && can_connect_ports(graph, iw.from_node, &iw.from_port, ow.to_node, &ow.to_port, reg)
                && !graph.would_cycle(iw.from_node, ow.to_node)
            {
                let (kind, mut role) =
                    infer_wire_role(graph, iw.from_node, &iw.from_port, ow.to_node, &ow.to_port, reg);
                if (iw.role == WireRole::TriggerFail || ow.role == WireRole::TriggerFail)
                    && role == WireRole::TriggerOk
                {
                    role = WireRole::TriggerFail;
                }
                let wid = graph.alloc_wire_id();
                graph.wires.push(GraphWire {
                    id: wid,
                    from_node: iw.from_node,
                    from_port: iw.from_port.clone(),
                    to_node: ow.to_node,
                    to_port: ow.to_port,
                    kind,
                    role,
                });
            }
        }
    }
}

