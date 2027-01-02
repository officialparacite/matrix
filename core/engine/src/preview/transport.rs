//! Unified DAW-Style Cached Transport Engine for Matrix.
//!
//! Architecture principles:
//!   - **Zero silent auto-run:** opening or editing a graph executes **0 subprocesses**
//!     (only instant zero-exec spool reads for pinned `Container` / pinned `Block` anchors).
//!   - **Content-addressed per-node cache:** every cooked node stores its bounded stdout/stderr
//!     spools and metadata on `SessionData.node_cache` tagged with deterministic cross-process
//!     64-bit FNV-1a `input_sig` & `output_sig` hashes.
//!   - **Three crystal-clear states (`cache_state`):**
//!     1. `"idle"` — never cooked yet (or cleared via `↺ Rewind`).
//!     2. `"fresh"` — `cached.input_sig == current_input_sig` (reused in 0ms by downstream!).
//!     3. `"stale"` — `cached.input_sig != current_input_sig` (previous cached output stays visible
//!        with an amber `STALE` badge until re-cooked via `▶ Play`, `⏭ Step`, or per-node `▶`!).
//!   - **Honest KDL `effect`-driven risk check:** replaces brittle regex bash sandboxing.
use super::process::{
    count_lines, head_lines, is_allowed_capture_path, read_bounded_file, read_bounded_spool,
    run_bash_bounded,
};
use super::{
    aggregate_out_sources, build_run_result_from_bytes, build_tap_scope, format_bytes,
    resolve_tap_mode, OutWireSource, RunResultMeta, MAX_PREVIEW_BYTES, MAX_SCOPE_HEAD_LINES,
    MAX_STDERR_BYTES, MAX_STDERR_HEAD_LINES, RUN_IN_MATRIX_TIMEOUT_MS,
};
use crate::graph::{GraphNode, GraphState, GraphWire};
use crate::nodes::NodeRegistry;
use crate::protocol::*;
use crate::quoting::{list_glob_matches, split_shell_tokens};
use crate::session::{write_debug_spool, CachedNodeRun};
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::UNIX_EPOCH;

// ---- Deterministic cross-process 64-bit FNV-1a hasher -----------------------

struct Fnv1a64(u64);

impl Fnv1a64 {
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;

    fn new() -> Self {
        Self(Self::OFFSET)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_i32(&mut self, v: i32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_bool(&mut self, v: bool) {
        self.write_u8(u8::from(v));
    }

    fn write_str(&mut self, s: &str) {
        self.write_u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }

    fn write_json(&mut self, val: &serde_json::Value) {
        match val {
            serde_json::Value::Null => self.write_u8(0),
            serde_json::Value::Bool(b) => {
                self.write_u8(1);
                self.write_bool(*b);
            }
            serde_json::Value::Number(n) => {
                self.write_u8(2);
                self.write_str(&n.to_string());
            }
            serde_json::Value::String(s) => {
                self.write_u8(3);
                self.write_str(s);
            }
            serde_json::Value::Array(arr) => {
                self.write_u8(4);
                self.write_u64(arr.len() as u64);
                for item in arr {
                    self.write_json(item);
                }
            }
            serde_json::Value::Object(map) => {
                self.write_u8(5);
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                self.write_u64(keys.len() as u64);
                for k in keys {
                    self.write_str(k);
                    if let Some(v) = map.get(k) {
                        self.write_json(v);
                    }
                }
            }
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}

fn wire_role_tag(role: WireRole) -> u8 {
    match role {
        WireRole::Pipe => 1,
        WireRole::Capture => 2,
        WireRole::List => 3,
        WireRole::TriggerOk => 4,
        WireRole::TriggerFail => 5,
        WireRole::Stderr => 6,
    }
}

fn effect_tag(e: NodeEffect) -> u8 {
    match e {
        NodeEffect::Pure => 1,
        NodeEffect::Reads => 2,
        NodeEffect::Changes => 3,
        NodeEffect::Interactive => 4,
        NodeEffect::Unknown => 5,
    }
}

fn hash_spool_meta(h: &mut Fnv1a64, path: &str) {
    h.write_str(path);
    if let Ok(meta) = std::fs::metadata(path) {
        h.write_bool(true);
        h.write_u64(meta.len());
        if let Ok(mt) = meta.modified() {
            if let Ok(dur) = mt.duration_since(UNIX_EPOCH) {
                h.write_u64(dur.as_secs());
                h.write_u32(dur.subsec_nanos());
            }
        }
    } else {
        h.write_bool(false);
    }
}

fn compute_output_sig(
    out_bytes: &[u8],
    err_bytes: &[u8],
    exit_code: i32,
    gated: bool,
    total_out_bytes: usize,
    total_out_lines: usize,
) -> u64 {
    let mut h = Fnv1a64::new();
    h.write_bytes(b"mx-out-v1");
    h.write_i32(exit_code);
    h.write_bool(gated);
    h.write_u64(total_out_bytes as u64);
    h.write_u64(total_out_lines as u64);
    h.write_u64(out_bytes.len() as u64);
    h.write_bytes(out_bytes);
    h.write_u64(err_bytes.len() as u64);
    h.write_bytes(err_bytes);
    h.finish()
}

// ---- Honest KDL `effect`-driven risk & routing predicates -------------------

fn is_pinned_block_source(n: &GraphNode, graph: Option<&GraphState>) -> bool {
    if n.node_type != "block" {
        return false;
    }
    let has_in_stream = graph
        .map(|g| {
            g.wires.iter().any(|w| {
                w.to_node == n.id
                    && matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List)
            })
        })
        .unwrap_or(false);
    if has_in_stream {
        return false;
    }
    let source_mode = n
        .fields
        .get("source_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("pinned");
    let sp = n
        .fields
        .get("spool_path")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    source_mode == "pinned" && !sp.is_empty()
}

fn has_pure_override(n: &GraphNode) -> bool {
    matches!(n.node_type.as_str(), "script" | "block")
        && n.fields
            .get("pure_override")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// True when executing `n` can modify disk/network/external state and requires
/// Confirm Run / Effect Receipt awareness (driven purely by KDL `effect`).
/// Interactive nodes pause for user input inside a floating PTY, so they do NOT
/// trigger the "Writes disk" confirmation banner.
pub(crate) fn is_node_risky(n: &GraphNode, reg: &NodeRegistry) -> bool {
    if n.bypassed || matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap") {
        return false;
    }
    if is_pinned_block_source(n, None) {
        return false;
    }
    let effect = reg
        .get(&n.node_type)
        .map(|r| r.spec.effect)
        .unwrap_or(NodeEffect::Unknown);
    match effect {
        NodeEffect::Changes => true,
        NodeEffect::Unknown => !has_pure_override(n),
        NodeEffect::Pure | NodeEffect::Reads | NodeEffect::Interactive => false,
    }
}

/// True when `n` is an active terminal sink kept routed by `GraphState::active_routed_nodes`
/// even when not wired into `OUT` (covers `Changes`, `Interactive`, and non-pure `Unknown`).
pub(crate) fn is_active_sink(n: &GraphNode, reg: &NodeRegistry) -> bool {
    if n.bypassed || matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap") {
        return false;
    }
    if is_pinned_block_source(n, None) {
        return false;
    }
    let effect = reg
        .get(&n.node_type)
        .map(|r| r.spec.effect)
        .unwrap_or(NodeEffect::Unknown);
    match effect {
        NodeEffect::Changes | NodeEffect::Interactive => true,
        NodeEffect::Unknown => !has_pure_override(n),
        NodeEffect::Pure | NodeEffect::Reads => false,
    }
}

// ---- Pass-through `Tap` resolution & topological ordering -------------------

/// Walk backwards across zero-overhead pass-through `tap` nodes to find the real upstream producer
/// AND the tapped signal mode (`"stderr"`, `"status"`, `"value"`, or `"stream"`).
///
/// Walking upstream-to-downstream, preserves the FIRST non-stream mode encountered near the
/// real producer so chained `Tap -> Tap -> Tap` never reverses signal modes.
pub(crate) fn resolve_passthrough_source(graph: &GraphState, mut nid: u32) -> (u32, &'static str) {
    let mut seen = HashSet::new();
    let mut hops: Vec<&'static str> = Vec::new();
    while seen.insert(nid) {
        let Some(node) = graph.node(nid) else {
            break;
        };
        if node.node_type != "tap" {
            break;
        }
        if let Some(iw) = graph.wires.iter().find(|w| w.to_node == nid) {
            let hop_mode = if iw.role == WireRole::Stderr || iw.from_port == "stderr" {
                "stderr"
            } else if matches!(iw.role, WireRole::TriggerOk | WireRole::TriggerFail)
                || iw.from_port == "status"
            {
                "status"
            } else if matches!(iw.role, WireRole::Capture | WireRole::List) {
                "value"
            } else {
                "stream"
            };
            hops.push(hop_mode);
            nid = iw.from_node;
        } else {
            break;
        }
    }
    // `hops` is downstream->upstream; reverse to walk upstream->downstream and take the FIRST explicit mode.
    let mode = hops
        .into_iter()
        .rev()
        .find(|&m| m != "stream")
        .unwrap_or("stream");
    (nid, mode)
}

fn topo_sort_subset(graph: &GraphState, eligible: &HashSet<u32>) -> Vec<u32> {
    if eligible.is_empty() {
        return Vec::new();
    }
    let mut indeg: HashMap<u32, usize> = eligible.iter().map(|&id| (id, 0)).collect();
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::new();
    for w in &graph.wires {
        if !eligible.contains(&w.to_node) {
            continue;
        }
        let (real_from, _) = resolve_passthrough_source(graph, w.from_node);
        if eligible.contains(&real_from) && real_from != w.to_node {
            let list = adj.entry(real_from).or_default();
            if !list.contains(&w.to_node) {
                list.push(w.to_node);
                if let Some(d) = indeg.get_mut(&w.to_node) {
                    *d += 1;
                }
            }
        }
    }

    let pos_map: HashMap<u32, (i32, i32, u32)> = graph
        .nodes
        .iter()
        .map(|n| (n.id, (n.gy, n.gx, n.id)))
        .collect();
    let pos_key = |id: u32| -> (i32, i32, u32) {
        pos_map.get(&id).copied().unwrap_or((i32::MAX, i32::MAX, id))
    };

    type StepKey = (i32, i32, u32);
    let mut ready: BinaryHeap<std::cmp::Reverse<(StepKey, u32)>> = BinaryHeap::new();
    for (&id, &d) in &indeg {
        if d == 0 {
            ready.push(std::cmp::Reverse((pos_key(id), id)));
        }
    }

    let mut order = Vec::with_capacity(eligible.len());
    while let Some(std::cmp::Reverse((_, cur))) = ready.pop() {
        order.push(cur);
        if let Some(nexts) = adj.get(&cur) {
            for &nx in nexts {
                if let Some(d) = indeg.get_mut(&nx) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        ready.push(std::cmp::Reverse((pos_key(nx), nx)));
                    }
                }
            }
        }
    }
    if order.len() < eligible.len() {
        let seen: HashSet<u32> = order.iter().copied().collect();
        let mut rem: Vec<u32> = eligible.iter().copied().filter(|id| !seen.contains(id)).collect();
        rem.sort_by_key(|&id| pos_key(id));
        order.extend(rem);
    }
    order
}

/// Deterministic topological order of executable routed nodes (honoring `gate_node_id` & `OUT`).
pub fn compute_step_order(graph: &GraphState, reg: &NodeRegistry) -> Vec<u32> {
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let routed: Option<HashSet<u32>> = graph.active_routed_nodes(reg);

    let eligible: HashSet<u32> = graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap"))
        .filter(|n| gate_allowed.as_ref().map(|s| s.contains(&n.id)).unwrap_or(true))
        .filter(|n| routed.as_ref().map(|s| s.contains(&n.id)).unwrap_or(true))
        .map(|n| n.id)
        .collect();

    topo_sort_subset(graph, &eligible)
}

/// Deterministic topological order of executable ancestors ending at `target_node_id`
/// (works even on unrouted nodes so per-node `▶` Audition works anywhere on the canvas!).
pub fn compute_node_ancestors_order(graph: &GraphState, target_node_id: u32) -> Vec<u32> {
    let anc = graph.ancestors_of(target_node_id);
    let eligible: HashSet<u32> = graph
        .nodes
        .iter()
        .filter(|n| anc.contains(&n.id))
        .filter(|n| !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap"))
        .map(|n| n.id)
        .collect();
    topo_sort_subset(graph, &eligible)
}

fn topo_order_all_nodes(graph: &GraphState) -> Vec<u32> {
    let mut in_deg: HashMap<u32, usize> = HashMap::with_capacity(graph.nodes.len());
    let mut adj: HashMap<u32, Vec<u32>> = HashMap::with_capacity(graph.nodes.len());
    let node_ids: HashSet<u32> = graph.nodes.iter().map(|n| n.id).collect();
    for n in &graph.nodes {
        in_deg.insert(n.id, 0);
    }
    for w in &graph.wires {
        if node_ids.contains(&w.from_node) && node_ids.contains(&w.to_node) && w.from_node != w.to_node {
            adj.entry(w.from_node).or_default().push(w.to_node);
            *in_deg.entry(w.to_node).or_insert(0) += 1;
        }
    }
    let mut q: VecDeque<u32> = VecDeque::new();
    for n in &graph.nodes {
        if in_deg.get(&n.id).copied().unwrap_or(0) == 0 {
            q.push_back(n.id);
        }
    }
    let mut order = Vec::with_capacity(graph.nodes.len());
    while let Some(id) = q.pop_front() {
        order.push(id);
        if let Some(nexts) = adj.get(&id) {
            for &nx in nexts {
                if let Some(d) = in_deg.get_mut(&nx) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        q.push_back(nx);
                    }
                }
            }
        }
    }
    if order.len() < graph.nodes.len() {
        let seen: HashSet<u32> = order.iter().copied().collect();
        for n in &graph.nodes {
            if !seen.contains(&n.id) {
                order.push(n.id);
            }
        }
    }
    order
}

// ---- Deterministic content-addressed signature computation ------------------

pub struct SignatureReport {
    pub input_sigs: HashMap<u32, u64>,
    /// `"idle"` | `"fresh"` | `"stale"` per node ID.
    pub cache_states: HashMap<u32, String>,
}

fn effective_node_cwd<'a>(n: &'a GraphNode, session_cwd: &'a str) -> &'a str {
    if n.node_type == "block"
        && n.fields
            .get("wrap_cwd")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        n.fields
            .get("block_cwd")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && Path::new(s).is_dir())
            .unwrap_or(session_cwd)
    } else {
        session_cwd
    }
}

/// Compute deterministic `input_sig` and `cache_state` (`"idle" | "fresh" | "stale"`) for every node
/// in a single O(N + W) topological pass with ZERO subprocess execution.
pub fn compute_signatures(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
    node_cache: &HashMap<u32, CachedNodeRun>,
) -> SignatureReport {
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let mut node_map: HashMap<u32, &GraphNode> = HashMap::with_capacity(graph.nodes.len());
    let mut wires_in: HashMap<u32, Vec<&GraphWire>> = HashMap::with_capacity(graph.nodes.len());
    for n in &graph.nodes {
        node_map.insert(n.id, n);
    }
    for w in &graph.wires {
        wires_in.entry(w.to_node).or_default().push(w);
    }

    let order = topo_order_all_nodes(graph);
    let mut input_sigs: HashMap<u32, u64> = HashMap::with_capacity(graph.nodes.len());
    let mut cache_states: HashMap<u32, String> = HashMap::with_capacity(graph.nodes.len());
    // Downstream signal token per producer: (status_tag: 0=idle, 1=fresh, 2=stale; sig: output_sig or input_sig)
    let mut signal_tokens: HashMap<u32, (u8, u64)> = HashMap::with_capacity(graph.nodes.len());

    for nid in order {
        let Some(&n) = node_map.get(&nid) else {
            continue;
        };
        let is_gate_blocked = gate_allowed
            .as_ref()
            .map(|a| !a.contains(&nid) && !matches!(n.node_type.as_str(), "in" | "container"))
            .unwrap_or(false);

        if n.node_type == "in" {
            let mut h = Fnv1a64::new();
            h.write_bytes(b"mx-in-v1");
            h.write_str(cwd);
            let sig = h.finish();
            input_sigs.insert(nid, sig);
            cache_states.insert(nid, "fresh".into());
            signal_tokens.insert(nid, (1, sig));
            continue;
        }

        if n.node_type == "container" {
            let mut h = Fnv1a64::new();
            h.write_bytes(b"mx-container-v1");
            let sp = n
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or(session_spool)
                .unwrap_or("");
            hash_spool_meta(&mut h, sp);
            let rc = n
                .fields
                .get("exit_code")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as i32;
            h.write_i32(rc);
            let sig = h.finish();
            input_sigs.insert(nid, sig);
            cache_states.insert(nid, "fresh".into());
            signal_tokens.insert(nid, (1, sig));
            continue;
        }

        if n.node_type == "tap" || n.node_type == "out" {
            let in_list = wires_in.get(&nid).map(|v| v.as_slice()).unwrap_or(&[]);
            if is_gate_blocked || in_list.is_empty() {
                input_sigs.insert(nid, 0);
                cache_states.insert(nid, "idle".into());
                signal_tokens.insert(nid, (0, 0));
                continue;
            }
            let mut any_stale = false;
            let mut any_fresh = false;
            let mut h = Fnv1a64::new();
            h.write_str(&n.node_type);
            for iw in in_list {
                let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
                let st = cache_states.get(&rf).map(|s| s.as_str()).unwrap_or("idle");
                if st == "stale" {
                    any_stale = true;
                } else if st == "fresh" {
                    any_fresh = true;
                }
                if let Some(&(tag, tok)) = signal_tokens.get(&rf) {
                    h.write_u8(tag);
                    h.write_u64(tok);
                }
            }
            let sig = h.finish();
            let state = if any_stale {
                "stale"
            } else if any_fresh {
                "fresh"
            } else {
                "idle"
            };
            input_sigs.insert(nid, sig);
            cache_states.insert(nid, state.into());
            signal_tokens.insert(
                nid,
                (
                    match state {
                        "fresh" => 1,
                        "stale" => 2,
                        _ => 0,
                    },
                    sig,
                ),
            );
            continue;
        }

        // Instant zero-exec pinned `block` or pinned session spool anchor (when not bypassed & not gate-blocked)
        if !n.bypassed && !is_gate_blocked {
            if is_pinned_block_source(n, Some(graph)) {
                let mut h = Fnv1a64::new();
                h.write_bytes(b"mx-pinned-block-v1");
                let sp = n.fields.get("spool_path").and_then(|v| v.as_str()).unwrap_or("");
                hash_spool_meta(&mut h, sp);
                let sig = h.finish();
                input_sigs.insert(nid, sig);
                cache_states.insert(nid, "fresh".into());
                signal_tokens.insert(nid, (1, sig));
                continue;
            }
            if pinned_node_id == Some(nid) && session_spool.is_some() {
                let mut h = Fnv1a64::new();
                h.write_bytes(b"mx-pinned-sess-v1");
                hash_spool_meta(&mut h, session_spool.unwrap_or(""));
                let sig = h.finish();
                input_sigs.insert(nid, sig);
                cache_states.insert(nid, "fresh".into());
                signal_tokens.insert(nid, (1, sig));
                continue;
            }
        }

        // Standard executable node: hash node definition, fields, cwd, bundle source, gate, and upstream signals
        let mut h = Fnv1a64::new();
        h.write_bytes(b"mx-sig-v1");
        h.write_str(&n.node_type);
        h.write_bool(n.bypassed);
        h.write_bool(is_gate_blocked);
        h.write_str(effective_node_cwd(n, cwd));

        // Sorted fields (covers every control value, extra_flags, code, raw, pure_override, etc.)
        let mut fkeys: Vec<&String> = n.fields.keys().collect();
        fkeys.sort();
        h.write_u64(fkeys.len() as u64);
        for k in fkeys {
            h.write_str(k);
            if let Some(v) = n.fields.get(k) {
                h.write_json(v);
            }
        }

        // Registry bundle source hash so `:w` edits in Neovim immediately mark affected nodes STALE!
        if let Some(item) = reg.get(&n.node_type) {
            h.write_u8(effect_tag(item.spec.effect));
            h.write_str(&item.run_sh);
            h.write_str(&item.source);
        }

        // Sorted incoming wires and their upstream signal tokens
        let mut sorted_wires: Vec<(&str, u8, &str, u32, &str)> = wires_in
            .get(&nid)
            .map(|v| {
                v.iter()
                    .map(|w| {
                        let (rf, tm) = resolve_passthrough_source(graph, w.from_node);
                        (
                            w.to_port.as_str(),
                            wire_role_tag(w.role),
                            w.from_port.as_str(),
                            rf,
                            tm,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        sorted_wires.sort();
        h.write_u64(sorted_wires.len() as u64);
        for (to_port, role_t, from_port, rf, tm) in sorted_wires {
            h.write_str(to_port);
            h.write_u8(role_t);
            h.write_str(from_port);
            h.write_str(tm);
            if let Some(&(up_tag, up_sig)) = signal_tokens.get(&rf) {
                h.write_u8(up_tag);
                h.write_u64(up_sig);
            } else {
                h.write_u8(0);
                h.write_u64(0);
            }
        }

        let sig = h.finish();
        input_sigs.insert(nid, sig);

        if is_gate_blocked {
            cache_states.insert(nid, "idle".into());
            signal_tokens.insert(nid, (0, sig));
        } else if let Some(cached) = node_cache.get(&nid) {
            if cached.input_sig == sig {
                cache_states.insert(nid, "fresh".into());
                signal_tokens.insert(nid, (1, cached.output_sig));
            } else {
                cache_states.insert(nid, "stale".into());
                // Downstream sees `("stale", current_input_sig)` so staleness cascades immediately!
                signal_tokens.insert(nid, (2, sig));
            }
        } else {
            cache_states.insert(nid, "idle".into());
            signal_tokens.insert(nid, (0, sig));
        }
    }

    SignatureReport {
        input_sigs,
        cache_states,
    }
}

// ---- Single-node execution engine ------------------------------------------

pub struct TransportRunCtx<'a> {
    pub session_id: &'a str,
    pub graph: &'a GraphState,
    pub reg: &'a NodeRegistry,
    pub cwd: &'a str,
    pub node_cache: &'a HashMap<u32, CachedNodeRun>,
    pub pinned_node_id: Option<u32>,
    pub session_spool: Option<&'a str>,
}

pub enum StepOutcome {
    Completed(CachedNodeRun),
    NeedsInteractive(InteractiveStepSpec),
}

fn read_upstream_bytes(
    from_node: u32,
    want_stderr: bool,
    graph: &GraphState,
    node_cache: &HashMap<u32, CachedNodeRun>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> Vec<u8> {
    let (real_from, tap_mode) = resolve_passthrough_source(graph, from_node);
    let read_err = want_stderr || tap_mode == "stderr";
    if let Some(rec) = node_cache.get(&real_from) {
        let file = if read_err {
            rec.stderr_file.as_deref()
        } else {
            rec.stdout_file.as_deref()
        };
        if let Some(f) = file {
            let cap = if read_err {
                MAX_STDERR_BYTES
            } else {
                MAX_PREVIEW_BYTES
            };
            if let Some((b, _)) = read_bounded_file(f, cap) {
                return b;
            }
        }
        return Vec::new();
    }
    if read_err {
        return Vec::new();
    }
    if let Some(src) = graph.node(real_from) {
        if src.node_type == "container" {
            let sp = src
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or(session_spool);
            if let Some((b, _)) = sp.and_then(read_bounded_spool) {
                return b;
            }
        } else if is_pinned_block_source(src, Some(graph)) {
            let sp = src
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            if let Some((b, _)) = sp.and_then(read_bounded_spool) {
                return b;
            }
        } else if pinned_node_id == Some(real_from) && !src.bypassed {
            if let Some((b, _)) = session_spool.and_then(read_bounded_spool) {
                return b;
            }
        }
    }
    Vec::new()
}

/// Parse first whitespace-separated integer token for `PortMode::Int` (matching Bash `awk 'NR==1{print int($1)}'`).
fn parse_int_capture(raw: &str) -> i64 {
    raw.split_whitespace()
        .next()
        .and_then(|tok| {
            tok.parse::<i64>()
                .ok()
                .or_else(|| tok.parse::<f64>().ok().map(|f| f as i64))
        })
        .unwrap_or(0)
}

/// Execute ONE node in the unified Cached Transport Engine, returning a content-hashed
/// `CachedNodeRun` (or `NeedsInteractive` for floating PTY handoff).
pub fn run_single_node(node_id: u32, ctx: &TransportRunCtx<'_>) -> Result<StepOutcome, String> {
    let graph = ctx.graph;
    let reg = ctx.reg;
    let node_cache = ctx.node_cache;
    let n = graph
        .node(node_id)
        .ok_or_else(|| format!("node {node_id} not found"))?;
    let sig_rep = compute_signatures(
        graph,
        reg,
        ctx.cwd,
        ctx.pinned_node_id,
        ctx.session_spool,
        node_cache,
    );
    let input_sig = sig_rep.input_sigs.get(&node_id).copied().unwrap_or(0);

    let spec_opt = reg.get(&n.node_type).map(|r| &r.spec);
    let effect = spec_opt.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
    let node_name = spec_opt
        .map(|s| s.name.clone())
        .unwrap_or_else(|| n.node_type.clone());

    // 1. Incoming TriggerOk (`&&`) / TriggerFail (`||`) gate check
    if let Some(tw) = graph
        .wires
        .iter()
        .find(|w| w.to_node == n.id && matches!(w.role, WireRole::TriggerOk | WireRole::TriggerFail))
    {
        let (real_from, _) = resolve_passthrough_source(graph, tw.from_node);
        let up_state: Option<(bool, i32)> = node_cache
            .get(&real_from)
            .map(|up| (up.gated, up.exit_code))
            .or_else(|| {
                graph.node(real_from).and_then(|sn| {
                    if sn.node_type == "container" {
                        let rc = sn
                            .fields
                            .get("exit_code")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0) as i32;
                        Some((false, rc))
                    } else if sn.node_type == "in" || is_pinned_block_source(sn, Some(graph)) {
                        Some((false, 0))
                    } else {
                        None
                    }
                })
            });
        if let Some((up_gated, up_code)) = up_state {
            let should_run = !up_gated
                && ((tw.role == WireRole::TriggerOk && up_code == 0)
                    || (tw.role == WireRole::TriggerFail && up_code != 0));
            if !should_run {
                let output_sig = compute_output_sig(&[], &[], up_code, true, 0, 0);
                return Ok(StepOutcome::Completed(CachedNodeRun {
                    scope: NodeScope {
                        status_text: if tw.role == WireRole::TriggerFail {
                            "skipped (exit 0)".into()
                        } else {
                            format!("halted (exit {up_code})")
                        },
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up_code,
                    duration_ms: 0,
                    gated: true,
                    input_sig,
                    output_sig,
                    total_out_bytes: 0,
                    total_out_lines: 0,
                }));
            }
        }
    }

    // 2. Incoming stdin bytes from Pipe / Stderr / List (propagating upstream `gated`)
    let in_wire = graph.wires.iter().find(|w| {
        w.to_node == n.id && matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List)
    });
    if let Some(iw) = in_wire {
        let (real_from, _) = resolve_passthrough_source(graph, iw.from_node);
        if let Some(up) = node_cache.get(&real_from) {
            if up.gated {
                let output_sig = compute_output_sig(&[], &[], up.exit_code, true, 0, 0);
                return Ok(StepOutcome::Completed(CachedNodeRun {
                    scope: NodeScope {
                        status_text: "gated (upstream halted)".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up.exit_code,
                    duration_ms: 0,
                    gated: true,
                    input_sig,
                    output_sig,
                    total_out_bytes: 0,
                    total_out_lines: 0,
                }));
            }
        }
    }
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_upstream_bytes(
            iw.from_node,
            iw.role == WireRole::Stderr || iw.from_port == "stderr",
            graph,
            node_cache,
            ctx.pinned_node_id,
            ctx.session_spool,
        )
    } else {
        Vec::new()
    };
    let in_lines = count_lines(&in_bytes);

    // 3. Bypassed / Muted pass-through (also cleanly passes empty exit 0 when unwired!)
    if n.bypassed {
        let up_rec = in_wire.and_then(|iw| {
            let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
            node_cache.get(&rf)
        });
        let container_exit = in_wire.and_then(|iw| {
            let (rf, _) = resolve_passthrough_source(graph, iw.from_node);
            graph
                .node(rf)
                .filter(|u| u.node_type == "container")
                .and_then(|u| u.fields.get("exit_code").and_then(|v| v.as_i64()).map(|c| c as i32))
        });
        let up_code = up_rec
            .map(|r| r.exit_code)
            .or(container_exit)
            .unwrap_or(0);
        let from_stderr_wire = in_wire
            .map(|iw| iw.role == WireRole::Stderr || iw.from_port == "stderr")
            .unwrap_or(false);
        let up_failed = if from_stderr_wire {
            false
        } else {
            up_rec
                .map(|r| r.scope.exit_failed)
                .unwrap_or(container_exit.map(|c| c != 0).unwrap_or(false))
        };
        let stdout_file = if !in_bytes.is_empty() {
            write_debug_spool(ctx.session_id, n.id, "out", &in_bytes).ok()
        } else {
            None
        };
        let (stderr_file, stderr_bytes, stderr_head) = if from_stderr_wire {
            (None, Vec::new(), Vec::new())
        } else if let Some(ur) = up_rec {
            let eb = ur
                .stderr_file
                .as_deref()
                .and_then(|p| read_bounded_file(p, MAX_STDERR_BYTES))
                .map(|(b, _)| b)
                .unwrap_or_default();
            let ef = if !eb.is_empty() {
                write_debug_spool(ctx.session_id, n.id, "err", &eb).ok()
            } else {
                None
            };
            (ef, eb, ur.scope.stderr_head.clone())
        } else {
            (None, Vec::new(), Vec::new())
        };
        let head = head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES);
        let total_b = in_bytes.len();
        let output_sig = compute_output_sig(&in_bytes, &stderr_bytes, up_code, false, total_b, in_lines);
        return Ok(StepOutcome::Completed(CachedNodeRun {
            scope: NodeScope {
                in_lines,
                out_lines: in_lines,
                out_bytes: total_b,
                in_head: head.clone(),
                out_head: head,
                stderr_head,
                exit_code: Some(up_code),
                exit_failed: up_failed,
                duration_ms: Some(0),
                status_text: "muted (pass-through)".into(),
                pinned: false,
                lifecycle: "muted".into(),
                scope_mode: "stream".into(),
            },
            stdout_file,
            stderr_file,
            exit_code: up_code,
            duration_ms: 0,
            gated: false,
            input_sig,
            output_sig,
            total_out_bytes: total_b,
            total_out_lines: in_lines,
        }));
    }

    // 3b. Pinned `block` or pinned session anchor: serve pinned spool directly (zero subprocess)
    if is_pinned_block_source(n, Some(graph)) {
        let sp_path = n.fields.get("spool_path").and_then(|v| v.as_str()).unwrap_or("");
        if let Some((bytes, lines)) = read_bounded_spool(sp_path) {
            let stdout_file = write_debug_spool(ctx.session_id, n.id, "out", &bytes).ok();
            let out_len = bytes.len();
            let output_sig = compute_output_sig(&bytes, &[], 0, false, out_len, lines);
            return Ok(StepOutcome::Completed(CachedNodeRun {
                scope: NodeScope {
                    in_lines: 0,
                    out_lines: lines,
                    out_bytes: out_len,
                    in_head: Vec::new(),
                    out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                    stderr_head: Vec::new(),
                    exit_code: Some(0),
                    exit_failed: false,
                    duration_ms: Some(0),
                    status_text: format!("pinned ({lines} lines)"),
                    pinned: true,
                    lifecycle: "done_ok".into(),
                    scope_mode: "stream".into(),
                },
                stdout_file,
                stderr_file: None,
                exit_code: 0,
                duration_ms: 0,
                gated: false,
                input_sig,
                output_sig,
                total_out_bytes: out_len,
                total_out_lines: lines,
            }));
        }
        let err_msg = b"pinned spool missing";
        let output_sig = compute_output_sig(&[], err_msg, 1, false, 0, 0);
        return Ok(StepOutcome::Completed(CachedNodeRun {
            scope: NodeScope {
                in_lines: 0,
                out_lines: 0,
                out_bytes: 0,
                in_head: Vec::new(),
                out_head: Vec::new(),
                stderr_head: vec!["pinned spool missing".into()],
                exit_code: Some(1),
                exit_failed: true,
                duration_ms: Some(0),
                status_text: "pinned spool missing".into(),
                pinned: true,
                lifecycle: "done_err".into(),
                scope_mode: "stderr".into(),
            },
            stdout_file: None,
            stderr_file: None,
            exit_code: 1,
            duration_ms: 0,
            gated: false,
            input_sig,
            output_sig,
            total_out_bytes: 0,
            total_out_lines: 0,
        }));
    }

    // 4. Collect wired scalar/int args from upstream cached outputs (propagating `gated`!)
    let mut wired_args = HashMap::new();
    for cw in graph
        .wires
        .iter()
        .filter(|w| w.to_node == n.id && w.role == WireRole::Capture)
    {
        let (real_from, _) = resolve_passthrough_source(graph, cw.from_node);
        if let Some(up) = node_cache.get(&real_from) {
            if up.gated {
                let output_sig = compute_output_sig(&[], &[], up.exit_code, true, 0, 0);
                return Ok(StepOutcome::Completed(CachedNodeRun {
                    scope: NodeScope {
                        status_text: "gated (arg upstream halted)".into(),
                        lifecycle: "gated".into(),
                        scope_mode: "idle".into(),
                        ..Default::default()
                    },
                    stdout_file: None,
                    stderr_file: None,
                    exit_code: up.exit_code,
                    duration_ms: 0,
                    gated: true,
                    input_sig,
                    output_sig,
                    total_out_bytes: 0,
                    total_out_lines: 0,
                }));
            }
        }
        let arg_bytes = read_upstream_bytes(
            cw.from_node,
            false,
            graph,
            node_cache,
            ctx.pinned_node_id,
            ctx.session_spool,
        );
        let s = String::from_utf8_lossy(&arg_bytes)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        let field = cw.to_port.strip_prefix("arg:").unwrap_or(&cw.to_port).to_string();
        let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
        if mode == PortMode::Int {
            let num = parse_int_capture(&s);
            wired_args.insert(field, num.to_string());
        } else {
            wired_args.insert(field, crate::quoting::quote_arg(&s));
        }
    }

    let exec_cmd = if n.node_type == "block" {
        n.fields
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        reg.render_bash(&n.node_type, &n.fields, &wired_args)
    };
    let eff_cwd = effective_node_cwd(n, ctx.cwd);

    // 5. Interactive TUI / prompt node -> hand off to floating Herdr PTY!
    if effect == NodeEffect::Interactive {
        let stdin_file = if !in_bytes.is_empty() {
            write_debug_spool(ctx.session_id, n.id, "in", &in_bytes).ok()
        } else {
            None
        };
        return Ok(StepOutcome::NeedsInteractive(InteractiveStepSpec {
            node_id: n.id,
            node_name,
            cmd: exec_cmd,
            cwd: eff_cwd.to_string(),
            stdin_file,
        }));
    }

    // 6. Execute single node with bounded stdout/stderr & full byte/line totals
    let final_exec_cmd = if in_wire.map(|w| w.role == WireRole::List).unwrap_or(false) {
        let clean = crate::graph::strip_unescaped_trailing_semicolon(exec_cmd.trim());
        if clean.contains('\n') || clean.contains('#') {
            format!("while IFS= read -r item; do\n{clean}\ndone")
        } else {
            format!("while IFS= read -r item; do {clean}; done")
        }
    } else {
        exec_cmd
    };
    match run_bash_bounded(&final_exec_cmd, eff_cwd, &in_bytes, RUN_IN_MATRIX_TIMEOUT_MS) {
        Ok(res) => {
            let stdout_file = write_debug_spool(ctx.session_id, n.id, "out", &res.out).ok();
            let stderr_file = if !res.err.is_empty() {
                write_debug_spool(ctx.session_id, n.id, "err", &res.err).ok()
            } else {
                None
            };
            let err_head = head_lines(&res.err, MAX_STDERR_HEAD_LINES);
            let failed = spec_opt
                .map(|sp| sp.is_exit_failed(res.exit_code))
                .unwrap_or(res.exit_code != 0);
            let meaning = spec_opt
                .map(|sp| sp.exit_meaning(res.exit_code))
                .unwrap_or_else(|| format!("exit {}", res.exit_code));
            let output_sig = compute_output_sig(
                &res.out,
                &res.err,
                res.exit_code,
                false,
                res.total_out_bytes,
                res.total_out_lines,
            );
            Ok(StepOutcome::Completed(CachedNodeRun {
                scope: NodeScope {
                    in_lines,
                    out_lines: res.total_out_lines,
                    out_bytes: res.total_out_bytes,
                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                    out_head: head_lines(&res.out, MAX_SCOPE_HEAD_LINES),
                    stderr_head: err_head.clone(),
                    exit_code: Some(res.exit_code),
                    exit_failed: failed,
                    duration_ms: Some(res.duration_ms),
                    status_text: meaning,
                    pinned: false,
                    lifecycle: if !failed && err_head.is_empty() {
                        "done_ok"
                    } else {
                        "done_err"
                    }
                    .into(),
                    scope_mode: "stream".into(),
                },
                stdout_file,
                stderr_file,
                exit_code: res.exit_code,
                duration_ms: res.duration_ms,
                gated: false,
                input_sig,
                output_sig,
                total_out_bytes: res.total_out_bytes,
                total_out_lines: res.total_out_lines,
            }))
        }
        Err((rc, ms, msg)) => {
            let output_sig = compute_output_sig(&[], msg.as_bytes(), rc, false, 0, 0);
            Ok(StepOutcome::Completed(CachedNodeRun {
                scope: NodeScope {
                    in_lines,
                    in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
                    stderr_head: vec![msg],
                    exit_code: Some(rc),
                    exit_failed: true,
                    duration_ms: Some(ms),
                    status_text: "error".into(),
                    lifecycle: "done_err".into(),
                    scope_mode: "stderr".into(),
                    ..Default::default()
                },
                stdout_file: None,
                stderr_file: None,
                exit_code: rc,
                duration_ms: ms,
                gated: false,
                input_sig,
                output_sig,
                total_out_bytes: 0,
                total_out_lines: 0,
            }))
        }
    }
}

/// Convert captured files from an Interactive Floating-PTY node back into a content-hashed `CachedNodeRun`.
pub fn record_interactive_node(
    node_id: u32,
    ctx: &TransportRunCtx<'_>,
    stdout_file_in: &str,
    stderr_file_in: &str,
    exit_code: i32,
    duration_ms: u64,
) -> CachedNodeRun {
    let graph = ctx.graph;
    let reg = ctx.reg;
    let sig_rep = compute_signatures(
        graph,
        reg,
        ctx.cwd,
        ctx.pinned_node_id,
        ctx.session_spool,
        ctx.node_cache,
    );
    let input_sig = sig_rep.input_sigs.get(&node_id).copied().unwrap_or(0);
    let spec_opt = graph
        .node(node_id)
        .and_then(|n| reg.get(&n.node_type))
        .map(|r| &r.spec);
    let in_wire = graph.wires.iter().find(|w| {
        w.to_node == node_id && matches!(w.role, WireRole::Pipe | WireRole::Stderr | WireRole::List)
    });
    let in_bytes: Vec<u8> = if let Some(iw) = in_wire {
        read_upstream_bytes(
            iw.from_node,
            iw.role == WireRole::Stderr || iw.from_port == "stderr",
            graph,
            ctx.node_cache,
            ctx.pinned_node_id,
            ctx.session_spool,
        )
    } else {
        Vec::new()
    };
    let out_bytes = if !stdout_file_in.is_empty() && is_allowed_capture_path(stdout_file_in) {
        read_bounded_file(stdout_file_in, MAX_PREVIEW_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let err_bytes = if !stderr_file_in.is_empty() && is_allowed_capture_path(stderr_file_in) {
        read_bounded_file(stderr_file_in, MAX_STDERR_BYTES)
            .map(|(b, _)| b)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let stdout_file = write_debug_spool(ctx.session_id, node_id, "out", &out_bytes).ok();
    let stderr_file = if !err_bytes.is_empty() {
        write_debug_spool(ctx.session_id, node_id, "err", &err_bytes).ok()
    } else {
        None
    };
    let out_lines = count_lines(&out_bytes);
    let out_len = out_bytes.len();
    let err_head = head_lines(&err_bytes, MAX_STDERR_HEAD_LINES);
    let failed = spec_opt
        .map(|sp| sp.is_exit_failed(exit_code))
        .unwrap_or(exit_code != 0);
    let meaning = spec_opt
        .map(|sp| sp.exit_meaning(exit_code))
        .unwrap_or_else(|| format!("exit {exit_code}"));
    let output_sig = compute_output_sig(&out_bytes, &err_bytes, exit_code, false, out_len, out_lines);
    CachedNodeRun {
        scope: NodeScope {
            in_lines: count_lines(&in_bytes),
            out_lines,
            out_bytes: out_len,
            in_head: head_lines(&in_bytes, MAX_SCOPE_HEAD_LINES),
            out_head: head_lines(&out_bytes, MAX_SCOPE_HEAD_LINES),
            stderr_head: err_head.clone(),
            exit_code: Some(exit_code),
            exit_failed: failed,
            duration_ms: Some(duration_ms),
            status_text: format!("pty · {meaning}"),
            pinned: false,
            lifecycle: if !failed && err_head.is_empty() {
                "done_ok"
            } else {
                "done_err"
            }
            .into(),
            scope_mode: "stream".into(),
        },
        stdout_file,
        stderr_file,
        exit_code,
        duration_ms,
        gated: false,
        input_sig,
        output_sig,
        total_out_bytes: out_len,
        total_out_lines: out_lines,
    }
}

// ---- Zero-exec View Projection (`scopes`, `cache_states`, `effects`) --------

pub struct TransportProjection {
    pub scopes: HashMap<u32, NodeScope>,
    pub cache_states: HashMap<u32, String>,
    pub effects: Vec<EffectReceipt>,
    pub stale_count: usize,
    pub cached_count: usize,
}

struct OwnedOutSource {
    from_node: u32,
    from_port: String,
    to_port: String,
    is_stderr_wire: bool,
    bytes: Vec<u8>,
    stderr_head: Vec<String>,
    exit_code: Option<i32>,
    exit_failed: bool,
    duration_ms: Option<u64>,
    total_out_bytes: usize,
    total_out_lines: usize,
}

fn collect_out_sources(
    wires: &[&GraphWire],
    node_cache: &HashMap<u32, CachedNodeRun>,
    graph: &GraphState,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> Vec<OwnedOutSource> {
    let mut out = Vec::new();
    for iw in wires {
        let (rf, tap_mode) = resolve_passthrough_source(graph, iw.from_node);
        let is_err = tap_mode == "stderr" || iw.role == WireRole::Stderr || iw.from_port == "stderr";
        if let Some(rec) = node_cache.get(&rf) {
            if rec.gated {
                continue;
            }
            let b = read_upstream_bytes(
                iw.from_node,
                is_err,
                graph,
                node_cache,
                pinned_node_id,
                session_spool,
            );
            let tb = if is_err {
                b.len()
            } else {
                rec.total_out_bytes.max(b.len())
            };
            let tl = if is_err {
                count_lines(&b)
            } else {
                rec.total_out_lines.max(count_lines(&b))
            };
            out.push(OwnedOutSource {
                from_node: rf,
                from_port: iw.from_port.clone(),
                to_port: iw.to_port.clone(),
                is_stderr_wire: is_err,
                bytes: b,
                stderr_head: rec.scope.stderr_head.clone(),
                exit_code: Some(rec.exit_code),
                exit_failed: rec.scope.exit_failed,
                duration_ms: Some(rec.duration_ms),
                total_out_bytes: tb,
                total_out_lines: tl,
            });
        } else if let Some(sn) = graph.node(rf) {
            if sn.node_type == "container"
                || is_pinned_block_source(sn, Some(graph))
                || (pinned_node_id == Some(rf) && session_spool.is_some() && !sn.bypassed)
            {
                let b = read_upstream_bytes(
                    iw.from_node,
                    is_err,
                    graph,
                    node_cache,
                    pinned_node_id,
                    session_spool,
                );
                let rc = if sn.node_type == "container" {
                    sn.fields
                        .get("exit_code")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0) as i32
                } else {
                    0
                };
                let tl = count_lines(&b);
                let tb = b.len();
                out.push(OwnedOutSource {
                    from_node: rf,
                    from_port: iw.from_port.clone(),
                    to_port: iw.to_port.clone(),
                    is_stderr_wire: is_err,
                    bytes: b,
                    stderr_head: Vec::new(),
                    exit_code: Some(rc),
                    exit_failed: rc != 0,
                    duration_ms: Some(0),
                    total_out_bytes: tb,
                    total_out_lines: tl,
                });
            }
        }
    }
    out
}

fn as_out_wire_sources(owned: &[OwnedOutSource]) -> Vec<OutWireSource<'_>> {
    owned
        .iter()
        .map(|x| OutWireSource {
            from_node: x.from_node,
            from_port: x.from_port.as_str(),
            to_port: x.to_port.as_str(),
            is_stderr_wire: x.is_stderr_wire,
            bytes: x.bytes.as_slice(),
            stderr_head: x.stderr_head.as_slice(),
            exit_code: x.exit_code,
            exit_failed: x.exit_failed,
            duration_ms: x.duration_ms,
        })
        .collect()
}

/// Pure zero-subprocess projection of `node_cache` + pinned anchors (`IN`, `Container`, pinned `Block`)
/// onto `scopes`, `cache_states`, `effects`, `stale_count`, and `cached_count`.
pub fn project_transport_view(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
    node_cache: &HashMap<u32, CachedNodeRun>,
) -> TransportProjection {
    let sig_rep = compute_signatures(graph, reg, cwd, pinned_node_id, session_spool, node_cache);
    let cache_states = sig_rep.cache_states;
    let gate_allowed: Option<HashSet<u32>> = graph.gate_node_id.map(|gid| graph.ancestors_of(gid));
    let mut scopes: HashMap<u32, NodeScope> = HashMap::with_capacity(graph.nodes.len());
    let mut gated_nodes: HashSet<u32> = HashSet::new();

    // 1. Project anchors + cached executable nodes (0 subprocesses!)
    for n in &graph.nodes {
        let is_gate_blocked = gate_allowed
            .as_ref()
            .map(|a| !a.contains(&n.id) && !matches!(n.node_type.as_str(), "in" | "container"))
            .unwrap_or(false);
        if is_gate_blocked {
            gated_nodes.insert(n.id);
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "gated".into(),
                    lifecycle: "gated".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        }

        if n.node_type == "in" {
            let short_cwd = if let Ok(home) = std::env::var("HOME") {
                if cwd == home {
                    "~".to_string()
                } else if let Some(rest) = cwd.strip_prefix(&format!("{home}/")) {
                    format!("~/{rest}")
                } else {
                    cwd.to_string()
                }
            } else {
                cwd.to_string()
            };
            scopes.insert(
                n.id,
                NodeScope {
                    out_head: vec![short_cwd.clone()],
                    exit_code: Some(0),
                    exit_failed: false,
                    duration_ms: Some(0),
                    status_text: format!("cwd: {short_cwd}"),
                    lifecycle: "done_ok".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        }

        if n.node_type == "container" {
            let sp = n
                .fields
                .get("spool_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or(session_spool);
            let (bytes, lines) = sp.and_then(read_bounded_spool).unwrap_or_else(|| (Vec::new(), 0));
            let rc = n
                .fields
                .get("exit_code")
                .and_then(|v| v.as_i64())
                .unwrap_or(0) as i32;
            let out_bytes = bytes.len();
            scopes.insert(
                n.id,
                NodeScope {
                    out_lines: lines,
                    out_bytes,
                    out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                    exit_code: Some(rc),
                    exit_failed: rc != 0,
                    duration_ms: Some(0),
                    status_text: format!("pinned ({lines} lines)"),
                    pinned: true,
                    lifecycle: if rc == 0 {
                        "done_ok".into()
                    } else {
                        "done_err".into()
                    },
                    scope_mode: "stream".into(),
                    ..Default::default()
                },
            );
            continue;
        }

        if matches!(n.node_type.as_str(), "tap" | "out") {
            continue;
        }

        // Instant zero-exec pinned `block` or pinned session anchor
        if !n.bypassed && is_pinned_block_source(n, Some(graph)) {
            let sp = n.fields.get("spool_path").and_then(|v| v.as_str()).unwrap_or("");
            if let Some((bytes, lines)) = read_bounded_spool(sp) {
                let out_bytes = bytes.len();
                scopes.insert(
                    n.id,
                    NodeScope {
                        out_lines: lines,
                        out_bytes,
                        out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                        exit_code: Some(0),
                        exit_failed: false,
                        duration_ms: Some(0),
                        status_text: format!("pinned ({lines} lines)"),
                        pinned: true,
                        lifecycle: "done_ok".into(),
                        scope_mode: "stream".into(),
                        ..Default::default()
                    },
                );
                continue;
            }
        }
        if !n.bypassed && pinned_node_id == Some(n.id) && session_spool.is_some() {
            if let Some((bytes, lines)) = session_spool.and_then(read_bounded_spool) {
                let out_bytes = bytes.len();
                scopes.insert(
                    n.id,
                    NodeScope {
                        out_lines: lines,
                        out_bytes,
                        out_head: head_lines(&bytes, MAX_SCOPE_HEAD_LINES),
                        exit_code: Some(0),
                        exit_failed: false,
                        duration_ms: Some(0),
                        status_text: format!("pinned ({lines} lines)"),
                        pinned: true,
                        lifecycle: "done_ok".into(),
                        scope_mode: "stream".into(),
                        ..Default::default()
                    },
                );
                continue;
            }
        }

        // Serve cached output (for BOTH `"fresh"` AND `"stale"` so previous output stays visible!)
        if let Some(rec) = node_cache.get(&n.id) {
            if rec.gated {
                gated_nodes.insert(n.id);
            }
            scopes.insert(n.id, rec.scope.clone());
        } else if n.bypassed {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "muted".into(),
                    lifecycle: "muted".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
        } else if let Some(missing_label) = reg.get(&n.node_type).and_then(|r| {
            r.spec.ui.controls.iter().find_map(|c| {
                if !c.required {
                    return None;
                }
                let arg_port = format!("arg:{}", c.field);
                let wired = graph
                    .wires
                    .iter()
                    .any(|w| w.to_node == n.id && w.to_port == arg_port);
                if wired {
                    return None;
                }
                let is_empty = match n.fields.get(&c.field) {
                    None | Some(serde_json::Value::Null) => true,
                    Some(serde_json::Value::String(s)) => s.trim().is_empty(),
                    _ => false,
                };
                if is_empty {
                    Some(c.label.clone())
                } else {
                    None
                }
            })
        }) {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: format!("needs {missing_label}"),
                    lifecycle: "waiting".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
        } else {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "press Play".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
        }
    }

    // 2. Project `Tap` scopes from upstream cached/pinned scopes (handling gated & stale Taps cleanly!)
    for n in &graph.nodes {
        if n.node_type != "tap" || scopes.contains_key(&n.id) {
            continue;
        }
        let Some(iw) = graph.wires.iter().find(|w| w.to_node == n.id) else {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "waiting".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        };
        let (real_from, tap_mode) = resolve_passthrough_source(graph, iw.from_node);
        if gated_nodes.contains(&real_from) {
            gated_nodes.insert(n.id);
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "gated".into(),
                    lifecycle: "gated".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        }
        let Some(up_sc) = scopes.get(&real_from).cloned() else {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "press Play".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        };
        if up_sc.lifecycle == "idle" && up_sc.exit_code.is_none() && up_sc.out_lines == 0 {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "press Play".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "idle".into(),
                    ..Default::default()
                },
            );
            continue;
        }
        let mode = resolve_tap_mode(iw, if tap_mode != "stream" { Some(tap_mode) } else { None });
        let src_name = graph
            .node(real_from)
            .and_then(|u| {
                reg.get(&u.node_type)
                    .map(|r| r.spec.name.as_str())
                    .or(Some(u.node_type.as_str()))
            })
            .unwrap_or("node");
        let is_stale = cache_states.get(&n.id).map(|s| s == "stale").unwrap_or(false);
        let scope = build_tap_scope(
            mode,
            src_name,
            &up_sc.status_text,
            &[],
            &[],
            &up_sc.out_head,
            &up_sc.stderr_head,
            up_sc.exit_code,
            up_sc.exit_failed,
            up_sc.duration_ms,
            if is_stale { "stale · " } else { "" },
            Some(up_sc.out_lines),
            Some(up_sc.out_bytes),
        );
        scopes.insert(n.id, scope);
    }

    // 3. Project `OUT` scopes from upstream cached/pinned outputs
    for n in &graph.nodes {
        if n.node_type != "out" || scopes.contains_key(&n.id) {
            continue;
        }
        let in_wires: Vec<&GraphWire> = graph.wires.iter().filter(|w| w.to_node == n.id).collect();
        if in_wires.is_empty() {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "disconnected".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "stream".into(),
                    ..Default::default()
                },
            );
            continue;
        }
        let owned = collect_out_sources(&in_wires, node_cache, graph, pinned_node_id, session_spool);
        if owned.is_empty() {
            scopes.insert(
                n.id,
                NodeScope {
                    status_text: "press Play".into(),
                    lifecycle: "idle".into(),
                    scope_mode: "stream".into(),
                    ..Default::default()
                },
            );
            continue;
        }
        let total_lines_sum: usize = owned
            .iter()
            .filter(|s| s.to_port != "stderr" && s.to_port != "exit")
            .map(|s| s.total_out_lines)
            .sum();
        let total_bytes_sum: usize = owned
            .iter()
            .filter(|s| s.to_port != "stderr" && s.to_port != "exit")
            .map(|s| s.total_out_bytes)
            .sum();
        let sources = as_out_wire_sources(&owned);
        let (combined_out, combined_err, final_code, any_failed, total_ms) =
            aggregate_out_sources(&sources);
        let out_lines = total_lines_sum.max(count_lines(&combined_out));
        let out_bytes = total_bytes_sum.max(combined_out.len());
        let out_head = head_lines(&combined_out, MAX_SCOPE_HEAD_LINES);
        let has_err = !combined_err.is_empty() || any_failed;
        let is_stale = cache_states.get(&n.id).map(|s| s == "stale").unwrap_or(false);
        scopes.insert(
            n.id,
            NodeScope {
                in_lines: out_lines,
                out_lines,
                out_bytes,
                in_head: out_head.clone(),
                out_head,
                stderr_head: combined_err,
                exit_code: final_code.or(Some(0)),
                exit_failed: any_failed,
                duration_ms: Some(total_ms),
                status_text: if is_stale {
                    format!("stale · {out_lines} ln")
                } else if out_lines > 0 {
                    format!("{out_lines} ln · {}", format_bytes(out_bytes))
                } else if has_err {
                    format!("exit {}", final_code.unwrap_or(1))
                } else {
                    "0 ln".into()
                },
                pinned: false,
                lifecycle: if has_err { "done_err" } else { "done_ok" }.into(),
                scope_mode: "stream".into(),
            },
        );
    }

    // 4. Compute active routed stale / cached counts for DAW Transport Bar
    let active_order = compute_step_order(graph, reg);
    let mut stale_count = 0usize;
    let mut cached_count = 0usize;
    for nid in &active_order {
        match cache_states.get(nid).map(|s| s.as_str()) {
            Some("stale") => {
                stale_count += 1;
                cached_count += 1;
            }
            Some("fresh") => {
                cached_count += 1;
            }
            _ => {}
        }
    }

    // 5. Build honest Effect Receipts (with `executed: true` whenever the risky node is `"fresh"` & exit 0!)
    let effects = evaluate_effect_receipts(graph, reg, cwd, &gated_nodes, &cache_states, node_cache);

    TransportProjection {
        scopes,
        cache_states,
        effects,
        stale_count,
        cached_count,
    }
}

/// Synthesize a `RunResult` from `node_cache` + pinned anchors (`OUT`, `gate_node_id`, or terminal/interactive sinks).
pub fn synthesize_run_result(
    order: &[u32],
    node_cache: &HashMap<u32, CachedNodeRun>,
    graph: &GraphState,
    reg: &NodeRegistry,
    meta: RunResultMeta<'_>,
    pinned_node_id: Option<u32>,
    session_spool: Option<&str>,
) -> RunResult {
    let mut total_ms = 0u64;
    for &nid in order {
        if let Some(rec) = node_cache.get(&nid) {
            total_ms = total_ms.saturating_add(rec.duration_ms);
        }
    }

    // Case A: Active Gate (`gate_node_id`) -> synthesize output directly from the gated node!
    if let Some(gid) = graph.gate_node_id {
        if let Some(rec) = node_cache.get(&gid) {
            let fo = read_upstream_bytes(gid, false, graph, node_cache, pinned_node_id, session_spool);
            let mut rr = build_run_result_from_bytes(
                &fo,
                &[],
                RunResultMeta {
                    exit_code: rec.exit_code,
                    duration_ms: total_ms,
                    ..meta
                },
            );
            rr.stderr_lines = rec.scope.stderr_head.clone();
            rr.total_bytes = rec.total_out_bytes.max(fo.len());
            rr.total_stdout_lines = rec.total_out_lines.max(count_lines(&fo));
            return rr;
        }
    }

    let mut out_nodes: Vec<&GraphNode> = graph
        .nodes
        .iter()
        .filter(|n| n.node_type == "out")
        .collect();
    out_nodes.sort_by_key(|n| (n.gy, n.gx, n.id));

    let mut all_out_wires: Vec<&GraphWire> = Vec::new();
    for on in &out_nodes {
        all_out_wires.extend(graph.wires.iter().filter(|w| w.to_node == on.id));
    }

    let (final_out, final_err_lines, final_code, true_bytes, true_lines) = if !all_out_wires.is_empty() {
        let owned = collect_out_sources(&all_out_wires, node_cache, graph, pinned_node_id, session_spool);
        let mut t_bytes: usize = owned
            .iter()
            .filter(|s| s.to_port != "stderr" && s.to_port != "exit")
            .map(|s| s.total_out_bytes)
            .sum();
        let mut t_lines: usize = owned
            .iter()
            .filter(|s| s.to_port != "stderr" && s.to_port != "exit")
            .map(|s| s.total_out_lines)
            .sum();
        let sources = as_out_wire_sources(&owned);
        let (mut co, mut ce_lines, fc, _af, _ms) = aggregate_out_sources(&sources);
        let mut code = fc.unwrap_or(0);

        // Surface failures from ALL routed sinks, AND append stdout from standalone routed
        // Interactive nodes (like `ask-name` not wired into `OUT`) so floating-PTY output
        // shows up in `RUN OUTPUT` just like a real bash run!
        let wired_to_out: HashSet<u32> = owned.iter().map(|s| s.from_node).collect();
        for &nid in order {
            let Some(rec) = node_cache.get(&nid) else {
                continue;
            };
            if rec.gated {
                continue;
            }
            if rec.scope.exit_failed && code == 0 {
                code = rec.exit_code;
            }
            if rec.scope.exit_failed {
                for l in &rec.scope.stderr_head {
                    if ce_lines.len() < MAX_STDERR_HEAD_LINES && !ce_lines.contains(l) {
                        ce_lines.push(l.clone());
                    }
                }
            }
            let is_standalone_interactive = !wired_to_out.contains(&nid)
                && !graph.wires.iter().any(|w| w.from_node == nid)
                && graph
                    .node(nid)
                    .and_then(|n| reg.get(&n.node_type))
                    .map(|r| r.spec.effect == NodeEffect::Interactive)
                    .unwrap_or(false);
            if is_standalone_interactive {
                let extra = read_upstream_bytes(nid, false, graph, node_cache, pinned_node_id, session_spool);
                if !extra.is_empty() {
                    if !co.is_empty() && co.last() != Some(&b'\n') {
                        co.push(b'\n');
                    }
                    let rem = MAX_PREVIEW_BYTES.saturating_sub(co.len());
                    let take_n = extra.len().min(rem);
                    co.extend_from_slice(&extra[..take_n]);
                    t_bytes = t_bytes.saturating_add(rec.total_out_bytes.max(extra.len()));
                    t_lines = t_lines.saturating_add(rec.total_out_lines.max(count_lines(&extra)));
                }
            }
        }
        (co, ce_lines, code, t_bytes, t_lines)
    } else if let Some(&last_id) = order.last() {
        if let Some(rec) = node_cache.get(&last_id) {
            let fo = read_upstream_bytes(last_id, false, graph, node_cache, pinned_node_id, session_spool);
            let mut fe = rec.scope.stderr_head.clone();
            let mut code = rec.exit_code;
            for &nid in order {
                if let Some(r) = node_cache.get(&nid) {
                    if !r.gated && r.scope.exit_failed && code == 0 {
                        code = r.exit_code;
                    }
                    if !r.gated && r.scope.exit_failed {
                        for l in &r.scope.stderr_head {
                            if fe.len() < MAX_STDERR_HEAD_LINES && !fe.contains(l) {
                                fe.push(l.clone());
                            }
                        }
                    }
                }
            }
            let tb = rec.total_out_bytes.max(fo.len());
            let tl = rec.total_out_lines.max(count_lines(&fo));
            (fo, fe, code, tb, tl)
        } else {
            (Vec::new(), Vec::new(), 0, 0, 0)
        }
    } else {
        (Vec::new(), Vec::new(), 0, 0, 0)
    };

    let mut rr = build_run_result_from_bytes(
        &final_out,
        &[],
        RunResultMeta {
            exit_code: final_code,
            duration_ms: total_ms,
            ..meta
        },
    );
    rr.stderr_lines = final_err_lines;
    rr.total_bytes = true_bytes.max(final_out.len());
    rr.total_stdout_lines = true_lines.max(count_lines(&final_out));
    rr
}

// ---- Side-Effect Ledger (EffectReceipts) -----------------------------------

fn evaluate_effect_receipts(
    graph: &GraphState,
    reg: &NodeRegistry,
    cwd: &str,
    gated_nodes: &HashSet<u32>,
    cache_states: &HashMap<u32, String>,
    node_cache: &HashMap<u32, CachedNodeRun>,
) -> Vec<EffectReceipt> {
    let routed = graph.active_routed_nodes(reg);
    let mut ordered: Vec<&GraphNode> = graph.nodes.iter().collect();
    ordered.sort_by_key(|n| (n.gy, n.gx, n.id));
    let mut receipts = Vec::new();

    for n in ordered {
        if n.bypassed || gated_nodes.contains(&n.id) || n.node_type == "tap" {
            continue;
        }
        if let Some(ref rset) = routed {
            if !rset.contains(&n.id) {
                continue;
            }
        }
        if !is_node_risky(n, reg) {
            continue;
        }
        let spec = reg.get(&n.node_type).map(|r| &r.spec);
        let node_name = spec
            .map(|s| s.name.clone())
            .unwrap_or_else(|| n.node_type.clone());
        let cmd = reg.render_bash(&n.node_type, &n.fields, &HashMap::new());
        let low = cmd.trim().to_ascii_lowercase();
        let (action, summary, detail_lines) = if low.starts_with("rm ") {
            let mut matched = Vec::new();
            let toks = split_shell_tokens(cmd.trim())
                .unwrap_or_else(|_| cmd.split_whitespace().map(|s| s.to_string()).collect());
            let mut after_eoo = false;
            for tok in toks.into_iter().skip(1) {
                if !after_eoo && tok == "--" {
                    after_eoo = true;
                    continue;
                }
                if !after_eoo && tok.starts_with('-') {
                    continue;
                }
                for m in list_glob_matches(&tok, cwd, 32) {
                    if matched.len() < 32 && !matched.contains(&m) {
                        matched.push(m);
                    }
                }
            }
            let sum = if matched.is_empty() {
                "Would run rm (0 existing local matches)".to_string()
            } else {
                format!("Would delete {} path(s)", matched.len())
            };
            let mut details = vec![format!("$ {cmd}")];
            for m in matched {
                details.push(format!("- {m}"));
            }
            ("DELETE".to_string(), sum, details)
        } else if low.starts_with("curl ") || low.starts_with("wget ") || low.contains(" curl ") {
            (
                "NET".to_string(),
                "Would send network request".to_string(),
                vec![format!("$ {cmd}")],
            )
        } else if low.starts_with("mv ")
            || low.starts_with("cp ")
            || contains_output_redir_hint(&cmd)
        {
            (
                "WRITE".to_string(),
                "Would modify files on disk".to_string(),
                vec![format!("$ {cmd}")],
            )
        } else {
            (
                "EXEC".to_string(),
                "Would execute side-effect command".to_string(),
                vec![format!("$ {cmd}")],
            )
        };
        let executed = cache_states.get(&n.id).map(|s| s == "fresh").unwrap_or(false)
            && node_cache
                .get(&n.id)
                .map(|r| !r.gated && r.exit_code == 0)
                .unwrap_or(false);
        receipts.push(EffectReceipt {
            node_id: n.id,
            node_name,
            action,
            target: cmd.lines().next().unwrap_or("").to_string(),
            summary,
            detail_lines,
            diff_added: 0,
            diff_removed: 0,
            executed,
        });
    }
    receipts
}

/// Lightweight hint for classifying effect receipt action (`WRITE` vs `EXEC`).
fn contains_output_redir_hint(cmd: &str) -> bool {
    let bytes = cmd.as_bytes();
    let mut in_s = false;
    let mut in_d = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_s {
            if b == b'\'' {
                in_s = false;
            }
            i += 1;
            continue;
        }
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if b == b'"' {
            in_d = !in_d;
            i += 1;
            continue;
        }
        if !in_d && b == b'\'' {
            in_s = true;
            i += 1;
            continue;
        }
        if !in_d && b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if !in_d && b == b'>' {
            let after = cmd[i + 1..].trim_start_matches(' ');
            let safe_devnull = i > 0 && bytes[i - 1] == b'2' && after.starts_with("/dev/null");
            let safe_fd = after.starts_with("&1") || after.starts_with("&2");
            if !safe_devnull && !safe_fd {
                return true;
            }
        }
        i += 1;
    }
    false
}
