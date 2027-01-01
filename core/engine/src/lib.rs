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
    fn clean_slate_single_name_kdl_palette_and_even_sizes() {
        let (sess, reg) = make_sess("cat a.log | grep -i error", false);
        let view = build_view(&sess, &reg, Vec::new());

        let vis_factory: Vec<&str> = view
            .palette
            .iter()
            .flat_map(|c| {
                c.nodes
                    .iter()
                    .filter(|n| n.has_factory_default)
                    .map(|n| n.node_type.as_str())
            })
            .collect();
        assert_eq!(vis_factory, vec!["in", "cat", "tap", "out", "grep"]);
        let cat_ids: Vec<&str> = view.palette.iter().map(|c| c.id.as_str()).collect();
        assert!(cat_ids.contains(&"io") && cat_ids.contains(&"text"));

        // Built-in categories default to locked
        assert!(view.palette.iter().find(|c| c.id == "io").unwrap().locked);
        assert!(view.palette.iter().find(|c| c.id == "text").unwrap().locked);

        // Internal Law-1 fallback nodes remain registered but hidden from palette
        let all_vis: Vec<&str> = view
            .palette
            .iter()
            .flat_map(|c| c.nodes.iter().map(|n| n.node_type.as_str()))
            .collect();
        for internal in ["command", "script", "block", "container"] {
            assert!(reg.get(internal).is_some(), "missing internal {internal}");
            assert!(!all_vis.contains(&internal), "internal {internal} leaked into palette");
        }

        // Every palette node has even grid width & height for 4-side flush snapping!
        for cat in &view.palette {
            for pn in &cat.nodes {
                assert_eq!(pn.default_gw % 2, 0, "odd gw on {}: {}", pn.node_type, pn.default_gw);
                assert_eq!(pn.default_gh % 2, 0, "odd gh on {}: {}", pn.node_type, pn.default_gh);
            }
        }

        let grep_n = view.nodes.iter().find(|n| n.node_type == "grep").unwrap();
        assert!(grep_n.layout.len() >= 3, "expected KDL layout rows: {:?}", grep_n.layout);
        assert!(grep_n.kdl_source.contains("node \"grep\""));
        assert!(!view.starter_kdl.is_empty() && view.starter_kdl.contains("layout {"));
    }

    #[test]
    fn law1_code_to_graph_to_code_byte_for_byte_and_local_span_edit() {
        let scripts = [
            "cat 'my logs'/*.log | grep -i 'error' | wc -l",
            "# keep header comment\ncat a.log | grep -i 'warn' | wc -l\n",
            "for f in 'my logs'/*.log; do [ -e \"$f\" ] || continue; echo \"$f\"; done",
            "grep -P 'foo\\d+' app.log",
            "cat a.log b.log | grep -i error",
        ];
        let reg = NodeRegistry::load(None);
        for s in scripts {
            let g = parse_bash_to_graph(s, &reg, false).expect("parse");
            assert_eq!(g.emit_bash(&reg), s, "Law 1 violated for: {s}");
        }

        // Multi-file `cat a.log b.log` must stay two arguments even after dirty topology re-emit!
        let mut g_multi = parse_bash_to_graph("cat a.log b.log", &reg, false).unwrap();
        g_multi.dirty_topology = true;
        assert_eq!(g_multi.emit_bash(&reg), "cat a.log b.log");

        // Local field edit patches ONLY the touched span, keeping leading comment byte-for-byte!
        let src = "# keep my comment\ncat a.log | grep -i 'warn' | wc -l\n";
        let (mut sess, mut reg) = make_sess(src, false);
        let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetField {
                node_id: grep_id,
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
    fn law2_graph_to_code_to_graph_pipes_fanout_and_custom_kdl_bundle() {
        let tmp = format!("/tmp/matrix-kdl-fanout-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let log_file = format!("{tmp}/app.log");
        std::fs::write(
            &log_file,
            "12:00 ERROR db\n12:01 ok\n12:02 error db\n12:03 Error net\n",
        )
        .unwrap();

        let custom_kdl = r#"
node "top-words" family="yours" effect="pure" summary="Top N words" {
  ports {
    in "in" kind="stream" help="stdin"
    out "out" kind="stream" help="ranked stdout"
  }
  layout {
    row {
      stepper "limit" label="Top" default=5 min=1 max=50
    }
    preview lines=2
  }
}
"#;
        let custom_sh = "#!/usr/bin/env bash\n# matrix: inline\nawk '{print $3}' | tr 'a-z' 'A-Z' | sort | uniq -c | head -n {limit}\n";

        let (mut sess, mut reg) = make_sess(&format!("cat {log_file} | grep -i 'error'"), false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeBundle {
                node_type: "top-words".into(),
                kdl_source: custom_kdl.into(),
                run_sh: custom_sh.into(),
                readme_md: None,
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "save custom bundle probs: {probs:?}");
        assert!(std::path::Path::new(&format!("{tmp}/.matrix/nodes/top-words/node.kdl")).is_file());

        let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnPort {
                node_type: "grep".into(),
                target_node: grep_id,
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
                from_node: grep_id,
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

        let reparsed = parse_bash_to_graph(&emitted, &reg, false).expect("reparse fanout");
        let types: Vec<&str> = reparsed.nodes.iter().map(|n| n.node_type.as_str()).collect();
        assert!(types.contains(&"cat"), "types={types:?}");
        assert!(types.contains(&"grep"), "types={types:?}");
        assert!(types.contains(&"top-words"), "custom KDL node must round-trip: {types:?}");
        assert!(!types.contains(&"command"), "mktemp/trap leaked: {types:?}");

        let out = Command::new("bash").arg("-c").arg(&emitted).output().unwrap();
        assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("2 DB"), "stdout={stdout:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn gestures_ctrl_unplug_wire_delete_and_autobridge() {
        let (mut sess, mut reg) = make_sess("cat a.log | grep -i 'error' | grep -i 'db'", false);
        let mut probs = Vec::new();
        let read_id = sess.graph.nodes[0].id;
        let g1_id = sess.graph.nodes[1].id;
        let g2_id = sess.graph.nodes[2].id;

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "tap".into(),
                gx: 40,
                gy: 16,
            },
            &mut probs,
        )
        .unwrap();
        let tap_id = sess.graph.nodes.last().unwrap().id;

        let w_12 = sess
            .graph
            .wires
            .iter()
            .find(|w| w.from_node == g1_id && w.to_node == g2_id)
            .unwrap()
            .id;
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

        let w_1t = sess
            .graph
            .wires
            .iter()
            .find(|w| w.from_node == g1_id && w.to_node == tap_id)
            .unwrap()
            .id;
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
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: s0 }, &mut probs)
            .unwrap();
        assert_eq!(sess.graph.nodes.len(), 2);
        let row1 = sess.graph.nodes[0].id;
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: row1 }, &mut probs)
            .unwrap();
        assert!(sess.graph.nodes.iter().any(|n| n.node_type == "grep"));

        let mut_kdl = r#"
node "safe-tee" family="yours" effect="changes" summary="Write file" {
  ports {
    in "in" kind="stream"
    out "out" kind="stream"
  }
  layout {
    row {
      file-input "file" label="File" default="out.txt" flex=1
    }
  }
}
"#;
        let mut_sh = "#!/usr/bin/env bash\n# matrix: inline\ntee {file}\n";
        let (mut psess, mut preg) = make_sess("cat dummy.log | grep -i 'error'", false);
        psess.cwd = tmp.clone();
        psess.spool_path = Some(spool);
        psess.pinned_node_id = Some(psess.graph.nodes[0].id);
        apply_in_memory(
            &mut psess,
            &mut preg,
            MatrixCommand::SaveNodeBundle {
                node_type: "safe-tee".into(),
                kdl_source: mut_kdl.into(),
                run_sh: mut_sh.into(),
                readme_md: None,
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
        let orig_kdl = reg.get("grep").unwrap().source.clone();
        let orig_sh = reg.get("grep").unwrap().run_sh.clone();
        let mod_kdl = orig_kdl.replace("Filter matching lines", "Custom KDL grep summary");
        let mut probs = Vec::new();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeBundle {
                node_type: "grep".into(),
                kdl_source: mod_kdl,
                run_sh: orig_sh,
                readme_md: None,
                project_only: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(probs.is_empty(), "probs={probs:?}");
        let v1 = build_view(&sess, &reg, Vec::new());
        let kn1 = v1.nodes.iter().find(|n| n.node_type == "grep").unwrap();
        assert!(kn1.has_factory_default && kn1.is_factory_override && !kn1.can_delete);
        assert_eq!(kn1.summary, "Custom KDL grep summary");

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::ResetFactoryNode {
                node_type: "grep".into(),
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let kn2 = v2.nodes.iter().find(|n| n.node_type == "grep").unwrap();
        assert!(!kn2.is_factory_override && kn2.summary == "Filter matching lines");

        // Custom bundle create + delete + factory delete blocked!
        let custom_kdl = "node \"temp-kdl\" family=\"yours\" effect=\"pure\" {\n  layout { preview lines=1 }\n}\n";
        let custom_sh = "#!/usr/bin/env bash\ncat\n";
        let (_spec, dir) =
            crate::nodes::write_user_node_bundle(custom_kdl, custom_sh, None, Some(&tmp), true)
                .unwrap();
        assert!(dir.join("node.kdl").is_file());
        let reg2 = NodeRegistry::load(Some(&tmp));
        assert!(crate::nodes::delete_user_node("grep", Some(&tmp), &reg2).is_err());
        crate::nodes::delete_user_node("temp-kdl", Some(&tmp), &reg2).unwrap();
        assert!(!dir.exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resizable_tap_wire_telemetry_and_shape_sniffing() {
        let tmp = format!("/tmp/matrix-tap-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let json_f = format!("{tmp}/data.jsonl");
        std::fs::write(
            &json_f,
            "{\"id\":1,\"lvl\":\"ERROR\"}\n{\"id\":2,\"lvl\":\"INFO\"}\n{\"id\":3,\"lvl\":\"ERROR\"}\n",
        )
        .unwrap();

        let (mut sess, mut reg) = make_sess(&format!("cat {json_f} | grep -i error"), false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();
        let v0 = build_view(&sess, &reg, Vec::new());

        let w0 = &v0.wires[0];
        assert_eq!(w0.state, "active");
        assert_eq!(w0.shape.as_deref(), Some("JSONL"));
        assert_eq!(w0.peek_lines.len(), 3);
        assert!(w0.peek_header.contains("3 ln"));

        assert_eq!(
            sniff_stream_shape(&["a,b,c".into(), "1,2,3".into()]).as_deref(),
            Some("CSV[3 cols]")
        );
        assert_eq!(
            sniff_stream_shape(&["src/main.rs".into(), "src/lib.rs".into()]).as_deref(),
            Some("Paths")
        );
        assert_eq!(sniff_stream_shape(&["hello world".into()]).as_deref(), Some("Lines"));

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::InsertNodeOnWire {
                node_type: "tap".into(),
                wire_id: w0.id,
                gx: Some(20),
                gy: Some(2),
            },
            &mut probs,
        )
        .unwrap();
        let v1 = build_view(&sess, &reg, Vec::new());
        let tap = v1.nodes.iter().find(|n| n.node_type == "tap").unwrap();
        assert_eq!(tap.name, "Tap");
        assert!(tap.resizable);
        assert_eq!((tap.gw, tap.gh), (22, 12));
        assert_eq!(v1.bash, format!("cat {json_f} | grep -i error"));

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::ResizeNode {
                node_id: tap.id,
                gw: 37, // odd input rounds to clean even 38!
                gh: 23, // odd input rounds to clean even 24!
            },
            &mut probs,
        )
        .unwrap();
        let v2 = build_view(&sess, &reg, Vec::new());
        let tap2 = v2.nodes.iter().find(|n| n.id == tap.id).unwrap();
        assert_eq!((tap2.gw, tap2.gh), (38, 24));
        for i in 0..v2.nodes.len() {
            for j in (i + 1)..v2.nodes.len() {
                let a = &v2.nodes[i];
                let b = &v2.nodes[j];
                assert!(
                    !(a.gx < b.gx + b.gw
                        && a.gx + a.gw > b.gx
                        && a.gy < b.gy + b.gh
                        && a.gy + a.gh > b.gy)
                );
            }
        }
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
        let v3 = build_view(&sess, &reg, Vec::new());
        let tap3 = v3.nodes.iter().find(|n| n.id == tap.id).unwrap();
        assert_eq!((tap3.gw, tap3.gh), (22, 12));

        let grep_id = v3.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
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
                node_type: "tap".into(),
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
    fn autopush_vertical_skim_flush_dock_wired_other_side_and_stderr_guard() {
        let tmp = format!("/tmp/matrix-autopush-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (mut sess, mut reg) = make_sess("", false);
        sess.cwd = tmp.clone();
        let mut probs = Vec::new();

        // 1. Shallow vertical skim pushes vertically, preserving X!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "cat".into(),
                gx: 10,
                gy: 10,
            },
            &mut probs,
        )
        .unwrap();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "grep".into(),
                gx: 10,
                gy: 17,
            },
            &mut probs,
        )
        .unwrap();
        let a_id = sess.graph.nodes[0].id;
        let b_id = sess.graph.nodes[1].id;
        let v_skim = build_view(&sess, &reg, Vec::new());
        let na = v_skim.nodes.iter().find(|n| n.id == a_id).unwrap();
        let nb = v_skim.nodes.iter().find(|n| n.id == b_id).unwrap();
        assert_eq!(na.gx, nb.gx, "shallow vertical skim must push vertically, not sideways!");

        // 2. Hard `stderr -> stream` auto-wire guard
        let err_only_kdl = r#"
node "err-src" family="yours" effect="pure" {
  ports {
    out "stderr" kind="stderr" help="error stream only"
  }
  layout { preview lines=1 }
}
"#;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SaveNodeBundle {
                node_type: "err-src".into(),
                kdl_source: err_only_kdl.into(),
                run_sh: "#!/usr/bin/env bash\ntrue\n".into(),
                readme_md: None,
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

        // 3. Docking a node whose OTHER side is already wired (`cat -> grep` docked left of `OUT`)
        //    MUST auto-wire its open facing side (`grep.out -> OUT.stdout`)!
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::Connect {
                from_node: a_id,
                from_port: "out".into(),
                to_node: b_id,
                to_port: "in".into(),
            },
            &mut probs,
        )
        .unwrap();
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "out".into(),
                gx: 70,
                gy: 10,
            },
            &mut probs,
        )
        .unwrap();
        let out_id = sess.graph.nodes.last().unwrap().id;
        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DockModule {
                node_id: Some(b_id),
                node_type: None,
                target_node: out_id,
                side: "left".into(),
                auto_wire: true,
            },
            &mut probs,
        )
        .unwrap();
        assert!(
            sess.graph
                .wires
                .iter()
                .any(|w| w.from_node == b_id && w.to_node == out_id && w.to_port == "stdout"),
            "already-wired-on-left grep must still auto-wire its open right edge to OUT!"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn terminal_block_subgrid_bypass_extra_flags_and_run_diff() {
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

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::DiveSubGrid {
                node_id: bn.id,
                lane: None,
            },
            &mut probs,
        )
        .unwrap();
        let v_in = build_view(&sess, &reg, Vec::new());
        assert!(v_in.subgrid.is_some());
        assert!(v_in.nodes.iter().any(|n| n.node_type == "grep"));
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::ExitSubGrid { to_depth: None }, &mut probs)
            .unwrap();

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::SplitScript { node_id: bn.id }, &mut probs)
            .unwrap();
        let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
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

        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs)
            .unwrap();
        let r1 = build_view(&sess, &reg, Vec::new()).last_run.unwrap();
        assert_eq!(r1.stdout_lines, vec!["2:beta"]);

        apply_in_memory(
            &mut sess,
            &mut reg,
            MatrixCommand::SetBypass {
                node_ids: vec![grep_id],
                bypassed: true,
            },
            &mut probs,
        )
        .unwrap();
        apply_in_memory(&mut sess, &mut reg, MatrixCommand::RunInMatrix { force: false }, &mut probs)
            .unwrap();
        let r2 = build_view(&sess, &reg, Vec::new()).last_run.unwrap();
        assert_eq!(r2.stdout_lines, vec!["alpha", "beta", "gamma"]);
        assert_eq!(r2.diff_added, 3);
        assert_eq!(r2.diff_removed, 1);

        let hints = crate::preview::suggest_cli_flags("grep", "line-number");
        assert!(hints.iter().any(|h| h.flag == "-n"), "hints={hints:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn in_out_routing_rule_detached_out_diagnostic_and_lock_cleanup() {
        let sid = format!("test-in-out-{}", std::process::id());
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
        assert_eq!(v0.nodes.iter().filter(|n| n.node_type == "in").count(), 1);
        assert_eq!(v0.nodes.iter().filter(|n| n.node_type == "out").count(), 1);
        assert_eq!(v0.bash, "");
        let out1 = v0.nodes.iter().find(|n| n.node_type == "out").unwrap();
        let out1_id = out1.id;
        assert!(out1.has_warning, "detached OUT must advertise visual warning hint");
        assert!(
            v0.problems.iter().any(|d| d.node_id == Some(out1_id) && d.message.contains("OUT")),
            "detached OUT detail must appear in Inspector problems"
        );
        let rev0 = v0.rev;
        let drev0 = v0.data_rev;

        let v_dup_in = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "in".into(),
                gx: 10,
                gy: 20,
            },
        )
        .unwrap();
        assert_eq!(v_dup_in.nodes.iter().filter(|n| n.node_type == "in").count(), 1);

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
        assert_eq!(v_mv.data_rev, v_dup_in.data_rev);
        assert!(v_dup_in.data_rev > drev0);

        // Two `cat` nodes: c1 -> Out1, c2 unrouted -> then c2 -> Out2.stderr (`>&2`)
        let v_c1 = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "cat".into(),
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
                node_type: "cat".into(),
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
        assert_eq!(v_unr.bash, "cat first.log");
        assert!(!v_unr.nodes.iter().find(|n| n.id == c1_id).unwrap().unrouted);
        assert!(v_unr.nodes.iter().find(|n| n.id == c2_id).unwrap().unrouted);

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

        // Block open places IN + OUT verbatim and preserves disconnect across resume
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
        assert!(vb.nodes.iter().any(|n| n.node_type == "in" && n.name == "IN"));
        assert!(vb.nodes.iter().any(|n| n.node_type == "out" && n.name == "OUT"));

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
        assert_eq!(vb_disc.bash, "");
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
        assert_eq!(vb_resumed.bash, "");

        // Verify delete_session cleans up companion `.lock` file too (no lock leaks!)
        let lock_file = crate::session::sessions_dir().join(format!(".{sid}.lock"));
        crate::session::delete_session(&sid);
        crate::session::delete_session(&bsid);
        assert!(!lock_file.exists(), "delete_session must clean up companion .lock file!");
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
    fn phase1_fixes_reads_root_pure_bash_grep_exit1_reload_and_category_locks() {
        // 1. Quote-aware `is_safe_pure_bash`: must allow `grep 'add user'`, `grep 'form data'`, `grep 'confirm '`
        //    while blocking actual mutating commands (`rm -rf`, `dd if=`, `kill`, redirections)!
        assert!(crate::preview::is_safe_pure_bash("grep 'add user' app.log"));
        assert!(crate::preview::is_safe_pure_bash("grep 'form data' app.log"));
        assert!(crate::preview::is_safe_pure_bash("grep 'confirm delete' app.log"));
        assert!(!crate::preview::is_safe_pure_bash("rm -rf /tmp/foo"));
        assert!(!crate::preview::is_safe_pure_bash("dd if=/dev/zero of=/tmp/x"));
        assert!(!crate::preview::is_safe_pure_bash("echo hi > /tmp/out.txt"));
        assert!(!crate::preview::is_safe_pure_bash("cat a | tee out.txt"));

        let tmp = format!("/tmp/matrix-phase1-fixes-{}", std::process::id());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let sample = format!("{tmp}/hello.txt");
        std::fs::write(&sample, "line_one\nline_two\n").unwrap();

        let sid = format!("test-p1-fixes-{}", std::process::id());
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

        // 2. Custom `effect="reads"` user root node (like `bat`!) MUST live-preview immediately!
        let bat_kdl = r#"
node "custom-reader" family="yours" effect="reads" summary="Read file like bat" {
  ports {
    out "out" kind="stream"
    out "status" kind="status"
  }
  layout {
    row {
      glob-input "paths" label="Files" default="hello.txt" flex=1
    }
    preview lines=2
  }
}
"#;
        let bat_sh = "#!/usr/bin/env bash\n# shellcheck source=.matrix_env.sh\nset -euo pipefail\ncat -- \"$paths\"\n";
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "custom-reader".into(),
                kdl_source: bat_kdl.into(),
                run_sh: bat_sh.into(),
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        let v_r = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "custom-reader".into(),
                gx: 14,
                gy: 4,
            },
        )
        .unwrap();
        let r_id = v_r.nodes.iter().find(|n| n.node_type == "custom-reader").unwrap().id;
        let r_sc = v_r.scopes.get(&r_id).expect("custom effect=reads root must have live scope!");
        assert_eq!(r_sc.out_head, vec!["line_one", "line_two"]);

        // 3. `grep` exit-1 (0 matches) with `status -> OUT.exit` MUST NOT falsely gate `OUT`!
        let v_g = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "grep".into(),
                gx: 32,
                gy: 4,
            },
        )
        .unwrap();
        let g_id = v_g.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
        let out_id = v_g.nodes.iter().find(|n| n.node_type == "out").unwrap().id;
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetField {
                node_id: g_id,
                field: "text".into(),
                value: Value::String("NEVER_MATCHES_XYZ".into()),
            },
        )
        .unwrap();
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect {
                from_node: r_id,
                from_port: "out".into(),
                to_node: g_id,
                to_port: "in".into(),
            },
        )
        .unwrap();
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect {
                from_node: g_id,
                from_port: "out".into(),
                to_node: out_id,
                to_port: "stdout".into(),
            },
        )
        .unwrap();
        let v_out = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::Connect {
                from_node: g_id,
                from_port: "status".into(),
                to_node: out_id,
                to_port: "exit".into(),
            },
        )
        .unwrap();
        let out_sc = v_out.scopes.get(&out_id).unwrap();
        assert_ne!(out_sc.lifecycle, "gated", "grep exit 1 must NOT falsely gate OUT!");
        assert_eq!(out_sc.out_lines, 0);

        // 4. `ReloadNodeBundles` surfaces disk KDL errors into `problems` AND refreshes `.matrix_env.sh`!
        let bad_dir = std::path::PathBuf::from(&tmp).join(".matrix/nodes/broken-kdl");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::write(bad_dir.join("node.kdl"), "node \"broken-kdl\" {\n  layout { broken-widget\n").unwrap();
        std::fs::write(bad_dir.join("run.sh"), "#!/usr/bin/env bash\necho hi\n").unwrap();
        let v_rel = crate::ops::dispatch_command(&sid, MatrixCommand::ReloadNodeBundles).unwrap();
        assert!(
            v_rel.problems.iter().any(|p| p.message.contains("broken-kdl")),
            "ReloadNodeBundles must surface KDL errors in problems: {:?}",
            v_rel.problems
        );
        let _ = std::fs::remove_dir_all(&bad_dir);

        // 5. Undefined `$VAR` warning skips `#` comments and surfaces cleanly in `problems` + `has_warning`!
        let comment_kdl = r#"
node "var-warn-test" family="yours" effect="pure" summary="Warn test" {
  ports { out "out" kind="stream" }
  layout { preview lines=1 }
}
"#;
        let comment_sh = "#!/usr/bin/env bash\n# $ignored_comment_var\necho \"$real_missing_var\" # $trailing_comment\n";
        crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SaveNodeBundle {
                node_type: "var-warn-test".into(),
                kdl_source: comment_kdl.into(),
                run_sh: comment_sh.into(),
                readme_md: None,
                project_only: true,
            },
        )
        .unwrap();
        let v_vw = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::DropNodeOnCanvas {
                node_type: "var-warn-test".into(),
                gx: 14,
                gy: 18,
            },
        )
        .unwrap();
        let vw_n = v_vw.nodes.iter().find(|n| n.node_type == "var-warn-test").unwrap();
        assert!(vw_n.has_warning);
        let var_diag = v_vw
            .problems
            .iter()
            .find(|p| p.node_id == Some(vw_n.id) && p.message.contains("undefined variable"))
            .expect("expected undefined variable diagnostic");
        assert!(var_diag.message.contains("$real_missing_var"));
        assert!(!var_diag.message.contains("$ignored_comment_var"));
        assert!(!var_diag.message.contains("$trailing_comment"));

        // 6. Gate isolation keeps `in` active & refuses gating `in` itself
        let in_id = v_vw.nodes.iter().find(|n| n.node_type == "in").unwrap().id;
        let v_gate = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetGate {
                node_id: Some(r_id),
            },
        )
        .unwrap();
        assert_eq!(v_gate.gate_node_id, Some(r_id));
        assert_ne!(v_gate.scopes.get(&in_id).unwrap().lifecycle, "gated");
        assert_eq!(v_gate.scopes.get(&out_id).unwrap().lifecycle, "gated");
        let v_gate_in = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::SetGate {
                node_id: Some(in_id),
            },
        )
        .unwrap();
        assert_eq!(v_gate_in.gate_node_id, None);

        // 7. Category lock blocks moves into locked categories and allows moves when unlocked!
        let v_mv_locked = crate::ops::dispatch_command(
            &sid,
            MatrixCommand::MoveNodeToCategory {
                node_type: "custom-reader".into(),
                target_category: "text".into(),
            },
        )
        .unwrap();
        assert!(
            v_mv_locked.problems.iter().any(|p| p.message.contains("locked")),
            "moving into locked category must warn!"
        );

        crate::session::delete_session(&sid);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn container_mode_locked_source_immovable_downstream_pipe_and_spool_run() {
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
        let cnode = v0
            .nodes
            .iter()
            .find(|n| n.node_type == "container")
            .expect("container node exists");
        assert!(cnode.locked);
        assert_eq!(cnode.name, "Container #42");
        assert_eq!(v0.bash.trim(), "");
        let (orig_gx, orig_gy) = (cnode.gx, cnode.gy);
        let init_wire = v0.wires[0].id;

        // Locked container cannot be deleted OR moved!
        let v_mv = crate::ops::dispatch_command(
            sid,
            MatrixCommand::MoveNode {
                node_id: cnode.id,
                gx: 80,
                gy: 40,
            },
        )
        .unwrap();
        let cn_after = v_mv.nodes.iter().find(|n| n.id == cnode.id).unwrap();
        assert_eq!((cn_after.gx, cn_after.gy), (orig_gx, orig_gy), "locked container must not move");

        let v_del = crate::ops::dispatch_command(
            sid,
            MatrixCommand::DeleteSelection {
                node_ids: vec![cnode.id],
                wire_ids: vec![],
            },
        )
        .unwrap();
        assert!(v_del.nodes.iter().any(|n| n.id == cnode.id));

        // Splice `grep` onto `Container #42 -> OUT` wire!
        let v_sp = crate::ops::dispatch_command(
            sid,
            MatrixCommand::InsertNodeOnWire {
                node_type: "grep".into(),
                wire_id: init_wire,
                gx: Some(22),
                gy: Some(4),
            },
        )
        .unwrap();
        let grep_id = v_sp.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
        let v_f = crate::ops::dispatch_command(
            sid,
            MatrixCommand::SetField {
                node_id: grep_id,
                field: "text".into(),
                value: serde_json::json!("ERROR"),
            },
        )
        .unwrap();
        assert_eq!(v_f.bash, "grep -i ERROR");
        let out_id = v_f.nodes.iter().find(|n| n.node_type == "out").unwrap().id;
        assert_eq!(v_f.scopes.get(&out_id).unwrap().out_lines, 2);

        let v_run = crate::ops::dispatch_command(
            sid,
            MatrixCommand::RunInMatrix { force: false },
        )
        .unwrap();
        let lr = v_run.last_run.expect("last_run populated");
        assert_eq!(lr.exit_code, 0);
        assert_eq!(lr.total_stdout_lines, 2);

        let c_wire = v_run.wires.iter().find(|w| w.from_node == cnode.id).unwrap().id;
        let v_disc = crate::ops::dispatch_command(
            sid,
            MatrixCommand::DisconnectWire { wire_id: c_wire },
        )
        .unwrap();
        assert!(v_disc.wires.iter().all(|w| w.id != c_wire));

        crate::session::delete_session(sid);
        let _ = std::fs::remove_file(spool);
    }
}
