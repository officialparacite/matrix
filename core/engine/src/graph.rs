//! Command-Anatomy graph state, cycle validation, and deterministic bash emitter.
//!
//! Enforces:
//!   - Law 1 (`Code -> Graph -> Code`): untouched source emits byte-for-byte; local edits
//!     patch only the touched byte span `[start, end)`.
//!   - Law 2 (`Graph -> Code -> Graph`): pipelines (`|`), scalar arg captures (`"$(...)"` /
//!     `_vN=$(...)`), triggers (`&&`/`||`), `For each`, and deterministic subshell stream
//!     fan-out (`( _m1=$(mktemp); trap 'rm -f "$_m1"' EXIT; ... )`) all round-trip cleanly.
use crate::nodes::NodeRegistry;
use crate::preview::is_safe_pure_bash;
use crate::protocol::{NodeEffect, PortKind, PortMode, WireRole};
use crate::quoting::is_valid_ident;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub node_type: String,
    pub gx: i32,
    pub gy: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gw: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh: Option<i32>,
    #[serde(default)]
    pub fields: HashMap<String, Value>,
    #[serde(default)]
    pub span: Option<(usize, usize)>,
    #[serde(default)]
    pub bypassed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphWire {
    pub id: u32,
    pub from_node: u32,
    pub from_port: String,
    pub to_node: u32,
    pub to_port: String,
    pub kind: PortKind,
    pub role: WireRole,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GraphState {
    pub next_node_id: u32,
    pub next_wire_id: u32,
    pub nodes: Vec<GraphNode>,
    pub wires: Vec<GraphWire>,
    /// Original untouched bash text (for Law 1 byte-for-byte preservation & local span patches).
    #[serde(default)]
    pub original_source: Option<String>,
    /// True once any topological edit occurred (regenerate cleanly from graph).
    #[serde(default)]
    pub dirty_topology: bool,
    /// Nodes whose fields were edited locally (eligible for byte-span patch if `!dirty_topology`).
    #[serde(default)]
    pub dirty_nodes: Vec<u32>,
    /// Optional Soloed node ID (`s`): previews/runs only the ancestor subgraph up to this node.
    #[serde(default)]
    pub solo_node_id: Option<u32>,
}

impl GraphState {
    pub fn new() -> Self {
        Self {
            next_node_id: 1,
            next_wire_id: 1,
            nodes: Vec::new(),
            wires: Vec::new(),
            original_source: None,
            dirty_topology: false,
            dirty_nodes: Vec::new(),
            solo_node_id: None,
        }
    }

    /// Return the node IDs in the ancestor subgraph feeding `target_id` (inclusive).
    pub fn ancestors_of(&self, target_id: u32) -> HashSet<u32> {
        let mut set = HashSet::new();
        let mut q = VecDeque::new();
        if self.node(target_id).is_some() {
            set.insert(target_id);
            q.push_back(target_id);
        }
        while let Some(cur) = q.pop_front() {
            for w in &self.wires {
                if w.to_node == cur && set.insert(w.from_node) {
                    q.push_back(w.from_node);
                }
            }
        }
        set
    }

    /// Emit clean standalone Bash for ONLY the subgraph terminating at `target_id` (used for `Gate`).
    pub fn emit_bash_up_to(&self, target_id: u32, reg: &NodeRegistry) -> String {
        let mut keep = self.ancestors_of(target_id);
        if keep.is_empty() {
            return String::new();
        }
        // Always include `IN` (`start`) and locked `container` so inherited cwd/env & container source stay intact.
        for n in &self.nodes {
            if matches!(n.node_type.as_str(), "start" | "container") {
                keep.insert(n.id);
            }
        }
        let sub = GraphState {
            next_node_id: self.next_node_id,
            next_wire_id: self.next_wire_id,
            nodes: self.nodes.iter().filter(|n| keep.contains(&n.id)).cloned().collect(),
            wires: self
                .wires
                .iter()
                .filter(|w| keep.contains(&w.from_node) && keep.contains(&w.to_node))
                .cloned()
                .collect(),
            original_source: None,
            dirty_topology: true,
            dirty_nodes: Vec::new(),
            solo_node_id: None,
        };
        sub.emit_bash(reg)
    }

    pub fn alloc_node_id(&mut self) -> u32 {
        let id = self.next_node_id.max(1);
        self.next_node_id = id + 1;
        id
    }

    pub fn alloc_wire_id(&mut self) -> u32 {
        let id = self.next_wire_id.max(1);
        self.next_wire_id = id + 1;
        id
    }

    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut GraphNode> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// True if adding a directed edge `from_node -> to_node` would create a cycle.
    pub fn would_cycle(&self, from_node: u32, to_node: u32) -> bool {
        if from_node == to_node {
            return true;
        }
        // BFS from `to_node` following existing outgoing edges; if we reach `from_node`, it's a cycle.
        let mut seen = HashSet::new();
        let mut q = VecDeque::new();
        seen.insert(to_node);
        q.push_back(to_node);
        while let Some(cur) = q.pop_front() {
            if cur == from_node {
                return true;
            }
            for w in &self.wires {
                if w.from_node == cur && seen.insert(w.to_node) {
                    q.push_back(w.to_node);
                }
            }
        }
        false
    }

    /// Pre-compute all forbidden `(from_node, to_node)` pairs for 0-lag UI reticle snapping.
    pub fn forbidden_pairs(&self) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for a in &self.nodes {
            for b in &self.nodes {
                if self.would_cycle(a.id, b.id) {
                    out.push((a.id, b.id));
                }
            }
        }
        out
    }

    /// True when `nid` is a terminal Scope (`probe`) tap with no downstream stream wire.
    pub fn is_leaf_probe(&self, nid: u32) -> bool {
        self.node(nid).map(|n| n.node_type == "probe").unwrap_or(false)
            && !self.wires.iter().any(|w| w.from_node == nid && w.role == WireRole::Pipe)
    }

    /// Bitwig Audio-Out routing rule:
    ///   - If the canvas has NO `out` node, returns `None` (all chains emit normally).
    ///   - If >= 1 `out` node exists, returns `Some(routed)` containing every `out` node,
    ///     every non-bypassed side-effect sink, and all of their upstream ancestors.
    ///     Pure nodes outside `routed` remain live for preview/Tap, dim as `unrouted`,
    ///     and are omitted from emitted Bash so scratch experiments never pollute stdout!
    pub fn active_routed_nodes(&self, reg: &NodeRegistry) -> Option<HashSet<u32>> {
        if !self.nodes.iter().any(|n| n.node_type == "out") {
            return None;
        }
        let mut routed = HashSet::new();
        for n in &self.nodes {
            let is_sink = if n.node_type == "out" {
                true
            } else if n.bypassed || matches!(n.node_type.as_str(), "start" | "container" | "probe") {
                false
            } else {
                let eff = reg
                    .get(&n.node_type)
                    .map(|r| r.spec.effect)
                    .unwrap_or(NodeEffect::Unknown);
                match eff {
                    NodeEffect::Changes | NodeEffect::Interactive => true,
                    NodeEffect::Unknown => {
                        let pure_ov = (n.node_type == "script" || n.node_type == "block")
                            && n.fields
                                .get("pure_override")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                        if pure_ov {
                            false
                        } else {
                            let cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
                            !is_safe_pure_bash(&cmd)
                        }
                    }
                    _ => false,
                }
            };
            if is_sink {
                routed.extend(self.ancestors_of(n.id));
            }
        }
        Some(routed)
    }

    /// Number of outgoing stream wires from `(node_id, port)` (ignoring transparent leaf Scope taps).
    pub fn out_stream_degree(&self, node_id: u32, port: &str) -> usize {
        self.wires
            .iter()
            .filter(|w| {
                w.from_node == node_id
                    && w.from_port == port
                    && w.role == WireRole::Pipe
                    && !self.is_leaf_probe(w.to_node)
            })
            .count()
    }

    /// Emit clean, deterministic bash from the current graph.
    pub fn emit_bash(&self, reg: &NodeRegistry) -> String {
        // Law 1: untouched file/command stays byte-for-byte identical!
        if !self.dirty_topology {
            if let Some(orig) = &self.original_source {
                if self.dirty_nodes.is_empty() {
                    return orig.clone();
                }
                // Local-only byte-span patching when every dirty node has a valid non-overlapping span
                if let Some(patched) = self.try_patch_local_spans(orig, reg) {
                    return patched;
                }
            }
        }
        if self.nodes.is_empty() {
            return String::new();
        }
        let mut emitter = BashEmitter {
            graph: self,
            reg,
            temp_idx: 0,
            var_idx: 0,
            consumed: HashSet::new(),
            var_names: HashMap::new(),
            prefix_stmts: Vec::new(),
            func_defs: Vec::new(),
            emitted_funcs: HashSet::new(),
        };
        emitter.emit_all()
    }

    fn try_patch_local_spans(&self, orig: &str, reg: &NodeRegistry) -> Option<String> {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for &nid in &self.dirty_nodes {
            let n = self.node(nid)?;
            let (s, e) = n.span?;
            if s > e || e > orig.len() || !orig.is_char_boundary(s) || !orig.is_char_boundary(e) {
                return None;
            }
            // If this node has wired arg inputs, let full graph emission handle it cleanly
            if self.wires.iter().any(|w| w.to_node == nid && w.role == WireRole::Capture) {
                return None;
            }
            let rendered = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
            edits.push((s, e, rendered));
        }
        // Sort descending by start offset and verify non-overlapping
        edits.sort_by(|a, b| b.0.cmp(&a.0));
        for pair in edits.windows(2) {
            if pair[0].0 < pair[1].1 {
                return None;
            }
        }
        let mut out = orig.to_string();
        for (s, e, rep) in edits {
            out.replace_range(s..e, &rep);
        }
        Some(out)
    }
}

struct BashEmitter<'a> {
    graph: &'a GraphState,
    reg: &'a NodeRegistry,
    temp_idx: usize,
    var_idx: usize,
    consumed: HashSet<u32>,
    var_names: HashMap<u32, String>,
    prefix_stmts: Vec<String>,
    func_defs: Vec<String>,
    emitted_funcs: HashSet<String>,
}

impl<'a> BashEmitter<'a> {
    fn ensure_hoisted_var(&mut self, nid: u32, visiting: &mut HashSet<u32>) -> Option<String> {
        if let Some(existing) = self.var_names.get(&nid) {
            return Some(existing.clone());
        }
        if !visiting.insert(nid) {
            return None;
        }
        let n = self.graph.node(nid)?;
        if n.node_type != "set-var" {
            return None;
        }
        // Hoist any upstream `set-var` feeding this `set-var` first (preserves topological order!)
        let up_caps: Vec<u32> = self
            .graph
            .wires
            .iter()
            .filter(|w| w.to_node == nid && w.role == WireRole::Capture)
            .map(|w| w.from_node)
            .collect();
        for uid in up_caps {
            self.ensure_hoisted_var(uid, visiting);
        }
        let raw_name = n
            .fields
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("VAR")
            .trim();
        let vname = if is_valid_ident(raw_name) {
            raw_name.to_string()
        } else {
            "VAR".to_string()
        };
        let assign = self.render_single_node(nid);
        self.prefix_stmts.push(assign);
        self.var_names.insert(nid, vname.clone());
        let also_pipes = self
            .graph
            .wires
            .iter()
            .any(|w| w.from_node == nid && matches!(w.role, WireRole::Pipe | WireRole::List));
        if !also_pipes {
            self.consumed.insert(nid);
        }
        Some(vname)
    }

    fn emit_all(&mut self) -> String {
        // Bitwig Audio-Out pruning: when >= 1 `Out` node exists on canvas, omit unrouted pure nodes
        // so scratchpad experiments stay live in preview/Tap without polluting container stdout!
        let routed = self.graph.active_routed_nodes(self.reg);
        if let Some(ref keep) = routed {
            for n in &self.graph.nodes {
                if !keep.contains(&n.id) {
                    self.consumed.insert(n.id);
                }
            }
        }

        // 1. Find any producer whose output feeds Capture (`arg`/`int`) wires:
        //    - `set-var` nodes with >=1 Capture wire hoist cleanly as `VAR=...` (never `"$(VAR=...)"`!)
        //    - Command streams with >=2 Capture wires hoist once as `_vN=$(...)` so they never execute twice!
        let mut capture_fanout: HashMap<u32, usize> = HashMap::new();
        for w in &self.graph.wires {
            if w.role == WireRole::Capture
                && !self.consumed.contains(&w.from_node)
                && !self.consumed.contains(&w.to_node)
            {
                *capture_fanout.entry(w.from_node).or_insert(0) += 1;
            }
        }
        let mut ordered_nodes: Vec<&GraphNode> = self.graph.nodes.iter().collect();
        ordered_nodes.sort_by_key(|n| (n.gy, n.gx, n.id));

        for n in &ordered_nodes {
            if self.consumed.contains(&n.id) {
                continue;
            }
            let cap_deg = capture_fanout.get(&n.id).copied().unwrap_or(0);
            if cap_deg >= 1 && n.node_type == "set-var" {
                self.ensure_hoisted_var(n.id, &mut HashSet::new());
            }
        }
        for n in &ordered_nodes {
            if self.consumed.contains(&n.id) {
                continue;
            }
            let cap_deg = capture_fanout.get(&n.id).copied().unwrap_or(0);
            if cap_deg >= 2
                && !matches!(n.node_type.as_str(), "set-var" | "start" | "container" | "out")
                && !self.var_names.contains_key(&n.id)
            {
                let root = self.chain_root(n.id);
                let expr = self.emit_chain_until(root, Some(n.id), None);
                self.var_idx += 1;
                let vname = format!("_v{}", self.var_idx);
                self.prefix_stmts.push(format!("{vname}=$({expr})"));
                self.var_names.insert(n.id, vname);
            }
        }

        // 2. Identify nodes owned inline by a single Capture wire OR owned as inputs to a Logic gate (`&&` / `||`)
        let mut owned_inline: HashSet<u32> = HashSet::new();
        for n in &ordered_nodes {
            if self.consumed.contains(&n.id) {
                continue;
            }
            let outs: Vec<&GraphWire> = self
                .graph
                .wires
                .iter()
                .filter(|w| w.from_node == n.id && !self.consumed.contains(&w.to_node))
                .collect();
            if outs.len() == 1 && outs[0].role == WireRole::Capture && n.node_type != "set-var" {
                owned_inline.insert(n.id);
            }
            if !outs.is_empty()
                && outs.iter().all(|w| {
                    self.graph
                        .node(w.to_node)
                        .map(|tn| tn.node_type == "and-then" || tn.node_type == "or-else")
                        .unwrap_or(false)
                })
            {
                // Mark the whole upstream chain leading into this Logic gate as owned by the gate
                let mut cur = n.id;
                let mut guard = HashSet::new();
                while guard.insert(cur) {
                    owned_inline.insert(cur);
                    if let Some(pw) = self.graph.wires.iter().find(|w| w.to_node == cur && w.role == WireRole::Pipe) {
                        cur = pw.from_node;
                    } else {
                        break;
                    }
                }
            }
        }

        let mut stmts = std::mem::take(&mut self.prefix_stmts);

        // 3. When explicit `Out` sink(s) exist, emit each `Out` top-to-bottom by Y position!
        let mut out_nodes: Vec<&GraphNode> = ordered_nodes
            .iter()
            .copied()
            .filter(|n| n.node_type == "out" && !self.consumed.contains(&n.id))
            .collect();
        out_nodes.sort_by_key(|n| (n.gy, n.gx, n.id));
        for out_n in &out_nodes {
            self.consumed.insert(out_n.id);
            let mut in_wires: Vec<&GraphWire> = self
                .graph
                .wires
                .iter()
                .filter(|w| w.to_node == out_n.id)
                .collect();
            // Order ports cleanly: stdout first, then stderr (>&2), then exit
            in_wires.sort_by_key(|w| {
                let rank = match w.to_port.as_str() {
                    "stdout" | "in" => 0,
                    "stderr" => 1,
                    "exit" => 2,
                    _ => 3,
                };
                (rank, w.id)
            });
            for iw in in_wires {
                if self.consumed.contains(&iw.from_node) {
                    continue;
                }
                let root = self.chain_root(iw.from_node);
                if self.consumed.contains(&root) {
                    continue;
                }
                let anc = self.graph.ancestors_of(iw.from_node);
                let has_fanout = anc
                    .iter()
                    .any(|&aid| self.graph.out_stream_degree(aid, "out") >= 2 || self.graph.out_stream_degree(aid, "stdin") >= 2);
                let mut s = if has_fanout {
                    self.emit_chain_from(root, None)
                } else {
                    self.emit_chain_until(root, Some(iw.from_node), None)
                };
                if s.is_empty() {
                    continue;
                }
                if iw.to_port == "stderr" && !s.ends_with(">&2") {
                    s = format!("{s} >&2");
                }
                stmts.push(s);
            }
        }

        // 4. Emit any remaining routed roots (e.g. side-effect sinks or graphs without `Out`)
        for n in &ordered_nodes {
            if self.consumed.contains(&n.id)
                || owned_inline.contains(&n.id)
                || matches!(n.node_type.as_str(), "start" | "container" | "out")
            {
                continue;
            }
            let is_logic = n.node_type == "and-then" || n.node_type == "or-else";
            let has_in_flow = !is_logic
                && self.graph.wires.iter().any(|w| {
                    w.to_node == n.id
                        && !self
                            .graph
                            .node(w.from_node)
                            .map(|fn_node| matches!(fn_node.node_type.as_str(), "start" | "container"))
                            .unwrap_or(false)
                        && matches!(w.role, WireRole::Pipe | WireRole::TriggerOk | WireRole::TriggerFail | WireRole::List)
                });
            if !has_in_flow {
                let s = self.emit_chain_from(n.id, None);
                if !s.is_empty() {
                    stmts.push(s);
                }
            }
        }
        // Fallback: emit any remaining non-bookend routed nodes deterministically
        for n in &ordered_nodes {
            if !self.consumed.contains(&n.id) && !matches!(n.node_type.as_str(), "start" | "container" | "out") {
                let s = self.emit_chain_from(n.id, None);
                if !s.is_empty() {
                    stmts.push(s);
                }
            }
        }
        if !self.func_defs.is_empty() {
            let mut full = std::mem::take(&mut self.func_defs);
            full.extend(stmts);
            return full.join("\n");
        }
        stmts.join("\n")
    }

    fn chain_root(&self, mut nid: u32) -> u32 {
        let mut seen = HashSet::new();
        while seen.insert(nid) {
            if let Some(w) = self
                .graph
                .wires
                .iter()
                .find(|w| w.to_node == nid && w.role == WireRole::Pipe)
            {
                nid = w.from_node;
            } else {
                break;
            }
        }
        nid
    }

    fn render_single_node(&mut self, nid: u32) -> String {
        let Some(n) = self.graph.node(nid) else {
            return "true".to_string();
        };
        if n.node_type == "and-then" || n.node_type == "or-else" {
            let op = if n.node_type == "and-then" { "&&" } else { "||" };
            let second_port = if n.node_type == "and-then" { "then" } else { "else" };
            let first_w = self
                .graph
                .wires
                .iter()
                .find(|w| w.to_node == nid && w.to_port == "first")
                .cloned();
            let second_w = self
                .graph
                .wires
                .iter()
                .find(|w| w.to_node == nid && w.to_port == second_port)
                .cloned();
            let lhs = first_w
                .map(|w| {
                    let root = self.chain_root(w.from_node);
                    self.emit_chain_until(root, Some(w.from_node), None)
                })
                .unwrap_or_default();
            let rhs = second_w
                .map(|w| {
                    let root = self.chain_root(w.from_node);
                    self.emit_chain_until(root, Some(w.from_node), None)
                })
                .unwrap_or_default();
            let expr = match (lhs.is_empty(), rhs.is_empty()) {
                (false, false) => format!("{lhs} {op} {rhs}"),
                (false, true) => lhs,
                (true, false) => rhs,
                (true, true) => "true".to_string(),
            };
            let has_pipe_out = self
                .graph
                .wires
                .iter()
                .any(|w| w.from_node == nid && w.role == WireRole::Pipe);
            return if has_pipe_out && expr.contains(op) {
                format!("{{ {expr}; }}")
            } else {
                expr
            };
        }
        let mut wired_args: HashMap<String, String> = HashMap::new();
        let cap_wires: Vec<GraphWire> = self
            .graph
            .wires
            .iter()
            .filter(|w| w.to_node == nid && w.role == WireRole::Capture)
            .cloned()
            .collect();
        let is_arith = self.reg.is_arithmetic_node(&n.node_type);
        for cw in cap_wires {
            let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
            let mode = self.reg.input_port_mode(&n.node_type, &cw.to_port);
            let from_is_start = self
                .graph
                .node(cw.from_node)
                .map(|sn| sn.node_type == "start")
                .unwrap_or(false);
            let expr = if from_is_start {
                if cw.from_port == "args" {
                    "\"$@\"".to_string()
                } else {
                    "\"$(cat)\"".to_string()
                }
            } else if let Some(vname) = self.var_names.get(&cw.from_node).cloned() {
                match (mode, is_arith) {
                    (PortMode::Int, true) => format!("${{{vname}:-0}}"),
                    (PortMode::Int, false) => format!("\"$(( ${{{vname}:-0}} ))\""),
                    _ => format!("\"${vname}\""),
                }
            } else {
                let root = self.chain_root(cw.from_node);
                let inner = self.emit_chain_until(root, Some(cw.from_node), None);
                match (mode, is_arith) {
                    (PortMode::Int, true) => format!("$({inner})"),
                    (PortMode::Int, false) => format!("\"$(( $({inner}) ))\""),
                    _ => format!("\"$({inner})\""),
                }
            };
            wired_args.insert(field, expr);
        }
        if let Some((fn_name, fn_def)) = self.reg.script_func_def(&n.node_type) {
            if self.emitted_funcs.insert(fn_name) {
                self.func_defs.push(fn_def);
            }
            return self.reg.render_bash_with_mode(&n.node_type, &n.fields, &wired_args, true);
        }
        self.reg.render_bash(&n.node_type, &n.fields, &wired_args)
    }

    fn emit_chain_until(&mut self, start_id: u32, stop_at: Option<u32>, stdin_redir: Option<&str>) -> String {
        let mut parts = Vec::new();
        let mut cur = start_id;
        let mut first = true;
        loop {
            self.consumed.insert(cur);
            let skip_stage = self
                .graph
                .node(cur)
                .map(|n| matches!(n.node_type.as_str(), "probe" | "start" | "container" | "out") || n.bypassed)
                .unwrap_or(false);
            if !skip_stage {
                let mut cmd = self.render_single_node(cur);
                if first {
                    if let Some(in_var) = stdin_redir {
                        cmd = attach_stdin_redir(&cmd, in_var);
                    }
                    first = false;
                }
                parts.push(cmd);
            }
            if stop_at == Some(cur) {
                break;
            }
            let pipe_outs: Vec<GraphWire> = self
                .graph
                .wires
                .iter()
                .filter(|w| {
                    w.from_node == cur
                        && w.role == WireRole::Pipe
                        && !self.graph.is_leaf_probe(w.to_node)
                })
                .cloned()
                .collect();
            if pipe_outs.len() == 1 {
                cur = pipe_outs[0].to_node;
            } else if pipe_outs.len() > 1 {
                if let Some(target) = stop_at {
                    let anc = self.graph.ancestors_of(target);
                    if let Some(next_w) = pipe_outs
                        .iter()
                        .find(|w| w.to_node == target || anc.contains(&w.to_node))
                    {
                        cur = next_w.to_node;
                        continue;
                    }
                }
                break;
            } else {
                break;
            }
        }
        parts.join(" | ")
    }

    fn emit_chain_from(&mut self, start_id: u32, stdin_redir: Option<&str>) -> String {
        let mut pipe_parts: Vec<String> = Vec::new();
        let mut cur = start_id;
        let mut first = true;

        loop {
            if self.consumed.contains(&cur) {
                break;
            }
            self.consumed.insert(cur);
            // Transparent zero-overhead Scope (`probe`), I/O bookend (`start`/`out`), OR bypassed module
            let skip_stage = self
                .graph
                .node(cur)
                .map(|n| matches!(n.node_type.as_str(), "probe" | "start" | "container" | "out") || n.bypassed)
                .unwrap_or(false);
            if !skip_stage {
                let is_write_file = self
                    .graph
                    .node(cur)
                    .map(|n| n.node_type == "write-file")
                    .unwrap_or(false);
                if is_write_file && stdin_redir.is_some() {
                    // Fan-out branch into `write-file`: `cat < "$_m1" > out.txt`
                    let (op, file_expr) = self.write_file_redir(cur);
                    let in_var = stdin_redir.unwrap();
                    pipe_parts.push(format!("cat < \"${in_var}\" {op} {file_expr}"));
                    first = false;
                } else {
                    let mut cmd = self.render_single_node(cur);
                    // Implicit auto-adapter: value (`set-var`) -> stream/list pipe emits `printf '%s\n' "$VAR"`!
                    let pipes_into_stream = self
                        .graph
                        .wires
                        .iter()
                        .any(|w| w.from_node == cur && matches!(w.role, WireRole::Pipe | WireRole::List));
                    if pipes_into_stream
                        && self.graph.node(cur).map(|n| n.node_type == "set-var").unwrap_or(false)
                    {
                        let vname = self
                            .var_names
                            .get(&cur)
                            .cloned()
                            .unwrap_or_else(|| {
                                self.graph
                                    .node(cur)
                                    .and_then(|n| n.fields.get("name"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("VAR")
                                    .to_string()
                            });
                        if self.var_names.contains_key(&cur) {
                            // Already hoisted above in `prefix_stmts` -> emit clean `printf` without duplicating assignment!
                            cmd = format!("printf '%s\\n' \"${vname}\"");
                        } else {
                            cmd = format!("{{ {cmd}; printf '%s\\n' \"${vname}\"; }}");
                        }
                    }
                    if first {
                        if let Some(in_var) = stdin_redir {
                            cmd = attach_stdin_redir(&cmd, in_var);
                        }
                        first = false;
                    }
                    pipe_parts.push(cmd);
                }
            }

            let mut pipe_outs: Vec<GraphWire> = Vec::new();
            for w in self.graph.wires.iter().filter(|w| w.from_node == cur && w.role == WireRole::Pipe) {
                if self.graph.is_leaf_probe(w.to_node) {
                    self.consumed.insert(w.to_node);
                } else {
                    pipe_outs.push(w.clone());
                }
            }
            pipe_outs.sort_by_key(|w| {
                self.graph
                    .node(w.to_node)
                    .map(|n| (n.gy, n.gx, n.id))
                    .unwrap_or((0, 0, w.to_node))
            });

            if pipe_outs.len() == 1 {
                let next_id = pipe_outs[0].to_node;
                if let Some(nn) = self.graph.node(next_id) {
                    if nn.node_type == "out" {
                        self.consumed.insert(next_id);
                        if pipe_outs[0].to_port == "stderr" && !pipe_parts.is_empty() {
                            if let Some(last) = pipe_parts.last_mut() {
                                *last = format!("{last} >&2");
                            }
                        }
                        cur = next_id;
                        break;
                    }
                    if nn.node_type == "write-file" && !nn.bypassed && !pipe_parts.is_empty() {
                        // True Unix redirection: `cmd1 | cmd2 > out.txt` (or `>> out.txt`)!
                        self.consumed.insert(next_id);
                        let (op, file_expr) = self.write_file_redir(next_id);
                        if let Some(last) = pipe_parts.last_mut() {
                            *last = format!("{last} {op} {file_expr}");
                        }
                        cur = next_id;
                        break;
                    }
                }
                cur = next_id;
                continue;
            }

            if pipe_outs.len() >= 2 && !pipe_parts.is_empty() {
                // Deterministic stream fan-out: scoped subshell with temp file + EXIT trap!
                self.temp_idx += 1;
                let tvar = format!("_m{}", self.temp_idx);
                let prod = pipe_parts.join(" | ");
                let mut sub_stmts = vec![
                    format!("{tvar}=$(mktemp)"),
                    format!("trap 'rm -f \"${tvar}\"' EXIT"),
                    format!("{prod} > \"${tvar}\""),
                ];
                for br in pipe_outs {
                    let br_cmd = self.emit_chain_from(br.to_node, Some(&tvar));
                    if !br_cmd.is_empty() {
                        sub_stmts.push(br_cmd);
                    }
                }
                return format!("( {} )", sub_stmts.join("; "));
            }
            break;
        }

        let mut stmt = pipe_parts.join(" | ");

        // Follow outgoing `each_line` (WireRole::List) wires from tail node `cur`
        let list_outs: Vec<GraphWire> = self
            .graph
            .wires
            .iter()
            .filter(|w| {
                w.from_node == cur
                    && w.role == WireRole::List
                    && !self.graph.node(w.to_node).map(|n| n.node_type == "probe").unwrap_or(false)
            })
            .cloned()
            .collect();
        for lw in list_outs {
            if self.consumed.contains(&lw.to_node) {
                continue;
            }
            let is_while = self
                .graph
                .node(lw.to_node)
                .map(|n| n.node_type == "while-lines")
                .unwrap_or(false);
            let rhs = self.emit_chain_from(lw.to_node, None);
            if !rhs.is_empty() {
                if is_while {
                    stmt = format!("{stmt} | {rhs}");
                } else {
                    stmt = format!("{stmt} | while IFS= read -r item; do {rhs}; done");
                }
            }
        }

        // Follow outgoing Trigger (`&&` / `||`) wires from the tail node `cur` (ignoring Scope taps)
        let mut triggers: Vec<GraphWire> = self
            .graph
            .wires
            .iter()
            .filter(|w| {
                w.from_node == cur
                    && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail)
                    && !self.graph.node(w.to_node).map(|n| n.node_type == "probe").unwrap_or(false)
            })
            .cloned()
            .collect();
        triggers.sort_by_key(|w| (w.role as u8, w.id));
        for tw in triggers {
            if self.consumed.contains(&tw.to_node) {
                continue;
            }
            let op = if tw.role == WireRole::TriggerOk { "&&" } else { "||" };
            let rhs = self.emit_chain_from(tw.to_node, None);
            if !rhs.is_empty() {
                stmt = format!("{stmt} {op} {rhs}");
            }
        }

        stmt
    }

    fn write_file_redir(&mut self, nid: u32) -> (&'static str, String) {
        let Some(n) = self.graph.node(nid) else {
            return (">", "out.txt".to_string());
        };
        let append = n.fields.get("append").and_then(|v| v.as_bool()).unwrap_or(false);
        let op = if append { ">>" } else { ">" };
        if let Some(cw) = self
            .graph
            .wires
            .iter()
            .find(|w| w.to_node == nid && w.role == WireRole::Capture && w.to_port == "arg:file")
            .cloned()
        {
            if let Some(vname) = self.var_names.get(&cw.from_node).cloned() {
                return (op, format!("\"${vname}\""));
            }
            let root = self.chain_root(cw.from_node);
            let inner = self.emit_chain_until(root, Some(cw.from_node), None);
            return (op, format!("\"$({inner})\""));
        }
        let raw = n.fields.get("file").and_then(|v| v.as_str()).unwrap_or("out.txt").trim();
        let file_expr = if raw.contains('$') {
            format!("\"{}\"", raw.replace('"', "\\\""))
        } else {
            crate::quoting::quote_arg(if raw.is_empty() { "out.txt" } else { raw })
        };
        (op, file_expr)
    }
}

/// Attach `< "$var"` cleanly: wrap multi-command pipelines in `{ ...; } < "$var"`
/// so stdin feeds the FIRST stage instead of only the last stage!
fn attach_stdin_redir(cmd: &str, in_var: &str) -> String {
    if cmd.contains('|') || cmd.contains(';') || cmd.contains("&&") || cmd.contains("||") {
        format!("{{ {cmd}; }} < \"${in_var}\"")
    } else {
        format!("{cmd} < \"${in_var}\"")
    }
}
