//! Sub-Grid dive/exit navigation and folded full-bash synthesis.
use crate::graph::{GraphNode, GraphState};
use crate::nodes::NodeRegistry;
use crate::protocol::{Diagnostic, MatrixCommand};
use crate::session::{SessionData, SubGridFrame, UndoSnapshot, MAX_PARENT_UNDO, MAX_SUBGRID_DEPTH};
use crate::shfmt::parse_bash_to_graph;
use serde_json::Value;

pub(super) fn apply_subgrid_cmd(
    sess: &mut SessionData,
    reg: &mut NodeRegistry,
    cmd: MatrixCommand,
    problems: &mut Vec<Diagnostic>,
) -> Result<(), String> {
    match cmd {
        MatrixCommand::DiveSubGrid { node_id, .. } => {
            if sess.subgrid_stack.len() >= MAX_SUBGRID_DEPTH {
                return Err(format!(
                    "max Sub-Grid nesting depth ({MAX_SUBGRID_DEPTH}) reached"
                ));
            }
            let node = sess
                .graph
                .node(node_id)
                .cloned()
                .ok_or_else(|| format!("node {node_id} not found"))?;
            if !can_dive_node_type(&node.node_type) {
                return Err(format!(
                    "node '{}' cannot be opened as a Sub-Grid",
                    node.node_type
                ));
            }

            let body_text = node
                .fields
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let inner_graph = parse_subgrid_lane_body(body_text, reg, problems);
            let label = subgrid_label(&node);

            let parent_graph = std::mem::replace(&mut sess.graph, inner_graph);
            let mut parent_undo = std::mem::take(&mut sess.undo);
            if parent_undo.len() > MAX_PARENT_UNDO {
                let excess = parent_undo.len() - MAX_PARENT_UNDO;
                parent_undo.drain(0..excess);
            }
            let mut parent_redo = std::mem::take(&mut sess.redo);
            if parent_redo.len() > MAX_PARENT_UNDO {
                let excess = parent_redo.len() - MAX_PARENT_UNDO;
                parent_redo.drain(0..excess);
            }
            sess.subgrid_stack.push(SubGridFrame {
                parent_graph,
                parent_undo,
                parent_redo,
                parent_node_id: node_id,
                parent_node_type: node.node_type,
                label,
                lane: "code".to_string(),
            });
        }

        MatrixCommand::ExitSubGrid { to_depth } => {
            if sess.subgrid_stack.is_empty() {
                return Ok(());
            }
            let target = to_depth
                .unwrap_or_else(|| sess.subgrid_stack.len().saturating_sub(1))
                .min(sess.subgrid_stack.len());
            while sess.subgrid_stack.len() > target {
                let Some(mut frame) = sess.subgrid_stack.pop() else {
                    break;
                };
                let before_parent = UndoSnapshot {
                    graph: frame.parent_graph.clone(),
                    pinned_node_id: sess.pinned_node_id,
                    spool_path: sess.spool_path.clone(),
                };
                let changed = fold_into_parent(
                    &mut frame.parent_graph,
                    frame.parent_node_id,
                    &sess.graph,
                    reg,
                );
                sess.graph = frame.parent_graph;
                sess.undo = frame.parent_undo;
                sess.redo = frame.parent_redo;
                if changed {
                    sess.undo.push(before_parent);
                    if sess.undo.len() > crate::session::MAX_UNDO {
                        let excess = sess.undo.len() - crate::session::MAX_UNDO;
                        sess.undo.drain(0..excess);
                    }
                    sess.redo.clear();
                }
            }
        }

        _ => {}
    }
    Ok(())
}

pub(super) fn can_dive_node_type(node_type: &str) -> bool {
    matches!(node_type, "block" | "script")
}

pub(super) fn subgrid_label(n: &GraphNode) -> String {
    if n.node_type == "block" {
        n.fields
            .get("label")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Block")
            .to_string()
    } else {
        "script".to_string()
    }
}

pub(super) fn parse_subgrid_lane_body(
    body_text: &str,
    reg: &NodeRegistry,
    problems: &mut Vec<Diagnostic>,
) -> GraphState {
    let trimmed = body_text.trim();
    if trimmed.is_empty() || trimmed == ":" {
        return GraphState::new();
    }
    match parse_bash_to_graph(trimmed, reg, false) {
        Ok(g) => g,
        Err(e) => {
            problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!("Sub-Grid body opened verbatim: {e}"),
                node_id: None,
                help: None,
            });
            let mut g = GraphState::new();
            g.original_source = Some(trimmed.to_string());
            let mut fields = reg.default_fields("script");
            fields.insert("code".into(), Value::String(trimmed.to_string()));
            let nid = g.alloc_node_id();
            g.nodes.push(GraphNode {
                id: nid,
                node_type: "script".into(),
                gx: 2,
                gy: 2,
                gw: None,
                gh: None,
                fields,
                span: Some((0, trimmed.len())),
                bypassed: false,
                ..Default::default()
            });
            g
        }
    }
}

pub(super) fn fold_into_parent(
    parent_graph: &mut GraphState,
    parent_node_id: u32,
    inner_graph: &GraphState,
    reg: &NodeRegistry,
) -> bool {
    let new_body = if inner_graph.nodes.is_empty() {
        String::new()
    } else {
        inner_graph.emit_bash(reg)
    };
    let mut changed = false;
    if let Some(n) = parent_graph.node_mut(parent_node_id) {
        let old_val = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("");
        if old_val.trim() != new_body.trim() {
            n.fields.insert("code".to_string(), Value::String(new_body));
            changed = true;
        }
    }
    if changed && !parent_graph.dirty_nodes.contains(&parent_node_id) {
        parent_graph.dirty_nodes.push(parent_node_id);
    }
    changed
}

/// Non-destructively fold any active Sub-Grid stack back to the complete root Bash script.
pub fn fold_full_bash(sess: &SessionData, reg: &NodeRegistry) -> String {
    let raw = if sess.subgrid_stack.is_empty() {
        sess.graph.emit_bash(reg)
    } else {
        let mut cur = sess.graph.clone();
        for frame in sess.subgrid_stack.iter().rev() {
            let mut parent = frame.parent_graph.clone();
            fold_into_parent(&mut parent, frame.parent_node_id, &cur, reg);
            cur = parent;
        }
        cur.emit_bash(reg)
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return raw;
    }
    let orig = if sess.orig_cwd.is_empty() { &sess.cwd } else { &sess.orig_cwd };
    if sess.cwd != *orig && !sess.cwd.trim().is_empty() {
        let qcwd = crate::quoting::quote_arg(&sess.cwd);
        // Keep clean 1-liner for simple commands without newlines or `# comments`;
        // use newline-separated verbatim body whenever `\n` or `#` is present so
        // comments, multiline strings, and heredocs are never corrupted!
        if trimmed.contains('\n') || trimmed.contains('#') {
            format!("(\n  cd {qcwd} || exit 1\n{trimmed}\n)")
        } else {
            format!("(cd {qcwd} || exit 1; {trimmed})")
        }
    } else {
        raw
    }
}

