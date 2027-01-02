//! Command-Anatomy graph state, cycle validation, and deterministic bash emitter.
//!
//! Enforces:
//!   - Law 1 (`Code -> Graph -> Code`): untouched source emits byte-for-byte; local edits
//!     patch only the touched byte span `[start, end)`.
//!   - Law 2 (`Graph -> Code -> Graph`): pipelines (`|`), scalar arg captures (`"$(...)"` /
//!     `_vN=$(...)`), triggers (`&&`/`||`), and deterministic subshell stream fan-out
//!     (`( _m1=$(mktemp); trap 'rm -f "$_m1"' EXIT; ... )`) all round-trip cleanly.
use crate::nodes::NodeRegistry;
use crate::protocol::{PortKind, PortMode, WireRole};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alt_matches: Vec<String>,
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
    /// Optional Gated node ID (`s`): previews/runs only the ancestor subgraph up to this node.
    #[serde(default, alias = "solo_node_id")]
    pub gate_node_id: Option<u32>,
    /// Active step-debugger breakpoint node IDs (sorted & deduplicated).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breakpoints: Vec<u32>,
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
            gate_node_id: None,
            breakpoints: Vec::new(),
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
        // Always include `IN` (`in`) and locked `container` so inherited cwd/env & container source stay intact.
        for n in &self.nodes {
            if matches!(n.node_type.as_str(), "in" | "container") {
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
            gate_node_id: None,
            breakpoints: Vec::new(),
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

    /// True if adding a directed edge `from_node -> to_node` would create a cycle
    /// (optionally ignoring an existing wire being re-plugged).
    pub fn would_cycle_ignoring(&self, from_node: u32, to_node: u32, ignore_wire_id: Option<u32>) -> bool {
        if from_node == to_node {
            return true;
        }
        let mut seen = HashSet::new();
        let mut q = VecDeque::new();
        seen.insert(to_node);
        q.push_back(to_node);
        while let Some(cur) = q.pop_front() {
            if cur == from_node {
                return true;
            }
            for w in &self.wires {
                if Some(w.id) == ignore_wire_id {
                    continue;
                }
                if w.from_node == cur && seen.insert(w.to_node) {
                    q.push_back(w.to_node);
                }
            }
        }
        false
    }

    /// True if adding a directed edge `from_node -> to_node` would create a cycle.
    pub fn would_cycle(&self, from_node: u32, to_node: u32) -> bool {
        self.would_cycle_ignoring(from_node, to_node, None)
    }

    /// Pre-compute all forbidden `(from_node, to_node)` pairs in O(V*(V+E)) using a single
    /// adjacency map and one forward traversal per target node.
    pub fn forbidden_pairs(&self) -> Vec<(u32, u32)> {
        let n = self.nodes.len();
        if n == 0 {
            return Vec::new();
        }
        let id_to_idx: HashMap<u32, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, nd)| (nd.id, i))
            .collect();
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        for w in &self.wires {
            if let (Some(&fi), Some(&ti)) = (id_to_idx.get(&w.from_node), id_to_idx.get(&w.to_node)) {
                adj[fi].push(ti);
            }
        }
        let mut out = Vec::with_capacity(n * 2);
        let mut visited = vec![false; n];
        let mut stack = Vec::with_capacity(n);
        for bi in 0..n {
            visited.fill(false);
            stack.clear();
            visited[bi] = true;
            stack.push(bi);
            while let Some(cur) = stack.pop() {
                // Adding `cur -> bi` would close a cycle since `bi` reaches `cur`
                out.push((self.nodes[cur].id, self.nodes[bi].id));
                for &nx in &adj[cur] {
                    if !visited[nx] {
                        visited[nx] = true;
                        stack.push(nx);
                    }
                }
            }
        }
        out
    }

    /// Build a single-node verbatim `script` graph when bash cannot be parsed or is opened collapsed.
    pub fn from_raw_script(src: &str, reg: &NodeRegistry) -> Self {
        let mut g = Self::new();
        g.original_source = Some(src.to_string());
        let mut fields = reg.default_fields("script");
        fields.insert("code".into(), serde_json::Value::String(src.trim().to_string()));
        let nid = g.alloc_node_id();
        g.nodes.push(GraphNode {
            id: nid,
            node_type: "script".into(),
            gx: 2,
            gy: 2,
            fields,
            span: Some((0, src.len())),
            ..Default::default()
        });
        g
    }

    /// Return the index of the first node that is NOT transitively Capture-only (i.e., the pipeline entry node).
    pub fn first_pipeline_entry_idx(&self) -> usize {
        let mut capture_only: HashSet<u32> = HashSet::new();
        loop {
            let mut progressed = false;
            for cn in &self.nodes {
                if capture_only.contains(&cn.id) {
                    continue;
                }
                let mut has_out = false;
                let mut all_cap = true;
                for w in &self.wires {
                    if w.from_node == cn.id {
                        has_out = true;
                        if w.role != WireRole::Capture && !capture_only.contains(&w.to_node) {
                            all_cap = false;
                            break;
                        }
                    }
                }
                if has_out && all_cap {
                    capture_only.insert(cn.id);
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        self.nodes
            .iter()
            .position(|cn| !capture_only.contains(&cn.id))
            .unwrap_or(0)
    }

    /// True when `nid` is a terminal `Tap` (`tap`) with no downstream wires of any kind.
    pub fn is_leaf_tap(&self, nid: u32) -> bool {
        self.node(nid).map(|n| n.node_type == "tap").unwrap_or(false)
            && !self.wires.iter().any(|w| w.from_node == nid)
    }

    /// Audio-Out routing rule:
    ///   - If the canvas has NO `out` node, returns `None` (all chains emit normally).
    ///   - If >= 1 `out` node exists, returns `Some(routed)` containing every `out` node,
    ///     every non-bypassed side-effect sink, and all of their upstream ancestors in O(N + W).
    pub fn active_routed_nodes(&self, reg: &NodeRegistry) -> Option<HashSet<u32>> {
        if !self.nodes.iter().any(|n| n.node_type == "out") {
            return None;
        }
        let mut rev_adj: HashMap<u32, Vec<u32>> = HashMap::with_capacity(self.nodes.len());
        for w in &self.wires {
            rev_adj.entry(w.to_node).or_default().push(w.from_node);
        }
        let mut routed = HashSet::with_capacity(self.nodes.len());
        let mut queue = VecDeque::new();
        for n in &self.nodes {
            let is_sink = n.node_type == "out"
                || (!n.bypassed
                    && !matches!(n.node_type.as_str(), "in" | "container" | "tap")
                    && crate::preview::is_active_sink(n, reg));
            if is_sink && routed.insert(n.id) {
                queue.push_back(n.id);
            }
        }
        while let Some(cur) = queue.pop_front() {
            if let Some(parents) = rev_adj.get(&cur) {
                for &p in parents {
                    if routed.insert(p) {
                        queue.push_back(p);
                    }
                }
            }
        }
        Some(routed)
    }

    /// Total number of outgoing non-leaf-tap stream (`Pipe`) wires from `node_id` across any port name.
    pub fn out_pipe_degree(&self, node_id: u32) -> usize {
        self.wires
            .iter()
            .filter(|w| {
                w.from_node == node_id
                    && w.role == WireRole::Pipe
                    && !self.is_leaf_tap(w.to_node)
            })
            .count()
    }

    /// Emit clean, deterministic bash from the current graph.
    pub fn emit_bash(&self, reg: &NodeRegistry) -> String {
        if !self.dirty_topology {
            if let Some(orig) = &self.original_source {
                if self.dirty_nodes.is_empty() {
                    return orig.clone();
                }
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
            rc_names: HashMap::new(),
            prefix_stmts: Vec::new(),
            func_defs: Vec::new(),
            emitted_funcs: HashSet::new(),
        };
        emitter.emit_all()
    }

    fn try_patch_local_spans(&self, orig: &str, reg: &NodeRegistry) -> Option<String> {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut seen_ids: HashSet<u32> = HashSet::new();
        for &nid in &self.dirty_nodes {
            if !seen_ids.insert(nid) {
                continue;
            }
            let n = self.node(nid)?;
            if n.bypassed {
                return None;
            }
            let (s, e) = n.span?;
            if s > e || e > orig.len() || !orig.is_char_boundary(s) || !orig.is_char_boundary(e) {
                return None;
            }
            if self.wires.iter().any(|w| w.to_node == nid && w.role == WireRole::Capture) {
                return None;
            }
            // Custom multi-line `run.sh` scripts need top-level function hoisting, not inline span patching!
            if reg.script_func_def(&n.node_type).is_some() {
                return None;
            }
            let rendered = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
            // Do not splice compound/comment/newline edits directly into a wired pipeline/list!
            let is_wired = self.wires.iter().any(|w| w.from_node == nid || w.to_node == nid);
            if is_wired {
                let syn = scan_unquoted_syntax(&rendered);
                if syn.has_nl || syn.has_comment || syn.has_semi || syn.has_and_or {
                    return None;
                }
            }
            edits.push((s, e, rendered));
        }
        edits.sort_by_key(|a| std::cmp::Reverse(a.0));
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
    rc_names: HashMap<u32, String>,
    prefix_stmts: Vec<String>,
    func_defs: Vec<String>,
    emitted_funcs: HashSet<String>,
}

impl<'a> BashEmitter<'a> {
    fn emit_all(&mut self) -> String {
        let routed = self.graph.active_routed_nodes(self.reg);
        if let Some(ref keep) = routed {
            for n in &self.graph.nodes {
                if !keep.contains(&n.id) {
                    self.consumed.insert(n.id);
                }
            }
        }

        // 1. Command streams with >= 2 Capture (`arg`/`int`) wires — OR both Capture AND
        // another outgoing flow wire (Pipe/Stderr/Trigger/List) — hoist once as `_vN=$(...)`
        // so the producer is neither dropped nor executed twice.
        let mut capture_fanout: HashMap<u32, usize> = HashMap::new();
        let mut non_capture_out: HashMap<u32, usize> = HashMap::new();
        for w in &self.graph.wires {
            if self.consumed.contains(&w.from_node)
                || self.consumed.contains(&w.to_node)
                || self.graph.is_leaf_tap(w.to_node)
            {
                continue;
            }
            if w.role == WireRole::Capture {
                *capture_fanout.entry(w.from_node).or_insert(0) += 1;
            } else {
                *non_capture_out.entry(w.from_node).or_insert(0) += 1;
            }
        }
        // Sort hoist candidates in TOPOLOGICAL order (upstream producers before downstream consumers,
        // breaking ties by `(gy, gx, id)`) so hoisting B never prematurely consumes A!
        let mut ordered_nodes: Vec<&GraphNode> = self.graph.nodes.iter().collect();
        ordered_nodes.sort_by_key(|n| (n.gy, n.gx, n.id));
        let topo_hoist_ids = {
            let mut in_deg: HashMap<u32, usize> = HashMap::new();
            let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
            let mut pos_map: HashMap<u32, (i32, i32, u32)> = HashMap::new();
            for n in &self.graph.nodes {
                if !self.consumed.contains(&n.id) {
                    in_deg.insert(n.id, 0);
                    pos_map.insert(n.id, (n.gy, n.gx, n.id));
                }
            }
            for w in &self.graph.wires {
                if in_deg.contains_key(&w.from_node) && in_deg.contains_key(&w.to_node) {
                    adj.entry(w.from_node).or_default().push(w.to_node);
                    *in_deg.entry(w.to_node).or_insert(0) += 1;
                }
            }
            type TopoKey = (i32, i32, u32);
            let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(TopoKey, u32)>> =
                std::collections::BinaryHeap::new();
            for (&nid, &deg) in &in_deg {
                if deg == 0 {
                    heap.push(std::cmp::Reverse((pos_map[&nid], nid)));
                }
            }
            let mut order = Vec::with_capacity(in_deg.len());
            while let Some(std::cmp::Reverse((_, nid))) = heap.pop() {
                order.push(nid);
                if let Some(nexts) = adj.get(&nid) {
                    for &nx in nexts {
                        if let Some(d) = in_deg.get_mut(&nx) {
                            *d = d.saturating_sub(1);
                            if *d == 0 {
                                heap.push(std::cmp::Reverse((pos_map[&nx], nx)));
                            }
                        }
                    }
                }
            }
            order
        };

        // Pre-identify nodes that are part of an upstream Capture subgraph (e.g. `A -> B -> D(Cap)` + `A -> C`)
        // so shared fan-out producers feeding both a Capture consumer and a regular branch are hoisted as `_vN`!
        let mut feeds_capture: HashSet<u32> = HashSet::new();
        {
            let mut q: VecDeque<u32> = VecDeque::new();
            for w in &self.graph.wires {
                if w.role == WireRole::Capture
                    && !self.consumed.contains(&w.from_node)
                    && !self.consumed.contains(&w.to_node)
                    && feeds_capture.insert(w.from_node)
                {
                    q.push_back(w.from_node);
                }
            }
            while let Some(cid) = q.pop_front() {
                for w in &self.graph.wires {
                    if w.to_node == cid
                        && matches!(w.role, WireRole::Pipe | WireRole::Stderr)
                        && !self.consumed.contains(&w.from_node)
                        && feeds_capture.insert(w.from_node)
                    {
                        q.push_back(w.from_node);
                    }
                }
            }
        }

        for nid in topo_hoist_ids {
            if self.consumed.contains(&nid) {
                continue;
            }
            let Some(n) = self.graph.node(nid) else {
                continue;
            };
            let cap_deg = capture_fanout.get(&n.id).copied().unwrap_or(0);
            let other_deg = non_capture_out.get(&n.id).copied().unwrap_or(0);
            let shared_capture_fanout = other_deg >= 2 && feeds_capture.contains(&n.id);
            let hoist_mixed = (cap_deg >= 1 && other_deg >= 1) || shared_capture_fanout;
            if (cap_deg >= 2 || hoist_mixed)
                && !matches!(n.node_type.as_str(), "in" | "container" | "out")
                && !self.var_names.contains_key(&n.id)
            {
                let root = self.chain_root(n.id);
                let expr = self.emit_chain_until(root, Some(n.id), None);
                self.var_idx += 1;
                let vname = format!("_v{}", self.var_idx);
                let has_trigger_out = hoist_mixed
                    && self.graph.wires.iter().any(|w| {
                        w.from_node == n.id
                            && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail)
                            && !self.consumed.contains(&w.to_node)
                    });
                if has_trigger_out {
                    let rcname = format!("_rc{}", self.var_idx);
                    self.prefix_stmts.push(format!("{vname}=$({expr}); {rcname}=$?"));
                    self.rc_names.insert(n.id, rcname);
                } else {
                    self.prefix_stmts.push(format!("{vname}=$({expr})"));
                }
                self.var_names.insert(n.id, vname.clone());
                // If this producer also feeds downstream pipes/OUT, keep it available to emit `${_vN}`
                if hoist_mixed {
                    self.consumed.remove(&n.id);
                }
            }
        }

        // 2. Identify nodes (and their exclusive upstream chains) owned inline by a single Capture wire
        let mut owned_inline: HashSet<u32> = HashSet::new();
        let mut cap_queue: VecDeque<u32> = VecDeque::new();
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
            if outs.len() == 1 && outs[0].role == WireRole::Capture && owned_inline.insert(n.id) {
                cap_queue.push_back(n.id);
            }
        }
        while let Some(cid) = cap_queue.pop_front() {
            for w in &self.graph.wires {
                if w.to_node == cid
                    && matches!(w.role, WireRole::Pipe | WireRole::Stderr)
                    && !self.consumed.contains(&w.from_node)
                    && !owned_inline.contains(&w.from_node)
                {
                    let all_outs_owned = self
                        .graph
                        .wires
                        .iter()
                        .filter(|ow| ow.from_node == w.from_node && !self.consumed.contains(&ow.to_node))
                        .all(|ow| owned_inline.contains(&ow.to_node) || self.graph.is_leaf_tap(ow.to_node));
                    if all_outs_owned {
                        owned_inline.insert(w.from_node);
                        cap_queue.push_back(w.from_node);
                    }
                }
            }
        }

        let mut stmts = std::mem::take(&mut self.prefix_stmts);

        // 3. Emit explicit `OUT` sink(s) top-to-bottom by Y position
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
                let root = self.flow_root(iw.from_node);
                if self.consumed.contains(&root) {
                    continue;
                }
                let anc = self.graph.ancestors_of(iw.from_node);
                let has_fanout_or_flow = anc.iter().any(|&aid| {
                    self.routed_out_pipe_degree(aid) >= 2
                        || self.graph.wires.iter().any(|w| {
                            w.from_node == aid
                                && !self.consumed.contains(&w.to_node)
                                && matches!(
                                    w.role,
                                    WireRole::TriggerOk
                                        | WireRole::TriggerFail
                                        | WireRole::List
                                        | WireRole::Stderr
                                )
                        })
                });
                let mut s = if has_fanout_or_flow {
                    self.emit_chain_from(root, None)
                } else {
                    self.emit_chain_until(root, Some(iw.from_node), None)
                };
                if s.is_empty() {
                    continue;
                }
                // Route stdout -> stderr (`>&2`) or stderr -> stdout (`2>&1 >/dev/null`) cleanly;
                // `emit_chain_from` already applies `OUT` redirs directly onto the tail stage.
                if !has_fanout_or_flow {
                    if iw.to_port == "stderr" && iw.from_port != "stderr" {
                        s = attach_out_redir(&s, ">&2");
                    } else if iw.to_port == "stdout" && iw.from_port == "stderr" {
                        s = attach_out_redir(&s, "2>&1 >/dev/null");
                    }
                }
                stmts.push(s);
            }
        }

        // 4. Emit any remaining routed roots (side-effect sinks or graphs without `OUT`)
        for n in &ordered_nodes {
            if self.consumed.contains(&n.id)
                || owned_inline.contains(&n.id)
                || matches!(n.node_type.as_str(), "in" | "container" | "out")
            {
                continue;
            }
            let has_in_flow = self.graph.wires.iter().any(|w| {
                w.to_node == n.id
                    && !self
                        .graph
                        .node(w.from_node)
                        .map(|fn_node| matches!(fn_node.node_type.as_str(), "in" | "container"))
                        .unwrap_or(false)
                    && matches!(
                        w.role,
                        WireRole::Pipe
                            | WireRole::Stderr
                            | WireRole::TriggerOk
                            | WireRole::TriggerFail
                            | WireRole::List
                    )
            });
            if !has_in_flow {
                let s = self.emit_chain_from(n.id, None);
                if !s.is_empty() {
                    stmts.push(s);
                }
            }
        }
        for n in &ordered_nodes {
            if !self.consumed.contains(&n.id)
                && !matches!(n.node_type.as_str(), "in" | "container" | "out")
            {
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

    fn routed_out_pipe_degree(&self, node_id: u32) -> usize {
        self.graph
            .wires
            .iter()
            .filter(|w| {
                if w.from_node != node_id || w.role != WireRole::Pipe || self.graph.is_leaf_tap(w.to_node) {
                    return false;
                }
                let is_out = self
                    .graph
                    .node(w.to_node)
                    .map(|n| n.node_type == "out")
                    .unwrap_or(false);
                is_out || !self.consumed.contains(&w.to_node)
            })
            .count()
    }

    /// Resolve outgoing targets through any pass-through `tap` nodes (with cycle guard)
    /// so splicing `Tap` onto `List`/`TriggerOk`/`TriggerFail` wires preserves downstream emission.
    fn collect_downstream_through_taps(&mut self, from_id: u32, is_list: bool) -> Vec<(WireRole, u32)> {
        let mut out = Vec::new();
        let mut queue: VecDeque<(u32, Option<WireRole>)> = VecDeque::new();
        let mut visited: HashSet<u32> = HashSet::new();
        visited.insert(from_id);
        queue.push_back((from_id, None));

        while let Some((cur_id, inherited_role)) = queue.pop_front() {
            let mut matching: Vec<&GraphWire> = self
                .graph
                .wires
                .iter()
                .filter(|w| {
                    if w.from_node != cur_id || self.consumed.contains(&w.to_node) {
                        return false;
                    }
                    if let Some(_r) = inherited_role {
                        // Exiting a pass-through `tap`: follow Pipe/List/Trigger
                        if is_list {
                            matches!(w.role, WireRole::List | WireRole::Pipe)
                        } else {
                            matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail | WireRole::Pipe)
                        }
                    } else if is_list {
                        w.role == WireRole::List
                    } else {
                        matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail)
                    }
                })
                .collect();
            matching.sort_by_key(|w| (w.role as u8, w.id));
            for w in matching {
                let eff_role = inherited_role.unwrap_or(w.role);
                let is_tap = self
                    .graph
                    .node(w.to_node)
                    .map(|n| n.node_type == "tap")
                    .unwrap_or(false);
                if is_tap {
                    self.consumed.insert(w.to_node);
                    if !self.graph.is_leaf_tap(w.to_node) && visited.insert(w.to_node) {
                        queue.push_back((w.to_node, Some(eff_role)));
                    }
                } else {
                    out.push((eff_role, w.to_node));
                }
            }
        }
        out
    }

    fn chain_root(&self, mut nid: u32) -> u32 {
        let mut seen = HashSet::new();
        while seen.insert(nid) {
            if let Some(w) = self
                .graph
                .wires
                .iter()
                .find(|w| w.to_node == nid && matches!(w.role, WireRole::Pipe | WireRole::Stderr))
            {
                nid = w.from_node;
            } else {
                break;
            }
        }
        nid
    }

    /// Walk upstream across Pipe, Stderr, Trigger, and List edges (stopping at `in`/`container`)
    /// so `cat && grep -> OUT` emits in the right order (`cat && grep`).
    fn flow_root(&self, mut nid: u32) -> u32 {
        let mut seen = HashSet::new();
        while seen.insert(nid) {
            let incoming = self.graph.wires.iter().find(|w| {
                w.to_node == nid
                    && !self.consumed.contains(&w.from_node)
                    && matches!(
                        w.role,
                        WireRole::Pipe
                            | WireRole::Stderr
                            | WireRole::TriggerOk
                            | WireRole::TriggerFail
                            | WireRole::List
                    )
            });
            if let Some(w) = incoming {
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
        let mut wired_args: HashMap<String, String> = HashMap::new();
        let cap_wires: Vec<GraphWire> = self
            .graph
            .wires
            .iter()
            .filter(|w| w.to_node == nid && w.role == WireRole::Capture)
            .cloned()
            .collect();
        for cw in cap_wires {
            let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
            let mode = self.reg.input_port_mode(&n.node_type, &cw.to_port);
            let from_is_in = self
                .graph
                .node(cw.from_node)
                .map(|sn| sn.node_type == "in")
                .unwrap_or(false);
            let expr = if from_is_in {
                if cw.from_port == "args" {
                    "\"$@\"".to_string()
                } else {
                    "\"$(cat)\"".to_string()
                }
            } else if let Some(vname) = self.var_names.get(&cw.from_node).cloned() {
                match mode {
                    PortMode::Int => format!("\"$(printf '%s\\n' \"${{{vname}:-0}}\" | awk 'NR==1{{print int($1);f=1}}END{{if(!f)print 0}}')\""),
                    _ => format!("\"${vname}\""),
                }
            } else {
                let root = self.chain_root(cw.from_node);
                let inner = self.emit_chain_until(root, Some(cw.from_node), None);
                match mode {
                    PortMode::Int => format!("\"$({inner} | awk 'NR==1{{print int($1);f=1}}END{{if(!f)print 0}}')\""),
                    _ => format!("\"$({inner})\""),
                }
            };
            wired_args.insert(field, expr);
        }
        if let Some((fn_name, fn_def)) = self.reg.script_func_def(&n.node_type) {
            if self.emitted_funcs.insert(fn_name) {
                self.func_defs.push(fn_def);
            }
            return self
                .reg
                .render_bash_with_mode(&n.node_type, &n.fields, &wired_args, true);
        }
        self.reg.render_bash(&n.node_type, &n.fields, &wired_args)
    }

    fn emit_chain_until(
        &mut self,
        start_id: u32,
        stop_at: Option<u32>,
        stdin_redir: Option<&str>,
    ) -> String {
        let mut parts = Vec::new();
        let mut cur = start_id;
        let mut first = true;
        loop {
            if self.consumed.contains(&cur) {
                break;
            }
            let is_hoisted_var = self.var_names.contains_key(&cur);
            if !is_hoisted_var || stop_at == Some(cur) {
                self.consumed.insert(cur);
            }
            let skip_stage = self
                .graph
                .node(cur)
                .map(|n| matches!(n.node_type.as_str(), "tap" | "in" | "container" | "out") || n.bypassed)
                .unwrap_or(false);
            if !skip_stage {
                let mut cmd = if let Some(vname) = self.var_names.get(&cur).cloned() {
                    format!("printf '%s' \"${{{vname}:+${{{vname}}}$'\\n'}}\"")
                } else {
                    self.render_single_node(cur)
                };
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
                        && matches!(w.role, WireRole::Pipe | WireRole::Stderr)
                        && !self.consumed.contains(&w.to_node)
                        && !self.graph.is_leaf_tap(w.to_node)
                })
                .cloned()
                .collect();
            if pipe_outs.len() == 1 {
                if pipe_outs[0].role == WireRole::Stderr {
                    if let Some(last) = parts.last_mut() {
                        *last = attach_out_redir(last, "2>&1 >/dev/null");
                    }
                }
                cur = pipe_outs[0].to_node;
            } else if pipe_outs.len() > 1 {
                if let Some(target) = stop_at {
                    let anc = self.graph.ancestors_of(target);
                    if let Some(next_w) = pipe_outs
                        .iter()
                        .find(|w| w.to_node == target || anc.contains(&w.to_node))
                    {
                        if next_w.role == WireRole::Stderr {
                            if let Some(last) = parts.last_mut() {
                                *last = attach_out_redir(last, "2>&1 >/dev/null");
                            }
                        }
                        cur = next_w.to_node;
                        continue;
                    }
                }
                break;
            } else {
                break;
            }
        }
        join_pipeline_stages(&parts)
    }

    fn emit_chain_from(&mut self, start_id: u32, stdin_redir: Option<&str>) -> String {
        let mut pipe_parts: Vec<String> = Vec::new();
        let mut visited_stages: Vec<u32> = Vec::new();
        let mut cur = start_id;
        let mut first = true;
        let mut fanout_stmt: Option<String> = None;

        loop {
            if self.consumed.contains(&cur) {
                break;
            }
            self.consumed.insert(cur);
            visited_stages.push(cur);
            let skip_stage = self
                .graph
                .node(cur)
                .map(|n| matches!(n.node_type.as_str(), "tap" | "in" | "container" | "out") || n.bypassed)
                .unwrap_or(false);
            if !skip_stage {
                let mut cmd = if let Some(vname) = self.var_names.get(&cur).cloned() {
                    let emit_var = format!("printf '%s' \"${{{vname}:+${{{vname}}}$'\\n'}}\"");
                    if let Some(rcname) = self.rc_names.get(&cur).cloned() {
                        format!("{{ {emit_var}; (exit \"${rcname}\"); }}")
                    } else {
                        emit_var
                    }
                } else {
                    self.render_single_node(cur)
                };
                if first {
                    if let Some(in_var) = stdin_redir {
                        cmd = attach_stdin_redir(&cmd, in_var);
                    }
                    first = false;
                }
                pipe_parts.push(cmd);
            }

            let mut pipe_outs: Vec<GraphWire> = Vec::new();
            let mut stderr_outs: Vec<GraphWire> = Vec::new();
            let mut leaf_taps: Vec<u32> = Vec::new();
            let mut out_stderr_sink = false;
            let mut out_stdout_from_stderr = false;
            let mut direct_out_pipe_sinks: Vec<GraphWire> = Vec::new();
            for w in self.graph.wires.iter() {
                if w.from_node != cur || !matches!(w.role, WireRole::Pipe | WireRole::Stderr) {
                    continue;
                }
                // Even if Step 3 already marked `OUT` consumed, track direct `OUT` sinks for redirs & `A->OUT + A->B` fan-outs!
                if let Some(tn) = self.graph.node(w.to_node) {
                    if tn.node_type == "out" && self.consumed.contains(&w.to_node) {
                        if w.to_port == "stderr" && w.from_port != "stderr" {
                            out_stderr_sink = true;
                        } else if w.to_port == "stdout" && w.from_port == "stderr" {
                            out_stdout_from_stderr = true;
                        }
                        if w.role == WireRole::Pipe {
                            direct_out_pipe_sinks.push(w.clone());
                        }
                        continue;
                    }
                }
                if self.consumed.contains(&w.to_node) {
                    continue;
                }
                if self.graph.is_leaf_tap(w.to_node) {
                    leaf_taps.push(w.to_node);
                } else if w.role == WireRole::Stderr {
                    stderr_outs.push(w.clone());
                } else {
                    pipe_outs.push(w.clone());
                }
            }
            for tid in leaf_taps {
                self.consumed.insert(tid);
            }
            pipe_outs.sort_by_key(|w| {
                self.graph
                    .node(w.to_node)
                    .map(|n| (n.gy, n.gx, n.id))
                    .unwrap_or((0, 0, w.to_node))
            });
            stderr_outs.sort_by_key(|w| {
                self.graph
                    .node(w.to_node)
                    .map(|n| (n.gy, n.gx, n.id))
                    .unwrap_or((0, 0, w.to_node))
            });

            // Handle stderr -> non-OUT consumers cleanly:
            // - Include `out` sinks when checking whether stdout is ALSO consumed (so `cmd.out -> OUT.stdout`
            //   + `cmd.stderr -> grep` never discards stdout with `>/dev/null`!).
            // - For 2+ stderr consumers, fan out via `2> >(tee >(g1) >(g2) >/dev/null)` instead of overwriting FD 2!
            let non_out_stderr: Vec<GraphWire> = stderr_outs
                .iter()
                .filter(|w| {
                    self.graph
                        .node(w.to_node)
                        .map(|n| n.node_type != "out")
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            if !non_out_stderr.is_empty() && !pipe_parts.is_empty() {
                let has_stdout_consumer = !pipe_outs.is_empty()
                    || self.graph.wires.iter().any(|w| {
                        w.from_node == cur
                            && w.role == WireRole::Pipe
                            && self
                                .graph
                                .node(w.to_node)
                                .map(|n| n.node_type == "out")
                                .unwrap_or(false)
                    });
                if non_out_stderr.len() > 1 {
                    let mut subs: Vec<String> = Vec::new();
                    for sw in non_out_stderr {
                        let br = self.emit_chain_from(sw.to_node, None);
                        if !br.is_empty() {
                            subs.push(format!(">({})", wrap_compound_stage(&br, false)));
                        }
                    }
                    if !subs.is_empty() {
                        if let Some(last) = pipe_parts.last_mut() {
                            let redir = format!("2> >(tee {} >/dev/null)", subs.join(" "));
                            *last = attach_out_redir(last, &redir);
                        }
                    }
                } else if has_stdout_consumer {
                    let br = self.emit_chain_from(non_out_stderr[0].to_node, None);
                    if !br.is_empty() {
                        if let Some(last) = pipe_parts.last_mut() {
                            let redir = format!("2> >({})", wrap_compound_stage(&br, false));
                            *last = attach_out_redir(last, &redir);
                        }
                    }
                } else {
                    if let Some(last) = pipe_parts.last_mut() {
                        *last = attach_out_redir(last, "2>&1 >/dev/null");
                    }
                    cur = non_out_stderr[0].to_node;
                    continue;
                }
            }

            if pipe_outs.len() == 1 && direct_out_pipe_sinks.is_empty() {
                let next_id = pipe_outs[0].to_node;
                if let Some(nn) = self.graph.node(next_id) {
                    if nn.node_type == "out" {
                        self.consumed.insert(next_id);
                        if !pipe_parts.is_empty() {
                            if pipe_outs[0].to_port == "stderr" && pipe_outs[0].from_port != "stderr" {
                                if let Some(last) = pipe_parts.last_mut() {
                                    *last = attach_out_redir(last, ">&2");
                                }
                            } else if pipe_outs[0].to_port == "stdout" && pipe_outs[0].from_port == "stderr" {
                                if let Some(last) = pipe_parts.last_mut() {
                                    *last = attach_out_redir(last, "2>&1 >/dev/null");
                                }
                            }
                        }
                        // Keep `cur` as the last command node (NOT `OUT`) so outgoing triggers/lists still emit!
                        break;
                    }
                }
                cur = next_id;
                continue;
            }

            // Collect direct `OUT` sinks (both consumed and unconsumed) alongside non-OUT branches so `A->OUT + A->B` fans out cleanly!
            let mut out_sinks_here: Vec<GraphWire> = direct_out_pipe_sinks;
            for w in &pipe_outs {
                if self.graph.node(w.to_node).map(|n| n.node_type == "out").unwrap_or(false) {
                    out_sinks_here.push(w.clone());
                }
            }
            let non_out_branches: Vec<GraphWire> = pipe_outs
                .iter()
                .filter(|w| {
                    self.graph
                        .node(w.to_node)
                        .map(|n| n.node_type != "out")
                        .unwrap_or(false)
                })
                .cloned()
                .collect();

            let total_fanout = non_out_branches.len() + if !out_sinks_here.is_empty() && !non_out_branches.is_empty() { 1 } else { 0 };
            if total_fanout >= 2 {
                for ow in &out_sinks_here {
                    self.consumed.insert(ow.to_node);
                }
                self.temp_idx += 1;
                let tvar = format!("_m{}", self.temp_idx);
                // Support fan-out directly from `IN.stdin` / `Container` / bypassed stage via `cat`,
                // preserving any incoming `stdin_redir` on nested fan-outs!
                let prod = if pipe_parts.is_empty() {
                    if let Some(in_var) = stdin_redir {
                        attach_stdin_redir("cat", in_var)
                    } else {
                        "cat".to_string()
                    }
                } else {
                    join_pipeline_stages(&pipe_parts)
                };
                let mut sub_stmts = vec![
                    format!("{tvar}=$(mktemp)"),
                    format!("trap 'rm -f \"${tvar}\"' EXIT"),
                    attach_out_redir(&prod, &format!("> \"${tvar}\"")),
                ];
                if let Some(ow) = out_sinks_here.first() {
                    let cat_br = if ow.to_port == "stderr" && ow.from_port != "stderr" {
                        format!("cat < \"${tvar}\" >&2")
                    } else {
                        format!("cat < \"${tvar}\"")
                    };
                    sub_stmts.push(cat_br);
                }
                for br in non_out_branches {
                    let br_cmd = self.emit_chain_from(br.to_node, Some(&tvar));
                    if !br_cmd.is_empty() {
                        sub_stmts.push(br_cmd);
                    }
                }
                let has_nl_or_comment = sub_stmts.iter().any(|s| {
                    let syn = scan_unquoted_syntax(s);
                    syn.has_nl || syn.has_comment
                });
                fanout_stmt = Some(if has_nl_or_comment {
                    format!("(\n{}\n)", sub_stmts.join("\n"))
                } else {
                    format!(
                        "( {} )",
                        sub_stmts
                            .iter()
                            .map(|s| strip_unescaped_trailing_semicolon(s))
                            .collect::<Vec<_>>()
                            .join("; ")
                    )
                });
                break;
            }
            if non_out_branches.len() == 1 {
                cur = non_out_branches[0].to_node;
                continue;
            }
            if !pipe_parts.is_empty() {
                if out_stderr_sink {
                    if let Some(last) = pipe_parts.last_mut() {
                        *last = attach_out_redir(last, ">&2");
                    }
                } else if out_stdout_from_stderr {
                    if let Some(last) = pipe_parts.last_mut() {
                        *last = attach_out_redir(last, "2>&1 >/dev/null");
                    }
                }
            }
            break;
        }

        let mut stmt = fanout_stmt.unwrap_or_else(|| join_pipeline_stages(&pipe_parts));

        // Follow outgoing `each_line` (`WireRole::List`) and Trigger (`&&`/`||`) wires
        // from the tail node AND any visited intermediate stages (walking through pass-through `tap` nodes).
        for &stage_id in visited_stages.iter().rev() {
            let list_targets = self.collect_downstream_through_taps(stage_id, true);
            let mut list_bodies: Vec<String> = Vec::new();
            for (_role, target_id) in list_targets {
                if self.consumed.contains(&target_id) {
                    continue;
                }
                let rhs = self.emit_chain_from(target_id, None);
                if !rhs.is_empty() {
                    list_bodies.push(rhs);
                }
            }
            if !list_bodies.is_empty() {
                let any_nl = list_bodies.iter().any(|b| b.contains('\n') || b.contains('#'));
                let loop_cmd = if any_nl {
                    format!("while IFS= read -r item; do\n{}\ndone", list_bodies.join("\n"))
                } else {
                    let body = list_bodies
                        .iter()
                        .map(|b| strip_unescaped_trailing_semicolon(b))
                        .collect::<Vec<_>>()
                        .join("; ");
                    format!("while IFS= read -r item; do {body}; done")
                };
                if stmt.is_empty() {
                    stmt = loop_cmd;
                } else {
                    stmt = format!("{} | {loop_cmd}", wrap_compound_stage(&stmt, true));
                }
            }

            let trig_targets = self.collect_downstream_through_taps(stage_id, false);
            for (role, target_id) in trig_targets {
                if self.consumed.contains(&target_id) {
                    continue;
                }
                let op = if role == WireRole::TriggerOk { "&&" } else { "||" };
                let rhs = self.emit_chain_from(target_id, None);
                if !rhs.is_empty() {
                    if stmt.is_empty() {
                        stmt = rhs;
                    } else {
                        let lhs_w = wrap_compound_stage(&stmt, false);
                        let rhs_w = wrap_compound_stage(&rhs, false);
                        stmt = format!("{lhs_w} {op} {rhs_w}");
                    }
                }
            }
        }

        stmt
    }
}

/// Strip a single unescaped trailing `;` (never corrupting `\;` such as `find . -exec {} \;`).
pub(crate) fn strip_unescaped_trailing_semicolon(s: &str) -> &str {
    let mut cur = s.trim_end();
    while let Some(prefix) = cur.strip_suffix(';') {
        let bs = prefix.bytes().rev().take_while(|&b| b == b'\\').count();
        if bs % 2 == 1 {
            break;
        }
        cur = prefix.trim_end();
    }
    cur
}

#[derive(Default)]
struct UnquotedSyntax {
    has_nl: bool,
    has_comment: bool,
    has_semi: bool,
    has_pipe: bool,
    has_and_or: bool,
    has_fd_redir: bool,
}

/// Quote-aware scan of unquoted shell syntax so quoted `#`, `;`, `|`, `&&`, `||`
/// (e.g., `grep '#error' | wc -l`) never trigger spurious `{ ... }` wrapping!
fn scan_unquoted_syntax(s: &str) -> UnquotedSyntax {
    let mut out = UnquotedSyntax::default();
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut in_s = false;
    let mut in_d = false;
    let mut paren_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut at_word_start = true;
    while i < bytes.len() {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
            }
            if b == b'\n' {
                out.has_nl = true;
            }
            at_word_start = false;
            i += 1;
            continue;
        }
        if in_d {
            if b == b'\\' && i + 1 < bytes.len() {
                if bytes[i + 1] == b'\n' {
                    out.has_nl = true;
                }
                i += 2;
                continue;
            }
            if b == b'"' {
                in_d = false;
            }
            if b == b'\n' {
                out.has_nl = true;
            }
            at_word_start = false;
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'\n' {
                out.has_nl = true;
            }
            at_word_start = false;
            i += 2;
            continue;
        }
        match b {
            b'\'' => {
                in_s = true;
                at_word_start = false;
            }
            b'"' => {
                in_d = true;
                at_word_start = false;
            }
            b'\n' => {
                out.has_nl = true;
                at_word_start = true;
            }
            b'#' if at_word_start => {
                out.has_comment = true;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                paren_depth += 1;
                at_word_start = true;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                at_word_start = false;
            }
            b'{' if at_word_start => {
                brace_depth += 1;
                at_word_start = true;
            }
            b'}' if at_word_start && brace_depth > 0 => {
                brace_depth -= 1;
                at_word_start = false;
            }
            b';' => {
                if paren_depth == 0 && brace_depth == 0 {
                    out.has_semi = true;
                }
                at_word_start = true;
            }
            b'|' => {
                if paren_depth == 0 && brace_depth == 0 {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                        out.has_and_or = true;
                        at_word_start = true;
                        i += 2;
                        continue;
                    }
                    out.has_pipe = true;
                }
                at_word_start = true;
            }
            b'&' if i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                if paren_depth == 0 && brace_depth == 0 {
                    out.has_and_or = true;
                }
                at_word_start = true;
                i += 2;
                continue;
            }
            b'>' => {
                if paren_depth == 0
                    && brace_depth == 0
                    && ((i + 1 < bytes.len() && bytes[i + 1] == b'&')
                        || (i > 0 && bytes[i - 1].is_ascii_digit()))
                {
                    out.has_fd_redir = true;
                }
                at_word_start = true;
            }
            b' ' | b'\t' | b'\r' => {
                at_word_start = true;
            }
            _ => {
                at_word_start = false;
            }
        }
        i += 1;
    }
    out
}

/// Wrap a command snippet in `{ ... }` when it contains unquoted newlines, comments, or compound operators
/// so joining into a pipeline, trigger (`&&`/`||`), or redirection never corrupts Bash grammar.
fn wrap_compound_stage(cmd: &str, for_pipe: bool) -> String {
    let clean = strip_unescaped_trailing_semicolon(cmd.trim());
    if clean.is_empty() {
        return String::new();
    }
    let syn = scan_unquoted_syntax(clean);
    if syn.has_nl || syn.has_comment {
        format!("{{\n{clean}\n}}")
    } else if syn.has_semi || (for_pipe && syn.has_and_or) {
        format!("{{ {clean}; }}")
    } else {
        clean.to_string()
    }
}

fn join_pipeline_stages(parts: &[String]) -> String {
    if parts.len() <= 1 {
        return parts.first().cloned().unwrap_or_default();
    }
    parts
        .iter()
        .map(|p| wrap_compound_stage(p, true))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Attach `< "$var"` cleanly: wrap multi-command / multiline / comment-bearing snippets in `{ ... }`
/// so stdin feeds the FIRST stage and comments or trailing `;` never break Bash syntax!
fn attach_stdin_redir(cmd: &str, in_var: &str) -> String {
    let clean = strip_unescaped_trailing_semicolon(cmd.trim());
    let syn = scan_unquoted_syntax(clean);
    if syn.has_nl || syn.has_comment {
        format!("{{\n{clean}\n}} < \"${in_var}\"")
    } else if syn.has_pipe || syn.has_semi || syn.has_and_or {
        format!("{{ {clean}; }} < \"${in_var}\"")
    } else {
        format!("{clean} < \"${in_var}\"")
    }
}

/// Attach an output redirection (`>&2`, `2>&1 >/dev/null`, `> "$_m1"`, `2> >(...)`) cleanly
/// across compound/multiline/redirection-bearing commands (preserving FD ordering even if `cmd` contains `>&2`!).
fn attach_out_redir(cmd: &str, redir: &str) -> String {
    let clean = strip_unescaped_trailing_semicolon(cmd.trim());
    if clean.is_empty() {
        return String::new();
    }
    let syn = scan_unquoted_syntax(clean);
    if syn.has_nl || syn.has_comment {
        format!("{{\n{clean}\n}} {redir}")
    } else if syn.has_semi || syn.has_and_or || syn.has_fd_redir {
        format!("{{ {clean}; }} {redir}")
    } else {
        format!("{clean} {redir}")
    }
}
