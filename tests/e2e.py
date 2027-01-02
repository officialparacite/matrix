#!/usr/bin/env python3
"""End-to-end backend regression test suite for Matrix (`matrix-core` KDL bundles + real bash 5.3)."""
import json
import os
import shutil
import stat
import subprocess
import tempfile

MATRIX_BIN = os.path.expanduser("~/.local/bin/matrix-core")


def run_cmd(session, payload):
    res = subprocess.run(
        [MATRIX_BIN, "cmd", "--session", session, "--json", json.dumps(payload)],
        capture_output=True,
        text=True,
        check=False,
    )
    if res.returncode != 0:
        raise AssertionError(f"matrix-core cmd failed ({res.returncode}): {res.stdout} {res.stderr}")
    data = json.loads(res.stdout)
    if "error" in data:
        raise AssertionError(f"matrix-core returned error: {data}")
    return data


def test_doctor_and_clean_slate_kdl_palette():
    doc = json.loads(subprocess.check_output([MATRIX_BIN, "doctor"], text=True))
    assert doc["ok"] is True, doc
    assert doc["nodes_loaded"] >= 9, doc
    assert doc["shfmt"].startswith("v3."), doc

    cats = json.loads(subprocess.check_output([MATRIX_BIN, "nodes"], text=True))
    factory_ids = [n["node_type"] for c in cats for n in c["nodes"] if n.get("has_factory_default")]
    assert factory_ids == ["in", "cat", "tap", "out", "grep"], f"unexpected clean-slate primitives: {factory_ids}"
    all_vis = {n["node_type"] for c in cats for n in c["nodes"]}
    for hidden in ("command", "script", "block", "container"):
        assert hidden not in all_vis, f"internal node {hidden} leaked into palette"
    tap_pal = next(n for c in cats for n in c["nodes"] if n["node_type"] == "tap")
    assert tap_pal["name"] == "Tap" and tap_pal["resizable"] is True and (tap_pal["default_gw"], tap_pal["default_gh"]) == (22, 12), tap_pal
    for c in cats:
        for pn in c["nodes"]:
            assert pn["default_gw"] % 2 == 0 and pn["default_gh"] % 2 == 0, pn
    print("[PASS] doctor & clean-slate single-name KDL primitives palette (in, cat, tap, out, grep + even sizes)")


def test_law1_law2_custom_kdl_and_fanout_real_bash(tmp):
    sid = f"e2e-kdl-laws-{os.getpid()}"
    log_path = os.path.join(tmp, "app.log")
    with open(log_path, "w") as f:
        f.write("10:00 ERROR db_timeout\n10:01 INFO ok\n10:02 error db_timeout\n10:03 Error net_drop\n")

    # 1. Law 1: Code -> Graph -> Code verbatim on multi-stage pipeline (cat -> grep -> raw wc -l)
    src = f"cat {log_path} | grep -i error | wc -l"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "block",
        "cwd": tmp,
        "cmd": src,
        "spool_path": None,
        "edited_stage": False,
        "start_collapsed": False,
    })
    assert v["bash"] == src, f"Law 1 verbatim failed: {v['bash']!r}"
    assert [n["node_type"] for n in v["nodes"]] == ["cat", "grep", "command", "in", "out"], [n["node_type"] for n in v["nodes"]]
    assert v["starter_kdl"] and "layout {" in v["starter_kdl"]

    grep_id = v["nodes"][1]["id"]
    assert len(v["nodes"][1]["layout"]) >= 3, v["nodes"][1]["layout"]
    v = run_cmd(sid, {"op": "set_field", "node_id": grep_id, "field": "text", "value": "net_drop"})
    assert "net_drop" in v["bash"] and v["bash"].startswith(f"cat {log_path} |"), v["bash"]
    v = run_cmd(sid, {"op": "undo"})
    assert v["bash"] == src
    run_cmd(sid, {"op": "close_session"})

    # 2. Custom bundle creation, KDL line:col diagnostic, fan-out & Law 2 round-trip!
    sid2 = f"e2e-kdl-maker-{os.getpid()}"
    v = run_cmd(sid2, {
        "op": "open_session",
        "session_id": sid2,
        "mode": "block",
        "cwd": tmp,
        "cmd": f"cat {log_path}",
        "spool_path": log_path,
        "edited_stage": False,
        "start_collapsed": False,
    })
    read_id = v["nodes"][0]["id"]
    assert v["nodes"][0].get("pin_label"), v["nodes"][0]

    # Invalid KDL reports exact `line N, col M` diagnostic without crashing!
    v_bad = run_cmd(sid2, {
        "op": "save_node_bundle",
        "node_type": "broken",
        "kdl_source": 'node "broken" {\n  layout {\n    row {\n      text-input "x" label="unterminated\n    }\n  }\n}\n',
        "run_sh": "#!/usr/bin/env bash\ncat\n",
        "project_only": True,
    })
    assert v_bad["problems"] and "line 4" in v_bad["problems"][0]["message"], v_bad["problems"]

    # Create valid custom bundle with `# matrix: inline` & stepper layout
    custom_kdl = (
        'node "top-upper" family="yours" effect="pure" summary="Uppercase ranked tokens" {\n'
        '  ports {\n'
        '    in "in" kind="stream" help="stdin"\n'
        '    out "out" kind="stream" help="stdout"\n'
        '  }\n'
        '  layout {\n'
        '    row {\n'
        '      stepper "limit" label="Limit" default=5 min=1 max=50\n'
        '    }\n'
        '    preview lines=2\n'
        '  }\n'
        '}\n'
    )
    custom_sh = (
        "#!/usr/bin/env bash\n"
        "# matrix: inline\n"
        "awk '{print $3}' | tr 'a-z' 'A-Z' | sort | uniq -c | head -n {limit}\n"
    )
    v = run_cmd(sid2, {
        "op": "save_node_bundle",
        "node_type": "top-upper",
        "kdl_source": custom_kdl,
        "run_sh": custom_sh,
        "project_only": True,
    })
    assert not v["problems"], v["problems"]
    bdir = os.path.join(tmp, ".matrix", "nodes", "top-upper")
    assert os.path.isfile(os.path.join(bdir, "node.kdl")), "expected bundle node.kdl on disk"

    # Build fan-out: cat -> grep error -> (grep db -> Out AND top-upper -> Out2)
    out1_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "out")
    v = run_cmd(sid2, {
        "op": "drop_node_on_port",
        "node_type": "grep",
        "target_node": read_id,
        "target_port": "out",
        "target_side": "out",
    })
    g1_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "grep")
    v = run_cmd(sid2, {"op": "set_field", "node_id": g1_id, "field": "text", "value": "error"})
    v = run_cmd(sid2, {
        "op": "drop_node_on_port",
        "node_type": "grep",
        "target_node": g1_id,
        "target_port": "out",
        "target_side": "out",
        "gx": 42,
        "gy": 2,
    })
    g2_id = [n["id"] for n in v["nodes"] if n["node_type"] == "grep"][-1]
    run_cmd(sid2, {"op": "set_field", "node_id": g2_id, "field": "text", "value": "db_timeout"})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "top-upper", "gx": 42, "gy": 14})
    v = run_cmd(sid2, {"op": "get_view"})
    top_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "top-upper")
    run_cmd(sid2, {"op": "connect", "from_node": g1_id, "from_port": "out", "to_node": top_id, "to_port": "in"})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "out", "gx": 64, "gy": 14})
    v = run_cmd(sid2, {"op": "get_view"})
    out2_id = [n["id"] for n in v["nodes"] if n["node_type"] == "out" and n["id"] != out1_id][0]
    v = run_cmd(sid2, {"op": "connect", "from_node": top_id, "from_port": "out", "to_node": out2_id, "to_port": "stdout"})

    emitted = v["bash"]
    assert "mktemp" in emitted and "trap 'rm -f" in emitted, emitted
    out = subprocess.check_output(["bash", "-c", emitted], cwd=tmp, text=True)
    assert "2 DB_TIMEOUT" in out, repr(out)

    # Delete custom bundle cleanly
    v = run_cmd(sid2, {"op": "delete_user_node", "node_type": "top-upper"})
    assert not os.path.exists(bdir)

    run_cmd(sid2, {"op": "close_session"})
    print("[PASS] Law 1, Law 2, KDL bundle maker (save, line:col errors, delete) & fan-out real bash")


def test_tap_resize_wire_telemetry_and_shape_sniffing(tmp):
    sid = f"e2e-tap-{os.getpid()}"
    data_path = os.path.join(tmp, "events.jsonl")
    with open(data_path, "w") as f:
        f.write('{"id":1,"lvl":"ERROR"}\n{"id":2,"lvl":"INFO"}\n{"id":3,"lvl":"ERROR"}\n')

    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": f"cat {data_path} | grep -i error",
    })
    w0 = v["wires"][0]
    assert w0["state"] == "active", w0
    assert w0["shape"] == "JSONL", w0
    assert len(w0["peek_lines"]) == 3 and "3 ln" in w0["peek_header"], w0

    # Insert Tap onto wire, resize Tap 22x12 -> 38x24, verify zero bash overhead & Undo!
    v = run_cmd(sid, {"op": "insert_node_on_wire", "node_type": "tap", "wire_id": w0["id"], "gx": 22, "gy": 2})
    tap = next(n for n in v["nodes"] if n["node_type"] == "tap")
    assert tap["name"] == "Tap" and tap["resizable"] is True and (tap["gw"], tap["gh"]) == (22, 12), tap
    assert v["bash"] == f"cat {data_path} | grep -i error", v["bash"]

    v = run_cmd(sid, {"op": "resize_node", "node_id": tap["id"], "gw": 38, "gh": 24})
    tap2 = next(n for n in v["nodes"] if n["id"] == tap["id"])
    assert (tap2["gw"], tap2["gh"]) == (38, 24), tap2

    v = run_cmd(sid, {"op": "undo"})
    tap3 = next(n for n in v["nodes"] if n["id"] == tap["id"])
    assert (tap3["gw"], tap3["gh"]) == (22, 12), tap3

    # Write executable 0755 scratch .sh
    v = run_cmd(sid, {"op": "write_scratch", "name": "tap-demo"})
    sc = v["scratch"]
    assert os.path.isfile(sc["path"]) and stat.S_IMODE(os.stat(sc["path"]).st_mode) == 0o755
    os.remove(sc["path"])

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Resizable Tap, wire telemetry (state/shape/peek_lines) & 0755 scratch .sh")


def test_gestures_autopush_dock_and_kdl_factory_reset(tmp):
    sid = f"e2e-gestures-{os.getpid()}"
    v_init = run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp})
    out_id = next(n["id"] for n in v_init["nodes"] if n["node_type"] == "out")
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "cat", "gx": 10, "gy": 16})
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "grep", "gx": 10, "gy": 23})
    a = next(n for n in v["nodes"] if n["node_type"] == "cat")
    b = next(n for n in v["nodes"] if n["node_type"] == "grep")
    assert a["gx"] == b["gx"], f"shallow vertical skim scattered horizontally: {a} vs {b}"

    # Flush abutment docking + auto-wire
    v = run_cmd(sid, {
        "op": "dock_module",
        "node_id": b["id"],
        "node_type": None,
        "target_node": a["id"],
        "side": "right",
        "auto_wire": True,
    })
    b_dock = next(n for n in v["nodes"] if n["id"] == b["id"])
    assert b_dock["gx"] == a["gx"] + a["gw"], (a, b_dock)
    assert any(w["from_node"] == a["id"] and w["to_node"] == b["id"] for w in v["wires"]), v["wires"]

    # Built-in bundle override + Reset to Default!
    orig_kdl = b_dock["kdl_source"]
    orig_sh = b_dock["run_sh"]
    assert b_dock["has_factory_default"] is True and b_dock["is_factory_override"] is False
    v = run_cmd(sid, {
        "op": "save_node_bundle",
        "node_type": "grep",
        "kdl_source": orig_kdl.replace("Filter matching lines", "Custom KDL summary"),
        "run_sh": orig_sh,
        "project_only": True,
    })
    b_ov = next(n for n in v["nodes"] if n["node_type"] == "grep")
    assert b_ov["is_factory_override"] is True and b_ov["summary"] == "Custom KDL summary"
    v = run_cmd(sid, {"op": "reset_factory_node", "node_type": "grep"})
    b_rst = next(n for n in v["nodes"] if n["node_type"] == "grep")
    assert b_rst["is_factory_override"] is False and b_rst["summary"] == "Filter matching lines"

    # Extra flags + `--help` CLI hints + Group Mute + Run-in-Matrix Diff
    hints = json.loads(subprocess.check_output([MATRIX_BIN, "flags", "--node-type", "grep", "--query", "line-number"], text=True))
    assert any(h["flag"] in ("-n", "--line-number") for h in hints), hints

    sample = os.path.join(tmp, "lines.txt")
    with open(sample, "w") as f:
        f.write("alpha\nbeta\ngamma\n")
    run_cmd(sid, {"op": "set_field", "node_id": a["id"], "field": "paths", "value": sample})
    run_cmd(sid, {"op": "set_field", "node_id": b["id"], "field": "text", "value": "beta"})
    run_cmd(sid, {"op": "set_field", "node_id": b["id"], "field": "extra_flags", "value": "-n"})
    run_cmd(sid, {"op": "connect", "from_node": b["id"], "from_port": "out", "to_node": out_id, "to_port": "stdout"})
    v = run_cmd(sid, {"op": "run_in_matrix", "force": False})
    assert v["last_run"]["stdout_lines"] == ["2:beta"], v["last_run"]

    run_cmd(sid, {"op": "set_bypass", "node_ids": [b["id"]], "bypassed": True})
    v = run_cmd(sid, {"op": "run_in_matrix", "force": False})
    assert v["last_run"]["stdout_lines"] == ["alpha", "beta", "gamma"] and v["last_run"]["diff_added"] == 3, v["last_run"]

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Auto-Push skim, flush dock, KDL reset, Extra flags, Mute & Run-in-Matrix Diff")


def test_in_out_routing_ansi_and_paths(tmp):
    sid = f"e2e-in-out-{os.getpid()}"
    v = run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp})
    assert [n["node_type"] for n in v["nodes"]] == ["in", "out"], v["nodes"]
    assert v["bash"] == "", v["bash"]
    out1 = next(n["id"] for n in v["nodes"] if n["node_type"] == "out")
    drev_before_move = v["data_rev"]

    # MoveNode MUST NOT bump data_rev
    v_mv = run_cmd(sid, {"op": "move_node", "node_id": out1, "gx": 50, "gy": 4})
    assert v_mv["data_rev"] == drev_before_move, (v_mv["data_rev"], drev_before_move)

    # ANSI-colored file renders clean text in NodeScope.out_head
    ansi_f = os.path.join(tmp, "ls_color.txt")
    with open(ansi_f, "w") as f:
        f.write("\x1b[01;34mdrwxr-xr-x\x1b[0m - paracite 31 Dec 05:22 \x1b[36mDesktop_Full_Directory_Name_Verified\x1b[0m\n")
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "cat", "gx": 22, "gy": 4})
    c1 = next(n["id"] for n in v["nodes"] if n["node_type"] == "cat")
    v = run_cmd(sid, {"op": "set_field", "node_id": c1, "field": "paths", "value": ansi_f})
    assert v["bash"] == "", f"unrouted cat should be omitted when Out exists: {v['bash']!r}"
    assert next(n for n in v["nodes"] if n["id"] == c1)["unrouted"] is True
    v = run_cmd(sid, {"op": "connect", "from_node": c1, "from_port": "out", "to_node": out1, "to_port": "stdout"})
    assert v["bash"] == f"cat {ansi_f}", v["bash"]
    out_sc = v["scopes"][str(out1)]
    assert out_sc["out_head"] == ["drwxr-xr-x - paracite 31 Dec 05:22 Desktop_Full_Directory_Name_Verified"], out_sc

    # Disconnect OUT -> bash becomes empty, and `resume: True` preserves disconnected graph!
    w_out = next(w["id"] for w in v["wires"] if w["to_node"] == out1)
    v_disc = run_cmd(sid, {"op": "disconnect_wire", "wire_id": w_out})
    assert v_disc["bash"] == "", v_disc["bash"]
    v_res = run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp, "resume": True})
    assert v_res["bash"] == "" and not any(w["to_node"] == out1 for w in v_res["wires"]), v_res["wires"]

    # `matrix-core paths` suggests files & folders cleanly
    os.makedirs(os.path.join(tmp, "subdir"), exist_ok=True)
    with open(os.path.join(tmp, "subdir", "nested.log"), "w") as f:
        f.write("ok\n")
    ph = json.loads(subprocess.check_output([MATRIX_BIN, "paths", "--cwd", tmp, "--query", "sub"], text=True))
    assert any(p["path"] == "subdir/" and p["is_dir"] for p in ph), ph
    ph2 = json.loads(subprocess.check_output([MATRIX_BIN, "paths", "--cwd", tmp, "--query", "subdir/n"], text=True))
    assert any(p["path"] == "subdir/nested.log" and not p["is_dir"] for p in ph2), ph2

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] IN/OUT routing, ANSI stripping, data_rev move guard & `matrix-core paths`")


def test_directory_node_bundles_env_stub_and_hot_reload(tmp):
    sid = f"e2e-bundle-{os.getpid()}"
    v = run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp})
    assert "starter_run_sh" in v and "shellcheck source=.matrix_env.sh" in v["starter_run_sh"]
    assert "bash run=" not in v["starter_kdl"], "starter node.kdl must have zero inline bash"

    # Save a multi-line custom bundle in project `.matrix/nodes/e2e-upper/`
    kdl = (
        'node "e2e-upper" family="yours" effect="pure" summary="Uppercase lines" {\n'
        '  ports { in "in" kind="stream"; out "out" kind="stream"; out "status" kind="status" }\n'
        '  layout { row { text-input "prefix" label="Prefix" default="UP" port=#true flex=1 }; preview lines=2 }\n'
        '}\n'
    )
    sh = (
        "#!/usr/bin/env bash\n"
        "# shellcheck source=.matrix_env.sh\n"
        "set -euo pipefail\n"
        'while IFS= read -r ln; do printf \'%s:%s\\n\' "$prefix" "${ln^^}"; done\n'
    )
    v = run_cmd(sid, {
        "op": "save_node_bundle",
        "node_type": "e2e-upper",
        "kdl_source": kdl,
        "run_sh": sh,
        "readme_md": "# Upper\n\nUppercases incoming lines with a prefix.\n",
        "project_only": True,
    })
    errs = [p for p in v["problems"] if p["severity"] == "error"]
    assert not errs, v["problems"]
    assert any(p["severity"] == "warn" and "OUT" in p["message"] for p in v["problems"]), v["problems"]
    bdir = os.path.join(tmp, ".matrix", "nodes", "e2e-upper")
    assert os.path.isfile(os.path.join(bdir, "node.kdl"))
    assert os.path.isfile(os.path.join(bdir, "run.sh"))
    assert os.path.isfile(os.path.join(bdir, "README.md"))
    with open(os.path.join(bdir, ".matrix_env.sh")) as ef:
        env_txt = ef.read()
    assert 'prefix="UP"' in env_txt, env_txt

    # Wire cat -> e2e-upper -> OUT and verify real bash execution of hoisted `_mx_e2e_upper()`!
    sample = os.path.join(tmp, "bundle_in.txt")
    with open(sample, "w") as sf:
        sf.write("hello\nworld\n")
    out1 = next(n["id"] for n in v["nodes"] if n["node_type"] == "out")
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "cat", "gx": 12, "gy": 4})
    c1 = next(n["id"] for n in v["nodes"] if n["node_type"] == "cat")
    run_cmd(sid, {"op": "set_field", "node_id": c1, "field": "paths", "value": sample})
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "e2e-upper", "gx": 28, "gy": 4})
    u1 = next(n["id"] for n in v["nodes"] if n["node_type"] == "e2e-upper")
    run_cmd(sid, {"op": "connect", "from_node": c1, "from_port": "out", "to_node": u1, "to_port": "in"})
    v = run_cmd(sid, {"op": "connect", "from_node": u1, "from_port": "out", "to_node": out1, "to_port": "stdout"})
    assert "_mx_e2e_upper() (" in v["bash"], v["bash"]
    assert v["scopes"][str(out1)]["out_head"] == ["UP:HELLO", "UP:WORLD"], v["scopes"][str(out1)]
    real_out = subprocess.check_output(["bash", "-c", v["bash"]], cwd=tmp, text=True)
    assert real_out == "UP:HELLO\nUP:WORLD\n", real_out

    # Materialize + reload works cleanly
    vm = run_cmd(sid, {"op": "materialize_node_bundle", "node_type": "e2e-upper"})
    assert vm.get("materialized_bundle", {}).get("dir") == bdir, vm.get("materialized_bundle")
    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Directory-per-node bundles (node.kdl + run.sh + .matrix_env.sh + README.md) & hoisted execution")


def test_phases_a_b_d_cli(tmp):
    sid = f"e2e-phases-abd-{os.getpid()}"
    sub = os.path.join(tmp, "worksub")
    os.makedirs(sub, exist_ok=True)
    with open(os.path.join(sub, "events.log"), "w") as f:
        f.write("OK ready\nERR boom1\nOK ping\nERR boom2\n")

    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
    })
    out_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "out")
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "cat", "gx": 18, "gy": 4})
    cat_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "cat")
    run_cmd(sid, {"op": "set_field", "node_id": cat_id, "field": "paths", "value": "events.log"})
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "grep", "gx": 36, "gy": 4})
    grep_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "grep")
    run_cmd(sid, {"op": "set_field", "node_id": grep_id, "field": "text", "value": "ERR"})
    run_cmd(sid, {"op": "connect", "from_node": cat_id, "from_port": "out", "to_node": grep_id, "to_port": "in"})
    v = run_cmd(sid, {"op": "connect", "from_node": grep_id, "from_port": "out", "to_node": out_id, "to_port": "stdout"})

    # Phase B: editable IN.cwd scopes Bash + live preview!
    v = run_cmd(sid, {"op": "set_session_cwd", "cwd": "worksub"})
    assert v["cwd"].endswith("/worksub") and v["bash"].startswith("(cd "), v["bash"]
    assert v["scopes"][str(out_id)]["out_head"] == ["ERR boom1", "ERR boom2"], v["scopes"][str(out_id)]

    # Phase D: Breakpoint + DebugContinue pauses before grep, DebugStep completes, DebugReset clears!
    v = run_cmd(sid, {"op": "toggle_breakpoint", "node_id": grep_id})
    assert v["has_breakpoints"] is True
    v = run_cmd(sid, {"op": "debug_continue"})
    dbg = v.get("debug") or {}
    assert dbg.get("active") is True and dbg.get("done_count") == 1 and dbg.get("paused_at_breakpoint") is True and dbg.get("next_node_id") == grep_id, dbg
    v = run_cmd(sid, {"op": "debug_step"})
    assert v["debug"]["done_count"] == 2 and v["last_run"]["stdout_lines"] == ["ERR boom1", "ERR boom2"], v
    v = run_cmd(sid, {"op": "debug_reset"})
    assert v.get("debug") is None
    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Phases A/B/D CLI: editable IN.cwd, breakpoints, DebugContinue/Step/Reset")


def main():
    tmp = tempfile.mkdtemp(prefix="matrix-e2e-")
    os.environ["XDG_CONFIG_HOME"] = os.path.join(tmp, "xdg_config")
    try:
        test_doctor_and_clean_slate_kdl_palette()
        test_law1_law2_custom_kdl_and_fanout_real_bash(tmp)
        test_tap_resize_wire_telemetry_and_shape_sniffing(tmp)
        test_gestures_autopush_dock_and_kdl_factory_reset(tmp)
        test_in_out_routing_ansi_and_paths(tmp)
        test_directory_node_bundles_env_stub_and_hot_reload(tmp)
        test_phases_a_b_d_cli(tmp)
        print("\nALL MATRIX E2E CHECKS PASSED")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
