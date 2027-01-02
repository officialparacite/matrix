// Run-in-Matrix, Step-by-Step Debugger, breakpoints, and floating Interactive PTY execution.
import { shared, setShared, exec, hc, openOverlay, closeOverlay, terminals, readTextFile } from "herdr";
import { MATRIX_OPEN_KEY, MATRIX_RUN_PTY_KEY, clamp, safeJson } from "./theme.js";

export const runPtyMethods = {
  syncRunPtyTabVisibility(cx = null) {
    const rp = this.runPty;
    if (!rp || rp.closed) return;
    if (rp.ownerTab && !this.herdrTabExists(rp.ownerTab)) {
      if (cx?.spawn) {
        cx.spawn(async c => { await this.stopRunPtyAwait(c); });
      } else {
        this.stopRunPtySync();
      }
      return;
    }
    const curTab = this.activeHerdrTabId();
    const mOpen = shared(MATRIX_OPEN_KEY);
    const matrixVisibleOnOwner = Boolean(
      mOpen && typeof mOpen === "object"
      && (!rp.ownerTab || !curTab || (curTab === rp.ownerTab && (!mOpen.tab || mOpen.tab === rp.ownerTab)))
    );
    if (!matrixVisibleOnOwner) {
      if (!rp.hiddenByTab) {
        rp.hiddenByTab = true;
        const ov = rp.overlayId;
        rp.overlayId = null;
        try { if (ov) closeOverlay(ov); } catch (_) {}
        this.syncRunPtyState();
      }
    } else if (rp.hiddenByTab) {
      rp.hiddenByTab = false;
      try { rp.overlayId = this.openRunPtyOverlay(rp); } catch (_) {}
      this.syncRunPtyState();
    }
  },


  toggleNodeGate(nodeId, cx) {
    this.dispatchCmd({ op: "set_gate", node_id: nodeId ?? null }, cx);
  },

  diveSubGrid(nodeId, lane, cx) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "dive_subgrid", node_id: nodeId, lane: lane || null }, cx, () => {
      this.fitView();
    });
  },

  exitSubGrid(toDepth, cx) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "exit_subgrid", to_depth: toDepth == null ? null : toDepth }, cx, () => {
      this.fitView();
    });
  },

  setNodesBypass(nodeIds, bypassed, cx) {
    if (!Array.isArray(nodeIds) || nodeIds.length === 0) return;
    this.dispatchCmd({ op: "set_bypass", node_ids: nodeIds, bypassed: Boolean(bypassed) }, cx);
  },

  toggleSelectionMute(cx) {
    const nodes = (this.graph?.nodes || []).filter(
      n => this.sel.nodeIds.includes(n.id) && !n.locked && n.node_type !== "tap" && n.node_type !== "in" && n.node_type !== "container"
    );
    if (nodes.length === 0) return;
    const allMuted = nodes.every(n => Boolean(n.bypassed));
    this.setNodesBypass(nodes.map(n => n.id), !allMuted, cx);
  },

  scrollScopeCard(nodeId, dy, maxS, cx) {
    const cur = this.scopeScroll?.[nodeId] || 0;
    const next = clamp(cur + (dy < 0 ? 2 : -2), 0, maxS);
    if (next !== cur) {
      if (next === 0) delete this.scopeScroll[nodeId];
      else this.scopeScroll[nodeId] = next;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
  },

  runButtonHintText() {
    if (this.runPty && !this.runPty.closed) {
      return "Stop running interactive terminal process";
    }
    if (this.runHereConfirm) {
      return "Modifies files on disk · Click or press ^R again to confirm running in Matrix";
    }
    if (this.graph?.debug?.active) {
      return this.graph.debug.paused_at_breakpoint
        ? "Continue running past breakpoint until the next breakpoint or end"
        : "Run remaining steps until next breakpoint or end";
    }
    if (this.graph?.has_interactive) {
      return "Run interactively inside a floating terminal window (pauses for prompts/TUIs and resumes)";
    }
    const lr = this.graph?.last_run;
    if (lr) {
      const ok = lr.exit_code === 0;
      const curDataRev = this.graph?.data_rev ?? this.graph?.rev ?? 0;
      const runDataRev = lr.data_rev || lr.rev || 0;
      const stale = runDataRev < curDataRev ? " (edited since run)" : "";
      const errCnt = (lr.stderr_lines || []).length;
      const detail = ok
        ? `exit 0 · ${lr.total_stdout_lines} lines (${lr.duration_ms}ms)`
        : `exit ${lr.exit_code}${errCnt ? ` · ${errCnt} stderr ln` : ""} (${lr.duration_ms}ms)`;
      return `Run in Matrix · last run ${ok ? "OK" : "FAILED"}: ${detail}${stale}`;
    }
    return "Run the full graph inside Matrix without closing";
  },

  toggleBreakpoint(nodeId, cx) {
    if (nodeId == null) return;
    this.dispatchCmd({ op: "toggle_breakpoint", node_id: Number(nodeId) }, cx);
  },

  debugReset(cx) {
    this.runHereConfirm = false;
    this.statusMsg = null;
    if (this.runPty && !this.runPty.closed) {
      cx.spawn(async c => {
        await this.stopRunPtyAwait(c);
        await this.dispatchCmdAwait({ op: "debug_reset" }, c);
      });
      return;
    }
    this.dispatchCmd({ op: "debug_reset" }, cx);
  },

  debugStep(cx) {
    if (this.runPtyLaunching || (this.runPty && !this.runPty.closed)) return;
    if (this.textEdit) this.commitActiveTextEdit(cx, true);
    this.runHereConfirm = false;
    this.statusMsg = null;
    this.dispatchCmd({ op: "debug_step" }, cx, (_view, c) => {
      this.handlePendingInteractiveStep(c, false);
    });
  },

  handlePendingInteractiveStep(cx, continueAfter = false) {
    const pi = this.graph?.debug?.pending_interactive;
    if (!pi) return;
    this.launchRunPty({
      cmd: pi.cmd,
      cwd: pi.cwd || this.graph?.cwd || ".",
      title: `Step: ${pi.node_name || `#${pi.node_id}`}`,
      isStep: true,
      nodeId: pi.node_id,
      stdinFile: pi.stdin_file || "",
      continueAfter: Boolean(continueAfter),
    }, cx);
  },

  syncRunPtyState() {
    const rp = this.runPty;
    if (!rp || rp.closed) {
      try { setShared(MATRIX_RUN_PTY_KEY, null); } catch (_) {}
      return;
    }
    try {
      setShared(MATRIX_RUN_PTY_KEY, {
        title: rp.title,
        isStep: Boolean(rp.isStep),
        overlayId: rp.overlayId || null,
        tid: rp.tid || null,
        ownerTab: rp.ownerTab || null,
      });
    } catch (_) {}
  },

  openRunPtyOverlay(rp) {
    return openOverlay({
      kind: "window",
      key: "matrix-run-pty",
      width: 820,
      height: 500,
      layout: {
        type: "column",
        children: [
          { type: "block", size: { px: 34 }, content: { mod: "matrix-editor-chrome", props: { role: "run_pty_titlebar" } } },
          { type: "block", content: { terminal: rp.tid } },
        ],
      },
    });
  },

  stopRunPtySync() {
    const rp = this.runPty;
    if (!rp || rp.closed) return;
    rp.closed = true;
    rp.stopped = true;
    this.runPty = null;
    try { if (rp.overlayId) closeOverlay(rp.overlayId); } catch (_) {}
    try { if (rp.tid) hc(["kill", rp.tid]); } catch (_) {}
    try { setShared(MATRIX_RUN_PTY_KEY, null); } catch (_) {}
    if (rp.prefix) {
      try {
        exec("rm", [
          "-f",
          `${rp.prefix}.sh`, `${rp.prefix}.out`, `${rp.prefix}.err`,
          `${rp.prefix}.rc`, `${rp.prefix}.rc.tmp`,
          `${rp.prefix}.ofifo`, `${rp.prefix}.efifo`,
          `${rp.prefix}.ofifo2`, `${rp.prefix}.efifo2`,
        ], { timeout: 500 });
      } catch (_) {}
    }
  },

  async stopRunPtyAwait(cx = null) {
    const rp = this.runPty;
    if (!rp || rp.closed) return;
    rp.closed = true;
    rp.stopped = true;
    this.runPty = null;
    try { if (rp.overlayId) closeOverlay(rp.overlayId); } catch (_) {}
    if (rp.tid) {
      try { await hc(["kill", rp.tid]); } catch (_) {}
    }
    try { setShared(MATRIX_RUN_PTY_KEY, null); } catch (_) {}
    if (rp.prefix) {
      try {
        await exec("rm", [
          "-f",
          `${rp.prefix}.sh`, `${rp.prefix}.out`, `${rp.prefix}.err`,
          `${rp.prefix}.rc`, `${rp.prefix}.rc.tmp`,
          `${rp.prefix}.ofifo`, `${rp.prefix}.efifo`,
          `${rp.prefix}.ofifo2`, `${rp.prefix}.efifo2`,
        ], { timeout: 800 });
      } catch (_) {}
    }
    if (cx && this.alive) {
      if (rp.isStep && rp.nodeId != null && (!rp.sessionId || rp.sessionId === this.sessionId)) {
        await this.dispatchCmdAwait({ op: "debug_cancel_interactive" }, cx);
      }
      const curTab = this.activeHerdrTabId();
      if (!this.hasVisibleFloatingEditor() && (!rp.ownerTab || !curTab || curTab === rp.ownerTab)) {
        this.focusSelf(cx);
      }
      this.notifyAll(cx);
    }
  },

  launchRunPty(opts, cx) {
    if (this.runPtyLaunching || (this.runPty && !this.runPty.closed)) return;
    cx.spawn(async c => {
      await this.launchRunPtyAwait(opts, c);
    });
  },

  async launchRunPtyAwait(opts, cx) {
    if (this.runPtyLaunching || (this.runPty && !this.runPty.closed)) return;
    const cmd = String(opts?.cmd || "").trim();
    if (!cmd) {
      this.statusMsg = { err: false, text: "Nothing to run — wire a node first." };
      this.notifyAll(cx);
      return;
    }
    this.runPtyLaunching = true;
    const launchSid = this.sessionId;
    const cwd = String(opts?.cwd || this.graph?.cwd || ".");
    const stamp = `${Date.now()}_${Math.floor(Math.random() * 100000)}`;
    let ptyDir = "/tmp";
    try {
      const dr = await exec(
        "sh",
        ["-c", 'd="${XDG_RUNTIME_DIR:-}/matrix-pty"; if [ -n "${XDG_RUNTIME_DIR:-}" ]; then mkdir -p "$d" && chmod 700 "$d" && printf "%s" "$d"; fi'],
        { timeout: 1000 }
      );
      if (dr?.code === 0 && dr.stdout?.trim()) ptyDir = dr.stdout.trim();
    } catch (_) {}
    const prefix = `${ptyDir}/mx_pty_${stamp}`;
    const scriptFile = `${prefix}.sh`;
    const outFile = `${prefix}.out`;
    const errFile = `${prefix}.err`;
    const rcFile = `${prefix}.rc`;
    const outFifo = `${prefix}.ofifo`;
    const errFifo = `${prefix}.efifo`;
    const outFifo2 = `${prefix}.ofifo2`;
    const errFifo2 = `${prefix}.efifo2`;
    const allTmpFiles = [scriptFile, outFile, errFile, rcFile, `${rcFile}.tmp`, outFifo, errFifo, outFifo2, errFifo2];
    const stdinFile = String(opts?.stdinFile || "");

    const wr = await exec(
      "sh",
      ["-c", 'umask 077; printf "%s\\n" "$2" > "$1"', "--", scriptFile, cmd],
      { timeout: 2000 }
    );
    if (!this.alive || this.sessionId !== launchSid || wr?.code !== 0) {
      this.runPtyLaunching = false;
      try { await exec("rm", ["-f", ...allTmpFiles], { timeout: 500 }); } catch (_) {}
      if (this.alive && this.sessionId === launchSid && wr?.code !== 0) {
        this.statusMsg = { err: true, text: "Failed to prepare interactive script" };
        this.notifyAll(cx);
      }
      return;
    }

    // Hardened PTY wrapper: 0700 private dir, trap cleanup, SIGPIPE-safe 1 MiB / 32 KiB
    // capture caps (draining excess bytes via `cat >/dev/null` on explicit waited FIFOs),
    // atomic .rc publish, and command-position TUI detection BEFORE FIFO wrapping!
    const wrapper = [
      'S="$1"; O="$2"; E="$3"; R="$4"; IN="$5"; OF="$6"; EF="$7"; OF2="$8"; EF2="$9"',
      'umask 077; : > "$O"; : > "$E"; rc=130; t1=""; t2=""; c1=""; c2=""',
      'cleanup() { [ -n "$t1" ] && kill "$t1" 2>/dev/null || true; [ -n "$t2" ] && kill "$t2" 2>/dev/null || true; [ -n "$c1" ] && kill "$c1" 2>/dev/null || true; [ -n "$c2" ] && kill "$c2" 2>/dev/null || true; rm -f "$OF" "$EF" "$OF2" "$EF2" "$R.tmp"; }',
      'trap cleanup EXIT INT TERM',
      'is_tui=0',
      'if grep -Eq \'(^[[:space:]]*|[;&|][[:space:]]*)(nvim|vim|vi|less|htop|btop|top|lazygit|ranger|yazi|mc)([[:space:]]|$)\' "$S"; then is_tui=1; fi',
      'if [ "$is_tui" -eq 1 ]; then',
      '  if [ -n "$IN" ] && [ -f "$IN" ]; then bash "$S" < "$IN"; rc=$?; else bash "$S"; rc=$?; fi',
      'else',
      '  mkfifo "$OF" "$EF" "$OF2" "$EF2"',
      '  ( head -c 1048576 > "$O"; cat >/dev/null ) < "$OF2" & c1=$!',
      '  ( head -c 32768 > "$E"; cat >/dev/null ) < "$EF2" & c2=$!',
      '  tee "$OF2" < "$OF" & t1=$!',
      '  tee "$EF2" < "$EF" >&2 & t2=$!',
      '  if [ -n "$IN" ] && [ -f "$IN" ]; then bash "$S" < "$IN" > "$OF" 2> "$EF"; rc=$?; else bash "$S" > "$OF" 2> "$EF"; rc=$?; fi',
      '  wait "$t1" "$t2" "$c1" "$c2" 2>/dev/null || true',
      'fi',
      'printf "%d" "$rc" > "$R.tmp" && mv -f "$R.tmp" "$R"',
    ].join("\n");

    let tid = null;
    try {
      const sp = await hc([
        "run", "--bg", "--no-parent", "--no-notify", "--rm", "--json",
        "--cwd", cwd, "--",
        "bash", "-c", wrapper, "--", scriptFile, outFile, errFile, rcFile, stdinFile, outFifo, errFifo, outFifo2, errFifo2,
      ]);
      const parsed = safeJson(typeof sp === "string" ? sp : sp?.stdout);
      tid = (parsed?.address || parsed?.id) ? String(parsed.address || parsed.id) : null;
    } catch (_) {}

    if (!this.alive || this.sessionId !== launchSid) {
      this.runPtyLaunching = false;
      if (tid) { try { await hc(["kill", tid]); } catch (_) {} }
      try { await exec("rm", ["-f", ...allTmpFiles], { timeout: 500 }); } catch (_) {}
      return;
    }

    if (!tid) {
      this.runPtyLaunching = false;
      try { await exec("rm", ["-f", ...allTmpFiles], { timeout: 500 }); } catch (_) {}
      this.statusMsg = { err: true, text: "Failed to launch interactive terminal" };
      this.notifyAll(cx);
      return;
    }

    const rp = {
      tid,
      prefix,
      sessionId: launchSid,
      cmd,
      cwd,
      title: String(opts?.title || "Interactive Run"),
      isStep: Boolean(opts?.isStep),
      nodeId: opts?.nodeId ?? null,
      continueAfter: Boolean(opts?.continueAfter),
      ownerTab: String(this.openReq?.tab || this.activeHerdrTabId() || ""),
      overlayId: null,
      hiddenByTab: false,
      closed: false,
      stopped: false,
      startedAt: Date.now(),
    };
    this.runPty = rp;
    this.runPtyLaunching = false;
    try {
      rp.overlayId = this.openRunPtyOverlay(rp);
    } catch (_) {}
    this.syncRunPtyState();
    this.notifyAll(cx);

    let exitCode = 130;
    let seenLive = false;
    let missCount = 0;
    let ticks = 0;
    const readRc = async () => {
      try {
        const raw = await readTextFile(rcFile);
        const s = String(raw || "").trim();
        if (s !== "") {
          const n = parseInt(s, 10);
          if (Number.isFinite(n)) return n;
        }
      } catch (_) {}
      return null;
    };
    try {
      while (this.alive && !rp.closed) {
        if (cx?.sleep) await cx.sleep(120);
        if (!this.alive || rp.closed) break;
        ticks += 1;
        this.syncRunPtyTabVisibility(cx);
        if (!this.alive || rp.closed) break;
        const parsedRc = await readRc();
        if (parsedRc != null) {
          exitCode = parsedRc;
          break;
        }
        let inTerms = false;
        try {
          const list = terminals() || [];
          inTerms = list.some(t => (t.id === tid || t.address === tid) && t.state !== "exited");
        } catch (_) {}
        if (inTerms) {
          seenLive = true;
          missCount = 0;
        } else if (seenLive || ticks >= 10) {
          missCount += 1;
          if (missCount >= 3) {
            const lateRc = await readRc();
            if (lateRc != null) exitCode = lateRc;
            break;
          }
        }
      }
    } finally {
      const wasStopped = rp.stopped;
      const durMs = Math.max(1, Date.now() - rp.startedAt);
      rp.closed = true;
      if (this.runPty === rp) this.runPty = null;
      try { if (rp.overlayId) closeOverlay(rp.overlayId); } catch (_) {}
      try { setShared(MATRIX_RUN_PTY_KEY, null); } catch (_) {}
      if (!this.alive && tid) {
        try { await hc(["kill", tid]); } catch (_) {}
      }

      if (this.alive && !wasStopped && this.sessionId === launchSid) {
        if (rp.isStep && rp.nodeId != null) {
          await this.dispatchCmdAwait({
            op: "record_debug_step_result",
            node_id: rp.nodeId,
            stdout_file: outFile,
            stderr_file: errFile,
            exit_code: exitCode,
            duration_ms: durMs,
          }, cx);
        } else {
          await this.dispatchCmdAwait({
            op: "record_run_result",
            cmd: rp.cmd,
            stdout_file: outFile,
            stderr_file: errFile,
            exit_code: exitCode,
            duration_ms: durMs,
          }, cx);
          if (this.alive && this.sessionId === launchSid) {
            this.sel = { nodeIds: [], wireIds: [] };
            this.inspectorOpen = true;
            this.scrollInspectorTo(0);
            this.liveOutScroll = 0;
          }
        }
      }

      try {
        await exec("rm", ["-f", ...allTmpFiles], { timeout: 800 });
      } catch (_) {}

      if (this.alive && this.sessionId === launchSid) {
        const curTab = this.activeHerdrTabId();
        if (!this.hasVisibleFloatingEditor() && (!rp.ownerTab || !curTab || curTab === rp.ownerTab)) {
          this.focusSelf(cx);
        }
        this.notifyAll(cx);
        // Seamless multi-prompt auto-resume when running with breakpoints / Continue!
        if (!wasStopped && rp.isStep && rp.continueAfter && exitCode === 0) {
          const dbg = this.graph?.debug;
          if (dbg?.active && dbg.next_node_id != null && !dbg.paused_at_breakpoint) {
            await this.dispatchCmdAwait({ op: "debug_continue", force: true }, cx);
            if (!this.alive || this.sessionId !== launchSid) return;
            this.handlePendingInteractiveStep(cx, true);
            if (!this.graph?.debug?.paused_at_breakpoint && !this.graph?.debug?.pending_interactive && this.graph?.last_run) {
              this.sel = { nodeIds: [], wireIds: [] };
              this.inspectorOpen = true;
              this.scrollInspectorTo(0);
              this.liveOutScroll = 0;
              this.notifyAll(cx);
            }
          }
        }
      }
    }
  },

  runInMatrix(cx) {
    if (this.runPtyLaunching) return;
    if (this.runPty && !this.runPty.closed) {
      cx.spawn(async c => { await this.stopRunPtyAwait(c); });
      return;
    }
    if (this.textEdit) this.commitActiveTextEdit(cx, true);

    const hasMutating = this.graph?.gate_node_id == null && Boolean(this.graph?.guard_rail?.mutating_nodes?.length);
    if (hasMutating && !this.runHereConfirm) {
      this.runHereConfirm = true;
      this.statusMsg = {
        err: false,
        text: `Writes disk (${this.graph.guard_rail.mutating_nodes.join(", ")}). Click 'Confirm' or press ^R again.`,
      };
      this.notifyAll(cx);
      return;
    }
    const force = this.runHereConfirm;
    this.runHereConfirm = false;
    this.statusMsg = null;

    // 1. If mid-step OR active breakpoints exist, `Run` drives `DebugContinue` (pausing at breakpoints & interactive TUIs!)
    if (this.graph?.debug?.active || this.graph?.has_breakpoints) {
      this.dispatchCmd({ op: "debug_continue", force }, cx, (_view, c) => {
        this.handlePendingInteractiveStep(c, true);
        if (!this.graph?.debug?.paused_at_breakpoint && !this.graph?.debug?.pending_interactive && this.graph?.last_run) {
          this.sel = { nodeIds: [], wireIds: [] };
          this.inspectorOpen = true;
          this.scrollInspectorTo(0);
          this.liveOutScroll = 0;
        }
      });
      return;
    }

    // 2. If any active routed node is `effect="interactive"` (read/fzf/gum/nvim), launch floating Interactive PTY!
    if (this.graph?.has_interactive) {
      this.launchRunPty({
        cmd: this.graph?.bash || "",
        cwd: this.graph?.cwd || ".",
        title: this.graph?.title ? `Run · ${this.graph.title}` : "Interactive Run",
        isStep: false,
        nodeId: null,
        stdinFile: "",
        continueAfter: false,
      }, cx);
      return;
    }

    // 3. Fast headless execution inside Matrix
    this.dispatchCmd({ op: "run_in_matrix", force }, cx, () => {
      this.sel = { nodeIds: [], wireIds: [] };
      this.inspectorOpen = true;
      this.scrollInspectorTo(0);
      this.liveOutScroll = 0;
      this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", Boolean(this.runBtnHovered));
    });
  },

};
