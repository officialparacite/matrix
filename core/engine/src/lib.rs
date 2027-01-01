//! `matrix-engine`: pure, UI-agnostic Rust engine for Matrix.
pub mod graph;
pub mod kdl_nodes;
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
    use crate::ops::{apply_in_memory, build_view, sniff_stream_shape};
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
            origin_cmd: None,
            file: None,
            spool_path: None,
            edited_stage: false,
            pinned_node_id: None,
            rev: 1,
            data_rev: 1,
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
    fn clean_slate_kdl_palette_and_declarative_layout() {
        let (sess, reg) = make_sess("cat a.log | grep -i error", false);
        let view = build_view(&sess, &reg, Vec::new());

        // Visible built-in palette shows ONLY the clean-slate primitives (`Start`, `cat`, `Tap`, `Out`, `grep`)!
        let vis_factory: Vec<&str> = view
            .palette
            .iter()
            .flat_map(|c| c.nodes.iter().filter(|n| n.has_factory_default).map(|n| n.node_type.as_str()))
            .collect();
        assert_eq!(vis_factory, vec!["start", "read-file", "probe", "out", "keep-lines"]);
        let cat_ids: Vec<&str> = view.palette.iter().map(|c| c.id.as_str()).collect();
        assert!(cat_ids.contains(&"io") && cat_ids.contains(&"text") && cat_ids.contains(&"yours"));

        // Internal Law-1 fallback nodes remain registered but hidden from palette
        let all_vis: Vec<&str> = view
            .palette
            .iter()
            .flat_map(|c| c.nodes.iter().map(|n| n.node_type.as_str()))
            .collect();
        for internal in ["command", "script", "block"] {
            assert!(reg.get(internal).is_some(), "missing internal {internal}");
            assert!(!all_vis.contains(&internal), "internal {internal} leaked into palette");
        }

        // `grep` declarative KDL layout exposes nested rows + controls + preview!
        let grep_n = view.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert!(grep_n.layout.len() >= 3, "expected KDL layout rows: {:?}", grep_n.layout);
        assert!(grep_n.kdl_source.contains("node \"keep-lines\""));
        assert!(!view.starter_kdl.is_empty() && view.starter_kdl.contains("layout {"));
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

        // Real-world huge script stress test: CATALYST's own `install.sh`!
        let install_sh = "/home/paracite/Projects/catalyst/install.sh";
        if let Ok(real_src) = std::fs::read_to_string(install_sh) {
            let g_real = parse_bash_to_graph(&real_src, &reg, false).expect("parse real install.sh");
            assert!(g_real.nodes.len() >= 15);
            assert_eq!(g_real.emit_bash(&reg), real_src, "Law 1 failed on real install.sh");
            let mut g_dirty = g_real.clone();
            g_dirty.dirty_topology = true;
            let reemitted = g_dirty.emit_bash(&reg);
            crate::shfmt::check_bash_syntax(&reemitted)
                .unwrap_or_else(|e| panic!("re-emitted install.sh failed shfmt: {e}"));
        }
    }

    #[test]
    fn law2_graph_to_code_to_graph_pipes_fanout_and_custom_kdl_node() {
        let tmp = format!("/tmp/matrix-kdl-fanout-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let log_file = format!("{tmp}/app.log");
        std::fs::write(&log_file, "12:00 ERROR db\n12:01 ok\n12:02 error db\n12:03 Error net\n").unwrap();

        // Save a custom `.kdl` node with raw string & stepper layout into project `.matrix/nodes/`!
        let custom_kdl = r##"
node "top-words" name="top-words" family="yours" effect="pure" summary="Top N words" {
  ports {
    in "in" kind="stream" help="stdin"
    out "out" kind="stream" help="ranked stdout"
  }
  bash run=#"awk '{print $3}' | tr 'a-z' 'A-Z' | sort | uniq -c | head -n {limit}"#
  layout {
    row {
      stepper "limit" label="Top" default=5 min=1 max=50
    }
    preview lines=2
  }
}
"##;
        let (mut sess, mut reg) = make_sess(&format!("cat {log_file} | grep -i 'error'"), false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeConfig {
                node_type: "top-words".into(),
                source: custom_kdl.into(),
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "save custom kdl probs: {probs:?}");
        assert!(std::path::Path::new(&format!("{tmp}/.matrix/nodes/top-words.kdl")).is_file());

        let keep_id = sess.graph.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        // Fan-out branch 1: `grep -i 'db'`
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnPort {
                node_type: "keep-lines".into(),
                target_node: keep_id,
                target_port: "out".into(),
                target_side: PortSide::Out,
                gx: Some(42),
                gy: Some(2),
            },
            &mut probs,
        )
        .unwrap();
        let g2_id = sess.graph.nodes.last().unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: g2_id,
                field: "text".into(),
                value: Value::String("db".into()),
            },
            &mut probs,
        )
        .unwrap();

        // Fan-out branch 2: custom KDL node `top-words`
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "top-words".into(),
                gx: 42,
                gy: 14,
            },
            &mut probs,
        )
        .unwrap();
        let top_id = sess.graph.nodes.last().unwrap().id;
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

        let emitted = sess.graph.emit_bash(&reg);
        assert!(emitted.contains("mktemp"), "expected deterministic fan-out: {emitted}");
        assert!(emitted.contains("trap 'rm -f"), "expected EXIT cleanup trap: {emitted}");

        // Law 2: re-parse emitted bash and verify ZERO raw mktemp/trap nodes leak back!
        let reparsed = parse_bash_to_graph(&emitted, &reg, false).expect("reparse fanout");
        let types: Vec<&str> = reparsed.nodes.iter().map(|n| n.node_type.as_str()).collect();
        assert!(types.contains(&"read-file"), "types={types:?}");
        assert!(types.contains(&"keep-lines"), "types={types:?}");
        assert!(types.contains(&"top-words"), "custom KDL node must round-trip: {types:?}");
        assert!(!types.contains(&"command"), "mktemp/trap leaked: {types:?}");

        // Execute in real bash 5.3!
        let out = Command::new("bash").arg("-c").arg(&emitted).output().unwrap();
        assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("2 DB"), "stdout={stdout:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bitwig_gestures_ctrl_unplug_wire_delete_and_autobridge() {
        let (mut sess, mut reg) = make_sess("cat a.log | grep -i 'error' | grep -i 'db'", false);
        let mut probs = Vec::new();
        let read_id = sess.graph.nodes[0].id;
        let g1_id = sess.graph.nodes[1].id;
        let g2_id = sess.graph.nodes[2].id;

        // Add Tap node on canvas & Ctrl-unplug wire (g1 -> g2) into (g1 -> Tap)
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "probe".into(),
                gx: 40,
                gy: 16,
            },
            &mut probs,
        )
        .unwrap();
        let tap_id = sess.graph.nodes.last().unwrap().id;

        let w_12 = sess.graph.wires.iter().find(|w| w.from_node == g1_id && w.to_node == g2_id).unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::MoveWire {
                wire_id: w_12,
                to_node: tap_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.wires.iter().any(|w| w.from_node == g1_id && w.to_node == tap_id));
        assert!(!sess.graph.wires.iter().any(|w| w.from_node == g1_id && w.to_node == g2_id));

        // Wire-only delete leaves BOTH nodes intact!
        let w_1t = sess.graph.wires.iter().find(|w| w.from_node == g1_id && w.to_node == tap_id).unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DeleteSelection {
                node_ids: vec![],
                wire_ids: vec![w_1t],
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.node(tap_id).is_some());
        assert!(!sess.graph.wires.iter().any(|w| w.id == w_1t));

        // Undo back to g1 -> g2, then delete middle node g1 -> auto-bridges read -> g2!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DeleteSelection {
                node_ids: vec![g1_id],
                wire_ids: vec![],
            },
            &mut probs,
        )
        .unwrap();
        assert!(sess.graph.node(g1_id).is_none());
        assert!(sess.graph.wires.iter().any(|w| w.from_node == read_id && w.to_node == g2_id));
    }

    #[test]
    fn script_split_collapse_and_mutating_custom_kdl_preview_safety() {
        let tmp = format!("/tmp/matrix-kdl-safe-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let spool = format!("{tmp}/spool.log");
        let forbidden = format!("{tmp}/must-not-exist.txt");
        std::fs::write(&spool, "ERROR one\nok\nerror two\n").unwrap();

        let src = "cat a.log | grep -i 'error'\ncat b.log";
        let (mut sess, mut reg) = make_sess(src, true);
        assert_eq!(sess.graph.nodes.len(), 1);
        assert_eq!(sess.graph.nodes[0].node_type, "script");
        let mut probs = Vec::new();
        let s0 = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: s0 }, &mut probs).unwrap();
        assert_eq!(sess.graph.nodes.len(), 2);
        let row1 = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: row1 }, &mut probs).unwrap();
        assert!(sess.graph.nodes.iter().any(|n| n.node_type == "keep-lines"));

        // Register a mutating custom `.kdl` sink (`effect="changes"`) and verify live preview NEVER runs it!
        let mut_kdl = r#"
node "safe-tee" name="tee" family="yours" effect="changes" summary="Write file" {
  ports {
    in "in" kind="stream"
    out "out" kind="stream"
  }
  bash run="tee {file}"
  layout {
    row {
      file-input "file" label="File" default="out.txt" flex=1
    }
  }
}
"#;
        let (mut psess, mut preg) = make_sess("cat dummy.log | grep -i 'error'", false);
        psess.cwd = tmp.clone();
        psess.spool_path = Some(spool);
        psess.pinned_node_id = Some(psess.graph.nodes[0].id);
        apply_in_memory(
            &mut psess,
            &mut preg,
            MatrixCommand::SaveNodeConfig {
                node_type: "safe-tee".into(),
                source: mut_kdl.into(),
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        let grep_id = psess.graph.nodes[1].id;
        apply_in_memory(
            &mut psess,
            &mut preg,
            MatrixCommand::DropNodeOnPort {
                node_type: "safe-tee".into(),
                target_node: grep_id,
                target_port: "out".into(),
                target_side: PortSide::Out,
                gx: Some(40),
                gy: Some(2),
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
                value: Value::String(forbidden.clone()),
            },
            &mut probs,
        )
        .unwrap();
        let view = build_view(&psess, &preg, Vec::new());
        assert!(!std::path::Path::new(&forbidden).exists(), "MUTATING NODE RAN DURING PREVIEW!");
        assert_eq!(view.scopes.get(&grep_id).unwrap().out_lines, 2);
        assert!(view.guard_rail.is_some());
        let tee_nv = view.nodes.iter().find(|n| n.id == tee_id).unwrap();
        assert!(tee_nv.needs_trigger, "mutating un-executed node must advertise needs_trigger");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn kdl_factory_override_reset_and_custom_node_delete() {
        let tmp = format!("/tmp/matrix-kdl-freset-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (mut sess, mut reg) = make_sess("cat a.log | grep -i error", false);
        sess.cwd = tmp.clone();
        let orig_kdl = reg.get("keep-lines").unwrap().source.clone();
        let mod_kdl = orig_kdl.replace("Filter matching lines", "Custom KDL grep summary");
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeConfig {
                node_type: "keep-lines".into(),
                source: mod_kdl,
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "probs={probs:?}");
        let v1 = build_view(&sess, &reg, Vec::new());
        let kn1 = v1.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert!(kn1.has_factory_default && kn1.is_factory_override && !kn1.can_delete);
        assert_eq!(kn1.summary, "Custom KDL grep summary");

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::ResetFactoryNode {
                node_type: "keep-lines".into(),
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let kn2 = v2.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap();
        assert!(!kn2.is_factory_override && kn2.summary == "Filter matching lines");

        // Custom `.kdl` create + delete + factory delete blocked!
        let custom_kdl = r#"
node "temp-kdl" name="temp-kdl" family="yours" effect="pure" {
  bash run="cat"
  layout { preview lines=1 }
}
"#;
        let (_spec, path) = crate::nodes::write_user_node_config(custom_kdl, Some(&tmp), true).unwrap();
        assert!(path.extension().and_then(|s| s.to_str()) == Some("kdl") && path.is_file());
        assert!(crate::nodes::delete_user_node("keep-lines", Some(&tmp)).is_err());
        crate::nodes::delete_user_node("temp-kdl", Some(&tmp)).unwrap();
        assert!(!path.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resizable_tap_wire_telemetry_and_shape_sniffing() {
        let tmp = format!("/tmp/matrix-tap-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let json_f = format!("{tmp}/data.jsonl");
        std::fs::write(&json_f, "{\"id\":1,\"lvl\":\"ERROR\"}\n{\"id\":2,\"lvl\":\"INFO\"}\n{\"id\":3,\"lvl\":\"ERROR\"}\n").unwrap();

        let (mut sess, mut reg) = make_sess(&format!("cat {json_f} | grep -i error"), false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());

        // Wire between cat -> grep carries active JSONL telemetry + peek_lines + NO static badge!
        let w0 = &v0.wires[0];
        assert_eq!(w0.state, "active");
        assert_eq!(w0.shape.as_deref(), Some("JSONL"));
        assert!(w0.badge.is_none(), "idle wire line-count badge must be hidden!");
        assert_eq!(w0.peek_lines.len(), 3);
        assert!(w0.peek_header.contains("3 ln"));

        // Sniffer unit checks
        assert_eq!(sniff_stream_shape(&["a,b,c".into(), "1,2,3".into()]).as_deref(), Some("CSV[3 cols]"));
        assert_eq!(sniff_stream_shape(&["src/main.rs".into(), "src/lib.rs".into()]).as_deref(), Some("Paths"));
        assert_eq!(sniff_stream_shape(&["hello world".into()]).as_deref(), Some("Lines"));

        // Insert resizable `Tap` (`probe`) onto wire -> zero bash overhead + ResizeNode persists & undoes!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::InsertNodeOnWire {
                node_type: "probe".into(),
                wire_id: w0.id,
                gx: Some(20),
                gy: Some(2),
            },
            &mut probs,
        )
        .unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        let tap = v1.nodes.iter().find(|n| n.node_type == "probe").unwrap();
        assert_eq!(tap.name, "Tap");
        assert!(tap.resizable);
        assert_eq!((tap.gw, tap.gh), (22, 13));
        assert_eq!(v1.bash, format!("cat {json_f} | grep -i error"));

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::ResizeNode {
                node_id: tap.id,
                gw: 38,
                gh: 24,
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let tap2 = v2.nodes.iter().find(|n| n.id == tap.id).unwrap();
        assert_eq!((tap2.gw, tap2.gh), (38, 24));
        // Zero overlaps after expanding Tap!
        for i in 0..v2.nodes.len() {
            for j in (i + 1)..v2.nodes.len() {
                let a = &v2.nodes[i];
                let b = &v2.nodes[j];
                assert!(!(a.gx < b.gx + b.gw && a.gx + a.gw > b.gx && a.gy < b.gy + b.gh && a.gy + a.gh > b.gy));
            }
        }
        // Single Undo restores original Tap dimensions!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        let tap3 = v3.nodes.iter().find(|n| n.id == tap.id).unwrap();
        assert_eq!((tap3.gw, tap3.gh), (22, 13));

        // Filter to non-matching pattern -> wire after grep reports `empty` state cleanly!
        let grep_id = v3.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: grep_id,
                field: "text".into(),
                value: Value::String("ZZZ_NO_MATCH".into()),
            },
            &mut probs,
        )
        .unwrap();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnPort {
                node_type: "probe".into(),
                target_node: grep_id,
                target_port: "out".into(),
                target_side: PortSide::Out,
                gx: Some(68),
                gy: Some(2),
            },
            &mut probs,
        )
        .unwrap();
        let v4 = build_view(&sess, &reg, Vec::new());
        let w_empty = v4.wires.iter().find(|w| w.from_node == grep_id).unwrap();
        assert_eq!(w_empty.state, "empty");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn autopush_vertical_skim_flush_dock_parallel_autowire_and_stderr_guard() {
        let tmp = format!("/tmp/matrix-autopush-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (mut sess, mut reg) = make_sess("", false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();

        // 1. Shallow vertical skim: Node B placed at gy = A.gy + A.gh - 1 (1-cell vertical overlap, 16-cell horizontal overlap)
        //    MUST push vertically (staying at same X!), NEVER scattering sideways!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "read-file".into(), gx: 10, gy: 10 }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "keep-lines".into(), gx: 10, gy: 18 }, &mut probs).unwrap();
        let a_id = sess.graph.nodes[0].id;
        let b_id = sess.graph.nodes[1].id;
        let v_skim = build_view(&sess, &reg, Vec::new());
        let na = v_skim.nodes.iter().find(|n| n.id == a_id).unwrap();
        let nb = v_skim.nodes.iter().find(|n| n.id == b_id).unwrap();
        assert_eq!(na.gx, nb.gx, "shallow vertical skim must push vertically, not sideways! na={na:?} nb={nb:?}");

        // 2. Hard `stderr -> stream` auto-wire guard: a node with ONLY `stderr` output docked left of `grep` (`stream` input)
        //    MUST dock flush cleanly with ZERO auto-wire!
        let err_only_kdl = r#"
node "err-src" name="err-src" family="yours" effect="pure" {
  ports {
    out "stderr" kind="stderr" help="error stream only"
  }
  bash run="true"
  layout { preview lines=1 }
}
"#;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeConfig {
                node_type: "err-src".into(),
                source: err_only_kdl.into(),
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        let wires_before = sess.graph.wires.len();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: None,
                node_type: Some("err-src".into()),
                target_node: b_id,
                side: "left".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        assert_eq!(sess.graph.wires.len(), wires_before, "stderr MUST NEVER auto-wire to stdin on drop!");

        // 3. Parallel row-aligned multi-port auto-wire: dual-port producer docked left of dual-port consumer connects BOTH rows!
        let dual_out_kdl = r#"
node "dual-out" name="dual-out" family="yours" effect="pure" {
  ports {
    out "out" kind="stream"
    out "val" kind="value"
  }
  bash run="cat"
  layout { preview lines=1 }
}
"#;
        let dual_in_kdl = r#"
node "dual-in" name="dual-in" family="yours" effect="pure" {
  ports {
    in "in" kind="stream"
    in "arg:x" kind="value"
  }
  bash run="cat"
  layout { preview lines=1 }
}
"#;
        for src in [dual_out_kdl, dual_in_kdl] {
            apply_in_memory(
                &mut sess,
                &mut reg,
                MatrixCommand::SaveNodeConfig {
                    node_type: "x".into(),
                    source: src.into(),
                    project_only: true,
                },
                &mut probs,
            )
            .unwrap();
        }
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DropNodeOnCanvas { node_type: "dual-out".into(), gx: 60, gy: 40 }, &mut probs).unwrap();
        let do_id = sess.graph.nodes.last().unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: None,
                node_type: Some("dual-in".into()),
                target_node: do_id,
                side: "right".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        let di_id = sess.graph.nodes.last().unwrap().id;
        let paired: Vec<(&str, &str)> = sess
            .graph
            .wires
            .iter()
            .filter(|w| w.from_node == do_id && w.to_node == di_id)
            .map(|w| (w.from_port.as_str(), w.to_port.as_str()))
            .collect();
        assert_eq!(paired.len(), 2, "expected parallel row-aligned auto-wire on BOTH rows, got: {paired:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn terminal_block_subgrid_bypass_solo_extra_flags_and_run_diff() {
        let tmp = format!("/tmp/matrix-subgrid-run-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let spool = format!("{tmp}/spool.txt");
        std::fs::write(&spool, "cached_alpha\ncached_beta\n").unwrap();
        let live_f = format!("{tmp}/live.txt");
        std::fs::write(&live_f, "alpha\nbeta\ngamma\n").unwrap();

        let (mut sess, mut reg) = make_sess("", false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropTerminalBlock {
                block_id: 42,
                cmd: "cat live.txt | grep -i beta".into(),
                cwd: tmp.clone(),
                spool_path: Some(spool),
                gx: 2,
                gy: 2,
            },
            &mut probs,
        )
        .unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        let bn = v1.nodes.iter().find(|n| n.node_type == "block").unwrap();
        assert_eq!(v1.scopes.get(&bn.id).unwrap().out_head, vec!["cached_alpha", "cached_beta"]);

        // Dive into Block Sub-Grid -> edit -> exit folds cleanly!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::DiveSubGrid { node_id: bn.id, lane: None }, &mut probs).unwrap();
        let v_in = build_view(&sess, &reg, Vec::new());
        assert!(v_in.subgrid.is_some());
        assert!(v_in.nodes.iter().any(|n| n.node_type == "keep-lines"));
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs).unwrap();

        // Split Block -> test Extra Flags, Bypass, Solo & RunInMatrix with Diff!
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: bn.id }, &mut probs).unwrap();
        let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: grep_id,
                field: "extra_flags".into(),
                value: Value::String("-n".into()),
            },
            &mut probs,
        )
        .unwrap();
        let v_ef = build_view(&sess, &reg, Vec::new());
        assert!(v_ef.bash.contains("grep -n -i beta"), "bash={}", v_ef.bash);

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs).unwrap();
        let r1 = build_view(&sess, &reg, Vec::new()).last_run.unwrap();
        assert_eq!(r1.stdout_lines, vec!["2:beta"]);

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SetBypass { node_ids: vec![grep_id], bypassed: true }, &mut probs).unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs).unwrap();
        let r2 = build_view(&sess, &reg, Vec::new()).last_run.unwrap();
        assert_eq!(r2.stdout_lines, vec!["alpha", "beta", "gamma"]);
        assert_eq!(r2.diff_added, 3);
        assert_eq!(r2.diff_removed, 1);

        let hints = crate::preview::suggest_cli_flags("grep", "line-number");
        assert!(hints.iter().any(|h| h.flag == "-n"), "hints={hints:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn start_out_bitwig_audio_out_rule_multiple_outs_and_max_one_start() {
        let sid = format!("test-start-out-{}", std::process::id());
        // 1. Empty Scratch session auto-places Start + Out and emits empty bash!
        let v0 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::OpenSession {
                session_id: sid.clone(),
                mode: SessionMode::Scratch,
                cwd: "/tmp".into(),
                cmd: None,
                file: None,
                spool_path: None,
                edited_stage: false,
                start_collapsed: false,
                resume: false,
                block_id: None,
                stage: 0,
                exit_code: None,
                total_lines: None,
            },
        )
        .unwrap();
        assert_eq!(v0.nodes.iter().filter(|n| n.node_type == "start").count(), 1);
        assert_eq!(v0.nodes.iter().filter(|n| n.node_type == "out").count(), 1);
        assert_eq!(v0.bash, "", "empty Start+Out canvas must emit empty bash");
        let out1_id = v0.nodes.iter().find(|n| n.node_type == "out").unwrap().id;
        let rev0 = v0.rev;
        let drev0 = v0.data_rev;

        // 2. Dropping a second `Start` is refused with warning; moving a node bumps `rev` but NOT `data_rev`!
        let v_dup_start = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "start".into(),
                gx: 10,
                gy: 20,
            },
        )
        .unwrap();
        assert_eq!(v_dup_start.nodes.iter().filter(|n| n.node_type == "start").count(), 1);
        assert!(!v_dup_start.problems.is_empty());

        let v_mv = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::MoveNode {
                node_id: out1_id,
                gx: 48,
                gy: 4,
            },
        )
        .unwrap();
        assert!(v_mv.rev > rev0);
        assert_eq!(v_mv.data_rev, v_dup_start.data_rev, "MoveNode must NOT bump data_rev (prevents spurious wire pulse!)");
        assert!(v_dup_start.data_rev > drev0);

        // 3. Add two `cat` nodes: wire cat1 -> Out1, leave cat2 UNROUTED!
        let v_c1 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "read-file".into(),
                gx: 22,
                gy: 4,
            },
        )
        .unwrap();
        let c1_id = v_c1.nodes.last().unwrap().id;
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetField {
                node_id: c1_id,
                field: "paths".into(),
                value: Value::String("first.log".into()),
            },
        )
        .unwrap();
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect {
                from_node: c1_id,
                from_port: "out".into(),
                to_node: out1_id,
                to_port: "stdout".into(),
            },
        )
        .unwrap();
        let v_c2 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "read-file".into(),
                gx: 22,
                gy: 18,
            },
        )
        .unwrap();
        let c2_id = v_c2.nodes.last().unwrap().id;
        let v_unr = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetField {
                node_id: c2_id,
                field: "paths".into(),
                value: Value::String("scratch.log".into()),
            },
        )
        .unwrap();
        assert_eq!(v_unr.bash, "cat first.log", "unrouted pure node must be omitted when Out exists!");
        assert!(!v_unr.nodes.iter().find(|n| n.id == c1_id).unwrap().unrouted);
        assert!(v_unr.nodes.iter().find(|n| n.id == c2_id).unwrap().unrouted);

        // 4. Add a SECOND Out node below Out1 and wire c2 -> Out2.stderr -> top-to-bottom + `>&2`!
        let v_o2 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "out".into(),
                gx: 48,
                gy: 18,
            },
        )
        .unwrap();
        let out2_id = v_o2.nodes.last().unwrap().id;
        let v_both = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect {
                from_node: c2_id,
                from_port: "out".into(),
                to_node: out2_id,
                to_port: "stderr".into(),
            },
        )
        .unwrap();
        assert_eq!(v_both.bash, "cat first.log\ncat scratch.log >&2");
        assert!(!v_both.nodes.iter().find(|n| n.id == c2_id).unwrap().unrouted);

        // 5. Opening a terminal Block places `IN` on left + wires tail into `OUT` on right (Law 1 verbatim!)
        let bsid = format!("test-blk-out-{}", std::process::id());
        let vb = crate::ops::dispatch_command(
            &bsid,
            MatrixCommand::OpenSession {
                session_id: bsid.clone(),
                mode: SessionMode::Block,
                cwd: "/tmp".into(),
                cmd: Some("cat a.log | grep -i error".into()),
                file: None,
                spool_path: None,
                edited_stage: false,
                start_collapsed: false,
                resume: false,
                block_id: None,
                stage: 0,
                exit_code: None,
                total_lines: None,
            },
        )
        .unwrap();
        assert_eq!(vb.bash, "cat a.log | grep -i error");
        assert!(vb.nodes.iter().any(|n| n.node_type == "start" && n.name == "IN"));
        assert!(vb.nodes.iter().any(|n| n.node_type == "out" && n.name == "OUT"));

        // 6. Disconnecting `OUT` clears emitted bash, and re-opening with `resume: true` preserves
        //    the disconnected graph (never auto-rewiring!) until explicit `CloseSession` (Discard)!
        let out_wire_id = vb
            .wires
            .iter()
            .find(|w| vb.nodes.iter().any(|n| n.id == w.to_node && n.node_type == "out"))
            .unwrap()
            .id;
        let vb_disc = crate::ops::dispatch_command(
            &bsid,
            MatrixCommand::DisconnectWire { wire_id: out_wire_id },
        )
        .unwrap();
        assert_eq!(vb_disc.bash, "", "disconnecting OUT must omit unrouted chain from bash");
        let vb_resumed = crate::ops::dispatch_command(
            &bsid,
            MatrixCommand::OpenSession {
                session_id: bsid.clone(),
                mode: SessionMode::Block,
                cwd: "/tmp".into(),
                cmd: Some("cat a.log | grep -i error".into()),
                file: None,
                spool_path: None,
                edited_stage: false,
                start_collapsed: false,
                resume: true,
                block_id: None,
                stage: 0,
                exit_code: None,
                total_lines: None,
            },
        )
        .unwrap();
        assert_eq!(vb_resumed.bash, "", "resumed session must keep OUT disconnected!");
        assert!(!vb_resumed.wires.iter().any(|w| w.id == out_wire_id));

        crate::session::delete_session(&sid);
        crate::session::delete_session(&bsid);
    }

    #[test]
    fn strip_ansi_clean_and_suggest_paths() {
        let raw = b"\x1b[01;34mdrwxr-xr-x\x1b[0m - user 31 Dec 05:22 \x1b]8;;file:///home/u/Desktop\x07Desktop\x1b]8;;\x07\r\n\tREADME.md\n";
        let clean = crate::preview::strip_ansi_clean(raw);
        assert_eq!(clean, "drwxr-xr-x - user 31 Dec 05:22 Desktop\n    README.md\n");

        let tmp = format!("/tmp/matrix-paths-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(format!("{tmp}/docs")).unwrap();
        std::fs::write(format!("{tmp}/README.md"), "hi").unwrap();
        std::fs::write(format!("{tmp}/docs/guide.md"), "hi").unwrap();

        let all = crate::quoting::suggest_paths(&tmp, "", 10);
        assert!(all.iter().any(|p| p.path == "docs/" && p.is_dir));
        assert!(all.iter().any(|p| p.path == "README.md" && !p.is_dir));
        let sub = crate::quoting::suggest_paths(&tmp, "docs/g", 10);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].path, "docs/guide.md");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn directory_node_bundle_env_stub_multiline_hoist_and_hot_reload() {
        let tmp = format!("/tmp/matrix-bundle-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let data_file = format!("{tmp}/sample.txt");
        std::fs::write(&data_file, "alpha\nbeta\ngamma\n").unwrap();

        let sid = format!("test-bundle-{}", std::process::id());
        let v0 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::OpenSession {
                session_id: sid.clone(),
                mode: SessionMode::Scratch,
                cwd: tmp.clone(),
                cmd: None,
                file: None,
                spool_path: None,
                edited_stage: false,
                start_collapsed: false,
                resume: false,
                block_id: None,
                stage: 0,
                exit_code: None,
                total_lines: None,
            },
        )
        .unwrap();
        let pal_grep = v0
            .palette
            .iter()
            .flat_map(|c| c.nodes.iter())
            .find(|n| n.node_type == "keep-lines")
            .unwrap();
        assert!(!pal_grep.kdl_source.contains("bash run="), "factory node.kdl must have zero inline bash");
        assert!(pal_grep.run_sh.contains("grep "), "factory run.sh must contain grep");
        assert!(pal_grep.readme_md.contains("# grep"), "factory README.md must be populated");

        let custom_kdl = r#"
node "prefix-upper" name="UpperPrefix" family="yours" effect="pure" summary="Uppercase with prefix" {
  ports {
    in "in" kind="stream" help="stdin"
    out "out" kind="stream" help="stdout"
    out "status" kind="status" help="exit"
  }
  layout {
    row {
      text-input "tag" label="Tag" default="OK" port=#true flex=1
    }
    preview lines=2
  }
}
"#;
        let custom_sh = r#"#!/usr/bin/env bash
# shellcheck source=.matrix_env.sh
set -euo pipefail

while IFS= read -r line; do
  printf '%s:%s\n' "$tag" "${line^^}"
done
"#;
        let custom_md = "# UpperPrefix\n\nAdds a tag and uppercases every incoming line.\n";
        let v_saved = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "prefix-upper".into(),
                kdl_source: custom_kdl.into(),
                run_sh: custom_sh.into(),
                readme_md: Some(custom_md.into()),
                project_only: true,
            },
        )
        .unwrap();
        assert!(v_saved.problems.is_empty(), "unexpected problems: {:?}", v_saved.problems);

        let bdir = std::path::PathBuf::from(&tmp).join(".matrix/nodes/prefix-upper");
        assert!(bdir.join("node.kdl").is_file());
        assert!(bdir.join("run.sh").is_file());
        assert!(bdir.join("README.md").is_file());
        let env_stub = std::fs::read_to_string(bdir.join(".matrix_env.sh")).unwrap();
        assert!(env_stub.contains("tag=\"OK\""), "missing tag in .matrix_env.sh: {env_stub}");

        let out_id = v_saved.nodes.iter().find(|n| n.node_type == "out").unwrap().id;
        let v1 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas { node_type: "read-file".into(), gx: 12, gy: 4 },
        )
        .unwrap();
        let cat_id = v1.nodes.iter().find(|n| n.node_type == "read-file").unwrap().id;
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetField { node_id: cat_id, field: "paths".into(), value: serde_json::Value::String(data_file.clone()) },
        )
        .unwrap();
        let v2 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas { node_type: "prefix-upper".into(), gx: 28, gy: 4 },
        )
        .unwrap();
        let up_id = v2.nodes.iter().find(|n| n.node_type == "prefix-upper").unwrap().id;
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect { from_node: cat_id, from_port: "out".into(), to_node: up_id, to_port: "in".into() },
        )
        .unwrap();
        let v3 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect { from_node: up_id, from_port: "out".into(), to_node: out_id, to_port: "stdout".into() },
        )
        .unwrap();
        assert!(v3.bash.contains("_mx_prefix_upper() ("), "must hoist subshell function: {}", v3.bash);
        assert!(v3.bash.contains("tag=OK _mx_prefix_upper"), "must bind $tag env var: {}", v3.bash);
        let out_sc = v3.scopes.get(&out_id).expect("OUT live scope");
        assert_eq!(out_sc.out_head, vec!["OK:ALPHA", "OK:BETA", "OK:GAMMA"]);

        let wires_before = v3.wires.len();
        let custom_kdl_v2 = r#"
node "prefix-upper" name="UpperPrefix" family="yours" effect="pure" summary="Uppercase with prefix" {
  ports {
    in "in" kind="stream" help="stdin"
    out "out" kind="stream" help="stdout"
    out "status" kind="status" help="exit"
  }
  layout {
    row {
      text-input "tag" label="Tag" default="OK" port=#true flex=1
      toggle "exclaim" label="!" flag="!" default=#true
    }
    preview lines=2
  }
}
"#;
        let v4 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "prefix-upper".into(),
                kdl_source: custom_kdl_v2.into(),
                run_sh: custom_sh.into(),
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        assert_eq!(v4.wires.len(), wires_before, "hot-reload must preserve all wired edges!");
        let up_node = v4.nodes.iter().find(|n| n.id == up_id).unwrap();
        assert!(up_node.controls.iter().any(|c| c.field == "exclaim"), "new control must appear live");

        let v_bad = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "prefix-upper".into(),
                kdl_source: "node \"prefix-upper\" {\n  layout {\n    bad-widget\n  }\n}\n".into(),
                run_sh: custom_sh.into(),
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        assert!(!v_bad.problems.is_empty(), "invalid KDL must report problem");
        assert!(v_bad.nodes.iter().any(|n| n.id == up_id && n.controls.len() == 2), "previous valid UI must stay intact");

        let mut_kdl = r#"
node "danger-touch" name="DangerTouch" family="yours" effect="changes" summary="Mutating custom node" {
  ports {
    out "out" kind="stream"
  }
  layout {
    preview lines=1
  }
}
"#;
        let marker = format!("{tmp}/should_never_exist");
        let mut_sh = format!("#!/usr/bin/env bash\ntouch '{marker}'\necho done\n");
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "danger-touch".into(),
                kdl_source: mut_kdl.into(),
                run_sh: mut_sh,
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        let v_mut = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas { node_type: "danger-touch".into(), gx: 12, gy: 18 },
        )
        .unwrap();
        assert!(!std::path::Path::new(&marker).exists(), "effect=changes custom run.sh must NEVER run during preview!");
        let dn = v_mut.nodes.iter().find(|n| n.node_type == "danger-touch").unwrap();
        assert!(dn.needs_trigger, "effect=changes node must require explicit Run");

        let ext_dir = format!("{tmp}/ext-imported-node");
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            format!("{ext_dir}/node.kdl"),
            "node \"ext-hello\" name=\"ExtHello\" family=\"yours\" effect=\"pure\" summary=\"Imported\" {\n  ports { out \"out\" kind=\"stream\" }\n  layout { preview lines=1 }\n}\n",
        ).unwrap();
        std::fs::write(format!("{ext_dir}/run.sh"), "#!/usr/bin/env bash\necho imported_ok\n").unwrap();
        let v_imp = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::ImportNodeFolder { folder_path: ext_dir.clone(), gx: 40, gy: 18 },
        )
        .unwrap();
        assert!(v_imp.problems.is_empty(), "import problems: {:?}", v_imp.problems);
        assert!(v_imp.nodes.iter().any(|n| n.node_type == "ext-hello"), "imported node must spawn on canvas");
        let _ = crate::nodes::delete_user_node("ext-hello", Some(&tmp));

        // Gate isolation MUST pause downstream/other nodes while keeping `IN` (`start`) active!
        let start_id = v_imp.nodes.iter().find(|n| n.node_type == "start").unwrap().id;
        let v_gate = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetSolo { node_id: Some(cat_id) },
        )
        .unwrap();
        let start_sc = v_gate.scopes.get(&start_id).expect("IN scope exists");
        assert_ne!(start_sc.lifecycle, "gated", "IN (start) must NEVER be gated out when Gate is active!");
        let out_sc_g = v_gate.scopes.get(&out_id).expect("OUT scope exists");
        assert_eq!(out_sc_g.lifecycle, "gated", "downstream OUT must be gated when upstream node is gated");
        let v_gate_start = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetSolo { node_id: Some(start_id) },
        )
        .unwrap();
        assert_eq!(v_gate_start.solo_node_id, None, "IN (start) cannot itself be set as Gate target");

        // Custom categories: create, rename, custom node family preserved, and delete cleanly!
        let v_cat1 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::CreateCategory { name: "Test Docker Ops".into() },
        )
        .unwrap();
        assert!(v_cat1.problems.is_empty(), "create cat problems: {:?}", v_cat1.problems);
        let created_cat = v_cat1.palette.iter().find(|c| c.id == "test-docker-ops").expect("custom category created");
        assert!(created_cat.is_custom);
        assert_eq!(created_cat.label, "Test Docker Ops");

        let v_cat2 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::RenameCategory {
                id: "test-docker-ops".into(),
                name: "Containers".into(),
            },
        )
        .unwrap();
        assert!(v_cat2.problems.is_empty());
        assert_eq!(
            v_cat2.palette.iter().find(|c| c.id == "test-docker-ops").unwrap().label,
            "Containers"
        );

        let v_cat3 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DeleteCategory {
                id: "test-docker-ops".into(),
                delete_nodes: false,
            },
        )
        .unwrap();
        assert!(v_cat3.problems.is_empty());
        assert!(!v_cat3.palette.iter().any(|c| c.id == "test-docker-ops"));

        crate::session::delete_session(&sid);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn container_mode_locked_source_downstream_pipe_and_spool_run() {
        let sid = "test-container-mode-hl";
        crate::session::delete_session(sid);
        let spool = "/tmp/mx_container_mode_test.log";
        std::fs::write(spool, "alpha\nERROR db down\ninfo ok\nERROR timeout\n").unwrap();

        let v0 = crate::ops::dispatch_command(
            sid,
            MatrixCommand::OpenSession {
                session_id: sid.into(),
                mode: SessionMode::Container,
                cwd: "/tmp".into(),
                cmd: Some("cat app.log".into()),
                file: None,
                spool_path: Some(spool.into()),
                edited_stage: false,
                start_collapsed: false,
                resume: false,
                block_id: Some(42),
                stage: 0,
                exit_code: Some(0),
                total_lines: Some(4),
            },
        )
        .unwrap();
        assert_eq!(v0.mode, SessionMode::Container);
        let cnode = v0.nodes.iter().find(|n| n.node_type == "container").expect("container node exists");
        assert!(cnode.locked, "container anchor must be locked");
        assert_eq!(cnode.name, "Container #42");
        assert_eq!(v0.bash.trim(), "", "empty Container -> OUT chain emits empty downstream stage");
        assert_eq!(v0.wires.len(), 1, "Container starts pre-wired to OUT");
        let init_wire = v0.wires[0].id;

        // Container node cannot be deleted, even if selected!
        let v_del = crate::ops::dispatch_command(
            sid,
            MatrixCommand::DeleteSelection {
                node_ids: vec![cnode.id],
                wire_ids: vec![],
            },
        )
        .unwrap();
        assert!(v_del.nodes.iter().any(|n| n.id == cnode.id), "locked container node must survive DeleteSelection");

        // Splice `grep` onto `Container #42 -> OUT` wire!
        let v_sp = crate::ops::dispatch_command(
            sid,
            MatrixCommand::InsertNodeOnWire {
                node_type: "keep-lines".into(),
                wire_id: init_wire,
                gx: Some(22),
                gy: Some(4),
            },
        )
        .unwrap();
        let grep_id = v_sp.nodes.iter().find(|n| n.node_type == "keep-lines").unwrap().id;
        let v_f = crate::ops::dispatch_command(
            sid,
            MatrixCommand::SetField {
                node_id: grep_id,
                field: "text".into(),
                value: serde_json::json!("ERROR"),
            },
        )
        .unwrap();
        assert_eq!(v_f.bash, "grep -i ERROR", "Container mode emits ONLY downstream pipe command!");
        let out_id = v_f.nodes.iter().find(|n| n.node_type == "out").unwrap().id;
        let out_sc = v_f.scopes.get(&out_id).expect("OUT scope exists");
        assert_eq!(out_sc.out_lines, 2, "live preview filters container spool cleanly");

        // RunInMatrix feeds container spool directly into downstream bash!
        let v_run = crate::ops::dispatch_command(
            sid,
            MatrixCommand::RunInMatrix { force: false },
        )
        .unwrap();
        let lr = v_run.last_run.expect("last_run populated");
        assert_eq!(lr.exit_code, 0);
        assert_eq!(lr.total_stdout_lines, 2);

        // Disconnecting wire from Container works freely (wire is NOT locked!)
        let c_wire = v_run.wires.iter().find(|w| w.from_node == cnode.id).unwrap().id;
        let v_disc = crate::ops::dispatch_command(
            sid,
            MatrixCommand::DisconnectWire { wire_id: c_wire },
        )
        .unwrap();
        assert!(v_disc.wires.iter().all(|w| w.id != c_wire), "Container output wire stays freely re-routable");

        crate::session::delete_session(sid);
        let _ = std::fs::remove_file(spool);
    }

    #[test]
    fn pre_cords_ignore_bash_comments_in_custom_run_sh() {
        let tmp = format!("/tmp/mx_precord_comment_test_{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let sid = format!("test-precord-comments-{}", std::process::id());
        let _ = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::OpenSession {
                session_id: sid.clone(),
                mode: SessionMode::Scratch,
                cwd: tmp.clone(),
                cmd: None,
                file: None,
                spool_path: None,
                edited_stage: false,
                start_collapsed: false,
                resume: false,
                block_id: None,
                stage: 0,
                exit_code: None,
                total_lines: None,
            },
        )
        .unwrap();

        let bat_kdl = r#"
node "bat-test" name="bat" family="yours" effect="reads" summary="Read with style" {
  ports {
    out "out" kind="stream"
    out "status" kind="status"
  }
  layout {
    preview lines=2
  }
}
"#;
        let bat_sh = r#"#!/usr/bin/env bash
# shellcheck source=.matrix_env.sh
# Auto-injected from node.kdl controls:
#   $pattern     (text-input: Pattern)
#   $ignore_case (toggle: "-i")
set -euo pipefail
echo "${paths}" # trailing comment $comment_only
"#;
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "bat-test".into(),
                kdl_source: bat_kdl.into(),
                run_sh: bat_sh.into(),
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        let v = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "bat-test".into(),
                gx: 10,
                gy: 4,
            },
        )
        .unwrap();
        let bn = v.nodes.iter().find(|n| n.node_type == "bat-test").expect("bat-test node placed");
        assert_eq!(
            bn.pre_cords,
            vec!["$paths".to_string()],
            "comments (# $pattern, # $ignore_case, # $comment_only) must NEVER appear as pre-cords"
        );

        crate::session::delete_session(&sid);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
