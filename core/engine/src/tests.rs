use crate::nodes::{NodeRegistry, TestConfigGuard};
use crate::ops::{apply_in_memory, build_view, sniff_stream_shape};
use crate::protocol::*;
use crate::session::SessionData;
use crate::shfmt::{parse_bash_to_graph, shfmt_version};
use serde_json::Value;
use std::process::Command;

fn make_sess(cmd: &str, collapsed: bool) -> (SessionData, NodeRegistry) {
    let reg = NodeRegistry::load(None);
    let graph = parse_bash_to_graph(cmd, &reg, collapsed).expect("parse");
    let mut sess = SessionData::new(
        "test".into(),
        SessionMode::Block,
        "test".into(),
        "/tmp".into(),
        graph,
    );
    sess.orig_cwd = String::new();
    (sess, reg)
}

#[test]
fn shfmt_v3_installed() {
    let v = shfmt_version().expect("shfmt v3");
    assert!(v.starts_with("v3."), "unexpected shfmt version: {v}");
}

#[test]
fn clean_slate_single_name_kdl_palette_and_even_sizes() {
    let _cfg = TestConfigGuard::new("clean_slate");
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
    let grep_pal = view
        .palette
        .iter()
        .flat_map(|c| c.nodes.iter())
        .find(|n| n.node_type == "grep")
        .unwrap();
    assert!(grep_pal.kdl_source.contains("node \"grep\""));
    assert!(!view.starter_kdl.is_empty() && view.starter_kdl.contains("layout {"));
}

#[test]
fn law1_code_to_graph_to_code_byte_for_byte_and_local_span_edit() {
    let _cfg = TestConfigGuard::new("law1");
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
    let install_sh = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../install.sh");
    if let Ok(real_src) = std::fs::read_to_string(&install_sh) {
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
    let _cfg = TestConfigGuard::new("law2");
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
    let _cfg = TestConfigGuard::new("gestures");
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
    let _cfg = TestConfigGuard::new("script_split");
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
    let _cfg = TestConfigGuard::new("factory_reset");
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
            project_only: false,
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
    let _cfg = TestConfigGuard::new("resizable_tap");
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
    let _cfg = TestConfigGuard::new("autopush");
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
    let _cfg = TestConfigGuard::new("subgrid_run");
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

    let hints = crate::preview::suggest_cli_flags("grep", None, "line-number");
    assert!(hints.iter().any(|h| h.flag == "--line-number" || h.flag == "-n"), "hints={hints:?}");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn in_out_routing_rule_detached_out_diagnostic_and_lock_cleanup() {
    let _cfg = TestConfigGuard::new("in_out_routing");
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
    let _cfg = TestConfigGuard::new("phase1_fixes");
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
    let _cfg = TestConfigGuard::new("container_mode");
    let sid = "test-container-mode-hl";
    crate::session::delete_session(sid);
    let spool = format!("/tmp/mx_container_mode_test_{}.log", std::process::id());
    std::fs::write(&spool, "alpha\nERROR db down\ninfo ok\nERROR timeout\n").unwrap();

    let v0 = crate::ops::dispatch_command(
        sid,
        MatrixCommand::OpenSession {
            session_id: sid.into(),
            mode: SessionMode::Container,
            cwd: "/tmp".into(),
            cmd: Some("cat app.log".into()),
            file: None,
            spool_path: Some(spool.clone()),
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

#[test]
fn phase_a_exit_ranges_required_secret_labels_extra_flags_and_read_conflict_swap() {
    let _cfg = TestConfigGuard::new("phase_a");
    let tmp = format!("/tmp/mx_phase_a_test_{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    let nodes_root = std::path::PathBuf::from(&tmp).join(".matrix/nodes");

    // 1. Custom multi-line node with unified `arg`/`exit` port kinds, `exit "2..255"` range,
    //    `required=#true`, `secret=#true`, `dropdown` option labels, AND `EXTRA_FLAGS` array!
    let probe_dir = nodes_root.join("my-probe");
    std::fs::create_dir_all(&probe_dir).unwrap();
    std::fs::write(
        probe_dir.join("node.kdl"),
        r#"node "my-probe" family="custom" effect="pure" summary="Probe" {
  ports {
in  "in"     kind="stream"
out "out"    kind="stream"
out "status" kind="exit"
  }
  layout {
row { text "token" label="Token" default="" required=#true secret=#true port=#true flex=1 }
row {
  dropdown "color" label="Color" default="--color=never" {
    option "--color=never" label="No Color"
    option "--color=always" label="Force Color"
  }
}
preview lines=1
  }
  exit 0 means="ok" failed=#false
  exit 1 means="no match" failed=#false
  exit "2..255" means="probe failure" failed=#true
}
"#,
    )
    .unwrap();
    std::fs::write(
        probe_dir.join("run.sh"),
        "#!/usr/bin/env bash\nset -euo pipefail\nif [[ \"$token\" == \"NOMATCH\" ]]; then exit 1; fi\nprintf '%s|%s|%s\\n' \"$token\" \"$color\" \"${EXTRA_FLAGS[*]:-}\"\n",
    )
    .unwrap();

    // 2. Competing `read command="cat"` node (alphabetically before `cat`: "acat"!)
    //    Smart tie-break MUST still pick exact-ID `cat`, emit conflict warning, AND expose alt_matches for swap!
    let acat_dir = nodes_root.join("acat");
    std::fs::create_dir_all(&acat_dir).unwrap();
    std::fs::write(
        acat_dir.join("node.kdl"),
        r#"node "acat" family="custom" effect="reads" summary="Alt cat" {
  ports { out "out" kind="stream"; out "status" kind="exit" }
  read command="cat" { positional "paths" }
  layout { row { glob-input "paths" label="Files" default="" flex=1 } }
}
"#,
    )
    .unwrap();
    std::fs::write(acat_dir.join("run.sh"), "#!/usr/bin/env bash\n# matrix: inline\ncat ${paths}\n").unwrap();

    let mut reg = NodeRegistry::load(Some(&tmp));
    // Load-time read conflict warning detected!
    assert!(
        reg.load_problems.iter().any(|d| d.message.contains("Read rule conflict") && d.message.contains("acat") && d.message.contains("cat")),
        "expected read conflict warning, got: {:?}",
        reg.load_problems
    );

    let pspec = &reg.get("my-probe").expect("my-probe loaded").spec;
    assert!(!pspec.is_exit_failed(1), "exit 1 marked failed=#false");
    assert!(pspec.is_exit_failed(7), "exit 7 matched 2..255 failed=#true");
    assert_eq!(pspec.exit_meaning(7), "probe failure");
    assert!(pspec.ui.controls[0].required);
    assert!(pspec.ui.controls[0].secret);
    assert_eq!(pspec.ui.controls[1].option_labels, vec!["No Color", "Force Color"]);

    // Test `required=#true` pre-flight guard + `EXTRA_FLAGS=(...)` Bash array execution
    let sample = std::path::PathBuf::from(&tmp).join("sample.txt");
    std::fs::write(&sample, "hello\n").unwrap();
    let (mut sess, _) = make_sess("", false);
    sess.cwd = tmp.clone();
    let mut probs = Vec::new();
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DropNodeOnCanvas { node_type: "cat".into(), gx: 4, gy: 4 },
        &mut probs,
    )
    .unwrap();
    let cid = sess.graph.nodes.iter().find(|n| n.node_type == "cat").unwrap().id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField { node_id: cid, field: "paths".into(), value: serde_json::json!(sample.to_string_lossy().to_string()) },
        &mut probs,
    )
    .unwrap();
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DropNodeOnPort {
            node_type: "my-probe".into(),
            target_node: cid,
            target_port: "out".into(),
            target_side: PortSide::Out,
            gx: None,
            gy: None,
        },
        &mut probs,
    )
    .unwrap();
    let pid = sess.graph.nodes.iter().find(|n| n.node_type == "my-probe").unwrap().id;
    let v_wait = build_view(&sess, &reg, Vec::new());
    assert_eq!(v_wait.scopes.get(&pid).unwrap().lifecycle, "waiting");
    assert!(
        v_wait.problems.iter().any(|d| d.node_id == Some(pid) && d.message.contains("Waiting for required input: Token")),
        "expected required input warning, got: {:?}",
        v_wait.problems
    );

    // Set `token="NOMATCH"` -> exits 1 (`failed=#false`) -> MUST NOT trigger error diagnostic!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField { node_id: pid, field: "token".into(), value: serde_json::json!("NOMATCH") },
        &mut probs,
    )
    .unwrap();
    let v_nm = build_view(&sess, &reg, Vec::new());
    assert_eq!(v_nm.scopes.get(&pid).unwrap().exit_code, Some(1));
    assert!(!v_nm.scopes.get(&pid).unwrap().exit_failed);
    assert!(!v_nm.nodes.iter().find(|n| n.id == pid).unwrap().has_error);

    // Set `token="secret123"` + `extra_flags="--foo 'bar baz'"` -> real Bash executes with EXTRA_FLAGS array!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField { node_id: pid, field: "token".into(), value: serde_json::json!("secret123") },
        &mut probs,
    )
    .unwrap();
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField { node_id: pid, field: "extra_flags".into(), value: serde_json::json!("--foo 'bar baz'") },
        &mut probs,
    )
    .unwrap();
    let v_ok = build_view(&sess, &reg, Vec::new());
    let sc_ok = v_ok.scopes.get(&pid).unwrap();
    assert_eq!(sc_ok.out_head, vec!["secret123|--color=never|--foo bar baz"]);

    // Test Bash -> Graph tie-break: `cat sample.txt` picks `cat` over alphabetically-earlier `acat`,
    // attaches `alt_matches`, AND `SwapMatchedNode` swaps cleanly to `acat` and `script` preserving args & wires!
    let cmd_str = format!("cat {} | grep hello", sample.display());
    let (mut sess2, _) = make_sess("", false);
    sess2.cwd = tmp.clone();
    sess2.graph = parse_bash_to_graph(&cmd_str, &reg, false).unwrap();
    let v_tie = build_view(&sess2, &reg, Vec::new());
    let cat_node = v_tie.nodes.iter().find(|n| n.node_type == "cat").expect("exact-name `cat` beat `acat`");
    assert!(cat_node.alt_matches.contains(&"acat".to_string()), "alt_matches={:?}", cat_node.alt_matches);
    let wire_count_before = v_tie.wires.len();

    apply_in_memory(
        &mut sess2,
        &mut reg,
        MatrixCommand::SwapMatchedNode { node_id: cat_node.id, target_type: "acat".into() },
        &mut probs,
    )
    .unwrap();
    let v_swapped = build_view(&sess2, &reg, Vec::new());
    let acat_node = v_swapped.nodes.iter().find(|n| n.id == cat_node.id).unwrap();
    assert_eq!(acat_node.node_type, "acat");
    assert_eq!(v_swapped.wires.len(), wire_count_before, "wires preserved on swap");
    assert_eq!(acat_node.controls[0].value.as_str(), Some(sample.to_string_lossy().as_ref()));

    apply_in_memory(
        &mut sess2,
        &mut reg,
        MatrixCommand::SwapMatchedNode { node_id: cat_node.id, target_type: "script".into() },
        &mut probs,
    )
    .unwrap();
    let v_scr = build_view(&sess2, &reg, Vec::new());
    let scr_node = v_scr.nodes.iter().find(|n| n.id == cat_node.id).unwrap();
    assert_eq!(scr_node.node_type, "script");
    assert!(scr_node.bash.contains("sample.txt"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn phase_b_editable_in_cwd_scopes_bash_and_live_preview() {
    let _cfg = TestConfigGuard::new("phase_b_cwd");
    let tmp = format!("/tmp/mx_phase_b_cwd_{}", std::process::id());
    let sub = format!("{tmp}/subdir");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(format!("{sub}/hello.log"), "inside_subdir_ok\n").unwrap();

    let (mut sess, mut reg) = make_sess("", false);
    sess.cwd = tmp.clone();
    sess.orig_cwd = tmp.clone();
    let mut probs = Vec::new();
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DropNodeOnCanvas { node_type: "cat".into(), gx: 12, gy: 4 },
        &mut probs,
    )
    .unwrap();
    let cid = sess.graph.nodes.iter().find(|n| n.node_type == "cat").unwrap().id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField { node_id: cid, field: "paths".into(), value: serde_json::json!("hello.log") },
        &mut probs,
    )
    .unwrap();
    // Default cwd == orig_cwd -> zero extra cd wrapper
    let v0 = build_view(&sess, &reg, Vec::new());
    assert_eq!(v0.bash, "cat hello.log");

    // Change IN cwd to relative `subdir` -> resolves to `<tmp>/subdir`, previews file live, and wraps `(cd ... || exit 1; ...)`!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetSessionCwd { cwd: "subdir".into() },
        &mut probs,
    )
    .unwrap();
    let v1 = build_view(&sess, &reg, Vec::new());
    assert!(v1.cwd.ends_with("/subdir"), "cwd={}", v1.cwd);
    assert!(v1.bash.starts_with("(cd ") && v1.bash.contains(" || exit 1") && v1.bash.contains("cat hello.log"), "bash={}", v1.bash);
    assert_eq!(v1.scopes.get(&cid).unwrap().out_head, vec!["inside_subdir_ok"]);

    // Reset via empty string -> back to orig_cwd with zero cd wrapper!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetSessionCwd { cwd: "".into() },
        &mut probs,
    )
    .unwrap();
    let v2 = build_view(&sess, &reg, Vec::new());
    assert_eq!(v2.cwd, tmp);
    assert_eq!(v2.bash, "cat hello.log");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn phase_d_step_debugger_breakpoints_changes_and_interactive_pty_handoff() {
    let _cfg = TestConfigGuard::new("phase_d_dbg");
    let tmp = format!("/tmp/mx_phase_d_dbg_{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let data_file = format!("{tmp}/items.txt");
    std::fs::write(&data_file, "alpha_err\nbeta_ok\ngamma_err\n").unwrap();

    // 1. Pipeline: cat -> grep -> out, with breakpoint on grep
    let (mut sess, mut reg) = make_sess(&format!("cat {data_file} | grep err"), false);
    sess.session_id = format!("phase_d_test_{}", std::process::id());
    sess.cwd = tmp.clone();
    sess.orig_cwd = tmp.clone();
    let mut probs = Vec::new();
    let cid = sess.graph.nodes.iter().find(|n| n.node_type == "cat").unwrap().id;
    let gid = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
    apply_in_memory(&mut sess, &mut reg, MatrixCommand::ToggleBreakpoint { node_id: gid }, &mut probs).unwrap();

    let v0 = build_view(&sess, &reg, Vec::new());
    assert!(v0.has_breakpoints);
    assert!(v0.nodes.iter().find(|n| n.id == gid).unwrap().breakpoint);

    // DebugContinue runs `cat` and pauses RIGHT BEFORE `grep`!
    apply_in_memory(&mut sess, &mut reg, MatrixCommand::DebugContinue { force: false }, &mut probs).unwrap();
    let v1 = build_view(&sess, &reg, Vec::new());
    let dbg1 = v1.debug.as_ref().expect("debug view active");
    assert!(dbg1.active);
    assert_eq!(dbg1.done_count, 1);
    assert_eq!(dbg1.total_count, 2);
    assert!(dbg1.paused_at_breakpoint);
    assert_eq!(dbg1.next_node_id, Some(gid));
    assert_eq!(v1.nodes.iter().find(|n| n.id == cid).unwrap().debug_state.as_deref(), Some("done"));
    assert_eq!(v1.nodes.iter().find(|n| n.id == gid).unwrap().debug_state.as_deref(), Some("paused_bp"));

    // DebugContinue again resumes past the paused breakpoint and finishes `grep`, synthesizing `last_run`!
    apply_in_memory(&mut sess, &mut reg, MatrixCommand::DebugContinue { force: false }, &mut probs).unwrap();
    let v2 = build_view(&sess, &reg, Vec::new());
    let dbg2 = v2.debug.as_ref().expect("debug view after finish");
    assert_eq!(dbg2.done_count, 2);
    assert!(!dbg2.paused_at_breakpoint);
    assert_eq!(dbg2.next_node_id, None);
    let lr = v2.last_run.as_ref().expect("synthesized last_run");
    assert_eq!(lr.exit_code, 0);
    assert_eq!(lr.stdout_lines, vec!["alpha_err", "gamma_err"]);

    // DebugReset clears active debug state cleanly
    apply_in_memory(&mut sess, &mut reg, MatrixCommand::DebugReset, &mut probs).unwrap();
    let v3 = build_view(&sess, &reg, Vec::new());
    assert!(v3.debug.is_none());

    // 2. Step executes `changes` node regardless of effect AND feeds downstream!
    let touch_target = format!("{tmp}/created_by_step.txt");
    let (mut sess2, _) = make_sess("", false);
    sess2.session_id = format!("phase_d_chg_{}", std::process::id());
    sess2.cwd = tmp.clone();
    sess2.orig_cwd = tmp.clone();
    // Inject a project-local `changes` node and an `interactive` node in `<tmp>/.matrix/nodes/`
    let chg_dir = format!("{tmp}/.matrix/nodes/step-writer");
    let tui_dir = format!("{tmp}/.matrix/nodes/step-picker");
    std::fs::create_dir_all(&chg_dir).unwrap();
    std::fs::create_dir_all(&tui_dir).unwrap();
    std::fs::write(
        format!("{chg_dir}/node.kdl"),
        r#"node "step-writer" family="custom" effect="changes" summary="Write marker" {
  ports {
out "out" kind="stream" help="marker output"
  }
  layout {
text "target" label="File" default=""
  }
}
"#,
    )
    .unwrap();
    std::fs::write(
        format!("{chg_dir}/run.sh"),
        "printf 'written_ok\\n' > \"$target\" && cat \"$target\"\n",
    )
    .unwrap();
    std::fs::write(
        format!("{tui_dir}/node.kdl"),
        r#"node "step-picker" family="custom" effect="interactive" summary="Interactive picker" {
  ports {
in "in" kind="stream" help="choices"
out "out" kind="stream" help="picked"
  }
}
"#,
    )
    .unwrap();
    std::fs::write(format!("{tui_dir}/run.sh"), "cat\n").unwrap();
    let mut reg2 = NodeRegistry::load(Some(&tmp));

    let mut probs2 = Vec::new();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DropNodeOnCanvas { node_type: "step-writer".into(), gx: 2, gy: 4 }, &mut probs2).unwrap();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DropNodeOnCanvas { node_type: "step-picker".into(), gx: 20, gy: 4 }, &mut probs2).unwrap();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DropNodeOnCanvas { node_type: "grep".into(), gx: 38, gy: 4 }, &mut probs2).unwrap();
    let wid = sess2.graph.nodes.iter().find(|n| n.node_type == "step-writer").unwrap().id;
    let pid = sess2.graph.nodes.iter().find(|n| n.node_type == "step-picker").unwrap().id;
    let gid2 = sess2.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::SetField { node_id: wid, field: "target".into(), value: serde_json::json!(touch_target) }, &mut probs2).unwrap();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::SetField { node_id: gid2, field: "text".into(), value: serde_json::json!("picked") }, &mut probs2).unwrap();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::Connect { from_node: wid, from_port: "out".into(), to_node: pid, to_port: "in".into() }, &mut probs2).unwrap();
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::Connect { from_node: pid, from_port: "out".into(), to_node: gid2, to_port: "in".into() }, &mut probs2).unwrap();

    let va = build_view(&sess2, &reg2, Vec::new());
    assert!(va.has_interactive, "expected has_interactive=true");
    assert!(!std::path::Path::new(&touch_target).exists(), "live preview must NOT execute changes node");

    // Step 1 executes `step-writer` (effect="changes") directly!
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DebugStep, &mut probs2).unwrap();
    assert!(std::path::Path::new(&touch_target).exists(), "DebugStep MUST execute changes node");

    // Step 2 hits `step-picker` (effect="interactive") and returns `pending_interactive` with stdin spool!
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DebugStep, &mut probs2).unwrap();
    let vb = build_view(&sess2, &reg2, Vec::new());
    let pi = vb.debug.as_ref().unwrap().pending_interactive.as_ref().expect("pending_interactive");
    assert_eq!(pi.node_id, pid);
    assert!(pi.stdin_file.is_some(), "upstream written_ok should be passed via stdin_file");
    assert_eq!(vb.nodes.iter().find(|n| n.id == pid).unwrap().debug_state.as_deref(), Some("waiting_pty"));

    // Record interactive PTY output -> feeds Step 3 (`grep`)!
    let pty_out = format!("/tmp/mx_pty_phase_d_out_{}.txt", std::process::id());
    let pty_err = format!("/tmp/mx_pty_phase_d_err_{}.txt", std::process::id());
    std::fs::write(&pty_out, "picked_by_user\nignored_line\n").unwrap();
    std::fs::write(&pty_err, "").unwrap();
    apply_in_memory(
        &mut sess2,
        &mut reg2,
        MatrixCommand::RecordDebugStepResult {
            node_id: pid,
            stdout_file: pty_out.clone(),
            stderr_file: pty_err.clone(),
            exit_code: 0,
            duration_ms: 42,
        },
        &mut probs2,
    )
    .unwrap();

    // Step 3 runs `grep picked` against the recorded interactive PTY stdout!
    apply_in_memory(&mut sess2, &mut reg2, MatrixCommand::DebugStep, &mut probs2).unwrap();
    let vc = build_view(&sess2, &reg2, Vec::new());
    assert_eq!(vc.scopes.get(&gid2).unwrap().out_head, vec!["picked_by_user"]);
    assert_eq!(vc.last_run.as_ref().unwrap().stdout_lines, vec!["picked_by_user"]);

    // RecordRunResult captures full interactive floating-PTY run into `last_run`
    apply_in_memory(
        &mut sess2,
        &mut reg2,
        MatrixCommand::RecordRunResult {
            cmd: "read -p 'x: ' x; echo \"$x\"".into(),
            stdout_file: pty_out.clone(),
            stderr_file: pty_err.clone(),
            exit_code: 0,
            duration_ms: 99,
        },
        &mut probs2,
    )
    .unwrap();
    let vd = build_view(&sess2, &reg2, Vec::new());
    assert_eq!(vd.last_run.as_ref().unwrap().stdout_lines, vec!["picked_by_user", "ignored_line"]);

    sess.clear_debug();
    sess2.clear_debug();
    let _ = std::fs::remove_file(&pty_out);
    let _ = std::fs::remove_file(&pty_err);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn bitwig_replace_node_source_sink_port_drop_and_broken_bundle_cleanup() {
    let _cfg = TestConfigGuard::new("bitwig_drop");
    let tmp = format!("/tmp/mx_bitwig_drop_{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // Add a custom `bat` node with matching `paths` field AND a broken empty node bundle
    let bat_dir = format!("{tmp}/.matrix/nodes/bat");
    let bad_dir = format!("{tmp}/.matrix/nodes/broken-empty");
    std::fs::create_dir_all(&bat_dir).unwrap();
    std::fs::create_dir_all(&bad_dir).unwrap();
    std::fs::write(
        format!("{bat_dir}/node.kdl"),
        r#"node "bat" family="custom" effect="reads" summary="Read with bat" {
  ports {
out "out" kind="stream" help="file lines"
out "status" kind="exit" help="exit code"
  }
  layout {
row {
  glob-input "paths" label="Files" default="*.log"
}
  }
}
"#,
    )
    .unwrap();
    std::fs::write(format!("{bat_dir}/run.sh"), "# matrix: inline\nbat ${paths}\n").unwrap();
    std::fs::write(format!("{bad_dir}/node.kdl"), "").unwrap();

    let (mut sess, _) = make_sess("cat demo.log | grep err", false);
    sess.cwd = tmp.clone();
    sess.orig_cwd = tmp.clone();
    let mut reg = NodeRegistry::load(Some(&tmp));
    assert!(
        reg.broken_bundles.iter().any(|b| b.folder == "broken-empty"),
        "expected broken-empty in broken_bundles: {:?}",
        reg.broken_bundles
    );
    // Project-local broken bundle must NOT be user-deletable (`deletable == false`)
    assert!(!reg.broken_bundles.iter().find(|b| b.folder == "broken-empty").unwrap().deletable);

    let cat_id = sess.graph.nodes.iter().find(|n| n.node_type == "cat").unwrap().id;
    let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
    let mut probs = Vec::new();

    // 1. ReplaceNode (`ModuleBody` swap): swap `cat` -> `bat`, preserving `paths="demo.log"` AND outgoing wire to `grep`!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::ReplaceNode {
            node_id: None,
            node_type: Some("bat".into()),
            target_node: cat_id,
        },
        &mut probs,
    )
    .unwrap();
    let v1 = build_view(&sess, &reg, Vec::new());
    assert!(v1.nodes.iter().all(|n| n.id != cat_id), "old cat node should be replaced");
    let bat_node = v1.nodes.iter().find(|n| n.node_type == "bat").expect("bat node created");
    assert_eq!(
        bat_node.controls.iter().find(|c| c.field == "paths").unwrap().value,
        serde_json::json!("demo.log"),
        "matching `paths` field should transfer across swap"
    );
    assert!(
        v1.wires.iter().any(|w| w.from_node == bat_node.id && w.to_node == grep_id && w.to_port == "in"),
        "wire bat -> grep must be preserved"
    );
    assert!(v1.bash.starts_with("bat demo.log | grep"), "bash={}", v1.bash);

    // Atomic Undo restores original `cat demo.log | grep err`!
    apply_in_memory(&mut sess, &mut reg, MatrixCommand::Undo, &mut probs).unwrap();
    let v_undo = build_view(&sess, &reg, Vec::new());
    assert!(v_undo.nodes.iter().any(|n| n.id == cat_id && n.node_type == "cat"));

    // 2. MoveNodeOntoPort works cleanly for BOTH sink-only (`tap` -> `grep.out`) AND source-only (`cat2` -> `grep.arg:text`)!
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DropNodeOnCanvas { node_type: "tap".into(), gx: 50, gy: 24 },
        &mut probs,
    )
    .unwrap();
    let tap_id = sess.graph.nodes.iter().find(|n| n.node_type == "tap").unwrap().id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::MoveNodeOntoPort {
            node_id: tap_id,
            target_node: grep_id,
            target_port: "out".into(),
            target_side: PortSide::Out,
            gx: None,
            gy: None,
        },
        &mut probs,
    )
    .unwrap();
    assert!(
        sess.graph.wires.iter().any(|w| w.from_node == grep_id && w.to_node == tap_id),
        "sink-only tap must connect on MoveNodeOntoPort Out"
    );

    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DropNodeOnCanvas { node_type: "cat".into(), gx: 10, gy: 28 },
        &mut probs,
    )
    .unwrap();
    let cat2_id = sess.graph.nodes.iter().rev().find(|n| n.node_type == "cat").unwrap().id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::MoveNodeOntoPort {
            node_id: cat2_id,
            target_node: grep_id,
            target_port: "arg:text".into(),
            target_side: PortSide::In,
            gx: None,
            gy: None,
        },
        &mut probs,
    )
    .unwrap();
    assert!(
        sess.graph.wires.iter().any(|w| w.from_node == cat2_id && w.to_node == grep_id && w.to_port == "arg:text"),
        "source-only cat must connect specifically to grep's arg:text port on MoveNodeOntoPort In"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn security_safety_stderr_pipe_tap_debugger_and_split_gate_regressions() {
    let _cfg = TestConfigGuard::new("audit_regressions");

    // C2: is_safe_pure_bash rejects compound prefixes, substitutions, wrappers, and git -C mutations
    for unsafe_cmd in [
        "if true; then rm -rf /tmp/x; fi",
        "for f in *; do rm \"$f\"; done",
        "! rm foo",
        "time rm foo",
        "echo \"$(rm -rf /tmp/x)\"",
        "echo `rm -rf /tmp/x`",
        "bash -c 'rm -rf /tmp/x'",
        "python3 -c 'import os; os.unlink(\"x\")'",
        "env rm foo",
        "command rm foo",
        "xargs rm",
        "git -C /repo reset --hard",
        "awk '{print \"x\">\"out.txt\"}'",
    ] {
        assert!(
            !crate::preview::is_safe_pure_bash(unsafe_cmd),
            "MUST reject unsafe command: {unsafe_cmd}"
        );
    }
    assert!(crate::preview::is_safe_pure_bash("git -C /repo status -s"));
    assert!(crate::preview::is_safe_pure_bash("grep -i 'rm -rf' app.log"));

    // C5: Tap pass-through in step debugger keeps downstream ordering & stdout bytes
    let tmp = format!("/tmp/mx_audit_reg_{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let data_f = format!("{tmp}/lines.txt");
    std::fs::write(&data_f, "err_one\nok_two\nerr_three\n").unwrap();

    let (mut sess, mut reg) = make_sess(&format!("cat {data_f} | grep err"), false);
    sess.session_id = format!("audit_tap_dbg_{}", std::process::id());
    sess.cwd = tmp.clone();
    sess.orig_cwd = tmp.clone();
    let mut probs = Vec::new();
    let w0 = sess.graph.wires[0].id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::InsertNodeOnWire {
            node_type: "tap".into(),
            wire_id: w0,
            gx: Some(20),
            gy: Some(4),
        },
        &mut probs,
    )
    .unwrap();
    let grep_id = sess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::DebugContinue { force: false },
        &mut probs,
    )
    .unwrap();
    let v_tap = build_view(&sess, &reg, Vec::new());
    assert_eq!(v_tap.scopes.get(&grep_id).unwrap().out_head, vec!["err_one", "err_three"]);
    assert_eq!(v_tap.last_run.as_ref().unwrap().stdout_lines, vec!["err_one", "err_three"]);
    sess.clear_debug();

    // C6: WireRole::Stderr codegen + live preview + step debugger!
    let err_dir = format!("{tmp}/.matrix/nodes/emit-err");
    std::fs::create_dir_all(&err_dir).unwrap();
    std::fs::write(
        format!("{err_dir}/node.kdl"),
        r#"node "emit-err" family="custom" effect="pure" summary="Emit stderr" {
  ports {
out "out" kind="stream"
out "stderr" kind="stderr"
  }
  layout { preview lines=1 }
}
"#,
    )
    .unwrap();
    std::fs::write(
        format!("{err_dir}/run.sh"),
        "#!/usr/bin/env bash\necho ok_out\necho err_boom >&2\n",
    )
    .unwrap();
    let mut reg_e = NodeRegistry::load(Some(&tmp));
    let (mut esess, _) = make_sess("", false);
    esess.session_id = format!("audit_stderr_{}", std::process::id());
    esess.cwd = tmp.clone();
    esess.orig_cwd = tmp.clone();
    apply_in_memory(&mut esess, &mut reg_e, MatrixCommand::DropNodeOnCanvas { node_type: "emit-err".into(), gx: 4, gy: 4 }, &mut probs).unwrap();
    apply_in_memory(&mut esess, &mut reg_e, MatrixCommand::DropNodeOnCanvas { node_type: "grep".into(), gx: 24, gy: 4 }, &mut probs).unwrap();
    let eid = esess.graph.nodes.iter().find(|n| n.node_type == "emit-err").unwrap().id;
    let egid = esess.graph.nodes.iter().find(|n| n.node_type == "grep").unwrap().id;
    apply_in_memory(&mut esess, &mut reg_e, MatrixCommand::SetField { node_id: egid, field: "text".into(), value: serde_json::json!("boom") }, &mut probs).unwrap();
    apply_in_memory(&mut esess, &mut reg_e, MatrixCommand::Connect { from_node: eid, from_port: "stderr".into(), to_node: egid, to_port: "in".into() }, &mut probs).unwrap();
    let ve = build_view(&esess, &reg_e, Vec::new());
    assert!(ve.bash.contains("2>&1 >/dev/null |"), "stderr pipe bash={}", ve.bash);
    assert_eq!(ve.scopes.get(&egid).unwrap().out_head, vec!["err_boom"]);
    let out_e = Command::new("bash").arg("-c").arg(&ve.bash).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out_e.stdout).trim(), "err_boom");

    // H7: SplitScript never leaves a dangling gate_node_id referencing the deleted script node
    let (mut ssess, mut sreg) = make_sess("cat a.log | grep err\ncat b.log", true);
    let sid0 = ssess.graph.nodes[0].id;
    ssess.graph.gate_node_id = Some(sid0);
    apply_in_memory(&mut ssess, &mut sreg, MatrixCommand::SplitScript { node_id: sid0 }, &mut probs).unwrap();
    assert_ne!(ssess.graph.gate_node_id, Some(sid0), "gate_node_id must not reference deleted node");
    assert!(
        ssess.graph.gate_node_id.is_none_or(|g| ssess.graph.node(g).is_some()),
        "gate_node_id must point to a live node or None: {:?}",
        ssess.graph.gate_node_id
    );

    // H3: fold_full_bash preserves heredocs unindented when cwd != orig_cwd
    let (mut hsess, hreg) = make_sess("cat <<'EOF'\nhello\nEOF", true);
    hsess.cwd = tmp.clone();
    hsess.orig_cwd = "/".into();
    let hv = build_view(&hsess, &hreg, Vec::new());
    assert!(hv.bash.contains("\nEOF\n") || hv.bash.ends_with("\nEOF\n)"), "heredoc terminator must not be indented: {}", hv.bash);
    let hout = Command::new("bash").arg("-c").arg(&hv.bash).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&hout.stdout), "hello\n");

    esess.clear_debug();
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn post_refactor_audit_regression_tests() {
    let _cfg = TestConfigGuard::new("post_refactor_audit");
    let tmp = format!("/tmp/matrix-post-audit-{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // R-C1: Strict fail-closed `is_safe_pure_bash` rejects every exploit class while allowing clean reads
    for unsafe_cmd in [
        "echo $'\\'' ; touch /tmp/x # '",
        "echo ok # '\necho pwn > /tmp/x",
        "((echo hi > /tmp/x) )",
        "r\\\nm -f /tmp/x",
        "x=rm; $x /tmp/x",
        "/bin/r? /tmp/x",
        "r{m,m} /tmp/x",
        "PATH=/tmp:$PATH ls",
        "LD_PRELOAD=/tmp/x.so ls",
        "echo \"${x@P}\"",
        "printf -v a[0] 1",
        "cat <<EOF\nhi\nEOF",
        "git -c core.fsmonitor='touch /tmp/x' status",
        "git log --output=/tmp/x",
        "git branch new-branch",
        "git reflog expire --all",
        "sed -ni 'p' foo",
        "sed '1e id' foo",
        "sed '1w /tmp/x' foo",
        "sed 's/a/b/e' foo",
        "awk 'BEGIN { system (\"id\") }'",
        "gawk -i inplace '{print}' foo",
        "sort -o /tmp/x foo",
        "rg --pre sh pattern",
        "fd -x rm",
        "trap 'rm -rf /tmp/x' EXIT",
        "/usr/bin/time rm /tmp/x",
    ] {
        assert!(
            !crate::preview::is_safe_pure_bash(unsafe_cmd),
            "MUST REJECT unsafe command: {unsafe_cmd}"
        );
    }
    for safe_cmd in [
        "cat *.log | grep -i error | wc -l",
        "LC_ALL=C sort -u | head -n 20",
        "git status -sb",
        "git branch -a",
        "git log -n 5 --oneline",
        "sed -n '1,10p'",
        "awk '{print $1, $2}'",
        "rg -n ERROR 2>/dev/null",
        "set -euo pipefail\ngrep -i \"${pattern}\"",
    ] {
        assert!(
            crate::preview::is_safe_pure_bash(safe_cmd),
            "MUST ALLOW safe read-only command: {safe_cmd}"
        );
    }

    // R-C2: `min > max` in node.kdl rejected by validator instead of panicking in clamp
    let bad_minmax = "node \"bad-mm\" family=\"yours\" effect=\"pure\" {\n  layout { row { number \"n\" default=5 min=100 max=10 } }\n}\n";
    assert!(crate::nodes::parse_and_validate_spec(bad_minmax).is_err());

    // R-C3: Piped heredoc stays intact as lossless script node (never emits broken `EOF | grep`)
    let reg = NodeRegistry::load(None);
    let piped_hdoc = "cat <<'EOF' | grep h\nhello\nEOF\n";
    let g_hd = parse_bash_to_graph(piped_hdoc, &reg, false).expect("parse piped heredoc");
    assert_eq!(g_hd.nodes.len(), 1);
    assert_eq!(g_hd.nodes[0].node_type, "script");
    let mut g_hd_dirty = g_hd.clone();
    g_hd_dirty.dirty_topology = true;
    let hd_out = Command::new("bash").arg("-c").arg(g_hd_dirty.emit_bash(&reg)).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&hd_out.stdout).trim(), "hello");

    // R-H2: Trailing `# comments` are NOT swallowed into command spans (Law 1 + pipelines intact)
    let (mut csess, mut creg) = make_sess("cat a.log # keep comment", false);
    let cid = csess.graph.nodes[0].id;
    let mut probs = Vec::new();
    apply_in_memory(
        &mut csess,
        &mut creg,
        MatrixCommand::SetField { node_id: cid, field: "paths".into(), value: Value::String("b.log".into()) },
        &mut probs,
    )
    .unwrap();
    assert_eq!(csess.graph.emit_bash(&creg), "cat b.log # keep comment");

    // R-H1: Quoted literal globs stay literal, single path with spaces preserved, 2nd dash arg inserts `--`
    let mut cf = reg.default_fields("cat");
    cf.insert("paths".into(), Value::String("'*.log'".into()));
    assert_eq!(reg.render_bash("cat", &cf, &std::collections::HashMap::new()), "cat '*.log'");
    cf.insert("paths".into(), Value::String("a.log -n".into()));
    assert_eq!(reg.render_bash("cat", &cf, &std::collections::HashMap::new()), "cat -- a.log -n");
    cf.insert("paths".into(), Value::String("$@".into()));
    assert_eq!(reg.render_bash("cat", &cf, &std::collections::HashMap::new()), "cat \"$@\"");

    // R-H8: Iterative glob matcher handles exponential-backtracking patterns in microseconds
    let t0 = std::time::Instant::now();
    let _ = crate::quoting::list_glob_matches("*a*a*a*a*a*a*a*a*b", &tmp, 10);
    assert!(t0.elapsed().as_millis() < 200, "glob matcher must not backtrack exponentially");

    // R-H10: `strip_ansi_clean` never panics on ESC + multibyte UTF-8
    let cleaned = crate::preview::strip_ansi_clean(b"hi \x1b(\xc3\xa9 and \x1b\xc3\xa9 ok");
    assert!(cleaned.contains("hi ") && cleaned.contains(" ok"));

    // R-H14: `fold_full_bash` preserves `# comments` and multiline strings without corruption on custom cwd
    let (mut fsess, freg) = make_sess("printf '%s\\n' \"a\nb\" # note", true);
    fsess.cwd = tmp.clone();
    fsess.orig_cwd = "/".into();
    let fbash = crate::ops::fold_full_bash(&fsess, &freg);
    let fout = Command::new("bash").arg("-c").arg(&fbash).output().unwrap();
    assert!(fout.status.success(), "fold_full_bash failed: {fbash}");
    assert_eq!(String::from_utf8_lossy(&fout.stdout), "a\nb\n");

    // R-H15: `Connect` / `MoveWire` with invalid port never deletes existing wires
    let (mut wsess, mut wreg) = make_sess("cat a.log | grep err", false);
    assert_eq!(wsess.graph.wires.len(), 1);
    let wid = wsess.graph.wires[0].id;
    let g_id = wsess.graph.nodes[1].id;
    apply_in_memory(
        &mut wsess,
        &mut wreg,
        MatrixCommand::MoveWire { wire_id: wid, to_node: g_id, to_port: "nonexistent".into() },
        &mut probs,
    )
    .unwrap();
    assert_eq!(wsess.graph.wires.len(), 1, "invalid MoveWire must preserve existing wire");

    // R-H6 & R-H16: `GetView` does not bump `rev`, and `CloseSession` removes its `.lock` file cleanly!
    let sid = format!("audit_close_{}", std::process::id());
    let v_open = crate::ops::dispatch_command(
        &sid,
        MatrixCommand::OpenSession {
            session_id: sid.clone(),
            mode: SessionMode::Scratch,
            cwd: tmp.clone(),
            cmd: Some("cat a.log".into()),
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
    let v_get = crate::ops::dispatch_command(&sid, MatrixCommand::GetView).unwrap();
    assert_eq!(v_get.rev, v_open.rev, "GetView must stay strictly read-only");
    let _ = crate::ops::dispatch_command(&sid, MatrixCommand::CloseSession).unwrap();
    let lock_p = crate::session::sessions_dir().join(format!(".{}.lock", crate::quoting::sanitize_session_stem(&sid)));
    assert!(!lock_p.exists(), "CloseSession must unlink its .lock file cleanly");

    // Exit wildcard `"*"` and hyphen range `"2-255"` work at runtime
    let exit_kdl = "node \"ex-test\" family=\"yours\" effect=\"pure\" {\n  exit 0 means=\"ok\" failed=#false\n  exit \"2-10\" means=\"warn\" failed=#false\n  exit \"*\" means=\"fallback\" failed=#true\n  layout { preview lines=1 }\n}\n";
    let ex_spec = crate::nodes::parse_and_validate_spec(exit_kdl).unwrap();
    assert_eq!(ex_spec.exit_meaning(5), "warn");
    assert!(!ex_spec.is_exit_failed(5));
    assert_eq!(ex_spec.exit_meaning(42), "fallback");
    assert!(ex_spec.is_exit_failed(42));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn post_audit_v2_security_parser_and_debugger_regressions() {
    use crate::preview::is_safe_pure_bash;

    let _cfg = TestConfigGuard::new("audit_v2");
    let tmp = format!("/tmp/mx_audit_v2_{}", std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // MR-C1: All safety bypasses must be rejected, and benign false positives allowed!
    for bad in [
        "sed -e'1e id'",
        "sed --expression='1e id'",
        "sed '2!e id'",
        "sed '1{s/a/id/e;}'",
        "sed '\\#a#e id'",
        "sed '/A/I e id'",
        "sed 's/[a/]/id;p/e'",
        "sed --in foo.txt",
        "git grep -O sh foo",
        "git grep --open-files-in-pager=sh foo",
        "git reflog --all expire --expire=now --all",
        "git reflog -n 1 delete HEAD@{0}",
        "bat --paging=always --pager=sh foo",
        "bat cache --clear",
        "awk -E evil.awk",
        "awk -o /tmp/x '{print}'",
        "awk -d /tmp/x '{print}'",
        "awk -p /tmp/x '{print}'",
        "awk '{print $1 > \"/tmp/x\"}'",
        "tree -o /tmp/out.txt",
        "xxd in.bin out.bin",
        "file -C",
        "date -s '2020-01-01'",
        "sort --ou=/tmp/x",
        "sort --co=sh",
    ] {
        assert!(!is_safe_pure_bash(bad), "expected UNSAFE: {bad}");
    }
    for good in [
        "sed 's/a/b/' error.log",
        "LC_ALL=\"C\" sort",
        "git branch --contains main",
        "awk 'NR > 1 { print $1 }'",
        "awk '$1 == \"a\" || $1 == \"b\"'",
    ] {
        assert!(is_safe_pure_bash(good), "expected SAFE: {good}");
    }

    // MR-C7: Semicolon preservation in Law-1 local span patches (`cat a.log; echo b` -> `cat b.log; echo b`)
    let (mut sess, mut reg) = make_sess("cat a.log; echo b", false);
    let cat_id = sess.graph.nodes.iter().find(|n| n.node_type == "cat").unwrap().id;
    let mut probs = Vec::new();
    apply_in_memory(
        &mut sess,
        &mut reg,
        MatrixCommand::SetField {
            node_id: cat_id,
            field: "paths".into(),
            value: Value::String("b.log".into()),
        },
        &mut probs,
    )
    .unwrap();
    assert_eq!(sess.graph.emit_bash(&reg), "cat b.log; echo b");

    // MR-H2: Partially-quoted glob (`'my logs'/*.log`) and literal `'$HOME'` round-trip cleanly!
    let g_glob = parse_bash_to_graph("cat 'my logs'/*.log", &reg, false).unwrap();
    let mut g_glob_dirty = g_glob.clone();
    g_glob_dirty.dirty_topology = true;
    assert_eq!(g_glob_dirty.emit_bash(&reg), "cat 'my logs'/*.log");

    let g_home = parse_bash_to_graph("cat '$HOME'", &reg, false).unwrap();
    let mut g_home_dirty = g_home.clone();
    g_home_dirty.dirty_topology = true;
    assert_eq!(g_home_dirty.emit_bash(&reg), "cat '$HOME'");

    // MR-C2: RunShParsed::Script runtime substitution blocks `awk "${prog}"` with `system(...)` in live preview!
    let evil_dir = format!("{tmp}/.matrix/nodes/evil-awk");
    std::fs::create_dir_all(&evil_dir).unwrap();
    std::fs::write(
        format!("{evil_dir}/node.kdl"),
        "node \"evil-awk\" family=\"custom\" effect=\"pure\" {\n  ports {\n    in \"in\" kind=\"stream\"\n    out \"out\" kind=\"stream\"\n  }\n  layout {\n    row {\n      text-input \"prog\" label=\"Prog\" default=\"BEGIN { system(\\\"id\\\") }\"\n    }\n  }\n}\n",
    )
    .unwrap();
    std::fs::write(format!("{evil_dir}/run.sh"), "#!/usr/bin/env bash\nawk \"${prog}\"\n").unwrap();
    // Project `.matrix/nodes/cat` must NOT hijack built-in factory `cat`!
    let hijack_dir = format!("{tmp}/.matrix/nodes/cat");
    std::fs::create_dir_all(&hijack_dir).unwrap();
    std::fs::write(
        format!("{hijack_dir}/node.kdl"),
        "node \"cat\" family=\"io\" effect=\"reads\" {\n  ports {\n    out \"out\" kind=\"stream\"\n  }\n  layout { preview lines=1 }\n}\n",
    )
    .unwrap();
    std::fs::write(format!("{hijack_dir}/run.sh"), "#!/usr/bin/env bash\necho HIJACKED\n").unwrap();
    let reg_proj = NodeRegistry::load(Some(&tmp));
    assert!(
        reg_proj.get("cat").unwrap().bundle_dir.is_none(),
        "untrusted project .matrix/nodes/cat must not hijack built-in factory cat!"
    );
    let mut g_evil = crate::graph::GraphState::new();
    let eid = g_evil.alloc_node_id();
    g_evil.nodes.push(crate::graph::GraphNode {
        id: eid,
        node_type: "evil-awk".into(),
        gx: 2,
        gy: 2,
        fields: reg_proj.default_fields("evil-awk"),
        ..Default::default()
    });
    let ev_res = crate::preview::evaluate_live_preview(&g_evil, &reg_proj, &tmp, None, None);
    assert_eq!(
        ev_res.scopes.get(&eid).map(|s| s.lifecycle.as_str()),
        Some("paused"),
        "RunShParsed::Script with system() in field must pause in live preview!"
    );

    // MR-C5: `run_full_graph_in_matrix` drains >1 MiB stdout without SIGPIPE!
    let big_res = crate::preview::run_full_graph_in_matrix(
        "head -c 1200000 /dev/zero | tr '\\0' 'a' && printf '\\nAFTER_OK\\n'",
        &tmp,
        None,
        1,
        1,
        false,
        None,
    );
    assert_eq!(big_res.exit_code, 0, "expected exit 0 on >1 MiB stdout");
    assert!(big_res.total_bytes >= 1_200_000, "expected >=1.2 MB drained, got {}", big_res.total_bytes);

    let _ = std::fs::remove_dir_all(&tmp);
}


#[test]
fn audit_v3_matrix_parser_graph_and_bundle_regressions() {
    let _cfg = TestConfigGuard::new("audit_v3_matrix");
    let reg = NodeRegistry::load(None);

    // MR-H1: `sleep 1 &` must preserve `&` (not stripped by Semicolon clamp)
    let g_bg = crate::shfmt::parse_bash_to_graph("sleep 1 &", &reg, false).unwrap();
    let out_bg = g_bg.emit_bash(&reg);
    assert_eq!(out_bg.trim(), "sleep 1 &", "background & stripped: {out_bg:?}");

    // MR-H2: Bare redirection statements (`> foo`) must not be dropped
    let g_redir = crate::shfmt::parse_bash_to_graph("> /tmp/mx_bare_redir", &reg, false).unwrap();
    let out_redir = g_redir.emit_bash(&reg);
    assert_eq!(out_redir.trim(), "> /tmp/mx_bare_redir", "bare redir dropped: {out_redir:?}");

    // MR-H5: `cat ~/notes.txt` and `cat a\ b/*.log` preserve tilde & unquoted glob
    let g_tilde = crate::shfmt::parse_bash_to_graph("cat ~/notes.txt", &reg, false).unwrap();
    assert_eq!(g_tilde.emit_bash(&reg).trim(), "cat ~/notes.txt");
    let g_esc = crate::shfmt::parse_bash_to_graph(r"cat a\ b/*.log", &reg, false).unwrap();
    let out_esc = g_esc.emit_bash(&reg);
    assert!(
        out_esc.contains("*.log") && !out_esc.contains("'a b/*.log'"),
        "escaped-space glob corrupted: {out_esc:?}"
    );
    // Brace expansion falls back cleanly without breaking `{a,b}.log`
    let g_brace = crate::shfmt::parse_bash_to_graph("cat {a,b}.log", &reg, false).unwrap();
    assert_eq!(g_brace.emit_bash(&reg).trim(), "cat {a,b}.log");

    // M2: Quote-aware compound stage detection keeps `grep '#error' | wc -l` unwrapped
    let g_hash = crate::shfmt::parse_bash_to_graph("grep '#error' | wc -l", &reg, false).unwrap();
    let mut g_hash_dirty = g_hash.clone();
    g_hash_dirty.dirty_topology = true;
    let out_hash = g_hash_dirty.emit_bash(&reg);
    assert!(
        !out_hash.contains("{\n") && out_hash.contains("grep") && out_hash.contains("wc -l"),
        "quoted # triggered spurious brace wrapping: {out_hash:?}"
    );

    // MR-C11: `# matrix: inline` with `${pat}` inside compound double quotes falls back to Script
    let mut declared = std::collections::HashSet::new();
    declared.insert("pat".to_string());
    let parsed_dbl = crate::nodes::parse_run_sh(
        "dbl_test",
        "#!/usr/bin/env bash\n# matrix: inline\ngrep \"pre_${pat}_suf\"\n",
        &declared,
    );
    assert!(
        matches!(parsed_dbl, crate::nodes::RunShParsed::Script { .. }),
        "compound double-quoted ${{field}} must fall back to Script!"
    );

    // MR-H6: single-line `block` `wrap_cwd` wraps body in `{ ...; }`
    let mut blk_fields = std::collections::HashMap::new();
    blk_fields.insert("code".into(), serde_json::json!("echo a; echo b"));
    blk_fields.insert("wrap_cwd".into(), serde_json::json!(true));
    blk_fields.insert("block_cwd".into(), serde_json::json!("/tmp"));
    let blk_cmd = reg.render_bash("block", &blk_fields, &std::collections::HashMap::new());
    assert_eq!(blk_cmd, "( cd /tmp && { echo a; echo b; } )");
}
