#!/usr/bin/env python3
"""End-to-end backend regression test suite for Matrix (`matrix-core` + real bash 5.3)."""
import json
import os
import shutil
import stat
import subprocess
import sys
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


def test_doctor_and_nodes():
    doc = json.loads(subprocess.check_output([MATRIX_BIN, "doctor"], text=True))
    assert doc["ok"] is True, doc
    assert doc["nodes_loaded"] >= 8, doc
    assert doc["shfmt"].startswith("v3."), doc
    cats = json.loads(subprocess.check_output([MATRIX_BIN, "nodes"], text=True))
    all_ids = {n["node_type"] for c in cats for n in c["nodes"]}
    for need in (
        "read-file", "print", "save-copy", "fzf", "curl", "probe",
        "keep-lines", "replace-text", "awk", "jq", "cut-cols", "sort-lines", "take-lines", "tail-lines", "count-lines",
        "set-var", "math", "if-cond", "compare", "and-then", "or-else",
        "for-each", "while-lines", "find-files", "write-file", "make-dir",
        "script", "command", "func-def", "top-errors",
    ):
        assert need in all_ids, f"missing starter node {need} in {all_ids}"
    cat_ids = [c["id"] for c in cats]
    assert cat_ids == ["io", "text", "variables", "conditions", "loops", "files", "shell", "yours"], f"unexpected categories: {cat_ids}"
    print("[PASS] doctor & 8 programmatic categories / 30 curated Unix blocks")


def test_law1_and_law2_real_bash(tmp):
    sid = f"e2e-laws-{os.getpid()}"
    log_path = os.path.join(tmp, "app.log")
    with open(log_path, "w") as f:
        f.write("10:00 ERROR db_timeout\n10:01 INFO ok\n10:02 error db_timeout\n10:03 Error net_drop\n")

    # 1. Law 1: Code -> Graph -> Code verbatim on multi-stage pipeline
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
    assert [n["node_type"] for n in v["nodes"]] == ["read-file", "keep-lines", "count-lines"]
    keep_id = v["nodes"][1]["id"]
    v = run_cmd(sid, {"op": "set_field", "node_id": keep_id, "field": "text", "value": "net_drop"})
    assert "net_drop" in v["bash"] and v["bash"].startswith(f"cat {log_path} |"), v["bash"]
    v = run_cmd(sid, {"op": "undo"})
    assert v["bash"] == src
    run_cmd(sid, {"op": "close_session"})

    # 2. Pinned terminal block output -> live pure downstream preview + fan-out + Law 2
    sid2 = f"e2e-pin-{os.getpid()}"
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
    assert v["nodes"][0].get("pin_label"), f"expected pinned label on block source: {v['nodes'][0]}"

    # Drop Keep lines onto Read's out port -> live preview filters pinned 4 lines to 3!
    v = run_cmd(sid2, {
        "op": "drop_node_on_port",
        "node_type": "keep-lines",
        "target_node": read_id,
        "target_port": "out",
        "target_side": "out",
    })
    keep_id = [n["id"] for n in v["nodes"] if n["node_type"] == "keep-lines"][0]
    v = run_cmd(sid2, {"op": "set_field", "node_id": keep_id, "field": "text", "value": "error"})
    v = run_cmd(sid2, {"op": "set_field", "node_id": keep_id, "field": "ignore_case", "value": True})

    # Drop Count lines onto Keep lines' out port -> live hero_value == "3"!
    v = run_cmd(sid2, {
        "op": "drop_node_on_port",
        "node_type": "count-lines",
        "target_node": keep_id,
        "target_port": "out",
        "target_side": "out",
    })
    cnt_node = [n for n in v["nodes"] if n["node_type"] == "count-lines"][0]
    assert cnt_node["hero_value"] == "3", f"expected live Count lines = 3, got {cnt_node}"

    # Edit upstream Keep lines pattern -> live Count lines immediately updates to 1!
    v = run_cmd(sid2, {"op": "set_field", "node_id": keep_id, "field": "text", "value": "net_drop"})
    cnt_node = [n for n in v["nodes"] if n["node_type"] == "count-lines"][0]
    assert cnt_node["hero_value"] == "1", f"expected live Count lines = 1, got {cnt_node}"

    # Undo restores live Count lines = 3!
    v = run_cmd(sid2, {"op": "undo"})
    cnt_node = [n for n in v["nodes"] if n["node_type"] == "count-lines"][0]
    assert cnt_node["hero_value"] == "3", f"expected undo Count lines = 3, got {cnt_node}"

    # Fan-out + custom user node `top-errors` (Law 2 + real bash execution)
    v = run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "top-errors", "gx": 9, "gy": 4})
    top_id = [n["id"] for n in v["nodes"] if n["node_type"] == "top-errors"][0]
    v = run_cmd(sid2, {"op": "connect", "from_node": keep_id, "from_port": "out", "to_node": top_id, "to_port": "in"})
    emitted = v["bash"]
    assert "mktemp" in emitted and "trap 'rm -f" in emitted, emitted
    assert any(w["split_fanout"] for w in v["wires"]), "expected split_fanout wire flag"

    # Execute emitted bash in real bash
    out = subprocess.check_output(["bash", "-c", emitted], cwd=tmp, text=True)
    assert "3" in out and "db_timeout" in out, f"unexpected fanout bash output: {out!r}"

    # Law 2 re-parse via parse-line: zero raw mktemp/trap nodes leak back!
    reparsed = json.loads(subprocess.check_output([MATRIX_BIN, "parse-line", emitted], text=True))
    rtypes = [n["node_type"] for n in reparsed["nodes"]]
    assert "read-file" in rtypes and "keep-lines" in rtypes and "count-lines" in rtypes and "top-errors" in rtypes, rtypes
    assert "command" not in rtypes, f"mktemp/trap leaked as raw command: {rtypes}"

    run_cmd(sid2, {"op": "close_session"})
    print("[PASS] Law 1, Law 2, fan-out real bash, pinned spool live preview, undo")


def test_bitwig_gestures_and_mutating_guard(tmp):
    sid = f"e2e-bitwig-{os.getpid()}"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": None,
    })
    assert len(v["nodes"]) == 0

    # Drop Read -> Drop Keep lines onto Read's out port -> Drop Count lines onto Keep lines' out port
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "read-file", "gx": 1, "gy": 1})
    read_id = v["nodes"][0]["id"]
    v = run_cmd(sid, {
        "op": "drop_node_on_port",
        "node_type": "keep-lines",
        "target_node": read_id,
        "target_port": "out",
        "target_side": "out",
    })
    keep_id = [n["id"] for n in v["nodes"] if n["node_type"] == "keep-lines"][0]
    assert len(v["wires"]) == 1

    v = run_cmd(sid, {
        "op": "drop_node_on_port",
        "node_type": "count-lines",
        "target_node": keep_id,
        "target_port": "out",
        "target_side": "out",
    })
    cnt_id = [n["id"] for n in v["nodes"] if n["node_type"] == "count-lines"][0]
    assert len(v["wires"]) == 2

    # Drop Save copy (effect = changes) -> Ctrl-unplug Count lines' wire onto Save copy!
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "save-copy", "gx": 9, "gy": 4})
    save_id = [n["id"] for n in v["nodes"] if n["node_type"] == "save-copy"][0]
    out_file = os.path.join(tmp, "should-not-exist.log")
    v = run_cmd(sid, {"op": "set_field", "node_id": save_id, "field": "file", "value": out_file})
    w_keep_cnt = [w["id"] for w in v["wires"] if w["to_node"] == cnt_id][0]
    v = run_cmd(sid, {"op": "move_wire", "wire_id": w_keep_cnt, "to_node": save_id, "to_port": "in"})
    assert any(w["to_node"] == save_id for w in v["wires"])
    # Guard rail detects mutating node & preview MUST NOT create the file!
    assert v.get("guard_rail") and "tee" in v["guard_rail"]["mutating_nodes"], v.get("guard_rail")
    v = run_cmd(sid, {"op": "run_preview"})
    assert not os.path.exists(out_file), "Save copy executed during live preview!"

    # Wire-only delete leaves all nodes intact
    w_to_save = [w["id"] for w in v["wires"] if w["to_node"] == save_id][0]
    n_before = len(v["nodes"])
    v = run_cmd(sid, {"op": "delete_selection", "node_ids": [], "wire_ids": [w_to_save]})
    assert len(v["nodes"]) == n_before and not any(w["id"] == w_to_save for w in v["wires"])

    # Re-wire Keep -> Count, then delete single middle node Keep -> auto-bridges Read -> Count!
    v = run_cmd(sid, {"op": "connect", "from_node": keep_id, "from_port": "out", "to_node": cnt_id, "to_port": "in"})
    v = run_cmd(sid, {"op": "delete_selection", "node_ids": [keep_id], "wire_ids": []})
    assert any(w["from_node"] == read_id and w["to_node"] == cnt_id for w in v["wires"]), v["wires"]

    # Write executable 0755 scratch .sh
    v = run_cmd(sid, {"op": "write_scratch", "name": "e2e-demo"})
    sc = v.get("scratch")
    assert sc and os.path.isfile(sc["path"]), sc
    mode = stat.S_IMODE(os.stat(sc["path"]).st_mode)
    assert mode == 0o755, f"expected 0755 scratch script, got {oct(mode)}"
    os.remove(sc["path"])

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Bitwig gestures (port-drop, Ctrl-unplug, wire-only delete, auto-bridge, mutating guard, 0755 scratch .sh)")


def test_script_node_and_for_each_and_save_node(tmp):
    sid = f"e2e-script-{os.getpid()}"
    multi = "cat a.log | grep -i warn | wc -l\nfor f in *.log; do [ -e \"$f\" ] || continue; echo \"$f\"; done"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "file",
        "cwd": tmp,
        "cmd": multi,
        "start_collapsed": True,
    })
    assert len(v["nodes"]) == 1 and v["nodes"][0]["node_type"] == "script"
    assert v["nodes"][0]["can_split"] is True

    # Level 1 split: file -> 2 statement Script nodes
    v = run_cmd(sid, {"op": "split_script", "node_id": v["nodes"][0]["id"]})
    assert len(v["nodes"]) == 2 and all(n["node_type"] == "script" for n in v["nodes"])

    # Level 2 split on statement 2: explodes into For each!
    v = run_cmd(sid, {"op": "split_script", "node_id": v["nodes"][1]["id"]})
    assert any(n["node_type"] == "for-each" for n in v["nodes"]), [n["node_type"] for n in v["nodes"]]

    # Level 2 split on statement 1: explodes into Read -> Keep lines -> Count lines!
    st1 = [n for n in v["nodes"] if n["node_type"] == "script"][0]
    v = run_cmd(sid, {"op": "split_script", "node_id": st1["id"]})
    ntypes = [n["node_type"] for n in v["nodes"]]
    assert "read-file" in ntypes and "keep-lines" in ntypes and "count-lines" in ntypes and "for-each" in ntypes, ntypes

    # Verify For each empty-glob guard works in empty dir with real bash!
    fe = [n for n in v["nodes"] if n["node_type"] == "for-each"][0]
    empty_dir = os.path.join(tmp, "empty")
    os.makedirs(empty_dir, exist_ok=True)
    out = subprocess.check_output(["bash", "-c", fe["bash"]], cwd=empty_dir, text=True)
    assert out == "", f"empty-glob guard failed, got {out!r}"

    # Collapse back to Script
    pipe_ids = [n["id"] for n in v["nodes"] if n["node_type"] in ("read-file", "keep-lines", "count-lines")]
    v = run_cmd(sid, {"op": "collapse_to_script", "node_ids": pipe_ids})
    assert any(n["node_type"] == "script" for n in v["nodes"])

    # Save as project-local node (so we don't pollute ~/.config/matrix/nodes!)
    sc_node = [n for n in v["nodes"] if n["node_type"] == "script"][0]
    v = run_cmd(sid, {
        "op": "save_as_node",
        "node_ids": [],
        "script_node_id": sc_node["id"],
        "name": "Warn Counter",
        "family": "yours",
        "project_only": True,
    })
    assert os.path.isfile(os.path.join(tmp, ".matrix", "nodes", "warn-counter.toml"))
    yours = [c for c in v["palette"] if c["id"] == "yours"][0]["nodes"]
    assert any(n["node_type"] == "warn-counter" for n in yours), yours

    # Invalid TOML / invalid bash syntax rejected cleanly without crashing
    v = run_cmd(sid, {
        "op": "save_node_config",
        "node_type": "warn-counter",
        "toml": 'version = 1\nid = "warn-counter"\nname = "Bad"\nfamily = "yours"\neffect = "pure"\n[bash]\nrun = "if then fi ((("\n',
        "project_only": True,
    })
    assert len(v["problems"]) > 0, "expected bash syntax diagnostic on bad TOML"

    # Delete custom user node cleanly via DeleteUserNode command
    v = run_cmd(sid, {"op": "delete_user_node", "node_type": "warn-counter"})
    assert not os.path.exists(os.path.join(tmp, ".matrix", "nodes", "warn-counter.toml"))
    yours_after = [c for c in v["palette"] if c["id"] == "yours"][0]["nodes"]
    assert not any(n["node_type"] == "warn-counter" for n in yours_after), yours_after

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Script 2-level split, For each empty-glob guard, Collapse, SaveAsNode, DeleteUserNode, TOML validation")


def test_logic_nodes_and_negative_coords(tmp):
    sid = f"e2e-logic-{os.getpid()}"
    log_path = os.path.join(tmp, "a.log")
    with open(log_path, "w") as f:
        f.write("hello logic\n")
    src = f"echo ok && cat {log_path} || echo fallback"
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
    ntypes = [n["node_type"] for n in v["nodes"]]
    assert "and-then" in ntypes and "or-else" in ntypes, f"expected Logic nodes in {ntypes}"
    cat_node = next(n for n in v["nodes"] if n["node_type"] == "read-file")
    cat_in_ids = [p["id"] for p in cat_node["ports_in"]]
    assert "when" not in cat_in_ids and "trigger" not in cat_in_ids, f"cat must NOT have hidden when port: {cat_in_ids}"
    assert v["bash"] == src, f"Logic Law 1 failed: {v['bash']!r}"

    # Verify 4-quadrant infinite canvas preserves negative coordinates (never clamped to 0!)
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "keep-lines", "gx": -14, "gy": -8})
    kp = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    assert kp["gx"] == -14 and kp["gy"] == -8, f"negative coords were clamped: ({kp['gx']}, {kp['gy']})"
    v = run_cmd(sid, {"op": "move_node", "node_id": kp["id"], "gx": -24, "gy": -12})
    kp = next(n for n in v["nodes"] if n["id"] == kp["id"])
    assert kp["gx"] == -24 and kp["gy"] == -12, f"negative move clamped: ({kp['gx']}, {kp['gy']})"

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] dedicated Logic nodes (&&, ||), cat port parity, and 4-quadrant negative coordinates")


def test_huge_script_and_factory_reset(tmp):
    sid = f"e2e-huge-{os.getpid()}"
    huge = (
        "#!/usr/bin/env bash\n"
        "set -euo pipefail\n"
        'APP_DIR="/var/log/app"\n'
        'export MODE="prod"\n'
        "cat <<'EOF' > /tmp/mx_e2e_hdoc.txt\n"
        "alpha\n"
        "beta\n"
        "EOF\n"
        "mkdir -p /tmp/mx_e2e_out\n"
        "find . -type f -name '*.log' | grep -i error | sed 's/ERROR/ERR/g' | sort -u | head -n 10 | wc -l\n"
        "if [ -f app.log ]; then echo found; else echo missing; fi\n"
        "for f in *.log; do [ -e \"$f\" ] || continue; echo \"$f\"; done\n"
        "cat a.log | while IFS= read -r line; do echo \"$line\"; done\n"
        "echo ok && echo next || true\n"
    )
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "file",
        "cwd": tmp,
        "cmd": huge,
        "start_collapsed": False,
    })
    assert v["bash"] == huge, "Law 1 failed on huge script"
    ntypes = [n["node_type"] for n in v["nodes"]]
    for need in ("set-var", "make-dir", "find-files", "keep-lines", "replace-text", "sort-lines", "take-lines", "count-lines", "if-cond", "for-each", "while-lines", "and-then", "or-else"):
        assert need in ntypes, f"missing {need} in huge script nodes: {ntypes}"
    # Verify `|| true` did NOT create a phantom `and-then` node
    assert ntypes.count("and-then") == 1, f"true in `|| true` falsely became and-then: {ntypes}"
    # Strict port parity between every canvas node and its palette definition!
    pal = {pn["node_type"]: pn for c in v["palette"] for pn in c["nodes"]}
    for cn in v["nodes"]:
        if cn["node_type"] in pal:
            pn = pal[cn["node_type"]]
            assert [(p["kind"], p["label"]) for p in cn["ports_in"]] == [(p["kind"], p["label"]) for p in pn["ports_in_info"]], cn["node_type"]
            assert [(p["kind"], p["label"]) for p in cn["ports_out"] if p["id"] != "stderr"] == [(p["kind"], p["label"]) for p in pn["ports_out_info"]], cn["node_type"]
    # Zero overlapping nodes
    for i, a in enumerate(v["nodes"]):
        for b in v["nodes"][i + 1:]:
            ox = a["gx"] < b["gx"] + b["gw"] and a["gx"] + a["gw"] > b["gx"]
            oy = a["gy"] < b["gy"] + b["gh"] and a["gy"] + a["gh"] > b["gy"]
            assert not (ox and oy), f"overlap: {a['node_type']}@{a['gx']},{a['gy']} vs {b['node_type']}@{b['gx']},{b['gy']}"

    # Factory node override + Factory Reset!
    grep_node = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    orig_toml = grep_node["toml_source"]
    assert grep_node["has_factory_default"] is True and grep_node["is_factory_override"] is False
    v = run_cmd(sid, {
        "op": "save_node_config",
        "node_type": "keep-lines",
        "toml": orig_toml.replace("Filter matching lines", "Overridden grep"),
        "project_only": True,
    })
    g2 = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    assert g2["is_factory_override"] is True and g2["summary"] == "Overridden grep" and g2["can_delete"] is False

    v = run_cmd(sid, {"op": "reset_factory_node", "node_type": "keep-lines"})
    g3 = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    assert g3["is_factory_override"] is False and g3["summary"] == "Filter matching lines" and g3["toml_source"] == orig_toml

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] huge script import (heredocs, || true, port parity, zero overlap) & factory override + reset")


def test_scope_oscilloscope_wire_insert_autopush_and_duplicate(tmp):
    sid = f"e2e-scope-{os.getpid()}"
    # Scratch pipeline with NO pinned spool -> live preview runs automatically!
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": "echo live_oscilloscope_ok | grep -i oscilloscope",
        "start_collapsed": False,
    })
    grep_n = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    gsc = v["scopes"].get(str(grep_n["id"]))
    assert gsc and gsc["out_lines"] == 1 and gsc["out_head"][0] == "live_oscilloscope_ok", gsc

    # Drag-to-Insert Scope (`probe`) directly onto the wire between echo -> grep!
    w_id = v["wires"][0]["id"]
    v = run_cmd(sid, {"op": "insert_node_on_wire", "node_type": "probe", "wire_id": w_id, "gx": 10, "gy": 2})
    probe_n = next(n for n in v["nodes"] if n["node_type"] == "probe")
    psc = v["scopes"].get(str(probe_n["id"]))
    assert psc and psc["out_lines"] == 1 and psc["out_bytes"] >= 20, psc
    # Zero bash overhead: Scope does NOT pollute generated bash!
    assert v["bash"] == "echo live_oscilloscope_ok | grep -i oscilloscope", v["bash"]

    # Auto-push + Arrow nudge (`move_nodes`) + Ctrl+D (`duplicate_selection`)
    v = run_cmd(sid, {"op": "move_nodes", "moves": [[probe_n["id"], probe_n["gx"] + 2, probe_n["gy"]]]})
    before_n = len(v["nodes"])
    v = run_cmd(sid, {"op": "duplicate_selection", "node_ids": [probe_n["id"]]})
    assert len(v["nodes"]) == before_n + 1

    # Run inside Matrix (`run_in_matrix`) + Group Mute (`set_bypass`) + Tight Flush Placement + Run-to-Run Diff!
    v = run_cmd(sid, {"op": "run_in_matrix", "force": False})
    assert v.get("last_run") and v["last_run"]["exit_code"] == 0 and v["last_run"]["stdout_lines"] == ["live_oscilloscope_ok"], v.get("last_run")
    echo_n = v["nodes"][0]
    flush_x = echo_n["gx"] + echo_n["gw"]
    v = run_cmd(sid, {"op": "move_node", "node_id": probe_n["id"], "gx": flush_x, "gy": echo_n["gy"]})
    echo_after = next(n for n in v["nodes"] if n["id"] == echo_n["id"])
    probe_after = next(n for n in v["nodes"] if n["id"] == probe_n["id"])
    assert (echo_after["gx"], echo_after["gy"]) == (echo_n["gx"], echo_n["gy"]), "flush placement must NOT push neighbor!"
    assert (probe_after["gx"], probe_after["gy"]) == (flush_x, echo_n["gy"]), "flush node shifted!"

    v = run_cmd(sid, {"op": "set_bypass", "node_ids": [grep_n["id"], probe_n["id"]], "bypassed": True})
    assert "grep" not in v["bash"], v["bash"]
    assert next(n for n in v["nodes"] if n["id"] == grep_n["id"])["bypassed"] is True
    assert next(n for n in v["nodes"] if n["id"] == probe_n["id"])["bypassed"] is False  # probe never muted
    v = run_cmd(sid, {"op": "set_field", "node_id": echo_n["id"], "field": "text", "value": "changed_output"})
    v = run_cmd(sid, {"op": "run_in_matrix", "force": False})
    lr2 = v["last_run"]
    assert lr2["stdout_lines"] == ["changed_output"] and lr2["diff_added"] == 1 and lr2["diff_removed"] == 1, lr2
    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Scope oscilloscope, flush placement, group mute, wire-insert, auto-push, nudge, duplicate & Run-in-Matrix diff")


def test_milestone_a_and_b_subgrid_solo_scope_and_precords(tmp):
    # Milestone A: Terminal Block Sub-Grid (`drop_terminal_block` -> PINNED/LIVE, cwd wrap, scope_mode, Split)
    sid_a = f"e2e-subgrid-{os.getpid()}"
    spool_p = os.path.join(tmp, "pinned.txt")
    with open(spool_p, "w") as f:
        f.write("alpha\nbeta\ngamma\n")
    other_dir = os.path.join(tmp, "subproj")
    os.makedirs(other_dir, exist_ok=True)
    with open(os.path.join(other_dir, "live.txt"), "w") as f:
        f.write("gamma_live\ndelta_live\n")

    v = run_cmd(sid_a, {"op": "open_session", "session_id": sid_a, "mode": "scratch", "cwd": tmp})
    v = run_cmd(sid_a, {
        "op": "drop_terminal_block",
        "block_id": 77,
        "cmd": "cat live.txt | grep -i gamma",
        "cwd": other_dir,
        "spool_path": spool_p,
        "gx": 4,
        "gy": 4,
    })
    bn = next(n for n in v["nodes"] if n["node_type"] == "block")
    assert bn["source_mode"] == "pinned" and bn["has_spool"] is True, bn
    assert v["scopes"][str(bn["id"])]["out_lines"] == 3, v["scopes"]
    v = run_cmd(sid_a, {"op": "set_field", "node_id": bn["id"], "field": "source_mode", "value": "live"})
    assert v["scopes"][str(bn["id"])]["out_head"] == ["gamma_live"], v["scopes"]
    v = run_cmd(sid_a, {"op": "set_field", "node_id": bn["id"], "field": "wrap_cwd", "value": True})
    assert "cd " in v["bash"] and "subproj" in v["bash"], v["bash"]
    v = run_cmd(sid_a, {"op": "set_field", "node_id": bn["id"], "field": "wrap_cwd", "value": False})
    v = run_cmd(sid_a, {"op": "set_field", "node_id": bn["id"], "field": "scope_mode", "value": "group"})
    assert v["bash"] == "{ cat live.txt | grep -i gamma; }", v["bash"]
    v = run_cmd(sid_a, {"op": "split_script", "node_id": bn["id"]})
    ntypes = [n["node_type"] for n in v["nodes"]]
    assert "read-file" in ntypes and "keep-lines" in ntypes, ntypes
    run_cmd(sid_a, {"op": "close_session"})

    # Milestone B: Solo (`s`), Universal Scope (`status` mode), Branch Ghosting (`||`), Pre-Cord Promotion
    sid_b = f"e2e-solo-{os.getpid()}"
    v = run_cmd(sid_b, {
        "op": "open_session",
        "session_id": sid_b,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": "printf 'alpha\\nbeta\\ngamma\\n' | grep -i beta | wc -l",
        "start_collapsed": False,
    })
    grep_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "keep-lines")
    wc_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "count-lines")
    v = run_cmd(sid_b, {"op": "set_solo", "node_id": grep_id})
    assert v["solo_node_id"] == grep_id and v["scopes"][str(wc_id)]["lifecycle"] == "gated", v
    v = run_cmd(sid_b, {"op": "run_in_matrix", "force": False})
    assert v["last_run"]["stdout_lines"] == ["beta"], v["last_run"]
    v = run_cmd(sid_b, {"op": "set_solo", "node_id": None})
    v = run_cmd(sid_b, {"op": "drop_node_on_canvas", "node_type": "probe", "gx": 32, "gy": 16})
    probe_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "probe")
    v = run_cmd(sid_b, {"op": "connect", "from_node": grep_id, "from_port": "status", "to_node": probe_id, "to_port": "in"})
    psc = v["scopes"][str(probe_id)]
    assert psc["scope_mode"] == "status" and "PULSE OK" in psc["status_text"], psc
    assert "cat" not in v["bash"] and "mktemp" not in v["bash"], v["bash"]
    run_cmd(sid_b, {"op": "close_session"})

    sid_c = f"e2e-precord-{os.getpid()}"
    v = run_cmd(sid_c, {
        "op": "open_session",
        "session_id": sid_c,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": 'echo "$DEPLOY_ENV" || echo fallback',
        "start_collapsed": False,
    })
    assert any(sc.get("lifecycle") == "gated" for sc in v["scopes"].values()), v["scopes"]
    echo_n = next(n for n in v["nodes"] if "$DEPLOY_ENV" in n.get("pre_cords", []))
    v = run_cmd(sid_c, {"op": "promote_pre_cord", "node_id": echo_n["id"], "var_name": "$DEPLOY_ENV"})
    assert any(n["node_type"] == "set-var" for n in v["nodes"]), v["nodes"]
    echo_after = next(n for n in v["nodes"] if n["id"] == echo_n["id"])
    assert "$DEPLOY_ENV" not in echo_after.get("pre_cords", []), echo_after
    run_cmd(sid_c, {"op": "close_session"})

    # Formatted / interpolated strings in `var=` (`set-var`): auto double-quote, live preview, Pre-Cord & literal mode
    sid_f = f"e2e-fmtvar-{os.getpid()}"
    v = run_cmd(sid_f, {"op": "open_session", "session_id": sid_f, "mode": "scratch", "cwd": tmp})
    v = run_cmd(sid_f, {"op": "drop_node_on_canvas", "node_type": "set-var", "gx": 2, "gy": 2})
    h_id = v["nodes"][0]["id"]
    v = run_cmd(sid_f, {"op": "set_field", "node_id": h_id, "field": "name", "value": "HOST"})
    v = run_cmd(sid_f, {"op": "set_field", "node_id": h_id, "field": "value", "value": "api.local"})
    v = run_cmd(sid_f, {"op": "drop_node_on_canvas", "node_type": "set-var", "gx": 2, "gy": 14})
    u_id = v["nodes"][1]["id"]
    v = run_cmd(sid_f, {"op": "set_field", "node_id": u_id, "field": "name", "value": "URL"})
    v = run_cmd(sid_f, {"op": "set_field", "node_id": u_id, "field": "value", "value": "https://$HOST:$PORT/v1"})
    assert 'URL="https://$HOST:$PORT/v1"' in v["bash"], v["bash"]
    assert v["scopes"][str(u_id)]["out_head"] == ["$URL = https://api.local:/v1"], v["scopes"]
    u_node = next(n for n in v["nodes"] if n["id"] == u_id)
    assert "$PORT" in u_node.get("pre_cords", []) and "$HOST" not in u_node.get("pre_cords", []), u_node
    v = run_cmd(sid_f, {"op": "set_field", "node_id": u_id, "field": "literal", "value": True})
    assert "URL='https://$HOST:$PORT/v1'" in v["bash"], v["bash"]
    run_cmd(sid_f, {"op": "close_session"})
    print("[PASS] Milestones A & B + formatted var= strings (Block Sub-Grid, Solo, Universal Scope, Pre-Cords, var= format)")


def test_dock_module_flush_splice_and_shift_suppress(tmp):
    sid = f"e2e-dock-{os.getpid()}"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": "echo alpha | wc -l",
        "start_collapsed": False,
    })
    echo_n = next(n for n in v["nodes"] if n["node_type"] == "print")
    wc_n = next(n for n in v["nodes"] if n["node_type"] == "count-lines")

    # 1. Left-drop `keep-lines` onto `wc -l` -> flush abutment + splice `echo -> grep -> wc -l`!
    v = run_cmd(sid, {
        "op": "dock_module",
        "node_id": None,
        "node_type": "keep-lines",
        "target_node": wc_n["id"],
        "side": "left",
        "auto_wire": True,
    })
    grep_n = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    wc_after = next(n for n in v["nodes"] if n["id"] == wc_n["id"])
    assert wc_after["gx"] == grep_n["gx"] + grep_n["gw"], (grep_n, wc_after)
    assert any(w["from_node"] == echo_n["id"] and w["to_node"] == grep_n["id"] for w in v["wires"]), v["wires"]
    assert any(w["from_node"] == grep_n["id"] and w["to_node"] == wc_n["id"] for w in v["wires"]), v["wires"]

    # Single atomic undo restores original 2-node pipeline!
    v = run_cmd(sid, {"op": "undo"})
    assert len(v["nodes"]) == 2 and v["bash"] == "echo alpha | wc -l", v["bash"]
    wires_before = len(v["wires"])

    # 2. Right-drop with `auto_wire: False` (Shift suppress) -> flush right, zero new wires!
    v = run_cmd(sid, {
        "op": "dock_module",
        "node_id": None,
        "node_type": "keep-lines",
        "target_node": echo_n["id"],
        "side": "right",
        "auto_wire": False,
    })
    g2 = next(n for n in v["nodes"] if n["node_type"] == "keep-lines")
    assert g2["gx"] == echo_n["gx"] + echo_n["gw"], (echo_n, g2)
    assert len(v["wires"]) == wires_before, v["wires"]

    # 3. Existing unwired node docked right onto `echo` -> splices `echo -> grep -> wc -l`!
    v = run_cmd(sid, {
        "op": "dock_module",
        "node_id": g2["id"],
        "node_type": None,
        "target_node": echo_n["id"],
        "side": "right",
        "auto_wire": True,
    })
    wc3 = next(n for n in v["nodes"] if n["id"] == wc_n["id"])
    g3 = next(n for n in v["nodes"] if n["id"] == g2["id"])
    assert wc3["gx"] >= g3["gx"] + g3["gw"], (g3, wc3)
    assert any(w["from_node"] == echo_n["id"] and w["to_node"] == g3["id"] for w in v["wires"]), v["wires"]
    assert any(w["from_node"] == g3["id"] and w["to_node"] == wc3["id"] for w in v["wires"]), v["wires"]

    # 4. Right-drop transparent Scope (`probe`) onto `echo` -> splices `echo -> probe -> grep` with zero bash pollution!
    v = run_cmd(sid, {
        "op": "dock_module",
        "node_id": None,
        "node_type": "probe",
        "target_node": echo_n["id"],
        "side": "right",
        "auto_wire": True,
    })
    pr = next(n for n in v["nodes"] if n["node_type"] == "probe")
    assert any(w["from_node"] == echo_n["id"] and w["to_node"] == pr["id"] for w in v["wires"]), v["wires"]
    assert any(w["from_node"] == pr["id"] and w["to_node"] == g3["id"] for w in v["wires"]), v["wires"]
    assert "mktemp" not in v["bash"] and "probe" not in v["bash"], v["bash"]

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Bitwig module-on-module docking (flush abutment, left/right splice, Scope tap, Shift suppress, single undo)")


def test_port_modes_var_hoisting_math_and_compare(tmp):
    sid = f"e2e-modes-{os.getpid()}"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": tmp,
        "cmd": "printf 'a\\nb\\nc\\n' | wc -l",
        "start_collapsed": False,
    })
    wc_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "count-lines")
    # Wire `wc -l` -> `set-var` (`COUNT`) -> `math` (`* 2`) + `compare` (`> 2`) -> `&&` -> `echo ok_over`
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "set-var", "gx": 40, "gy": 2})
    cnt_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "set-var")
    run_cmd(sid, {"op": "set_field", "node_id": cnt_id, "field": "name", "value": "COUNT"})
    run_cmd(sid, {"op": "connect", "from_node": wc_id, "from_port": "out", "to_node": cnt_id, "to_port": "arg:value"})

    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "math", "gx": 60, "gy": 2})
    math_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "math")
    run_cmd(sid, {"op": "set_field", "node_id": math_id, "field": "op", "value": "*"})
    run_cmd(sid, {"op": "set_field", "node_id": math_id, "field": "b", "value": "2"})
    run_cmd(sid, {"op": "connect", "from_node": cnt_id, "from_port": "value", "to_node": math_id, "to_port": "arg:a"})

    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "compare", "gx": 60, "gy": 14})
    cmp_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "compare")
    run_cmd(sid, {"op": "set_field", "node_id": cmp_id, "field": "op", "value": ">"})
    run_cmd(sid, {"op": "set_field", "node_id": cmp_id, "field": "b", "value": "2"})
    run_cmd(sid, {"op": "connect", "from_node": cnt_id, "from_port": "value", "to_node": cmp_id, "to_port": "arg:a"})

    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "and-then", "gx": 80, "gy": 14})
    and_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "and-then")
    v = run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "print", "gx": 80, "gy": 26})
    pr_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "print")
    run_cmd(sid, {"op": "set_field", "node_id": pr_id, "field": "text", "value": "ok_over"})
    run_cmd(sid, {"op": "connect", "from_node": cmp_id, "from_port": "status", "to_node": and_id, "to_port": "first"})
    v = run_cmd(sid, {"op": "connect", "from_node": pr_id, "from_port": "status", "to_node": and_id, "to_port": "then"})

    assert 'COUNT="$(printf \'a\\nb\\nc\\n\' | wc -l)"' in v["bash"], v["bash"]
    assert "echo $(( ${COUNT:-0} * 2 ))" in v["bash"], v["bash"]
    assert "(( ${COUNT:-0} > 2 )) && echo ok_over" in v["bash"], v["bash"]
    assert "/dev/null" not in v["bash"], v["bash"]
    assert v["scopes"][str(math_id)]["out_head"] == ["6"], v["scopes"]
    assert v["scopes"][str(cmp_id)]["exit_code"] == 0, v["scopes"]

    # Execute generated Bash verbatim in real bash 5.3!
    out = subprocess.check_output(["bash", "-c", v["bash"]], cwd=tmp, text=True)
    assert out.splitlines() == ["6", "ok_over"], repr(out)

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] PortMode (arg/int), set-var hoisting, math & compare nodes + real bash execution")


def test_checkpoint1_extra_flags_help_cmd_and_dry_run_effects(tmp):
    # 1. On-demand `--help` flag suggestions CLI
    hints = json.loads(subprocess.check_output([MATRIX_BIN, "flags", "--node-type", "keep-lines", "--query", "line-number"], text=True))
    assert any(h["flag"] == "-n" for h in hints), hints

    # 2. Seed existing file + tmp files for live dry-run receipts
    out_log = os.path.join(tmp, "out.log")
    with open(out_log, "w") as f:
        f.write("old_err\nkeep_err\n")
    with open(os.path.join(tmp, "junk1.tmp"), "w") as f:
        f.write("x")

    sid = f"e2e-cp1-{os.getpid()}"
    v = run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "print", "gx": 2, "gy": 2})
    run_cmd(sid, {"op": "set_field", "node_id": 1, "field": "text", "value": "new_err\nkeep_err"})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "keep-lines", "gx": 22, "gy": 2})
    run_cmd(sid, {"op": "set_field", "node_id": 2, "field": "text", "value": "err"})
    run_cmd(sid, {"op": "set_field", "node_id": 2, "field": "extra_flags", "value": "-n --color=never"})
    run_cmd(sid, {"op": "connect", "from_node": 1, "from_port": "out", "to_node": 2, "to_port": "in"})
    v = run_cmd(sid, {"op": "get_view"})
    assert "grep -n --color=never -i err" in v["bash"], v["bash"]
    real_out = subprocess.check_output(["bash", "-c", v["bash"]], cwd=tmp, text=True)
    assert "1:new_err" in real_out and "2:keep_err" in real_out, repr(real_out)

    # Clear -n so tee diffs clean lines against out.log!
    run_cmd(sid, {"op": "set_field", "node_id": 2, "field": "extra_flags", "value": ""})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "save-copy", "gx": 44, "gy": 2})
    run_cmd(sid, {"op": "set_field", "node_id": 3, "field": "file", "value": "out.log"})
    run_cmd(sid, {"op": "connect", "from_node": 2, "from_port": "out", "to_node": 3, "to_port": "in"})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "make-dir", "gx": 2, "gy": 16})
    run_cmd(sid, {"op": "set_field", "node_id": 4, "field": "path", "value": "dist/out"})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "command", "gx": 22, "gy": 16})
    v = run_cmd(sid, {"op": "set_field", "node_id": 5, "field": "raw", "value": "rm *.tmp"})

    eff_by_act = {e["action"]: e for e in v["effects"]}
    assert "WRITE" in eff_by_act and eff_by_act["WRITE"]["diff_added"] == 1 and eff_by_act["WRITE"]["diff_removed"] == 1, v["effects"]
    assert "CREATE" in eff_by_act and "dist/out" in eff_by_act["CREATE"]["summary"], v["effects"]
    assert "DELETE" in eff_by_act and "1 path(s)" in eff_by_act["DELETE"]["summary"], v["effects"]
    assert os.path.exists(os.path.join(tmp, "junk1.tmp")), "dry-run must NOT delete files"

    run_cmd(sid, {"op": "close_session"})
    print("[PASS] Checkpoint 1 (Extra flags + --help CLI, cmd node, dry-run Effects ledger & file diffs)")


def test_checkpoint2_power_pack_awk_jq_fzf_write_curl(tmp):
    sid = f"e2e-cp2-{os.getpid()}"
    run_cmd(sid, {"op": "open_session", "session_id": sid, "mode": "scratch", "cwd": tmp})

    # 1. `awk` + `SetFields` recipe + real bash execution
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "print", "gx": 2, "gy": 2})
    run_cmd(sid, {"op": "set_field", "node_id": 1, "field": "text", "value": "10,x\n25,y\n5,z"})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "awk", "gx": 22, "gy": 2})
    run_cmd(sid, {"op": "set_fields", "node_id": 2, "fields": {"sep": ",", "program": "{ s += $1 } END { print s }"}})
    v = run_cmd(sid, {"op": "connect", "from_node": 1, "from_port": "out", "to_node": 2, "to_port": "in"})
    assert v["scopes"]["2"]["out_head"] == ["40"], v["scopes"]
    assert subprocess.check_output(["bash", "-c", v["bash"]], cwd=tmp, text=True).strip() == "40"

    # 2. `jq` live preview & real bash execution
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "print", "gx": 2, "gy": 16})
    run_cmd(sid, {"op": "set_field", "node_id": 3, "field": "text", "value": '[{"name":"foo"},{"name":"bar"}]'})
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "jq", "gx": 22, "gy": 16})
    run_cmd(sid, {"op": "set_field", "node_id": 4, "field": "filter", "value": ".[] | .name"})
    v = run_cmd(sid, {"op": "connect", "from_node": 3, "from_port": "out", "to_node": 4, "to_port": "in"})
    assert v["scopes"]["4"]["out_head"] == ["foo", "bar"], v["scopes"]
    run_cmd(sid, {"op": "close_session"})

    # 3. `fzf` mock-selection passthrough -> `cut` -> `write-file` (`>` redirect + diff!) + `curl` (`[NET]`)
    sid2 = f"e2e-cp2-fzf-{os.getpid()}"
    with open(os.path.join(tmp, "picked.txt"), "w") as f:
        f.write("old.rs\n")
    run_cmd(sid2, {"op": "open_session", "session_id": sid2, "mode": "scratch", "cwd": tmp})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "print", "gx": 2, "gy": 2})
    run_cmd(sid2, {"op": "set_field", "node_id": 1, "field": "text", "value": "a.rs:10\nb.rs:20"})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "fzf", "gx": 22, "gy": 2})
    run_cmd(sid2, {"op": "connect", "from_node": 1, "from_port": "out", "to_node": 2, "to_port": "in"})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "cut-cols", "gx": 42, "gy": 2})
    run_cmd(sid2, {"op": "connect", "from_node": 2, "from_port": "out", "to_node": 3, "to_port": "in"})
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "write-file", "gx": 62, "gy": 2})
    run_cmd(sid2, {"op": "set_field", "node_id": 4, "field": "file", "value": "picked.txt"})
    v = run_cmd(sid2, {"op": "connect", "from_node": 3, "from_port": "out", "to_node": 4, "to_port": "in"})
    assert "fzf --prompt 'Pick> ' | cut -d : -f 1 > picked.txt" in v["bash"], v["bash"]
    assert v["scopes"]["3"]["out_head"] == ["a.rs"], v["scopes"]
    v = run_cmd(sid2, {"op": "set_field", "node_id": 2, "field": "mock_pick", "value": 1})
    assert v["scopes"]["3"]["out_head"] == ["b.rs"], v["scopes"]
    run_cmd(sid2, {"op": "drop_node_on_canvas", "node_type": "curl", "gx": 2, "gy": 16})
    v = run_cmd(sid2, {"op": "set_field", "node_id": 5, "field": "method", "value": "POST"})
    assert any(e["action"] == "NET" and "POST" in e["summary"] for e in v["effects"]), v["effects"]
    run_cmd(sid2, {"op": "close_session"})
    print("[PASS] Checkpoint 2 (awk/jq code-faceplates + recipes, fzf mock-pick, write >, tail, cut, curl [NET])")


def test_checkpoint3_nested_subgrids_if_for_while_fn(tmp):
    sub = os.path.join(tmp, "cp3_sub")
    os.makedirs(sub, exist_ok=True)
    for name, body in [("alpha.log", "INFO a\n"), ("beta.log", "ERROR b\n"), ("gamma.log", "WARN c\n")]:
        with open(os.path.join(sub, name), "w") as f:
            f.write(body)

    # 1. `for-each` Sub-Grid + Iteration Scrubber (`alpha.log` -> `beta.log`) + edit folding
    sid = f"e2e-cp3-for-{os.getpid()}"
    v = run_cmd(sid, {
        "op": "open_session",
        "session_id": sid,
        "mode": "scratch",
        "cwd": sub,
        "cmd": 'for f in *.log; do [ -e "$f" ] || continue; echo "$f"; done',
    })
    for_id = v["nodes"][0]["id"]
    assert v["nodes"][0]["can_dive"] is True and v["nodes"][0]["iter_count"] == 3, v["nodes"][0]
    v = run_cmd(sid, {"op": "dive_subgrid", "node_id": for_id, "lane": None})
    assert v["subgrid"]["iter_var"] == "f" and v["subgrid"]["iter_items"] == ["alpha.log", "beta.log", "gamma.log"], v["subgrid"]
    inner_id = v["nodes"][0]["id"]
    assert v["scopes"][str(inner_id)]["out_head"] == ["alpha.log"], v["scopes"]
    v = run_cmd(sid, {"op": "set_subgrid_iter", "index": 1})
    assert v["scopes"][str(inner_id)]["out_head"] == ["beta.log"], v["scopes"]
    run_cmd(sid, {"op": "drop_node_on_canvas", "node_type": "read-file", "gx": 2, "gy": 14})
    v = run_cmd(sid, {"op": "get_view"})
    cat_id = next(n["id"] for n in v["nodes"] if n["node_type"] == "read-file")
    v = run_cmd(sid, {"op": "set_field", "node_id": cat_id, "field": "paths", "value": "$f"})
    assert v["scopes"][str(cat_id)]["out_head"] == ["ERROR b"], v["scopes"]
    v = run_cmd(sid, {"op": "exit_subgrid", "to_depth": None})
    assert v.get("subgrid") is None and 'cat "$f"' in v["bash"], v["bash"]
    real_out = subprocess.check_output(["bash", "-c", v["bash"]], cwd=sub, text=True)
    assert "alpha.log" in real_out and "ERROR b" in real_out, repr(real_out)
    run_cmd(sid, {"op": "close_session"})

    # 2. `if-cond` live `taken_lane` + THEN/ELSE lane switching + `func-def` + `rg-fzf` import
    sid2 = f"e2e-cp3-if-fn-{os.getpid()}"
    rg_src = (
        'die() {\n  echo "err: $1" >&2\n  exit 1\n}\n'
        'for cmd in rg fzf bat jq; do echo "$cmd"; done\n'
        'if [ -f alpha.log ]; then echo has_alpha; else echo missing; fi\n'
    )
    v = run_cmd(sid2, {"op": "open_session", "session_id": sid2, "mode": "scratch", "cwd": sub, "cmd": rg_src})
    assert v["bash"] == rg_src, f"Law 1 violated: {v['bash']!r}"
    ntypes = [n["node_type"] for n in v["nodes"]]
    assert ntypes == ["func-def", "for-each", "if-cond"], ntypes
    if_n = next(n for n in v["nodes"] if n["node_type"] == "if-cond")
    assert if_n["taken_lane"] == "then", if_n
    v = run_cmd(sid2, {"op": "dive_subgrid", "node_id": if_n["id"], "lane": "then"})
    assert v["subgrid"]["lane"] == "then" and v["subgrid"]["taken_lane"] == "then", v["subgrid"]
    v = run_cmd(sid2, {"op": "switch_subgrid_lane", "lane": "else"})
    assert v["subgrid"]["lane"] == "else", v["subgrid"]
    else_id = v["nodes"][0]["id"]
    run_cmd(sid2, {"op": "set_field", "node_id": else_id, "field": "text", "value": "no_alpha"})
    v = run_cmd(sid2, {"op": "exit_subgrid", "to_depth": 0})
    assert "else echo no_alpha; fi" in v["bash"], v["bash"]
    run_cmd(sid2, {"op": "close_session"})
    print("[PASS] Checkpoint 3 (True Nested Sub-Grids: if THEN/ELSE lanes, for/while Iteration Scrubber, fn(), rg-fzf import)")


def main():
    tmp = tempfile.mkdtemp(prefix="matrix-e2e-")
    try:
        test_doctor_and_nodes()
        test_law1_and_law2_real_bash(tmp)
        test_bitwig_gestures_and_mutating_guard(tmp)
        test_script_node_and_for_each_and_save_node(tmp)
        test_logic_nodes_and_negative_coords(tmp)
        test_huge_script_and_factory_reset(tmp)
        test_scope_oscilloscope_wire_insert_autopush_and_duplicate(tmp)
        test_milestone_a_and_b_subgrid_solo_scope_and_precords(tmp)
        test_dock_module_flush_splice_and_shift_suppress(tmp)
        test_port_modes_var_hoisting_math_and_compare(tmp)
        test_checkpoint1_extra_flags_help_cmd_and_dry_run_effects(tmp)
        test_checkpoint2_power_pack_awk_jq_fzf_write_curl(tmp)
        test_checkpoint3_nested_subgrids_if_for_while_fn(tmp)
        print("ALL MATRIX E2E TESTS PASSED!")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
