//! `matrix-engine`: pure, UI-agnostic Rust engine for Matrix.
pub mod graph;
pub mod nodes;
pub mod ops;
pub mod preview;
pub mod protocol;
pub mod quoting;
pub mod session;
pub mod shfmt;

#[cfg(test)]
mod tests {
    use crate::nodes::NodeRegistry;
    use crate::ops::{apply_in_memory, build_view};
    use crate::protocol::*;
    use crate::session::SessionData;
    use crate::shfmt::{parse_bash_to_graph, shfmt_version};
    use serde_json::Value;
    use std::process::Command;

    fn make_sess(cmd: &str, collapsed: bool) -> (SessionData, NodeRegistry) {
        let reg = NodeRegistry::load(None);
        let graph = parse_bash_to_graph(cmd, &reg, collapsed).expect("parse");
        let sess = SessionData {
            session_id: "test".into(),
            mode: SessionMode::Block,
            title: "test".into(),
            cwd: "/tmp".into(),
            file: None,
            spool_path: None,
            edited_stage: false,
            pinned_node_id: None,
            rev: 1,
            graph,
            undo: Vec::new(),
            redo: Vec::new(),
            scratch: None,
            last_run: None,
            subgrid_stack: Vec::new(),
        };
        (sess, reg)
    }

    #[test]
    fn shfmt_v3_installed() {
        let v = shfmt_version().expect("shfmt v3");
        assert!(v.starts_with("v3."), "unexpected shfmt version: {v}");
    }

    #[test]
    fn law1_code_to_graph_to_code_byte_for_byte_and_local_span_edit() {
        let scripts = [
            "cat 'my logs'/*.log | grep -i 'error' | wc -l",
            "# keep header comment\ncat a.log | grep -i 'warn' | wc -l\n",
            "for f in 'my logs'/*.log; do [ -e \"$f\" ] || continue; echo \"$f\"; done",
            "grep -P 'foo\\d+' app.log",
        ];
        let reg = NodeRegistry::load(None);
        for s in scripts {
            let g = parse_bash_to_graph(s, &reg, false).expect("parse");
            assert_eq!(g.emit_bash(&reg), s, "Law 1 violated for: {s}");
        }

        // Local field edit patches ONLY the touched span, keeping leading comment byte-for-byte!
        let src = "# keep my comment\ncat a.log | grep -i 'warn' | wc -l\n";
        let (mut sess, mut reg) = make_sess(src, false);
        let keep_id = sess.graph.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: keep_id,
                field: "text".into(),
                value: Value::String("error".into()),
            },
            &mut probs,
        )
        .unwrap();
        assert_eq!(
            sess.graph.emit_bash(&reg),
            "# keep my comment\ncat a.log | grep -i error | wc -l\n"
        );
    }

    #[test]
    fn law2_graph_to_code_to_graph_pipes_fanout_and_custom_node() {
        // 1. Build Read -> Keep lines -> (Count lines AND Top errors) fan-out via Bitwig port-drop!
        let (mut sess, mut reg) = make_sess("cat a.log | grep -i 'error'", false);
        let keep_id = sess.graph.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        let mut probs = Vec::new();

        // Drop Count lines onto Keep lines out port
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnPort {
                node_type: "count-lines".into(),
                target_node: keep_id,
                target_port: "out".into(),
                target_side: PortSide::Out,
                gx: None,
                gy: None,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty());

        // Drop custom user node `top-errors` onto canvas & connect second wire from Keep lines -> Top errors!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "top-errors".into(),
                gx: 9,
                gy: 4,
            },
            &mut probs,
        )
        .unwrap();
        let top_id = sess.graph.nodes.iter().find(|n| n.node_type == "top-errors").unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::Connect {
                from_node: keep_id,
                from_port: "out".into(),
                to_node: top_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty());

        let emitted = sess.graph.emit_bash(&reg);
        assert!(emitted.contains("mktemp"), "expected deterministic subshell fan-out: {emitted}");
        assert!(emitted.contains("trap 'rm -f"), "expected EXIT cleanup trap: {emitted}");

        // Law 2: Re-parse emitted bash and verify ZERO raw mktemp/trap nodes leak back!
        let reparsed = parse_bash_to_graph(&emitted, &reg, false).expect("reparse fanout");
        let types: Vec<&str> = reparsed.nodes.iter().map(|n| n.node_type.as_str()).collect();
        assert!(types.contains(&"read-file"), "types: {types:?}");
        assert!(types.contains(&"keep-lines"), "types: {types:?}");
        assert!(types.contains(&"count-lines"), "types: {types:?}");
        assert!(types.contains(&"top-errors"), "custom user node did not round-trip: {types:?}");
        assert!(!types.contains(&"command"), "raw mktemp/trap leaked into graph: {types:?}");

        // Execute emitted fan-out bash in real bash on a temp log file and verify deterministic output!
        let tmp = format!("/tmp/matrix-fanout-test-{}.log", std::process::id());
        std::fs::write(&tmp, "12:00 ERROR db\n12:01 ok\n12:02 error db\n12:03 Error net\n").unwrap();
        let runnable = emitted.replace("cat a.log", &format!("cat {tmp}"));
        let out = Command::new("bash").arg("-c").arg(&runnable).output().unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert!(out.status.success(), "fanout bash failed: {}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("3"), "expected wc -l = 3 in {stdout:?}");
        assert!(stdout.contains("2 db") || stdout.contains("db"), "expected ranked errors in {stdout:?}");
    }

    #[test]
    fn bitwig_gestures_ctrl_unplug_wire_delete_marquee_and_autobridge() {
        let (mut sess, mut reg) = make_sess("cat a.log | grep -i 'error' | wc -l", false);
        let mut probs = Vec::new();
        let read_id = sess.graph.nodes[0].id;
        let keep_id = sess.graph.nodes[1].id;
        let cnt_id = sess.graph.nodes[2].id;

        // Add Save copy node on canvas
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "save-copy".into(),
                gx: 10,
                gy: 4,
            },
            &mut probs,
        )
        .unwrap();
        let tee_id = sess.graph.nodes.last().unwrap().id;

        // Ctrl+Drag unplug wire (keep -> count) and replug into (keep -> save-copy)
        let w_kc = sess.graph.wires.iter().find(|w| w.from_node == keep_id && w.to_node == cnt_id).unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::MoveWire {
                wire_id: w_kc,
                to_node: tee_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.wires.iter().any(|w| w.from_node == keep_id && w.to_node == tee_id));
        assert!(!sess.graph.wires.iter().any(|w| w.from_node == keep_id && w.to_node == cnt_id));

        // Select ONLY the wire (keep -> tee) and delete -> wire gone, BOTH nodes stay intact!
        let w_kt = sess.graph.wires.iter().find(|w| w.from_node == keep_id && w.to_node == tee_id).unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DeleteSelection {
                node_ids: vec![],
                wire_ids: vec![w_kt],
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.node(tee_id).is_some());
        assert!(!sess.graph.wires.iter().any(|w| w.id == w_kt));

        // Undo brings wire back, then reconnect keep -> count and delete middle node `keep` -> auto-bridges read -> count!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        assert!(sess.graph.wires.iter().any(|w| w.from_node == keep_id && w.to_node == cnt_id));

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DeleteSelection {
                node_ids: vec![keep_id],
                wire_ids: vec![],
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.node(keep_id).is_none());
        assert!(
            sess.graph.wires.iter().any(|w| w.from_node == read_id && w.to_node == cnt_id),
            "single middle-node delete should auto-bridge Read -> Count"
        );
    }

    #[test]
    fn script_node_progressive_split_collapse_and_pure_preview_safety() {
        // Multi-statement script starts collapsed as 1 Script node
        let src = "cat a.log | grep -i 'error' | wc -l\necho done";
        let (mut sess, mut reg) = make_sess(src, true);
        assert_eq!(sess.graph.nodes.len(), 1);
        assert_eq!(sess.graph.nodes[0].node_type, "script");

        // Level 1 split: file -> 2 statement Script nodes
        let mut probs = Vec::new();
        let s0 = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: s0 }, &mut probs).unwrap();
        assert_eq!(sess.graph.nodes.len(), 2);
        assert!(sess.graph.nodes.iter().all(|n| n.node_type == "script"));

        // Level 2 split on row 1: pipeline -> Read -> Keep lines -> Count lines
        let row1 = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: row1 }, &mut probs).unwrap();
        assert!(sess.graph.nodes.iter().any(|n| n.node_type == "keep-lines"));
        assert!(sess.graph.nodes.iter().any(|n| n.node_type == "count-lines"));

        // Pure preview safety: attach Save copy (`changes`) to pinned Read spool -> Keep & Count preview live,
        // while Save copy NEVER writes to disk during preview!
        let tmp_spool = format!("/tmp/matrix-spool-{}.log", std::process::id());
        let tmp_forbidden = format!("/tmp/matrix-must-not-exist-{}.txt", std::process::id());
        let _ = std::fs::remove_file(&tmp_forbidden);
        std::fs::write(&tmp_spool, "ERROR one\nok\nerror two\n").unwrap();

        let (mut psess, mut preg) = make_sess("cat dummy.log | grep -i 'error' | wc -l", false);
        let read_id = psess.graph.nodes[0].id;
        let cnt_id = psess.graph.nodes[2].id;
        psess.spool_path = Some(tmp_spool.clone());
        psess.pinned_node_id = Some(read_id);
        apply_in_memory(
            &mut psess,
            &mut preg,
            MatrixCommand::DropNodeOnPort {
                node_type: "save-copy".into(),
                target_node: cnt_id,
                target_port: "out".into(),
                target_side: PortSide::Out,
                gx: None,
                gy: None,
            },
            &mut probs,
        )
        .unwrap();
        let tee_id = psess.graph.nodes.last().unwrap().id;
        apply_in_memory(
            &mut psess,
            &mut preg,
            MatrixCommand::SetField {
                node_id: tee_id,
                field: "file".into(),
                value: Value::String(tmp_forbidden.clone()),
            },
            &mut probs,
        )
        .unwrap();

        let view = build_view(&psess, &preg, Vec::new());
        let _ = std::fs::remove_file(&tmp_spool);
        assert!(!std::path::Path::new(&tmp_forbidden).exists(), "MUTATING NODE RAN DURING PREVIEW!");
        assert_eq!(view.scopes.get(&cnt_id).and_then(|s| s.out_head.first()).map(|s| s.trim()), Some("2"));
        assert!(view.guard_rail.is_some());
    }

    #[test]
    fn for_each_roundtrip_strips_trailing_semicolons_and_guards_empty_glob() {
        let reg = NodeRegistry::load(None);
        let src = r#"for f in *.log; do [ -e "$f" ] || continue; echo "$f"; done"#;
        let g = parse_bash_to_graph(src, &reg, false).expect("parse for-each");
        assert_eq!(g.nodes.len(), 1);
        assert_eq!(g.nodes[0].node_type, "for-each");
        let rendered = reg.render_bash("for-each", &g.nodes[0].fields, &std::collections::HashMap::new());
        assert_eq!(rendered, src);
        assert!(!rendered.contains(";;"), "double semicolon bug: {rendered}");
        let out = Command::new("bash")
            .arg("-c")
            .arg(&rendered)
            .current_dir("/tmp")
            .output()
            .expect("bash");
        assert!(out.status.success(), "for-each bash failed: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn delete_user_node_removes_project_toml_and_blocks_factory() {
        let tmp = format!("/tmp/matrix-del-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let raw = r#"
version = 1
id = "temp-custom"
name = "temp-custom"
family = "yours"
effect = "pure"
[bash]
run = "cat"
"#;
        let (_spec, path) = crate::nodes::write_user_node_toml(raw, Some(&tmp), true).unwrap();
        assert!(path.is_file());
        // Cannot delete built-in factory node
        assert!(crate::nodes::delete_user_node("keep-lines", Some(&tmp)).is_err());
        // Deletes custom node cleanly
        crate::nodes::delete_user_node("temp-custom", Some(&tmp)).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn logic_and_then_and_or_else_roundtrip_without_when_port_on_cat() {
        let reg = NodeRegistry::load(None);
        let src = "echo ok && cat a.log";
        let g = parse_bash_to_graph(src, &reg, false).expect("parse &&");
        assert!(g.nodes.iter().any(|n| n.node_type == "and-then"), "expected Logic && node");
        let cat_node = g.nodes.iter().find(|n| n.node_type == "read-file").expect("cat node");
        assert!(
            !g.wires.iter().any(|w| w.to_node == cat_node.id && w.to_port == "trigger"),
            "cat must not sprout a hidden when/trigger port!"
        );
        let mut g2 = g.clone();
        g2.dirty_topology = true;
        assert_eq!(g2.emit_bash(&reg), "echo ok && cat a.log");

        // Negative infinite-canvas coordinates preserved cleanly
        let (mut sess, mut reg2) = make_sess("", false);
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg2,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "keep-lines".into(),
                gx: -14,
                gy: -8,
            },
            &mut probs,
        )
        .unwrap();
        assert_eq!(sess.graph.nodes[0].gx, -14);
        assert_eq!(sess.graph.nodes[0].gy, -8);
    }

    #[test]
    fn huge_script_import_zero_overlaps_port_parity_and_law1() {
        let huge = r#"#!/usr/bin/env bash
# Production log triage & build pipeline
set -euo pipefail

APP_DIR="/var/log/app"
OUT_PATH="/tmp/$USER/triage"
export LOG_LEVEL="warn"
ITEMS=(alpha beta gamma)

cat <<'EOF' > /tmp/heredoc.txt
line one
line two
EOF

mkdir -p /tmp/triage-out
echo "starting triage"

find . -type f -name '*.log' | grep -i error | sed 's/ERROR/ERR/g' | sort -u | head -n 20 | wc -l

if [ -f app.log ]; then echo found; else echo missing; fi

for f in *.log; do [ -e "$f" ] || continue; echo "$f"; done

cat a.log | while IFS= read -r line; do echo "$line"; done

echo step1 && echo step2 || echo recovered
echo fallback_check || true

! grep -q fatal app.log
echo bg_job &
cat app.log > /tmp/out.log 2>&1

deploy_helper() {
  local target="$1"
  case "$target" in
    prod) echo "deploying prod" ;;
    *) echo "deploying $target" ;;
  esac
}

echo "done"
"#;
        let (sess, reg) = make_sess(huge, false);
        // 1. Law 1: untouched huge script emits byte-for-byte identically!
        assert_eq!(sess.graph.emit_bash(&reg), huge, "Law 1 failed on huge script");

        let view = build_view(&sess, &reg, Vec::new());
        let types: Vec<&str> = view.nodes.iter().map(|n| n.node_type.as_str()).collect();
        for expected in [
            "set-var",
            "make-dir",
            "print",
            "find-files",
            "keep-lines",
            "replace-text",
            "sort-lines",
            "take-lines",
            "count-lines",
            "if-cond",
            "for-each",
            "while-lines",
            "and-then",
            "or-else",
        ] {
            assert!(
                types.contains(&expected),
                "expected primitive '{expected}' to be recognized in huge script, got: {types:?}"
            );
        }

        // 2. STRICT PORT PARITY: every canvas node MUST have identical ports to its palette card!
        let mut pal_by_id = std::collections::HashMap::new();
        for cat in &view.palette {
            for pn in &cat.nodes {
                pal_by_id.insert(pn.node_type.as_str(), pn);
            }
        }
        for cn in &view.nodes {
            if let Some(pn) = pal_by_id.get(cn.node_type.as_str()) {
                let c_in: Vec<(PortKind, &str)> = cn.ports_in.iter().map(|p| (p.kind, p.label.as_str())).collect();
                let p_in: Vec<(PortKind, &str)> = pn.ports_in_info.iter().map(|p| (p.kind, p.label.as_str())).collect();
                assert_eq!(
                    c_in, p_in,
                    "canvas node '{}' ports_in mismatch vs palette!",
                    cn.node_type
                );
                let c_out: Vec<(PortKind, &str)> = cn
                    .ports_out
                    .iter()
                    .filter(|p| p.id != "stderr")
                    .map(|p| (p.kind, p.label.as_str()))
                    .collect();
                let p_out: Vec<(PortKind, &str)> = pn.ports_out_info.iter().map(|p| (p.kind, p.label.as_str())).collect();
                assert_eq!(
                    c_out, p_out,
                    "canvas node '{}' ports_out mismatch vs palette!",
                    cn.node_type
                );
            }
        }

        // 3. ZERO OVERLAPPING BOUNDING BOXES across the entire huge script!
        for i in 0..view.nodes.len() {
            for j in (i + 1)..view.nodes.len() {
                let a = &view.nodes[i];
                let b = &view.nodes[j];
                let overlap_x = a.gx < b.gx + b.gw && a.gx + a.gw > b.gx;
                let overlap_y = a.gy < b.gy + b.gh && a.gy + a.gh > b.gy;
                assert!(
                    !(overlap_x && overlap_y),
                    "overlapping nodes #{i} ({} @ {},{} {}x{}) and #{j} ({} @ {},{} {}x{})",
                    a.node_type, a.gx, a.gy, a.gw, a.gh,
                    b.node_type, b.gx, b.gy, b.gw, b.gh
                );
            }
        }

        // 4. Re-emitted bash (dirty_topology = true) stays 100% syntactically valid and preserves !, &, arrays, redirects!
        let mut g_dirty = sess.graph.clone();
        g_dirty.dirty_topology = true;
        let reemitted = g_dirty.emit_bash(&reg);
        crate::shfmt::check_bash_syntax(&reemitted)
            .unwrap_or_else(|e| panic!("re-emitted huge script failed shfmt: {e}\n{reemitted}"));
        assert!(reemitted.contains("! grep -q fatal app.log"), "lost negation `!`: {reemitted}");
        assert!(reemitted.contains("ITEMS=(alpha beta gamma)"), "lost array assignment: {reemitted}");
        assert!(reemitted.contains("export LOG_LEVEL="), "lost export variable: {reemitted}");
        assert!(reemitted.contains("OUT_PATH=\"/tmp/$USER/triage\""), "corrupted double-quoted $VAR: {reemitted}");
        assert!(reemitted.contains("line one\nline two\nEOF"), "truncated heredoc body: {reemitted}");
        assert!(reemitted.contains("echo fallback_check || true"), "mangled || true: {reemitted}");
        assert!(reemitted.contains("> /tmp/out.log 2>&1"), "lost redirection: {reemitted}");
        // Verify `true` in `|| true` was NOT misclassified as a phantom `and-then` node!
        assert_eq!(
            view.nodes.iter().filter(|n| n.node_type == "and-then").count(),
            1,
            "true in `|| true` was falsely classified as and-then!"
        );

        // 5. Real-world huge script stress test: CATALYST's own `install.sh`!
        let install_sh = "/home/paracite/Projects/catalyst/install.sh";
        if let Ok(real_src) = std::fs::read_to_string(install_sh) {
            let g_real = parse_bash_to_graph(&real_src, &reg, false).expect("parse real install.sh");
            assert!(g_real.nodes.len() >= 15, "expected real install.sh to import many nodes");
            assert_eq!(g_real.emit_bash(&reg), real_src, "Law 1 failed on real install.sh");
            let mut g_real_dirty = g_real.clone();
            g_real_dirty.dirty_topology = true;
            let reemitted_real = g_real_dirty.emit_bash(&reg);
            crate::shfmt::check_bash_syntax(&reemitted_real)
                .unwrap_or_else(|e| panic!("re-emitted install.sh failed shfmt: {e}"));
        }
    }

    #[test]
    fn factory_override_and_factory_reset_roundtrip() {
        let tmp = format!("/tmp/matrix-freset-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (mut sess, mut reg) = make_sess("cat a.log | grep -i error", false);
        sess.cwd = tmp.clone();
        let orig_toml = reg.get("keep-lines").unwrap().toml_source.clone();
        let modified_toml = orig_toml.replace("Filter matching lines", "Custom overridden grep summary");

        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeConfig {
                node_type: "keep-lines".into(),
                toml: modified_toml.clone(),
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "save override problems: {probs:?}");
        let v1 = build_view(&sess, &reg, Vec::new());
        let kn1 = v1.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert!(kn1.has_factory_default);
        assert!(kn1.is_factory_override);
        assert!(!kn1.can_delete);
        assert_eq!(kn1.summary, "Custom overridden grep summary");

        // Factory Reset restores exact pristine default!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::ResetFactoryNode {
                node_type: "keep-lines".into(),
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "reset problems: {probs:?}");
        let v2 = build_view(&sess, &reg, Vec::new());
        let kn2 = v2.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert!(kn2.has_factory_default);
        assert!(!kn2.is_factory_override);
        assert_eq!(kn2.summary, "Filter matching lines");
        assert_eq!(kn2.toml_source, orig_toml);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scope_probe_transparent_passthrough_live_preview_wire_insert_autopush_and_duplicate() {
        // 1. Scratch pipeline (NO pinned spool!) `echo hello_world | grep -i hello` previews LIVE automatically!
        let (mut sess, mut reg) = make_sess("echo hello_world | grep -i hello", false);
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());
        let grep_id = v0.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        let grep_sc = v0.scopes.get(&grep_id).expect("scratch live preview must run on echo -> grep");
        assert_eq!(grep_sc.out_lines, 1);
        assert_eq!(grep_sc.out_head.first().map(|s| s.as_str()), Some("hello_world"));
        assert_eq!(grep_sc.exit_code, Some(0));

        // 2. Drag-to-Insert `probe` (Scope oscilloscope) directly onto the wire between echo -> grep!
        let w_eg = sess.graph.wires[0].id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::InsertNodeOnWire {
                node_type: "probe".into(),
                wire_id: w_eg,
                gx: Some(12),
                gy: Some(2),
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty());
        let v1 = build_view(&sess, &reg, Vec::new());
        let probe_n = v1.nodes.iter().find(|n| n.node_type == "probe").expect("probe inserted");
        // Scope shows live stdout, bytes, and exit code!
        let psc = v1.scopes.get(&probe_n.id).expect("probe scope");
        assert_eq!(psc.out_lines, 1);
        assert!(psc.out_bytes >= 11);
        assert_eq!(psc.out_head.first().map(|s| s.as_str()), Some("hello_world"));
        // Transparent zero-overhead bash: emitted bash does NOT contain `cat` or `probe`!
        assert_eq!(v1.bash, "echo hello_world | grep -i hello");

        // 3. Auto-push overlap prevention: dropping another node right on top of `echo` pushes without overlapping!
        let echo_pos = (v1.nodes[0].gx, v1.nodes[0].gy);
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "count-lines".into(),
                gx: echo_pos.0,
                gy: echo_pos.1,
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        for i in 0..v2.nodes.len() {
            for j in (i + 1)..v2.nodes.len() {
                let a = &v2.nodes[i];
                let b = &v2.nodes[j];
                let ox = a.gx < b.gx + b.gw && a.gx + a.gw > b.gx;
                let oy = a.gy < b.gy + b.gh && a.gy + a.gh > b.gy;
                assert!(!(ox && oy), "auto-push failed to resolve overlap: {} vs {}", a.node_type, b.node_type);
            }
        }

        // 4. Duplicate selection (`Ctrl+D`) clones nodes + internal wire cleanly without overlap!
        let before_n = v2.nodes.len();
        let before_w = v2.wires.len();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DuplicateSelection {
                node_ids: vec![v2.nodes[0].id, probe_n.id],
            },
            &mut probs,
        )
        .unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        assert_eq!(v3.nodes.len(), before_n + 2);
        assert_eq!(v3.wires.len(), before_w + 1);
    }

    #[test]
    fn toggle_bypass_and_run_in_matrix_with_diff() {
        let (mut sess, mut reg) = make_sess("printf 'alpha\\nbeta\\ngamma\\n' | grep -i beta", false);
        let mut probs = Vec::new();

        // Run 1 inside Matrix -> stdout = ["beta"]
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs).unwrap();
        assert!(probs.is_empty());
        let v1 = build_view(&sess, &reg, Vec::new());
        let r1 = v1.last_run.as_ref().expect("RunResult after RunInMatrix");
        assert_eq!(r1.exit_code, 0);
        assert_eq!(r1.stdout_lines, vec!["beta".to_string()]);

        // Bypass `grep` (`⏻`) -> bash bridges straight through AND live preview passes all 3 lines!
        let grep_id = v1.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::ToggleBypass { node_id: grep_id }, &mut probs).unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        assert!(!v2.bash.contains("grep"), "bypassed grep must be skipped in bash: {}", v2.bash);
        let g2 = v2.nodes.iter().find(|n| n.id == grep_id).unwrap();
        assert!(g2.bypassed);

        // Run 2 inside Matrix -> stdout = ["alpha", "beta", "gamma"] with Run-to-Run Diff (+2 -0)!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs).unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        let r2 = v3.last_run.as_ref().expect("second RunResult");
        assert_eq!(r2.stdout_lines, vec!["alpha", "beta", "gamma"]);
        assert_eq!(r2.diff_added, 2);
        assert_eq!(r2.diff_removed, 0);
        assert!(r2.diff_lines.iter().any(|l| l == "+ alpha"));
        assert!(r2.diff_lines.iter().any(|l| l == "+ gamma"));
    }

    #[test]
    fn tight_flush_placement_does_not_push_and_group_set_bypass_works() {
        let (mut sess, mut reg) = make_sess("echo hi | grep hi | wc -l", false);
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());
        let n0 = &v0.nodes[0];
        let n1 = &v0.nodes[1];
        let n2 = &v0.nodes[2];

        // 1. Place node 1 FLUSH against node 0's right edge (gx = n0.gx + n0.gw, zero gap!) -> node 0 MUST NOT move!
        let flush_x = n0.gx + n0.gw;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::MoveNode {
                node_id: n1.id,
                gx: flush_x,
                gy: n0.gy,
            },
            &mut probs,
        )
        .unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        let m0 = v1.nodes.iter().find(|n| n.id == n0.id).unwrap();
        let m1 = v1.nodes.iter().find(|n| n.id == n1.id).unwrap();
        assert_eq!((m0.gx, m0.gy), (n0.gx, n0.gy), "flush placement pushed neighbor!");
        assert_eq!((m1.gx, m1.gy), (flush_x, n0.gy), "flush node moved unexpectedly!");

        // 2. Group SetBypass mutes multiple selected nodes in one atomic undoable op!
        let group_ids = vec![n1.id, n2.id];
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetBypass {
                node_ids: group_ids.clone(),
                bypassed: true,
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        assert!(v2.nodes.iter().find(|n| n.id == n1.id).unwrap().bypassed);
        assert!(v2.nodes.iter().find(|n| n.id == n2.id).unwrap().bypassed);
        assert_eq!(v2.bash, "echo hi");

        // Single undo restores BOTH nodes simultaneously!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        assert!(!v3.nodes.iter().find(|n| n.id == n1.id).unwrap().bypassed);
        assert!(!v3.nodes.iter().find(|n| n.id == n2.id).unwrap().bypassed);
    }

    #[test]
    fn terminal_block_subgrid_pinned_live_cwd_wrap_and_split() {
        let tmp = format!("/tmp/matrix-blk-subgrid-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let spool = format!("{tmp}/spool.txt");
        std::fs::write(&spool, "cached_alpha\ncached_beta\n").unwrap();
        let live_file = format!("{tmp}/live.txt");
        std::fs::write(&live_file, "live_gamma\n").unwrap();

        let (mut sess, mut reg) = make_sess("", false);
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropTerminalBlock {
                block_id: 42,
                cmd: "cat live.txt | grep -i gamma".into(),
                cwd: tmp.clone(),
                spool_path: Some(spool.clone()),
                gx: 2,
                gy: 2,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty());

        // 1. Default PINNED mode serves cached spool instantly!
        let v1 = build_view(&sess, &reg, Vec::new());
        let bn = v1.nodes.iter().find(|n| n.node_type == "block").expect("block node");
        assert_eq!(bn.name, "Block #42");
        assert_eq!(bn.source_mode.as_deref(), Some("pinned"));
        assert_eq!(bn.block_cwd.as_deref(), Some(tmp.as_str()));
        assert!(bn.can_split);
        let bsc1 = v1.scopes.get(&bn.id).expect("pinned block scope");
        assert!(bsc1.pinned);
        assert_eq!(bsc1.out_head, vec!["cached_alpha", "cached_beta"]);
        // Exported bash ALWAYS emits the real command!
        assert_eq!(v1.bash, "cat live.txt | grep -i gamma");

        // 2. Flip to LIVE mode -> re-executes live command in block's `cwd`!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: bn.id,
                field: "source_mode".into(),
                value: Value::String("live".into()),
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let bsc2 = v2.scopes.get(&bn.id).expect("live block scope");
        assert!(!bsc2.pinned);
        assert_eq!(bsc2.out_head, vec!["live_gamma"]);

        // 3. Toggle `wrap_cwd` -> emits `( cd '...' && ... )`, and `scope_mode = "group"` -> `{ ...; }`!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: bn.id,
                field: "wrap_cwd".into(),
                value: Value::Bool(true),
            },
            &mut probs,
        )
        .unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        assert!(v3.bash.starts_with(&format!("( cd {tmp} && ")), "wrap_cwd bash={}", v3.bash);

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: bn.id,
                field: "wrap_cwd".into(),
                value: Value::Bool(false),
            },
            &mut probs,
        )
        .unwrap();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: bn.id,
                field: "scope_mode".into(),
                value: Value::String("group".into()),
            },
            &mut probs,
        )
        .unwrap();
        let v4 = build_view(&sess, &reg, Vec::new());
        assert_eq!(v4.bash, "{ cat live.txt | grep -i gamma; }");

        // 4. Split / Dive In explodes the Block Sub-Grid into `read-file -> keep-lines`!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SplitScript { node_id: bn.id },
            &mut probs,
        )
        .unwrap();
        let v5 = build_view(&sess, &reg, Vec::new());
        let types: Vec<&str> = v5.nodes.iter().map(|n| n.node_type.as_str()).collect();
        assert!(types.contains(&"read-file") && types.contains(&"keep-lines"), "types={types:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solo_universal_scope_branch_ghosting_auto_adapters_and_precords() {
        // 1. Solo (`s`): isolates mid-pipeline `grep`, gates downstream `wc -l`, runs ONLY up to `grep`!
        let (mut sess, mut reg) = make_sess("printf 'alpha\\nbeta\\ngamma\\n' | grep -i beta | wc -l", false);
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());
        let grep_id = v0.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        let wc_id = v0.nodes.iter().find(|n| n.node_type == "count-lines").unwrap().id;

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetSolo { node_id: Some(grep_id) }, &mut probs).unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        assert_eq!(v1.solo_node_id, Some(grep_id));
        assert!(v1.nodes.iter().find(|n| n.id == grep_id).unwrap().soloed);
        assert_eq!(v1.scopes.get(&wc_id).unwrap().lifecycle, "gated");

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs).unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        assert_eq!(v2.last_run.as_ref().unwrap().stdout_lines, vec!["beta"]);

        // 2. Universal Scope connected to `status` (exit) port auto-morphs into logic-analyzer `status` mode!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetSolo { node_id: None }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "probe".into(), gx: 30, gy: 16 }, &mut probs).unwrap();
        let probe_id = sess.graph.nodes.last().unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::Connect {
                from_node: grep_id,
                from_port: "status".into(),
                to_node: probe_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        let psc = v3.scopes.get(&probe_id).expect("status probe scope");
        assert_eq!(psc.scope_mode, "status");
        assert!(psc.status_text.contains("PULSE OK"), "got {}", psc.status_text);
        assert!(!v3.bash.contains("cat") && !v3.bash.contains("mktemp"), "probe tap must stay zero-overhead: {}", v3.bash);

        // 2b. Value -> Stream implicit auto-adapter (`set-var` piped into `keep-lines` emits `printf`!)
        let (mut sess_ad, mut reg_ad) = make_sess("", false);
        apply_in_memory(&mut sess_ad, &mut reg_ad, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 4, gy: 4 }, &mut probs).unwrap();
        let var_id = sess_ad.graph.nodes[0].id;
        apply_in_memory(&mut sess_ad, &mut reg_ad, MatrixCommand::SetField { node_id: var_id, field: "name".into(), value: Value::String("MSG".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess_ad, &mut reg_ad, MatrixCommand::SetField { node_id: var_id, field: "value".into(), value: Value::String("hello-matrix".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess_ad, &mut reg_ad, MatrixCommand::DropNodeOnCanvas { node_type: "keep-lines".into(), gx: 24, gy: 4 }, &mut probs).unwrap();
        let g2_id = sess_ad.graph.nodes[1].id;
        apply_in_memory(&mut sess_ad, &mut reg_ad, MatrixCommand::SetField { node_id: g2_id, field: "pattern".into(), value: Value::String("matrix".into()) }, &mut probs).unwrap();
        apply_in_memory(
            &mut sess_ad,
            &mut reg_ad,
            MatrixCommand::Connect {
                from_node: var_id,
                from_port: "value".into(),
                to_node: g2_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        let vad = build_view(&sess_ad, &reg_ad, Vec::new());
        assert!(vad.bash.contains("printf '%s\\n' \"$MSG\""), "value->stream adapter bash={}", vad.bash);
        assert_eq!(vad.wires[0].adapter_label.as_deref(), Some("printf"));

        // 3. Branch ghosting (`||` untaken path gets `lifecycle == "gated"`)!
        let (sess_br, reg_br) = make_sess("echo ok || echo fallback", false);
        let vb = build_view(&sess_br, &reg_br, Vec::new());
        let gated_cnt = vb.scopes.values().filter(|s| s.lifecycle == "gated").count();
        assert!(gated_cnt >= 1, "expected untaken || fallback node to be gated: {:?}", vb.scopes);

        // 4. Pre-Cord detection & one-click `PromotePreCord` spawns a real `var=` node!
        let (mut sess_pc, mut reg_pc) = make_sess("echo \"$DEPLOY_ENV\"", false);
        let vpc0 = build_view(&sess_pc, &reg_pc, Vec::new());
        let echo_node = &vpc0.nodes[0];
        assert!(echo_node.pre_cords.contains(&"$DEPLOY_ENV".to_string()), "pre_cords={:?}", echo_node.pre_cords);
        apply_in_memory(
            &mut sess_pc,
            &mut reg_pc,
            MatrixCommand::PromotePreCord {
                node_id: echo_node.id,
                var_name: "$DEPLOY_ENV".into(),
            },
            &mut probs,
        )
        .unwrap();
        let vpc1 = build_view(&sess_pc, &reg_pc, Vec::new());
        assert!(vpc1.nodes.iter().any(|n| n.node_type == "set-var"), "PromotePreCord must create set-var");
        let echo_after = vpc1.nodes.iter().find(|n| n.id == echo_node.id).unwrap();
        assert!(!echo_after.pre_cords.contains(&"$DEPLOY_ENV".to_string()), "promoted var should clear pre-cord stub");

        // 5. Formatted / interpolated strings in `var=` (`set-var`): auto double-quote, live expansion & literal mode!
        let (mut sess_fmt, mut reg_fmt) = make_sess("", false);
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        let host_id = sess_fmt.graph.nodes[0].id;
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::SetField { node_id: host_id, field: "name".into(), value: Value::String("HOST".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::SetField { node_id: host_id, field: "value".into(), value: Value::String("api.local".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 2, gy: 14 }, &mut probs).unwrap();
        let url_id = sess_fmt.graph.nodes[1].id;
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::SetField { node_id: url_id, field: "name".into(), value: Value::String("URL".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::SetField { node_id: url_id, field: "value".into(), value: Value::String("https://$HOST:$PORT/v1".into()) }, &mut probs).unwrap();
        let vfmt = build_view(&sess_fmt, &reg_fmt, Vec::new());
        assert!(vfmt.bash.contains("URL=\"https://$HOST:$PORT/v1\""), "formatted var bash={}", vfmt.bash);
        assert_eq!(vfmt.scopes.get(&url_id).unwrap().out_head, vec!["$URL = https://api.local:/v1"]);
        let url_node = vfmt.nodes.iter().find(|n| n.id == url_id).unwrap();
        assert!(url_node.pre_cords.contains(&"$PORT".to_string()) && !url_node.pre_cords.contains(&"$HOST".to_string()), "pre_cords={:?}", url_node.pre_cords);
        // Literal switch keeps `$HOST` unexpanded with single quotes!
        apply_in_memory(&mut sess_fmt, &mut reg_fmt, MatrixCommand::SetField { node_id: url_id, field: "literal".into(), value: Value::Bool(true) }, &mut probs).unwrap();
        let vlit = build_view(&sess_fmt, &reg_fmt, Vec::new());
        assert!(vlit.bash.contains("URL='https://$HOST:$PORT/v1'"), "literal var bash={}", vlit.bash);
    }

    #[test]
    fn module_on_module_docking_right_left_splice_and_shift_suppress() {
        let (mut sess, mut reg) = make_sess("echo alpha | wc -l", false);
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());
        let echo_n = v0.nodes.iter().find(|n| n.node_type == "print").unwrap().clone();
        let wc_n = v0.nodes.iter().find(|n| n.node_type == "count-lines").unwrap().clone();

        // 1. Left-drop `keep-lines` onto `wc -l`: splices `echo -> grep -> wc -l` and pushes `wc -l` flush right!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: None,
                node_type: Some("keep-lines".into()),
                target_node: wc_n.id,
                side: "left".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        let grep_n = v1.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        let wc_after = v1.nodes.iter().find(|n| n.id == wc_n.id).unwrap();
        assert_eq!(wc_after.gx, grep_n.gx + grep_n.gw, "wc must sit flush right of spliced grep");
        assert!(v1.wires.iter().any(|w| w.from_node == echo_n.id && w.to_node == grep_n.id), "wires={:?}", v1.wires);
        assert!(v1.wires.iter().any(|w| w.from_node == grep_n.id && w.to_node == wc_n.id), "wires={:?}", v1.wires);

        // Single undo reverts splice + push + insert atomically!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        let vu = build_view(&sess, &reg, Vec::new());
        assert_eq!(vu.nodes.len(), 2);
        assert_eq!(vu.bash, "echo alpha | wc -l");

        // 2. Right-drop `keep-lines` onto `echo` with `auto_wire: false` (Shift suppress): flush, zero new wire!
        let wires_before = vu.wires.len();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: None,
                node_type: Some("keep-lines".into()),
                target_node: echo_n.id,
                side: "right".into(),
                auto_wire: false,
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let g2 = v2.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert_eq!(g2.gx, echo_n.gx + echo_n.gw, "must dock flush right of echo");
        assert_eq!(v2.wires.len(), wires_before, "Shift-suppress must NOT auto-wire");

        // 3. Existing unwired node (`g2`) docked right onto `echo` with `auto_wire: true`:
        //    splices `echo -> grep -> wc -l` and pushes `wc -l` flush right!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: Some(g2.id),
                node_type: None,
                target_node: echo_n.id,
                side: "right".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        let wc3 = v3.nodes.iter().find(|n| n.id == wc_n.id).unwrap();
        let g3 = v3.nodes.iter().find(|n| n.id == g2.id).unwrap();
        assert_eq!(g3.gx, echo_n.gx + echo_n.gw);
        assert!(wc3.gx >= g3.gx + g3.gw, "downstream wc must be pushed clear of docked grep");
        assert!(v3.wires.iter().any(|w| w.from_node == echo_n.id && w.to_node == g3.id));
        assert!(v3.wires.iter().any(|w| w.from_node == g3.id && w.to_node == wc3.id));

        // 4. Right-drop transparent Scope (`probe`) onto `echo` -> splices `echo -> probe -> grep` with zero bash pollution!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: None,
                node_type: Some("probe".into()),
                target_node: echo_n.id,
                side: "right".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        let v4 = build_view(&sess, &reg, Vec::new());
        let probe_n = v4.nodes.iter().find(|n| n.node_type == "probe").unwrap();
        assert!(v4.wires.iter().any(|w| w.from_node == echo_n.id && w.to_node == probe_n.id));
        assert!(v4.wires.iter().any(|w| w.from_node == probe_n.id && w.to_node == g3.id));
        assert!(!v4.bash.contains("mktemp") && !v4.bash.contains("probe"), "bash={}", v4.bash);

        // 5. Already-wired node docked onto another node NEVER adds unexpected wires!
        let wires_v4 = v4.wires.len();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: Some(g3.id),
                node_type: None,
                target_node: wc3.id,
                side: "right".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        let v5 = build_view(&sess, &reg, Vec::new());
        assert_eq!(v5.wires.len(), wires_v4, "already-wired node must NOT auto-wire on dock");
    }

    #[test]
    fn port_modes_set_var_hoisting_math_compare_and_fanout_real_bash() {
        let mut probs = Vec::new();

        // 0. Pure safety allows `(( 15 > 10 ))` arithmetic while strictly blocking file redirects!
        assert!(crate::preview::is_safe_pure_bash("(( 15 > 10 ))"));
        assert!(crate::preview::is_safe_pure_bash("echo $(( ${COUNT:-0} * 2 ))"));
        assert!(!crate::preview::is_safe_pure_bash("echo hi > /tmp/pwn.txt"));
        assert!(!crate::preview::is_safe_pure_bash("(( 1 > 0 )) && echo hi > /tmp/pwn.txt"));

        // 1. `set-var` -> `grep` (`arg` mode) hoists `HOST='api.local'` and passes `"$HOST"` (never `"$(HOST=...)"`!)
        let (mut sess1, mut reg1) = make_sess("", false);
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        let var_id = sess1.graph.nodes[0].id;
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::SetField { node_id: var_id, field: "name".into(), value: Value::String("HOST".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::SetField { node_id: var_id, field: "value".into(), value: Value::String("api.local".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 2, gy: 14 }, &mut probs).unwrap();
        let pr_id = sess1.graph.nodes[1].id;
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::SetField { node_id: pr_id, field: "text".into(), value: Value::String("hit api.local ok".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::DropNodeOnCanvas { node_type: "keep-lines".into(), gx: 22, gy: 14 }, &mut probs).unwrap();
        let gr_id = sess1.graph.nodes[2].id;
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::Connect { from_node: pr_id, from_port: "out".into(), to_node: gr_id, to_port: "in".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess1, &mut reg1, MatrixCommand::Connect { from_node: var_id, from_port: "value".into(), to_node: gr_id, to_port: "arg:text".into() }, &mut probs).unwrap();
        let v1 = build_view(&sess1, &reg1, Vec::new());
        assert!(v1.bash.starts_with("HOST=api.local\n"), "expected hoisted HOST, got: {}", v1.bash);
        assert!(v1.bash.contains("\"$HOST\"") && !v1.bash.contains("$(HOST="), "bash={}", v1.bash);
        let vw = v1.wires.iter().find(|w| w.from_node == var_id).unwrap();
        assert_eq!(vw.adapter_label.as_deref(), Some("$VAR"));
        let out1 = std::process::Command::new("bash").arg("-c").arg(&v1.bash).output().unwrap();
        assert!(out1.status.success());
        assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), "hit api.local ok");

        // 2. `set-var` (`LIMIT=2`) -> `head` (`mode = "int"`) hoists `LIMIT` and emits `"$(( ${LIMIT:-0} ))"`!
        let (mut sess2, mut reg2) = make_sess("printf 'a\\nb\\nc\\n' | head -n 10", false);
        apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 2, gy: 16 }, &mut probs).unwrap();
        let lim_id = sess2.graph.nodes.iter().find(|n| n.node_type == "set-var").unwrap().id;
        let head_id = sess2.graph.nodes.iter().find(|n| n.node_type == "take-lines").unwrap().id;
        apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::SetField { node_id: lim_id, field: "name".into(), value: Value::String("LIMIT".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::SetField { node_id: lim_id, field: "value".into(), value: Value::String("2".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::Connect { from_node: lim_id, from_port: "value".into(), to_node: head_id, to_port: "arg:count".into() }, &mut probs).unwrap();
        let v2 = build_view(&sess2, &reg2, Vec::new());
        assert!(v2.bash.contains("LIMIT=2\n") && v2.bash.contains("head -n \"$(( ${LIMIT:-0} ))\""), "bash={}", v2.bash);
        assert_eq!(v2.wires.iter().find(|w| w.from_node == lim_id).unwrap().adapter_label.as_deref(), Some("$((VAR))"));
        let out2 = std::process::Command::new("bash").arg("-c").arg(&v2.bash).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out2.stdout), "a\nb\n");

        // 3. Stream fan-out (`wc -l` -> `math * 2` AND `compare > 2`): hoists `_v1=$(...)` ONCE + previews live!
        let (mut sess3, mut reg3) = make_sess("printf 'a\\nb\\nc\\n' | wc -l", false);
        let wc_id = sess3.graph.nodes.iter().find(|n| n.node_type == "count-lines").unwrap().id;
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::DropNodeOnCanvas { node_type: "math".into(), gx: 44, gy: 2 }, &mut probs).unwrap();
        let math_id = sess3.graph.nodes.iter().find(|n| n.node_type == "math").unwrap().id;
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::SetField { node_id: math_id, field: "op".into(), value: Value::String("*".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::SetField { node_id: math_id, field: "b".into(), value: Value::String("2".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::DropNodeOnCanvas { node_type: "compare".into(), gx: 44, gy: 14 }, &mut probs).unwrap();
        let cmp_id = sess3.graph.nodes.iter().find(|n| n.node_type == "compare").unwrap().id;
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::SetField { node_id: cmp_id, field: "op".into(), value: Value::String(">".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::SetField { node_id: cmp_id, field: "b".into(), value: Value::String("2".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::Connect { from_node: wc_id, from_port: "out".into(), to_node: math_id, to_port: "arg:a".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess3, &mut reg3, MatrixCommand::Connect { from_node: wc_id, from_port: "out".into(), to_node: cmp_id, to_port: "arg:a".into() }, &mut probs).unwrap();
        let v3 = build_view(&sess3, &reg3, Vec::new());
        assert!(v3.bash.contains("_v1=$(printf 'a\\nb\\nc\\n' | wc -l)"), "fanout bash={}", v3.bash);
        assert!(v3.bash.contains("echo $(( ${_v1:-0} * 2 ))"), "math bash={}", v3.bash);
        assert!(v3.bash.contains("(( ${_v1:-0} > 2 ))"), "compare bash={}", v3.bash);
        assert_eq!(v3.scopes.get(&math_id).unwrap().out_head, vec!["6"]);
        assert_eq!(v3.scopes.get(&cmp_id).unwrap().exit_code, Some(0));
        let out3 = std::process::Command::new("bash").arg("-c").arg(&v3.bash).output().unwrap();
        assert!(out3.status.success());
        assert_eq!(String::from_utf8_lossy(&out3.stdout).trim(), "6");

        // 4. `wc -l` -> `set-var` (`COUNT`) -> `math` (`+ 5`) & `compare` (`> 10`) -> `&&` -> `echo 'big'`!
        let (mut sess4, mut reg4) = make_sess("printf 'a\\nb\\nc\\n' | wc -l", false);
        let wc4 = sess4.graph.nodes.iter().find(|n| n.node_type == "count-lines").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 40, gy: 2 }, &mut probs).unwrap();
        let cnt_id = sess4.graph.nodes.iter().find(|n| n.node_type == "set-var").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::SetField { node_id: cnt_id, field: "name".into(), value: Value::String("COUNT".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::Connect { from_node: wc4, from_port: "out".into(), to_node: cnt_id, to_port: "arg:value".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::DropNodeOnCanvas { node_type: "math".into(), gx: 60, gy: 2 }, &mut probs).unwrap();
        let m4 = sess4.graph.nodes.iter().find(|n| n.node_type == "math").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::SetField { node_id: m4, field: "b".into(), value: Value::String("5".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::Connect { from_node: cnt_id, from_port: "value".into(), to_node: m4, to_port: "arg:a".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::DropNodeOnCanvas { node_type: "compare".into(), gx: 60, gy: 14 }, &mut probs).unwrap();
        let c4 = sess4.graph.nodes.iter().find(|n| n.node_type == "compare").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::Connect { from_node: cnt_id, from_port: "value".into(), to_node: c4, to_port: "arg:a".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::DropNodeOnCanvas { node_type: "and-then".into(), gx: 80, gy: 14 }, &mut probs).unwrap();
        let and_id = sess4.graph.nodes.iter().find(|n| n.node_type == "and-then").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 80, gy: 26 }, &mut probs).unwrap();
        let big_id = sess4.graph.nodes.iter().find(|n| n.node_type == "print").unwrap().id;
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::SetField { node_id: big_id, field: "text".into(), value: Value::String("big".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::Connect { from_node: c4, from_port: "status".into(), to_node: and_id, to_port: "first".into() }, &mut probs).unwrap();
        apply_in_memory(&mut sess4, &mut reg4, MatrixCommand::Connect { from_node: big_id, from_port: "status".into(), to_node: and_id, to_port: "then".into() }, &mut probs).unwrap();
        let v4 = build_view(&sess4, &reg4, Vec::new());
        assert!(v4.bash.contains("COUNT=\"$(printf 'a\\nb\\nc\\n' | wc -l)\""), "bash={}", v4.bash);
        assert!(v4.bash.contains("echo $(( ${COUNT:-0} + 5 ))"), "bash={}", v4.bash);
        assert!(v4.bash.contains("(( ${COUNT:-0} > 10 )) && echo big"), "bash={}", v4.bash);
        assert!(!v4.bash.contains("/dev/null"), "trigger must NEVER swallow stdout: {}", v4.bash);
        assert_eq!(v4.scopes.get(&m4).unwrap().out_head, vec!["8"]);
        assert_eq!(v4.scopes.get(&c4).unwrap().exit_code, Some(1));
        assert_eq!(v4.scopes.get(&big_id).unwrap().lifecycle, "gated");
    }

    #[test]
    fn checkpoint1_extra_flags_cmd_save_and_dry_run_effects_with_guards() {
        let tmp = format!("/tmp/matrix-cp1-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let existing_out = format!("{tmp}/out.log");
        std::fs::write(&existing_out, "old_line\nkeep_line\n").unwrap();
        let junk_a = format!("{tmp}/a.tmp");
        let junk_b = format!("{tmp}/b.tmp");
        std::fs::write(&junk_a, "1").unwrap();
        std::fs::write(&junk_b, "2").unwrap();
        let sub_dir = format!("{tmp}/a_dir");
        std::fs::create_dir_all(&sub_dir).unwrap();

        let (mut sess, mut reg) = make_sess("", false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();

        // 1. Universal `cmd` node appears in `Shell` palette category
        let v0 = build_view(&sess, &reg, Vec::new());
        let shell_cat = v0.palette.iter().find(|c| c.id == "shell").unwrap();
        assert!(shell_cat.nodes.iter().any(|n| n.node_type == "command"), "cmd missing from Shell palette");

        // 2. Extra flags (quote-safe + diagnostic on shell operator) & `--help` hints
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        let p_id = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: p_id, field: "text".into(), value: Value::String("new_line\nkeep_line".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "keep-lines".into(), gx: 22, gy: 2 }, &mut probs).unwrap();
        let g_id = sess.graph.nodes[1].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: g_id, field: "text".into(), value: Value::String("line".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: g_id, field: "extra_flags".into(), value: Value::String("-n -C 1".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Connect { from_node: p_id, from_port: "out".into(), to_node: g_id, to_port: "in".into() }, &mut probs).unwrap();

        let vg = build_view(&sess, &reg, Vec::new());
        assert!(vg.bash.contains("grep -n -C 1 -i line"), "bash={}", vg.bash);
        let gn = vg.nodes.iter().find(|n| n.id == g_id).unwrap();
        assert!(gn.supports_extra_flags && gn.extra_flags == "-n -C 1");

        // Bad shell operator in extra_flags raises diagnostic and is NOT emitted!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: g_id, field: "extra_flags".into(), value: Value::String("-n; rm -rf /".into()) }, &mut probs).unwrap();
        let vbad = build_view(&sess, &reg, Vec::new());
        assert!(!vbad.bash.contains("rm -rf"), "unsafe extra_flags leaked into bash: {}", vbad.bash);
        assert!(vbad.problems.iter().any(|p| p.message.contains("Extra flags")), "problems={:?}", vbad.problems);
        // Clear extra_flags back so tee receives clean `new_line\nkeep_line`
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: g_id, field: "extra_flags".into(), value: Value::String(String::new()) }, &mut probs).unwrap();

        // 3. Dry-run Effects receipt with unified pre-run file diff on `tee` (`save-copy`)!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "save-copy".into(), gx: 44, gy: 2 }, &mut probs).unwrap();
        let t_id = sess.graph.nodes[2].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: t_id, field: "file".into(), value: Value::String("out.log".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Connect { from_node: g_id, from_port: "out".into(), to_node: t_id, to_port: "in".into() }, &mut probs).unwrap();

        // 4. `mkdir` + `rm *.tmp` (`cmd`) dry-run receipts!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "make-dir".into(), gx: 2, gy: 16 }, &mut probs).unwrap();
        let md_id = sess.graph.nodes[3].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: md_id, field: "path".into(), value: Value::String("dist/out".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "command".into(), gx: 22, gy: 16 }, &mut probs).unwrap();
        let rm_id = sess.graph.nodes[4].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: rm_id, field: "raw".into(), value: Value::String("rm *.tmp".into()) }, &mut probs).unwrap();

        let ve = build_view(&sess, &reg, Vec::new());
        let w_ef = ve.effects.iter().find(|e| e.node_id == t_id).expect("tee WRITE receipt");
        assert_eq!(w_ef.action, "WRITE");
        assert!(!w_ef.executed);
        assert_eq!((w_ef.diff_added, w_ef.diff_removed), (1, 1), "diff={:?}", w_ef.detail_lines);
        assert!(w_ef.detail_lines.iter().any(|l| l == "- old_line"));
        assert!(w_ef.detail_lines.iter().any(|l| l == "+ new_line"));

        let c_ef = ve.effects.iter().find(|e| e.node_id == md_id).expect("mkdir CREATE receipt");
        assert_eq!(c_ef.action, "CREATE");
        assert!(c_ef.summary.contains("Would create dir: dist/out"), "summary={}", c_ef.summary);

        let d_ef = ve.effects.iter().find(|e| e.node_id == rm_id).expect("rm DELETE receipt");
        assert_eq!(d_ef.action, "DELETE");
        assert!(d_ef.summary.contains("Would delete 2 path(s)"), "summary={}", d_ef.summary);
        assert!(std::path::Path::new(&junk_a).exists(), "dry-run must NEVER delete files!");

        // 5. Special-file / directory guard on tee diff (skips safely, never crashes or hangs!)
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetField { node_id: t_id, field: "file".into(), value: Value::String("a_dir".into()) }, &mut probs).unwrap();
        let vdir = build_view(&sess, &reg, Vec::new());
        let dir_ef = vdir.effects.iter().find(|e| e.node_id == t_id).unwrap();
        assert!(dir_ef.summary.contains("diff skipped"), "summary={}", dir_ef.summary);

        // 6. `--help` flag suggestions return real GNU grep flags (`-n`)
        let hints = crate::preview::suggest_cli_flags("grep", "line-number");
        assert!(hints.iter().any(|h| h.flag == "-n"), "hints={:?}", hints);

        // 7. Save `cmd` node directly to Yours (project-local) works!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveAsNode {
                node_ids: Vec::new(),
                script_node_id: Some(rm_id),
                name: "Clean Temps".into(),
                family: Some("yours".into()),
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(std::path::Path::new(&format!("{tmp}/.matrix/nodes/clean-temps.toml")).is_file());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn checkpoint2_power_pack_awk_jq_fzf_mock_write_file_curl_tail_cut() {
        let tmp = format!("/tmp/matrix-cp2-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let existing_out = format!("{tmp}/picked.txt");
        std::fs::write(&existing_out, "src/old.rs\n").unwrap();

        let mut probs = Vec::new();

        // 1. `awk` code faceplate + atomic `SetFields` recipe + live preview + bidirectional shfmt parse!
        let (mut s_awk, mut r_awk) = make_sess("", false);
        s_awk.cwd = tmp.clone();
        apply_in_memory(&mut s_awk, &mut r_awk, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_awk, &mut r_awk, MatrixCommand::SetField { node_id: 1, field: "text".into(), value: Value::String("10,a\n20,b\n30,c".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_awk, &mut r_awk, MatrixCommand::DropNodeOnCanvas { node_type: "awk".into(), gx: 22, gy: 2 }, &mut probs).unwrap();
        let mut rcp = std::collections::HashMap::new();
        rcp.insert("sep".into(), Value::String(",".into()));
        rcp.insert("program".into(), Value::String("{ s += $1 } END { print s }".into()));
        apply_in_memory(&mut s_awk, &mut r_awk, MatrixCommand::SetFields { node_id: 2, fields: rcp }, &mut probs).unwrap();
        apply_in_memory(&mut s_awk, &mut r_awk, MatrixCommand::Connect { from_node: 1, from_port: "out".into(), to_node: 2, to_port: "in".into() }, &mut probs).unwrap();
        let v_awk = build_view(&s_awk, &r_awk, Vec::new());
        assert!(v_awk.bash.contains("awk -F , '{ s += $1 } END { print s }'"), "bash={}", v_awk.bash);
        assert_eq!(v_awk.scopes.get(&2).unwrap().out_head, vec!["60"]);
        let awk_nv = v_awk.nodes.iter().find(|n| n.id == 2).unwrap();
        assert!(!awk_nv.recipes.is_empty(), "awk should expose beginner recipes");

        // Bidirectional shfmt parse recognizes `awk`, `jq`, `tail`, `cut`, `fzf`, `curl`!
        let parsed = crate::shfmt::parse_bash_to_graph(
            "cat a.json | jq -r '.[] | .name' | awk -F : '{ print $1 }' | tail -n 5 | cut -d , -f 1 | fzf -m --prompt 'Pick> '",
            &r_awk,
            false,
        )
        .unwrap();
        let ptypes: Vec<&str> = parsed.nodes.iter().map(|n| n.node_type.as_str()).collect();
        assert_eq!(ptypes, vec!["read-file", "jq", "awk", "tail-lines", "cut-cols", "fzf"]);

        // 2. `jq` live preview over JSON stream!
        let (mut s_jq, mut r_jq) = make_sess("", false);
        apply_in_memory(&mut s_jq, &mut r_jq, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_jq, &mut r_jq, MatrixCommand::SetField { node_id: 1, field: "text".into(), value: Value::String("[{\"name\":\"alpha\"},{\"name\":\"beta\"}]".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_jq, &mut r_jq, MatrixCommand::DropNodeOnCanvas { node_type: "jq".into(), gx: 22, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_jq, &mut r_jq, MatrixCommand::SetField { node_id: 2, field: "filter".into(), value: Value::String(".[] | .name".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_jq, &mut r_jq, MatrixCommand::Connect { from_node: 1, from_port: "out".into(), to_node: 2, to_port: "in".into() }, &mut probs).unwrap();
        let v_jq = build_view(&s_jq, &r_jq, Vec::new());
        assert_eq!(v_jq.scopes.get(&2).unwrap().out_head, vec!["alpha", "beta"]);

        // 3. `fzf` mock-selection passthrough (`rg-fzf` style!) -> `cut` -> `write-file` (`>` redirect + pre-run diff!) + `curl` `[NET]`
        let (mut s_fzf, mut r_fzf) = make_sess("", false);
        s_fzf.cwd = tmp.clone();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "print".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 1, field: "text".into(), value: Value::String("src/a.rs:10:err\nsrc/b.rs:25:warn".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "fzf".into(), gx: 22, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::Connect { from_node: 1, from_port: "out".into(), to_node: 2, to_port: "in".into() }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "cut-cols".into(), gx: 42, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::Connect { from_node: 2, from_port: "out".into(), to_node: 3, to_port: "in".into() }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "write-file".into(), gx: 62, gy: 2 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 4, field: "file".into(), value: Value::String("picked.txt".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::Connect { from_node: 3, from_port: "out".into(), to_node: 4, to_port: "in".into() }, &mut probs).unwrap();

        let vf0 = build_view(&s_fzf, &r_fzf, Vec::new());
        // Idiomatic Unix `>` redirect (NOT `| write-file`) and ZERO mock junk in bash!
        assert!(vf0.bash.contains("fzf --prompt 'Pick> ' | cut -d : -f 1 > picked.txt"), "bash={}", vf0.bash);
        assert_eq!(vf0.scopes.get(&3).unwrap().out_head, vec!["src/a.rs"]);
        let w0 = vf0.effects.iter().find(|e| e.node_id == 4).unwrap();
        assert_eq!(w0.action, "WRITE");
        assert!(w0.detail_lines.iter().any(|l| l == "+ src/a.rs") && w0.detail_lines.iter().any(|l| l == "- src/old.rs"));

        // Switch mock pick to index 1 -> downstream `cut` AND `write-file` pre-run diff BOTH update live!
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 2, field: "mock_pick".into(), value: Value::Number(1.into()) }, &mut probs).unwrap();
        let vf1 = build_view(&s_fzf, &r_fzf, Vec::new());
        assert_eq!(vf1.scopes.get(&3).unwrap().out_head, vec!["src/b.rs"]);
        let w1 = vf1.effects.iter().find(|e| e.node_id == 4).unwrap();
        assert!(w1.detail_lines.iter().any(|l| l == "+ src/b.rs"));

        // Append mode switches `>` to `>>` cleanly!
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 4, field: "append".into(), value: Value::Bool(true) }, &mut probs).unwrap();
        let vf_app = build_view(&s_fzf, &r_fzf, Vec::new());
        assert!(vf_app.bash.contains("cut -d : -f 1 >> picked.txt"), "bash={}", vf_app.bash);

        // 4. `curl` dry-run `[NET]` receipt expands `$HOST` without firing real HTTP!
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "set-var".into(), gx: 2, gy: 16 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 5, field: "name".into(), value: Value::String("HOST".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 5, field: "value".into(), value: Value::String("api.local".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::DropNodeOnCanvas { node_type: "curl".into(), gx: 22, gy: 16 }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 6, field: "method".into(), value: Value::String("POST".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fzf, &mut r_fzf, MatrixCommand::SetField { node_id: 6, field: "url".into(), value: Value::String("https://$HOST/hook".into()) }, &mut probs).unwrap();
        let vc = build_view(&s_fzf, &r_fzf, Vec::new());
        assert!(vc.bash.contains("curl -sS -X POST \"https://$HOST/hook\""), "bash={}", vc.bash);
        let net_ef = vc.effects.iter().find(|e| e.node_id == 6).expect("curl NET receipt");
        assert_eq!(net_ef.action, "NET");
        assert!(net_ef.summary.contains("POST") && net_ef.summary.contains("https://api.local/hook"), "summary={}", net_ef.summary);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn checkpoint3_nested_subgrids_if_lanes_loop_scrubber_func_and_rg_fzf_import() {
        let tmp = format!("/tmp/matrix_cp3_test_{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(format!("{tmp}/alpha.log"), "INFO alpha ok\n").unwrap();
        std::fs::write(format!("{tmp}/beta.log"), "ERROR beta boom\n").unwrap();
        std::fs::write(format!("{tmp}/gamma.log"), "WARN gamma slow\n").unwrap();

        let mut probs = Vec::new();

        // 1. `if-cond`: live `taken_lane` == `"then"`, dive THEN, edit, switch ELSE, drop node, exit -> folds cleanly + atomic Undo!
        let (mut s_if, mut r_if) = make_sess("if [ -f alpha.log ]; then echo found; else echo missing; fi", false);
        s_if.cwd = tmp.clone();
        let v_if0 = build_view(&s_if, &r_if, Vec::new());
        let if_node = v_if0.nodes.iter().find(|n| n.node_type == "if-cond").expect("if-cond");
        assert!(if_node.can_dive);
        assert_eq!(if_node.taken_lane.as_deref(), Some("then"), "alpha.log exists so THEN must be active");

        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::DiveSubGrid { node_id: if_node.id, lane: Some("then".into()) }, &mut probs).unwrap();
        let v_in_then = build_view(&s_if, &r_if, Vec::new());
        let sg = v_in_then.subgrid.as_ref().expect("subgrid view");
        assert_eq!(sg.lane, "then");
        assert_eq!(sg.taken_lane.as_deref(), Some("then"));
        assert_eq!(sg.available_lanes, vec!["then", "else"]);
        let then_echo = v_in_then.nodes.iter().find(|n| n.node_type == "print").unwrap().id;
        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::SetField { node_id: then_echo, field: "text".into(), value: Value::String("alpha_ready".into()) }, &mut probs).unwrap();

        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::SwitchSubGridLane { lane: "else".into() }, &mut probs).unwrap();
        let v_in_else = build_view(&s_if, &r_if, Vec::new());
        assert_eq!(v_in_else.subgrid.as_ref().unwrap().lane, "else");
        let else_echo = v_in_else.nodes.iter().find(|n| n.node_type == "print").unwrap().id;
        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::SetField { node_id: else_echo, field: "text".into(), value: Value::String("no_alpha".into()) }, &mut probs).unwrap();

        // Even BEFORE exiting Sub-Grid, `GraphView.bash` reflects the full folded root script!
        let v_folded = build_view(&s_if, &r_if, Vec::new());
        assert_eq!(v_folded.bash, "if [ -f alpha.log ]; then echo alpha_ready; else echo no_alpha; fi");

        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs).unwrap();
        let v_out = build_view(&s_if, &r_if, Vec::new());
        assert!(v_out.subgrid.is_none());
        assert_eq!(v_out.bash, "if [ -f alpha.log ]; then echo alpha_ready; else echo no_alpha; fi");

        // Single atomic Undo at Root reverts BOTH lane edits cleanly!
        apply_in_memory(&mut s_if, &mut r_if, MatrixCommand::Undo, &mut probs).unwrap();
        assert_eq!(build_view(&s_if, &r_if, Vec::new()).bash, "if [ -f alpha.log ]; then echo found; else echo missing; fi");

        // 2. `for-each` glob + Iteration Scrubber (`alpha.log` -> `beta.log`) live-updates inner `cat "$f"` & `echo "$f"`!
        let (mut s_for, mut r_for) = make_sess("for f in *.log; do [ -e \"$f\" ] || continue; echo \"$f\"; done", false);
        s_for.cwd = tmp.clone();
        let v_for0 = build_view(&s_for, &r_for, Vec::new());
        let for_id = v_for0.nodes[0].id;
        assert_eq!(v_for0.nodes[0].iter_count, 3);
        apply_in_memory(&mut s_for, &mut r_for, MatrixCommand::DiveSubGrid { node_id: for_id, lane: None }, &mut probs).unwrap();
        let vf_in0 = build_view(&s_for, &r_for, Vec::new());
        let fsg0 = vf_in0.subgrid.as_ref().unwrap();
        assert_eq!(fsg0.iter_var.as_deref(), Some("f"));
        assert_eq!(fsg0.iter_items, vec!["alpha.log", "beta.log", "gamma.log"]);
        assert_eq!(vf_in0.scopes.get(&vf_in0.nodes[0].id).unwrap().out_head, vec!["alpha.log"]);
        // No false `$f` pre-cord inside the loop Sub-Grid!
        assert!(vf_in0.nodes[0].pre_cords.is_empty(), "pre_cords={:?}", vf_in0.nodes[0].pre_cords);

        // Scrub to iteration 1 (`beta.log`) -> live preview immediately switches to `"beta.log"`!
        apply_in_memory(&mut s_for, &mut r_for, MatrixCommand::SetSubGridIter { index: 1 }, &mut probs).unwrap();
        let vf_in1 = build_view(&s_for, &r_for, Vec::new());
        assert_eq!(vf_in1.subgrid.as_ref().unwrap().iter_index, 1);
        assert_eq!(vf_in1.scopes.get(&vf_in1.nodes[0].id).unwrap().out_head, vec!["beta.log"]);

        // Drop a `cat "$f"` inside the loop Sub-Grid -> reads `beta.log` live AND folds cleanly on exit!
        apply_in_memory(&mut s_for, &mut r_for, MatrixCommand::DropNodeOnCanvas { node_type: "read-file".into(), gx: 2, gy: 14 }, &mut probs).unwrap();
        let cat_id = s_for.graph.nodes.iter().find(|n| n.node_type == "read-file").unwrap().id;
        apply_in_memory(&mut s_for, &mut r_for, MatrixCommand::SetField { node_id: cat_id, field: "paths".into(), value: Value::String("$f".into()) }, &mut probs).unwrap();
        let vf_cat = build_view(&s_for, &r_for, Vec::new());
        assert_eq!(vf_cat.scopes.get(&cat_id).unwrap().out_head, vec!["ERROR beta boom"]);
        apply_in_memory(&mut s_for, &mut r_for, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs).unwrap();
        let vf_done = build_view(&s_for, &r_for, Vec::new());
        assert!(vf_done.bash.contains("cat \"$f\"") && vf_done.bash.contains("[ -e \"$f\" ] || continue"), "bash={}", vf_done.bash);

        // 3. `for-each` explicit word list (`rg fzf bat jq`) MUST NOT emit `[ -e "$cmd" ] || continue`!
        let (mut s_wl, mut r_wl) = make_sess("", false);
        apply_in_memory(&mut s_wl, &mut r_wl, MatrixCommand::DropNodeOnCanvas { node_type: "for-each".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        let wl_id = s_wl.graph.nodes[0].id;
        apply_in_memory(&mut s_wl, &mut r_wl, MatrixCommand::SetField { node_id: wl_id, field: "var".into(), value: Value::String("cmd".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_wl, &mut r_wl, MatrixCommand::SetField { node_id: wl_id, field: "pattern".into(), value: Value::String("rg fzf bat jq".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_wl, &mut r_wl, MatrixCommand::SetField { node_id: wl_id, field: "body".into(), value: Value::String("echo \"$cmd\"".into()) }, &mut probs).unwrap();
        let v_wl = build_view(&s_wl, &r_wl, Vec::new());
        assert_eq!(v_wl.bash, "for cmd in rg fzf bat jq; do echo \"$cmd\"; done");
        let wl_out = Command::new("bash").arg("-c").arg(&v_wl.bash).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&wl_out.stdout), "rg\nfzf\nbat\njq\n");

        // 4. `while-lines` Sub-Grid captures upstream lines into the Iteration Scrubber!
        let (mut s_wh, mut r_wh) = make_sess("printf 'row1\\nrow2\\n' | while IFS= read -r item; do echo \"$item\"; done", false);
        let wh_id = s_wh.graph.nodes.iter().find(|n| n.node_type == "while-lines").unwrap().id;
        apply_in_memory(&mut s_wh, &mut r_wh, MatrixCommand::DiveSubGrid { node_id: wh_id, lane: None }, &mut probs).unwrap();
        let v_wh0 = build_view(&s_wh, &r_wh, Vec::new());
        assert_eq!(v_wh0.subgrid.as_ref().unwrap().iter_items, vec!["row1", "row2"]);
        assert_eq!(v_wh0.scopes.get(&v_wh0.nodes[0].id).unwrap().out_head, vec!["row1"]);
        apply_in_memory(&mut s_wh, &mut r_wh, MatrixCommand::SetSubGridIter { index: 1 }, &mut probs).unwrap();
        let v_wh1 = build_view(&s_wh, &r_wh, Vec::new());
        assert_eq!(v_wh1.scopes.get(&v_wh1.nodes[0].id).unwrap().out_head, vec!["row2"]);

        // 5. `func-def` (`fn()`) with preview-only `sample_arg1` — never leaks into Bash!
        let (mut s_fn, mut r_fn) = make_sess("", false);
        apply_in_memory(&mut s_fn, &mut r_fn, MatrixCommand::DropNodeOnCanvas { node_type: "func-def".into(), gx: 2, gy: 2 }, &mut probs).unwrap();
        let fn_id = s_fn.graph.nodes[0].id;
        apply_in_memory(&mut s_fn, &mut r_fn, MatrixCommand::SetField { node_id: fn_id, field: "name".into(), value: Value::String("greet".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fn, &mut r_fn, MatrixCommand::SetField { node_id: fn_id, field: "sample_arg1".into(), value: Value::String("Matrix".into()) }, &mut probs).unwrap();
        apply_in_memory(&mut s_fn, &mut r_fn, MatrixCommand::DiveSubGrid { node_id: fn_id, lane: None }, &mut probs).unwrap();
        let v_fn_in = build_view(&s_fn, &r_fn, Vec::new());
        assert_eq!(v_fn_in.scopes.get(&v_fn_in.nodes[0].id).unwrap().out_head, vec!["Matrix"]);
        apply_in_memory(&mut s_fn, &mut r_fn, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs).unwrap();
        let v_fn_out = build_view(&s_fn, &r_fn, Vec::new());
        assert_eq!(v_fn_out.bash, "greet() { echo \"$1\"; }");
        assert!(!v_fn_out.bash.contains("Matrix"), "sample_arg1 must NEVER leak into Bash!");

        // 6. Real `rg-fzf`-scale multi-function script import: parses `func-def`, `for-each`, `if-cond`, Law 1 byte-for-byte!
        let rg_fzf_src = r#"#!/usr/bin/env bash
set -euo pipefail

show_help() {
  echo "Usage: rg-fzf [query]"
}

die() {
  echo "error: $1" >&2
  exit 1
}

for cmd in rg fzf bat jq; do
  command -v "$cmd" >/dev/null || die "missing $cmd"
done

if [ -f alpha.log ]; then
  cat alpha.log | grep -i info
else
  echo "no log"
fi
"#;
        let (mut s_rg, mut r_rg) = make_sess(rg_fzf_src, false);
        s_rg.cwd = tmp.clone();
        let v_rg = build_view(&s_rg, &r_rg, Vec::new());
        assert_eq!(v_rg.bash, rg_fzf_src, "Law 1 violated on rg-fzf-scale script!");
        let fn_count = v_rg.nodes.iter().filter(|n| n.node_type == "func-def").count();
        assert_eq!(fn_count, 2, "expected 2 func-def nodes (show_help, die); nodes={:?}", v_rg.nodes.iter().map(|n| &n.node_type).collect::<Vec<_>>());
        assert!(v_rg.nodes.iter().any(|n| n.node_type == "for-each"), "expected for-each");
        assert!(v_rg.nodes.iter().any(|n| n.node_type == "if-cond" && n.taken_lane.as_deref() == Some("then")));
        // Diving into `die()` and exiting untouched preserves Law 1 byte-for-byte!
        let die_node = v_rg.nodes.iter().find(|n| n.node_type == "func-def" && n.bash.starts_with("die(")).unwrap();
        assert!(!die_node.pre_cords.contains(&"$1".to_string()), "func-def must not emit false $1 pre-cord: {:?}", die_node.pre_cords);
        let for_cmd_node = v_rg.nodes.iter().find(|n| n.node_type == "for-each").unwrap();
        assert!(!for_cmd_node.pre_cords.contains(&"$cmd".to_string()), "for-each must not emit false $cmd pre-cord: {:?}", for_cmd_node.pre_cords);
        let die_id = die_node.id;
        apply_in_memory(&mut s_rg, &mut r_rg, MatrixCommand::DiveSubGrid { node_id: die_id, lane: None }, &mut probs).unwrap();
        assert_eq!(s_rg.graph.nodes.len(), 2, "die() body should parse into 2 inner nodes");
        apply_in_memory(&mut s_rg, &mut r_rg, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs).unwrap();
        assert_eq!(build_view(&s_rg, &r_rg, Vec::new()).bash, rg_fzf_src, "untouched dive+exit must preserve Law 1!");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
