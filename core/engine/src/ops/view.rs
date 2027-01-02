//! `GraphView` projection, cached live preview, diagnostics, wire peek, and stream shape sniffing.
use super::layout::node_grid_size;
use super::subgrid::{can_dive_node_type, fold_full_bash};
use crate::graph::{GraphNode, GraphWire};
use crate::kdl_nodes::{STARTER_KDL_TEMPLATE, STARTER_README_MD, STARTER_RUN_SH};
use crate::nodes::{port_display_label, NodeRegistry};
use crate::preview::{evaluate_live_preview, format_bytes, overlay_debug_scopes};
use crate::protocol::*;
use crate::quoting::{count_glob_matches, split_extra_flags};
use crate::session::{SessionData, SessionViewCache};
use crate::shfmt::script_can_split;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) fn build_view_and_cache(
    sess: &mut SessionData,
    reg: &NodeRegistry,
    problems: Vec<Diagnostic>,
    precomputed_bash: Option<String>,
) -> GraphView {
    let cache_valid = sess
        .view_cache
        .as_ref()
        .map(|c| c.data_rev == sess.data_rev && c.cwd == sess.cwd)
        .unwrap_or(false);
    if !cache_valid {
        let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
            (sess.pinned_node_id, sess.spool_path.as_deref())
        } else {
            (None, None)
        };
        let eval = evaluate_live_preview(&sess.graph, reg, &sess.cwd, pin_id, sp_path);
        let mut can_split_map = HashMap::new();
        for n in &sess.graph.nodes {
            if n.node_type == "script" || n.node_type == "block" {
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("");
                can_split_map.insert(n.id, script_can_split(code, reg));
            } else if n.node_type == "command" {
                let raw = n.fields.get("raw").and_then(|v| v.as_str()).unwrap_or("");
                can_split_map.insert(n.id, script_can_split(raw, reg));
            }
        }
        sess.view_cache = Some(SessionViewCache {
            data_rev: sess.data_rev,
            cwd: sess.cwd.clone(),
            scopes: eval.scopes,
            effects: eval.effects,
            can_split: can_split_map,
        });
    }
    build_view_inner(sess, reg, problems, precomputed_bash)
}

pub fn build_view(
    sess: &SessionData,
    reg: &NodeRegistry,
    problems: Vec<Diagnostic>,
) -> GraphView {
    build_view_inner(sess, reg, problems, None)
}

fn build_view_inner(
    sess: &SessionData,
    reg: &NodeRegistry,
    mut problems: Vec<Diagnostic>,
    precomputed_bash: Option<String>,
) -> GraphView {
    for lp in &reg.load_problems {
        problems.push(lp.clone());
    }

    let bash = precomputed_bash.unwrap_or_else(|| fold_full_bash(sess, reg));
    let (pin_id, sp_path) = if sess.subgrid_stack.is_empty() {
        (sess.pinned_node_id, sess.spool_path.as_deref())
    } else {
        (None, None)
    };
    let cached = sess
        .view_cache
        .as_ref()
        .filter(|c| c.data_rev == sess.data_rev && c.cwd == sess.cwd);
    let (mut scopes, mut effects, cached_can_split) = if let Some(c) = cached {
        (c.scopes.clone(), c.effects.clone(), Some(&c.can_split))
    } else {
        let eval = evaluate_live_preview(&sess.graph, reg, &sess.cwd, pin_id, sp_path);
        (eval.scopes, eval.effects, None)
    };
    if let Some(ref dbg) = sess.debug {
        overlay_debug_scopes(dbg, &sess.graph, reg, &mut scopes, pin_id, sp_path);
    }
    if sess
        .last_run
        .as_ref()
        .map(|r| {
            let fresh = if r.data_rev > 0 {
                r.data_rev == sess.data_rev
            } else {
                r.rev == sess.rev
            };
            fresh && r.exit_code == 0
        })
        .unwrap_or(false)
    {
        for ef in &mut effects {
            ef.executed = true;
        }
    }

    // Pre-index incoming/outgoing wires per node once to avoid O(N * W * P) scans.
    let mut wires_in: HashMap<u32, Vec<&GraphWire>> = HashMap::new();
    let mut wires_out: HashMap<u32, Vec<&GraphWire>> = HashMap::new();
    for w in &sess.graph.wires {
        wires_in.entry(w.to_node).or_default().push(w);
        wires_out.entry(w.from_node).or_default().push(w);
    }

    // Per-node diagnostics: all verbose error/warning copy lives in `problems` (shown in Inspector),
    // while each `NodeView` only carries clean `has_error` / `has_warning` visual hint flags!
    let mut bin_cache: HashMap<String, bool> = HashMap::new();
    let mut missing_bins_by_node: HashMap<u32, Vec<String>> = HashMap::new();
    for n in &sess.graph.nodes {
        let item = reg.get(&n.node_type);
        let spec = item.map(|r| &r.spec);
        let scope = scopes.get(&n.id);
        let in_list = wires_in.get(&n.id).map(|v| v.as_slice()).unwrap_or(&[]);

        if let Some(raw) = n.fields.get("extra_flags").and_then(|v| v.as_str()) {
            if let Err(msg) = split_extra_flags(raw) {
                problems.push(Diagnostic {
                    severity: "error".into(),
                    message: format!("Extra flags: {msg}"),
                    node_id: Some(n.id),
                    help: Some("Use balanced quotes and omit shell separators like ; | >".into()),
                });
            }
        }

        if let Some(sp) = spec {
            let missing = crate::nodes::find_missing_bins_cached(&sp.requires, &mut bin_cache);
            if !missing.is_empty() {
                problems.push(Diagnostic {
                    severity: "warn".into(),
                    message: format!("Missing required CLI tool(s): {}", missing.join(", ")),
                    node_id: Some(n.id),
                    help: Some("Install the tool or update `requires` in node.kdl".into()),
                });
                missing_bins_by_node.insert(n.id, missing);
            }

            // Pre-flight `required=#true` control checks (quiet warning instead of running incomplete command!)
            if !n.bypassed {
                for c in &sp.ui.controls {
                    if !c.required {
                        continue;
                    }
                    let arg_port = format!("arg:{}", c.field);
                    let wired = in_list.iter().any(|w| w.to_port == arg_port);
                    if wired {
                        continue;
                    }
                    let is_empty = match n.fields.get(&c.field) {
                        None | Some(Value::Null) => true,
                        Some(Value::String(s)) => s.trim().is_empty(),
                        _ => false,
                    };
                    if is_empty {
                        problems.push(Diagnostic {
                            severity: "warn".into(),
                            message: format!("Waiting for required input: {}", c.label),
                            node_id: Some(n.id),
                            help: Some(format!("Fill in '{}' or wire its input port", c.label)),
                        });
                    }
                }
            }
        }

        // Detached OUT warning (moves verbose "Wire a stream here" copy into Inspector!)
        if n.node_type == "out" && in_list.is_empty() {
            problems.push(Diagnostic {
                severity: "warn".into(),
                message: "No stream wired to OUT — connect a node to stdout or stderr to emit Bash.".into(),
                node_id: Some(n.id),
                help: Some("Drag an output port into OUT, or dock a node flush on its left edge.".into()),
            });
        }

        // Ambiguous `read` match warning (non-blocking — offers 1-click swap in Inspector!)
        if n.alt_matches.len() >= 2 {
            problems.push(Diagnostic {
                severity: "warn".into(),
                message: format!(
                    "Matched {} nodes ({}) — pick the one you want below",
                    n.alt_matches.len(),
                    n.alt_matches.join(", ")
                ),
                node_id: Some(n.id),
                help: Some("Use the 1-click switcher in the Inspector to swap without losing arguments or wires".into()),
            });
        }

        // Data-driven runtime stderr / exit diagnostics (skip pass-through `tap`, `out`, and muted nodes
        // so one failure never emits 3 duplicate diagnostics or turns `Tap` red on legitimate `grep` exit 1!)
        if let Some(sc) = scope {
            if !n.bypassed && !matches!(n.node_type.as_str(), "tap" | "out") {
                let exit_failed = sc.exit_failed;
                if !sc.stderr_head.is_empty() {
                    let first_err = sc.stderr_head[0].trim();
                    let sev = if exit_failed { "error" } else { "warn" };
                    problems.push(Diagnostic {
                        severity: sev.into(),
                        message: if first_err.is_empty() {
                            format!("Command wrote {} line(s) to stderr", sc.stderr_head.len())
                        } else {
                            first_err.to_string()
                        },
                        node_id: Some(n.id),
                        help: sc.exit_code.map(|c| {
                            let meaning = spec
                                .map(|sp| sp.exit_meaning(c))
                                .unwrap_or_else(|| format!("exit {c}"));
                            format!("Exit {c}: {meaning} (see Live Output / stderr below)")
                        }),
                    });
                } else if let Some(code) = sc.exit_code {
                    if exit_failed {
                        let meaning = spec
                            .map(|sp| sp.exit_meaning(code))
                            .unwrap_or_else(|| format!("Exited with status {code}"));
                        problems.push(Diagnostic {
                            severity: "error".into(),
                            message: format!("Exit {code} — {meaning}"),
                            node_id: Some(n.id),
                            help: Some("Check the node's arguments, file paths, or run.sh".into()),
                        });
                    }
                }
            }
        }
    }

    let mut mutating_nodes = Vec::new();
    let mut touched_files = Vec::new();
    let gate_allowed = sess.graph.gate_node_id.map(|gid| sess.graph.ancestors_of(gid));
    let routed_set = sess.graph.active_routed_nodes(reg);
    let mut has_interactive = false;
    let mut has_breakpoints = false;

    let dbg_opt = sess.debug.as_ref().filter(|d| d.active);
    let dbg_next_id = dbg_opt.and_then(|d| {
        d.paused_node_id
            .or_else(|| d.order.iter().copied().find(|id| !d.completed.contains_key(id)))
    });
    let dbg_waiting_pty_id = dbg_opt
        .and_then(|d| d.pending_interactive.as_ref())
        .map(|p| p.node_id);

    let mut nodes: Vec<NodeView> = sess
        .graph
        .nodes
        .iter()
        .map(|n| {
            let item = reg.get(&n.node_type);
            let spec = item.map(|r| &r.spec);
            let effect = spec.map(|s| s.effect).unwrap_or(NodeEffect::Unknown);
            let name = spec
                .map(|s| s.name.clone())
                .unwrap_or_else(|| n.node_type.clone());
            let summary = spec.map(|s| s.summary.clone()).unwrap_or_default();
            let family = spec
                .map(|s| s.family.clone())
                .unwrap_or_else(|| "shell".into());

            let in_list = wires_in.get(&n.id).map(|v| v.as_slice()).unwrap_or(&[]);
            let out_list = wires_out.get(&n.id).map(|v| v.as_slice()).unwrap_or(&[]);
            let in_gate = gate_allowed.as_ref().map(|g| g.contains(&n.id)).unwrap_or(true);
            let in_routed = routed_set.as_ref().map(|r| r.contains(&n.id)).unwrap_or(true);
            if in_gate && in_routed && effect != NodeEffect::Interactive && crate::preview::is_node_risky(n, reg) {
                if !mutating_nodes.contains(&name) {
                    mutating_nodes.push(name.clone());
                }
                if let Some(f) = n.fields.get("file").and_then(|v| v.as_str()) {
                    if !f.is_empty() && !touched_files.iter().any(|x| x == f) {
                        touched_files.push(f.to_string());
                    }
                }
            }

            let mut ports_in = Vec::new();
            if let Some(sp) = spec {
                for p in &sp.ports.inputs {
                    let conn = in_list.iter().any(|w| w.to_port == p.id);
                    ports_in.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::In,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        field: None,
                    });
                }
                for c in &sp.ui.controls {
                    if c.port {
                        let pid = format!("arg:{}", c.field);
                        let conn = in_list.iter().any(|w| w.to_port == pid);
                        ports_in.push(PortView {
                            id: pid,
                            side: PortSide::In,
                            kind: PortKind::Value,
                            label: c.label.clone(),
                            help: c.help.clone(),
                            connected: conn,
                            field: Some(c.field.clone()),
                        });
                    }
                }
            }

            let mut ports_out = Vec::new();
            if let Some(sp) = spec {
                for p in &sp.ports.outputs {
                    let conn = out_list.iter().any(|w| w.from_port == p.id);
                    ports_out.push(PortView {
                        id: p.id.clone(),
                        side: PortSide::Out,
                        kind: p.kind,
                        label: port_display_label(&p.id),
                        help: p.help.clone(),
                        connected: conn,
                        field: None,
                    });
                }
            }
            if !ports_out.iter().any(|p| p.id == "stderr")
                && out_list.iter().any(|w| w.from_port == "stderr")
            {
                ports_out.push(PortView {
                    id: "stderr".into(),
                    side: PortSide::Out,
                    kind: PortKind::Stderr,
                    label: "stderr".into(),
                    help: "standard error stream (2>)".into(),
                    connected: true,
                    field: None,
                });
            }

            let controls: Vec<ControlView> = spec
                .map(|sp| {
                    sp.ui
                        .controls
                        .iter()
                        .map(|c| {
                            let pid = format!("arg:{}", c.field);
                            let wired = in_list.iter().any(|w| w.to_port == pid);
                            let val = n.fields.get(&c.field).cloned().unwrap_or(Value::Null);
                            ControlView {
                                field: c.field.clone(),
                                label: c.label.clone(),
                                widget: c.widget.clone(),
                                value: val,
                                min: c.min,
                                max: c.max,
                                step: c.step,
                                options: c.options.clone(),
                                option_labels: c.option_labels.clone(),
                                has_port: c.port,
                                wired,
                                required: c.required,
                                secret: c.secret,
                                visible_when: c.visible_when.clone(),
                                help: c.help.clone(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();

            let scope = scopes.get(&n.id);
            let can_split = if let Some(cs) = cached_can_split.and_then(|m| m.get(&n.id).copied()) {
                cs
            } else if n.node_type == "script" || n.node_type == "block" {
                let code = n.fields.get("code").and_then(|v| v.as_str()).unwrap_or("");
                script_can_split(code, reg)
            } else if n.node_type == "command" {
                let raw = n.fields.get("raw").and_then(|v| v.as_str()).unwrap_or("");
                script_can_split(raw, reg)
            } else {
                false
            };

            let (name, summary) = if n.node_type == "block" {
                let lbl = n
                    .fields
                    .get("label")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Block")
                    .to_string();
                let raw_cmd = n
                    .fields
                    .get("code")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let first_ln = raw_cmd.lines().next().unwrap_or("Sub-Grid").to_string();
                (lbl, first_ln)
            } else if n.node_type == "container" {
                let bid = n.fields.get("block_id").and_then(|v| v.as_u64()).unwrap_or(0);
                let st = n.fields.get("stage").and_then(|v| v.as_u64()).unwrap_or(0);
                let lbl = if st > 0 {
                    format!("#{bid} · stage {st}")
                } else if bid > 0 {
                    format!("Container #{bid}")
                } else {
                    "Container".to_string()
                };
                let raw_cmd = n
                    .fields
                    .get("cmd")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let first_ln = raw_cmd.lines().next().unwrap_or("terminal output").to_string();
                (lbl, first_ln)
            } else {
                (name, summary)
            };

            let block_cwd = if n.node_type == "block" {
                n.fields
                    .get("block_cwd")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            };
            let has_spool = if n.node_type == "block" {
                n.fields
                    .get("spool_path")
                    .and_then(|v| v.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
            } else {
                sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(n.id) && sess.spool_path.is_some()
            };
            let source_mode = if n.node_type == "block" {
                Some(
                    n.fields
                        .get("source_mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or(if has_spool { "pinned" } else { "live" })
                        .to_string(),
                )
            } else {
                None
            };
            let scope_mode = if n.node_type == "block" {
                Some(
                    n.fields
                        .get("scope_mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or("subshell")
                        .to_string(),
                )
            } else {
                None
            };
            let wrap_cwd = if n.node_type == "block" {
                n.fields
                    .get("wrap_cwd")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            } else {
                false
            };

            let badge = compute_badge(n, spec, scope, &sess.cwd, can_split);
            let pin_label = if n.node_type == "block" {
                if source_mode.as_deref() == Some("pinned") && has_spool {
                    let ln = scope.map(|s| s.out_lines).unwrap_or(0);
                    Some(format!("pinned · {ln} lines"))
                } else {
                    None
                }
            } else if sess.subgrid_stack.is_empty() && sess.pinned_node_id == Some(n.id) && sess.spool_path.is_some() {
                let ln = scope.map(|s| s.out_lines).unwrap_or(0);
                Some(if sess.edited_stage {
                    format!("edited stage · {ln} lines")
                } else {
                    format!("pinned · {ln} lines")
                })
            } else {
                None
            };

            let (gw, gh) = node_grid_size(n, reg);
            let layout = spec.map(|sp| sp.ui.layout.clone()).unwrap_or_default();
            let resizable =
                spec.map(|sp| sp.ui.resizable).unwrap_or(false) || n.node_type == "tap";
            let is_pure_override = (n.node_type == "script" || n.node_type == "block")
                && n.fields
                    .get("pure_override")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let ran_fresh = sess
                .last_run
                .as_ref()
                .map(|r| {
                    if r.data_rev > 0 {
                        r.data_rev == sess.data_rev
                    } else {
                        r.rev == sess.rev
                    }
                })
                .unwrap_or(false)
                || dbg_opt.map(|d| d.completed.contains_key(&n.id)).unwrap_or(false);
            let is_routed_active = in_gate && in_routed;
            if !n.bypassed && is_routed_active && effect == NodeEffect::Interactive {
                has_interactive = true;
            }
            let has_bp = sess.graph.breakpoints.contains(&n.id);
            if !n.bypassed && is_routed_active && has_bp {
                has_breakpoints = true;
            }
            let debug_state = dbg_opt.and_then(|d| {
                if dbg_waiting_pty_id == Some(n.id) {
                    Some("waiting_pty".to_string())
                } else if d.completed.contains_key(&n.id) {
                    Some("done".to_string())
                } else if dbg_next_id == Some(n.id) {
                    Some(if d.paused_at_breakpoint { "paused_bp" } else { "next" }.to_string())
                } else {
                    None
                }
            });
            let needs_trigger = !n.bypassed
                && !ran_fresh
                && !has_spool
                && match effect {
                    NodeEffect::Changes | NodeEffect::Interactive => true,
                    NodeEffect::Unknown => {
                        !is_pure_override
                            && scope
                                .map(|sc| sc.exit_code.is_none() && sc.out_lines == 0)
                                .unwrap_or(true)
                    }
                    _ => false,
                };
            let unrouted = routed_set
                .as_ref()
                .map(|r| {
                    !r.contains(&n.id)
                        && !matches!(n.node_type.as_str(), "in" | "container" | "out" | "tap")
                })
                .unwrap_or(false);

            let mut preview_wired_args: HashMap<String, String> = HashMap::new();
            for cw in in_list.iter().copied().filter(|w| w.role == WireRole::Capture) {
                let field = cw
                    .to_port
                    .strip_prefix("arg:")
                    .unwrap_or(&cw.to_port)
                    .to_string();
                let mode = reg.input_port_mode(&n.node_type, &cw.to_port);
                let src = sess.graph.node(cw.from_node);
                let expr = if src.map(|s| s.node_type.as_str()) == Some("in") {
                    if cw.from_port == "args" {
                        "\"$@\"".to_string()
                    } else {
                        "\"$(cat)\"".to_string()
                    }
                } else {
                    let src_cmd = sess.graph.emit_bash_up_to(cw.from_node, reg);
                    let src_cmd = if src_cmd.trim().is_empty() {
                        src.map(|s| reg.render_bash(&s.node_type, &s.fields, &HashMap::new()))
                            .unwrap_or_else(|| "…".into())
                    } else {
                        src_cmd
                    };
                    match mode {
                        PortMode::Int => format!("\"$({src_cmd} | awk 'NR==1{{print int($1);f=1}}END{{if(!f)print 0}}')\""),
                        _ => format!("\"$({src_cmd})\""),
                    }
                };
                preview_wired_args.insert(field, expr);
            }
            let node_bash = reg.render_bash(&n.node_type, &n.fields, &preview_wired_args);

            // Undefined `$VAR` diagnostics (Inspector only — no floating Pre-Cord pills on cards!)
            if !matches!(n.node_type.as_str(), "tap" | "in" | "out" | "container") {
                let mut node_def: HashSet<String> = HashSet::new();
                if let Some(sp) = spec {
                    for c in &sp.ui.controls {
                        node_def.insert(c.field.clone());
                    }
                }
                let undef_vars = extract_undefined_vars(&node_bash, &node_def);
                if !undef_vars.is_empty() {
                    problems.push(Diagnostic {
                        severity: "warn".into(),
                        message: format!(
                            "References undefined variable(s): {}",
                            undef_vars.join(", ")
                        ),
                        node_id: Some(n.id),
                        help: Some(
                            "Declare matching control(s) in node.kdl or export them in the environment"
                                .into(),
                        ),
                    });
                }
            }

            let supports_extra_flags = reg.supports_extra_flags(&n.node_type);
            let extra_flags = n
                .fields
                .get("extra_flags")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let can_dive = can_dive_node_type(&n.node_type);
            let missing_bins = missing_bins_by_node.remove(&n.id).unwrap_or_default();
            let locked_cat = reg.is_category_locked_cached(&family);
            NodeView {
                id: n.id,
                node_type: n.node_type.clone(),
                name,
                summary,
                family,
                effect,
                gx: n.gx,
                gy: n.gy,
                gw,
                gh,
                bash: node_bash,
                ports_in,
                ports_out,
                controls,
                layout,
                resizable,
                needs_trigger,
                unrouted,
                badge,
                pin_label,
                can_split,
                can_dive,
                bypassed: n.bypassed,
                gated: sess.graph.gate_node_id == Some(n.id),
                breakpoint: has_bp,
                debug_state,
                locked: n.node_type == "container",
                has_error: false,
                has_warning: false,
                block_cwd,
                source_mode,
                scope_mode,
                wrap_cwd,
                has_spool,
                supports_extra_flags,
                extra_flags,
                missing_bins,
                alt_matches: n.alt_matches.clone(),
                raw_cmd: None,
                is_user_node: item.map(|r| r.is_user).unwrap_or(false),
                can_delete: item
                    .map(|r| r.bundle_dir.is_some() && !r.has_factory_default && !locked_cat)
                    .unwrap_or(false),
                has_factory_default: item.map(|r| r.has_factory_default).unwrap_or(false),
                is_factory_override: item.map(|r| r.is_factory_override).unwrap_or(false),
                bundle_dir: item
                    .and_then(|r| r.bundle_dir.as_ref())
                    .map(|p| p.to_string_lossy().to_string()),
            }
        })
        .collect();

    // Populate clean `has_error` / `has_warning` hint booleans on each NodeView in O(P + N).
    let mut node_flags: HashMap<u32, (bool, bool)> = HashMap::new();
    for d in &problems {
        if let Some(nid) = d.node_id {
            let entry = node_flags.entry(nid).or_insert((false, false));
            if d.severity == "error" {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
        }
    }
    for nv in &mut nodes {
        if let Some(&(err, warn)) = node_flags.get(&nv.id) {
            nv.has_error = err;
            nv.has_warning = warn;
        }
    }

    let node_needs_trigger: HashMap<u32, bool> =
        nodes.iter().map(|n| (n.id, n.needs_trigger)).collect();
    let wires: Vec<WireView> = sess
        .graph
        .wires
        .iter()
        .map(|w| {
            let from_sc = scopes.get(&w.from_node);
            let to_sc = scopes.get(&w.to_node);
            let gated = to_sc.map(|s| s.lifecycle == "gated").unwrap_or(false)
                || from_sc.map(|s| s.lifecycle == "gated").unwrap_or(false);
            let needs_run = !gated
                && (node_needs_trigger.get(&w.from_node).copied().unwrap_or(false)
                    || node_needs_trigger.get(&w.to_node).copied().unwrap_or(false));
            let active = !gated
                && from_sc
                    .map(|sc| match w.role {
                        WireRole::Pipe | WireRole::List => sc.out_lines > 0,
                        WireRole::TriggerOk => sc.exit_code == Some(0),
                        WireRole::TriggerFail => sc.exit_code.map(|c| c != 0).unwrap_or(false),
                        WireRole::Stderr => !sc.stderr_head.is_empty(),
                        WireRole::Capture => !sc.out_head.is_empty(),
                    })
                    .unwrap_or(false);
            let ran_empty =
                !gated && !active && !needs_run && from_sc.and_then(|sc| sc.exit_code).is_some();
            let state = if gated {
                "gated".to_string()
            } else if active {
                "active".to_string()
            } else if needs_run {
                "needs_run".to_string()
            } else if ran_empty {
                "empty".to_string()
            } else {
                "idle".to_string()
            };

            let (shape, peek_header, peek_lines) = build_wire_peek(w, from_sc, &state);
            let to_is_tap = sess
                .graph
                .node(w.to_node)
                .map(|n| n.node_type == "tap")
                .unwrap_or(false);
            let to_mode = sess
                .graph
                .node(w.to_node)
                .map(|tn| reg.input_port_mode(&tn.node_type, &w.to_port));
            let adapter_label = if to_is_tap {
                None
            } else if w.role == WireRole::Capture && to_mode == Some(PortMode::Int) {
                Some("$((…))".into())
            } else if w.role == WireRole::Capture {
                Some("$(…)".into())
            } else if w.role == WireRole::Stderr && w.to_port == "in" {
                Some("2>&1".into())
            } else if w.role == WireRole::List {
                Some("lines".into())
            } else {
                None
            };
            WireView {
                id: w.id,
                from_node: w.from_node,
                from_port: w.from_port.clone(),
                to_node: w.to_node,
                to_port: w.to_port.clone(),
                kind: w.kind,
                role: w.role,
                active,
                gated,
                state,
                shape,
                peek_header,
                peek_lines,
                adapter_label,
            }
        })
        .collect();

    let guard_rail = if !mutating_nodes.is_empty() {
        Some(GuardRailSummary {
            mutating_nodes,
            files: touched_files,
        })
    } else {
        None
    };

    let subgrid = sess.subgrid_stack.last().map(|top| {
        let mut breadcrumbs = vec![SubGridCrumb {
            depth: 0,
            label: "Root".into(),
            lane: None,
        }];
        for (idx, fr) in sess.subgrid_stack.iter().enumerate() {
            breadcrumbs.push(SubGridCrumb {
                depth: idx + 1,
                label: fr.label.clone(),
                lane: None,
            });
        }
        SubGridView {
            depth: sess.subgrid_stack.len(),
            node_id: top.parent_node_id,
            node_type: top.parent_node_type.clone(),
            label: top.label.clone(),
            lane: top.lane.clone(),
            breadcrumbs,
        }
    });

    GraphView {
        rev: sess.rev,
        data_rev: sess.data_rev,
        session_id: sess.session_id.clone(),
        mode: sess.mode,
        title: sess.title.clone(),
        cwd: sess.cwd.clone(),
        orig_cwd: if sess.orig_cwd.is_empty() { sess.cwd.clone() } else { sess.orig_cwd.clone() },
        bash,
        palette: reg.to_palette_views(),
        nodes,
        wires,
        snap_rules: SnapRules {
            forbidden_pairs: sess.graph.forbidden_pairs(),
        },
        scopes,
        problems,
        broken_bundles: reg.broken_bundles.clone(),
        effects,
        guard_rail,
        scratch: sess.scratch.clone(),
        last_run: sess.last_run.clone(),
        gate_node_id: sess.graph.gate_node_id,
        has_interactive,
        has_breakpoints,
        debug: dbg_opt.map(|d| DebugView {
            active: d.active,
            done_count: d.completed.len(),
            total_count: d.order.len(),
            next_node_id: dbg_next_id,
            paused_at_breakpoint: d.paused_at_breakpoint,
            pending_interactive: d.pending_interactive.clone(),
        }),
        subgrid,
        starter_kdl: STARTER_KDL_TEMPLATE.to_string(),
        starter_run_sh: STARTER_RUN_SH.to_string(),
        starter_readme_md: STARTER_README_MD.to_string(),
        materialized_bundle: None,
        can_undo: !sess.undo.is_empty(),
        can_redo: !sess.redo.is_empty(),
    }
}

/// Lightweight bounded stream data-shape sniffer (JSON, JSONL, CSV, TSV, Paths, Lines).
pub fn sniff_stream_shape(lines: &[String]) -> Option<String> {
    let non_empty: Vec<&str> = lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(8)
        .collect();
    if non_empty.is_empty() {
        return None;
    }
    let first = non_empty[0];
    if (first.starts_with('{') && first.ends_with('}'))
        || (first.starts_with('[') && first.ends_with(']'))
    {
        if non_empty.len() >= 2
            && non_empty
                .iter()
                .all(|l| l.starts_with('{') && l.ends_with('}'))
        {
            return Some("JSONL".into());
        }
        return Some("JSON".into());
    }
    if first.starts_with('{') || first.starts_with('[') {
        return Some("JSON".into());
    }
    if non_empty.len() >= 2 {
        let tabs = first.matches('\t').count();
        if tabs >= 1 && non_empty.iter().all(|l| l.matches('\t').count() == tabs) {
            return Some(format!("TSV[{} cols]", tabs + 1));
        }
        let commas = first.matches(',').count();
        if commas >= 1 && non_empty.iter().all(|l| l.matches(',').count() == commas) {
            return Some(format!("CSV[{} cols]", commas + 1));
        }
    }
    let path_hits = non_empty
        .iter()
        .filter(|l| {
            !l.contains(' ')
                && (l.contains('/')
                    || l.ends_with(".log")
                    || l.ends_with(".rs")
                    || l.ends_with(".js")
                    || l.ends_with(".kdl")
                    || l.ends_with(".sh")
                    || l.ends_with(".json")
                    || l.ends_with(".txt"))
        })
        .count();
    if path_hits * 2 >= non_empty.len() && path_hits >= 1 {
        return Some("Paths".into());
    }
    Some("Lines".into())
}

pub(super) fn build_wire_peek(
    w: &GraphWire,
    from_sc: Option<&NodeScope>,
    state: &str,
) -> (Option<String>, String, Vec<String>) {
    if state == "gated" {
        return (None, "Gated · branch not taken".into(), Vec::new());
    }
    if state == "needs_run" {
        return (None, "Needs Run to execute".into(), Vec::new());
    }
    let Some(sc) = from_sc else {
        return (None, "Idle · no data yet".into(), Vec::new());
    };
    match w.role {
        WireRole::TriggerOk | WireRole::TriggerFail => {
            let code = sc.exit_code;
            let hdr = match code {
                Some(0) => format!(
                    "exit 0 ✓{}",
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                ),
                Some(c) => format!(
                    "exit {c} ✕{}",
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                ),
                None => "waiting for exit status".into(),
            };
            let mut lines = Vec::new();
            if !sc.status_text.is_empty() {
                lines.push(sc.status_text.clone());
            }
            (Some("Status".into()), hdr, lines)
        }
        WireRole::Stderr => {
            let lines: Vec<String> = sc.stderr_head.iter().take(8).cloned().collect();
            let hdr = if lines.is_empty() {
                "0 stderr lines".into()
            } else {
                format!("{} stderr line(s)", sc.stderr_head.len())
            };
            (Some("Stderr".into()), hdr, lines)
        }
        WireRole::Capture => {
            let lines: Vec<String> = sc.out_head.iter().take(6).cloned().collect();
            let hdr = if lines.is_empty() {
                "empty value".into()
            } else {
                format!("value · {}", format_bytes(sc.out_bytes))
            };
            (Some("Value".into()), hdr, lines)
        }
        WireRole::Pipe | WireRole::List => {
            let lines: Vec<String> = sc.out_head.iter().take(8).cloned().collect();
            let shape = sniff_stream_shape(&lines);
            let hdr = if sc.out_lines == 0 {
                format!(
                    "0 lines · 0 B{}",
                    sc.exit_code.map(|c| format!(" · exit {c}")).unwrap_or_default()
                )
            } else {
                format!(
                    "{} ln · {}{}",
                    sc.out_lines,
                    format_bytes(sc.out_bytes),
                    sc.duration_ms.map(|m| format!(" · {m}ms")).unwrap_or_default()
                )
            };
            (shape, hdr, lines)
        }
    }
}


pub(super) fn collect_local_bash_defs(bash: &str, out: &mut HashSet<String>) {
    for line in bash.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("for ") {
            if let Some(v) = rest.split_whitespace().next() {
                if crate::quoting::is_valid_ident(v) {
                    out.insert(v.to_string());
                }
            }
        }
        let stripped = t
            .strip_prefix("local ")
            .or_else(|| t.strip_prefix("export "))
            .or_else(|| t.strip_prefix("readonly "))
            .or_else(|| t.strip_prefix("declare "))
            .or_else(|| t.strip_prefix("typeset "))
            .unwrap_or(t);
        for tok in stripped.split_whitespace() {
            if tok.starts_with('-') {
                continue;
            }
            if let Some((lhs, _)) = tok.split_once('=') {
                let lhs = lhs.trim_end_matches('+');
                if crate::quoting::is_valid_ident(lhs) {
                    out.insert(lhs.to_string());
                }
            } else if stripped != t && crate::quoting::is_valid_ident(tok) {
                out.insert(tok.to_string());
            } else {
                break;
            }
        }
        if let Some(rest) = t.strip_prefix("read ") {
            let mut skip_next = false;
            for tok in rest.split_whitespace() {
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if matches!(tok, "-p" | "-d" | "-n" | "-N" | "-t" | "-u" | "-i") {
                    skip_next = true;
                    continue;
                }
                if tok.starts_with('-') {
                    continue;
                }
                let clean = tok.trim_end_matches(';');
                if crate::quoting::is_valid_ident(clean) {
                    out.insert(clean.to_string());
                }
            }
        }
    }
}

/// Extract up to 4 undefined `$VAR` / `${VAR}` / `$1` references for Inspector diagnostics.
/// Skips `#` Bash comments outside quotes and recognizes script-local definitions.
pub(super) fn extract_undefined_vars(bash: &str, defined: &HashSet<String>) -> Vec<String> {
    let mut all_defined = defined.clone();
    collect_local_bash_defs(bash, &mut all_defined);
    let bytes = bash.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut in_sgl = false;
    let mut in_dbl = false;
    let mut at_token_start = true;
    while i < bytes.len() && out.len() < 4 {
        if in_sgl {
            if bytes[i] == b'\'' {
                in_sgl = false;
            }
            at_token_start = false;
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            at_token_start = false;
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            in_dbl = !in_dbl;
            at_token_start = false;
            i += 1;
            continue;
        }
        if !in_dbl && bytes[i] == b'\'' {
            in_sgl = true;
            at_token_start = false;
            i += 1;
            continue;
        }
        if !in_dbl && at_token_start && bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            at_token_start = true;
            continue;
        }
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b'(' {
                at_token_start = true;
                i += 2;
                continue;
            }
            let (raw_name, end_idx) = if next == b'{' {
                let mut start = i + 2;
                if start < bytes.len() && matches!(bytes[start], b'#' | b'!') {
                    start += 1;
                }
                let mut j = start;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                if j > start
                    && j < bytes.len()
                    && matches!(
                        bytes[j],
                        b'}' | b':' | b'-' | b'=' | b'+' | b'?' | b'/' | b'[' | b'^' | b',' | b'#' | b'%'
                    )
                {
                    (&bash[start..j], j + 1)
                } else {
                    ("", i + 2)
                }
            } else if next.is_ascii_digit() && next != b'0' {
                (&bash[i + 1..i + 2], i + 2)
            } else if next.is_ascii_alphabetic() || next == b'_' {
                let mut j = i + 1;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                    j += 1;
                }
                (&bash[i + 1..j], j)
            } else {
                ("", i + 1)
            };
            i = end_idx;
            at_token_start = false;
            if raw_name.is_empty() || all_defined.contains(raw_name) {
                continue;
            }
            if matches!(
                raw_name,
                "HOME" | "USER" | "PATH" | "SHELL" | "TERM" | "IFS" | "PWD" | "EXTRA_FLAGS" | "f" | "line" | "item"
            ) || raw_name.starts_with("_m")
                || raw_name.starts_with("_v")
            {
                continue;
            }
            let stub = format!("${raw_name}");
            if !out.contains(&stub) {
                out.push(stub);
            }
        } else {
            let b = bytes[i];
            at_token_start = !in_dbl
                && matches!(
                    b,
                    b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')'
                );
            i += 1;
        }
    }
    out
}

pub(super) fn compute_badge(
    n: &GraphNode,
    spec: Option<&crate::nodes::NodeFileSpec>,
    scope: Option<&NodeScope>,
    cwd: &str,
    can_split: bool,
) -> Option<String> {
    if n.node_type == "script" {
        let is_pure = n
            .fields
            .get("pure_override")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        return Some(match (can_split, is_pure) {
            (true, true) => "splittable · pure".into(),
            (true, false) => "splittable · raw bash".into(),
            (false, true) => "raw bash · pure".into(),
            (false, false) => "raw bash".into(),
        });
    }
    let tpl = spec?.ui.badge.as_deref()?;
    if tpl == "{glob_count}" {
        let pat = n
            .fields
            .get("paths")
            .or_else(|| n.fields.get("pattern"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return count_glob_matches(pat, cwd).map(|c| {
            if c == 1 {
                "1 file".into()
            } else {
                format!("{c} files")
            }
        });
    }
    if tpl.contains("{lines}") {
        let sc = scope?;
        let mut s = tpl.replace("{lines}", &sc.out_lines.to_string());
        s = s.replace("{in_lines}", &sc.in_lines.to_string());
        return Some(s);
    }
    Some(tpl.to_string())
}
