// Strict FIFO Matrix command queue, session fencing, view application, wire pulse, and flag hints.
import { shared, exec, home, readTextFile, writeTextFile } from "herdr";
import { MATRIX_OPEN_KEY, matrixBin, clamp, safeJson } from "./theme.js";

const MAX_CMD_QUEUE = 16;

export const rpcMethods = {
  async loadFlagHintsAwait(nodeType, query, cx) {
    if (!this.alive || !nodeType) return;
    const q = String(query || "").trim();
    const key = `${nodeType}:${q}`;
    const gen = ++this.flagHintGen;
    if (this.flagHintCache?.has(key)) {
      this.flagHints = { nodeType, query: q, loading: false, items: this.flagHintCache.get(key) };
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      return;
    }
    this.flagHints = { nodeType, query: q, loading: true, items: [] };
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    try {
      const res = await exec(matrixBin(), ["flags", "--node-type", String(nodeType), "--query", q], { timeout: 1500 });
      if (!this.alive || gen !== this.flagHintGen) return;
      const items = res?.code === 0 && res.stdout?.trim() ? (safeJson(res.stdout.trim()) || []) : [];
      const bounded = Array.isArray(items) ? items.slice(0, 24) : [];
      if (this.flagHintCache) {
        if (this.flagHintCache.size >= 8) {
          const firstKey = this.flagHintCache.keys().next().value;
          if (firstKey !== undefined) this.flagHintCache.delete(firstKey);
        }
        this.flagHintCache.set(key, bounded);
      }
      this.flagHints = { nodeType, query: q, loading: false, items: bounded };
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    } catch (_) {
      if (this.alive && gen === this.flagHintGen) {
        this.flagHints = { nodeType, query: q, loading: false, items: [] };
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      }
    }
  },

  toggleFlagHints(node, cx) {
    if (!node?.supports_extra_flags) return;
    if (this.showFlagHints && this.flagHints?.nodeType === node.node_type) {
      this.showFlagHints = false;
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      return;
    }
    this.showFlagHints = true;
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    cx.spawn(async c => {
      await this.loadFlagHintsAwait(node.node_type, "", c);
    });
  },

  appendExtraFlag(node, flag, cx) {
    if (!node || !flag) return;
    // If the user is actively typing in `extra_flags`, read the live input, replace any trailing
    // incomplete `-...` token with `flag`, and cancel `textEdit` BEFORE dispatching so the 90ms blur never overwrites!
    let cur = String(node.extra_flags || "").trim();
    if (this.textEdit?.kind === "field" && this.textEdit.nodeId === node.id && this.textEdit.field === "extra_flags") {
      let liveVal = this.textEdit.value || "";
      try { if (this.textEdit.state) liveVal = this.textEdit.state.value(); } catch (_) {}
      cur = String(liveVal || "").trim();
      const toks = cur ? cur.split(/\s+/) : [];
      if (toks.length > 0 && toks[toks.length - 1].startsWith("-") && toks[toks.length - 1] !== flag) {
        toks.pop();
        cur = toks.join(" ");
      }
      this.cancelActiveTextEdit(cx, true);
    }
    const parts = cur ? cur.split(/\s+/) : [];
    if (parts.includes(flag)) return;
    const next = cur ? `${cur} ${flag}` : flag;
    this.setNodeField(node.id, "extra_flags", next, cx);
  },


  // ---- Strict FIFO Sequential Rust Command Queue (Zero Race Conditions!) ----

  syncFromOpenShared(cx) {
    const req = shared(MATRIX_OPEN_KEY);
    if (!req || typeof req !== "object") return;
    const reqAt = Number(req.at || 0);
    if (reqAt === this.lastOpenAt && this.graph) return;
    this.lastOpenAt = reqAt;
    this.openReq = req;
    const sid = req.sessionId
      ? String(req.sessionId)
      : req.mode === "container"
        ? `cnt-${req.terminal || "t"}-${req.blockId || "0"}-s${req.stage || 0}`
        : req.mode === "block"
          ? `blk-${req.terminal || "t"}-${req.blockId || "0"}`
          : `scratch-${req.tab || "main"}`;
    this.sessionId = sid;
    this.resetUiState(cx);
    // Resolve any pending awaiters from a previous session cleanly as null before switching sessions
    for (let i = 0; i < this.cmdQueue.length; i++) {
      try { this.cmdQueue[i]?.resolve?.(null); } catch (_) {}
    }
    this.cmdQueue = [];

    const openCmd = {
      op: "open_session",
      session_id: sid,
      mode: req.mode === "container" ? "container" : req.mode === "block" ? "block" : req.mode === "file" ? "file" : "scratch",
      cwd: req.cwd || home() || ".",
      cmd: req.cmd || null,
      file: req.file || null,
      spool_path: req.spoolPath || null,
      edited_stage: Boolean(req.editedStage),
      start_collapsed: Boolean(req.startCollapsed),
      resume: req.resume !== undefined ? Boolean(req.resume) : true,
      block_id: req.blockId != null ? Number(req.blockId) : null,
      stage: Number(req.stage || 0),
      exit_code: req.exitCode != null ? Number(req.exitCode) : null,
      total_lines: req.totalLines != null ? Number(req.totalLines) : null,
    };
    this.dispatchCmd(openCmd, cx, view => {
      this.openedRev = Number(view?.rev || 0);
      this.fitView();
    });
  },

  enqueueCmd(cmdObj, cx, onDone = null, resolve = null) {
    if (!this.alive) {
      if (resolve) resolve(null);
      return;
    }
    const sid = this.sessionId || "scratch";
    // Coalesce consecutive queued non-structural updates (`set_field`, `move_node`, `resize_node`, `move_nodes`)
    if (!resolve && !onDone && this.cmdQueue.length > 0) {
      const last = this.cmdQueue[this.cmdQueue.length - 1];
      if (last && !last.resolve && !last.onDone && last.sid === sid && last.cmdObj?.op === cmdObj?.op) {
        if (
          (cmdObj?.op === "set_field" && last.cmdObj.node_id === cmdObj.node_id && last.cmdObj.field === cmdObj.field)
          || ((cmdObj?.op === "move_node" || cmdObj?.op === "resize_node") && last.cmdObj.node_id === cmdObj.node_id)
        ) {
          last.cmdObj = cmdObj;
          return;
        }
        if (cmdObj?.op === "move_nodes" && Array.isArray(last.cmdObj.moves) && Array.isArray(cmdObj.moves)) {
          const byId = new Map();
          for (let i = 0; i < last.cmdObj.moves.length; i++) byId.set(last.cmdObj.moves[i].node_id, last.cmdObj.moves[i]);
          for (let i = 0; i < cmdObj.moves.length; i++) byId.set(cmdObj.moves[i].node_id, cmdObj.moves[i]);
          last.cmdObj = { ...cmdObj, moves: [...byId.values()] };
          return;
        }
      }
    }
    if (this.cmdQueue.length >= MAX_CMD_QUEUE) {
      // Never evict `open_session` or awaited ops if any coalescable op exists; drop newest non-structural op if full
      const dropIdx = this.cmdQueue.findIndex(
        it => !it.resolve && (it.cmdObj?.op === "set_field" || it.cmdObj?.op === "move_node" || it.cmdObj?.op === "resize_node" || it.cmdObj?.op === "move_nodes")
      );
      if (dropIdx >= 0) {
        this.cmdQueue.splice(dropIdx, 1);
      } else if (!resolve && (cmdObj?.op === "set_field" || cmdObj?.op === "move_node" || cmdObj?.op === "resize_node" || cmdObj?.op === "move_nodes")) {
        return;
      } else {
        const nonOpenIdx = this.cmdQueue.findIndex(it => it.cmdObj?.op !== "open_session");
        const evicted = this.cmdQueue.splice(nonOpenIdx >= 0 ? nonOpenIdx : 0, 1)[0];
        try { evicted?.resolve?.(null); } catch (_) {}
      }
    }
    this.cmdQueue.push({ cmdObj, sid, onDone, resolve });
    if (this.cmdRunning) return;
    this.drainCmdQueue(cx);
  },

  dispatchCmd(cmdObj, cx, onDone) {
    this.enqueueCmd(cmdObj, cx, onDone, null);
  },

  drainCmdQueue(cx) {
    if (!this.alive || this.cmdRunning || this.cmdQueue.length === 0) return;
    const runnerCx = cx?.spawn ? cx : this.rootCx;
    if (!runnerCx?.spawn) {
      while (this.cmdQueue.length > 0) {
        const it = this.cmdQueue.shift();
        try { it?.resolve?.(null); } catch (_) {}
      }
      return;
    }
    this.cmdRunning = true;
    try {
      runnerCx.spawn(async c => {
        try {
          while (this.alive && this.cmdQueue.length > 0) {
            const item = this.cmdQueue.shift();
            const reqSid = item.sid || this.sessionId || "scratch";
            let result = null;
            try {
              const op = item.cmdObj?.op;
              const timeout = (op === "run_in_matrix" || op === "debug_step" || op === "debug_continue") ? 30000 : 8000;
              const res = await exec(matrixBin(), ["cmd", "--session", reqSid, "--json", JSON.stringify(item.cmdObj)], { timeout });
              if (!this.alive) {
                try { item.resolve?.(null); } catch (_) {}
                break;
              }
              // Fence against stale session switch mid-flight!
              if (reqSid !== (this.sessionId || "scratch")) {
                try { item.resolve?.(null); } catch (_) {}
                continue;
              }
              const parsed = safeJson(res?.stdout);
              if (!parsed || parsed.error) {
                this.statusMsg = { err: true, text: parsed?.message || res?.stderr || "matrix-core failed" };
              } else {
                result = parsed;
                this.applyGraphView(parsed, c);
                if (item.onDone) item.onDone(parsed, c);
              }
            } catch (err) {
              if (!this.alive) {
                try { item.resolve?.(null); } catch (_) {}
                break;
              }
              if (reqSid === (this.sessionId || "scratch")) {
                this.statusMsg = { err: true, text: String(err?.message || err) };
              }
            }
            try { item.resolve?.(result); } catch (_) {}
            this.notifyAll(c);
          }
        } finally {
          this.cmdRunning = false;
          if (!this.alive) {
            while (this.cmdQueue.length > 0) {
              const it = this.cmdQueue.shift();
              try { it?.resolve?.(null); } catch (_) {}
            }
          } else if (this.cmdQueue.length > 0) {
            this.drainCmdQueue(c);
          }
        }
      });
    } catch (_) {
      this.cmdRunning = false;
      while (this.cmdQueue.length > 0) {
        const it = this.cmdQueue.shift();
        try { it?.resolve?.(null); } catch (_) {}
      }
    }
  },

  dispatchCmdAwait(cmdObj, cx) {
    if (!this.alive) return Promise.resolve(null);
    return new Promise(resolve => {
      this.enqueueCmd(cmdObj, cx, null, resolve);
    });
  },

  triggerWirePulse(cx) {
    if (!this.alive || !cx) return;
    this.pulseStartMs = Date.now();
    this.pulsePhase = 0.04;
    if (this.pulseRunning) return;
    this.pulseRunning = true;
    cx.spawn(async c => {
      try {
        while (this.alive) {
          const elapsed = Date.now() - this.pulseStartMs;
          if (elapsed >= 220) break;
          this.pulsePhase = clamp(elapsed / 220, 0.04, 1.0);
          try { if (this.overlay) c.notify(this.overlay); } catch (_) {}
          await c.sleep(20);
        }
      } finally {
        this.pulsePhase = 0;
        this.pulseRunning = false;
        if (this.alive) {
          try { if (this.overlay) c.notify(this.overlay); } catch (_) {}
        }
      }
    });
  },

  applyGraphView(view, cx = null) {
    const prevDataRev = this.graph?.data_rev ?? this.graph?.rev ?? 0;
    const nextDataRev = view?.data_rev ?? view?.rev ?? 0;
    const nodeById = new Map();
    const rawNodes = view?.nodes || [];
    for (let i = 0; i < rawNodes.length; i++) nodeById.set(rawNodes[i].id, rawNodes[i]);
    if (view && typeof view === "object") {
      view._nodeById = nodeById;
      const fset = new Set();
      const fpairs = view.snap_rules?.forbidden_pairs;
      if (Array.isArray(fpairs)) {
        for (let i = 0; i < fpairs.length; i++) fset.add(`${fpairs[i][0]}:${fpairs[i][1]}`);
      }
      view._forbiddenSet = fset;
    }
    this.graph = view;
    this.guardConfirm = false;
    const liveNodes = new Set((view.nodes || []).map(n => n.id));
    const liveWires = new Set((view.wires || []).map(w => w.id));
    this.sel.nodeIds = this.sel.nodeIds.filter(id => liveNodes.has(id));
    this.sel.wireIds = this.sel.wireIds.filter(id => liveWires.has(id));
    if (this.textEdit?.kind === "field" && !liveNodes.has(this.textEdit.nodeId)) {
      this.cancelActiveTextEdit(cx, true);
    }
    if ((this.hoverTarget?.kind === "node" || this.hoverTarget?.kind === "port" || this.hoverTarget?.kind === "resize") && !liveNodes.has(this.hoverTarget.node?.id)) {
      this.hoverTarget = null;
      this.hoverKey = "";
    } else if (this.hoverTarget?.kind === "wire") {
      const updated = (view.wires || []).find(w => w.id === this.hoverTarget.wire?.id);
      if (updated) this.hoverTarget = { ...this.hoverTarget, wire: updated };
      else {
        this.hoverTarget = null;
        this.hoverKey = "";
      }
    }
    if (this.drag) {
      const dk = this.drag.kind;
      const dragStale =
        ((dk === "node" || dk === "resize_node") && this.drag.node && !liveNodes.has(this.drag.node.id))
        || ((dk === "scroll_tap" || dk === "scrub_stepper") && !liveNodes.has(this.drag.nodeId))
        || (dk === "wire" && !liveNodes.has(this.drag.fromNodeId))
        || ((dk === "wire_click" || dk === "unplug" || dk === "pwire_move" || dk === "pwire_resize") && !liveWires.has(this.drag.wireId));
      if (dragStale) {
        if (cx) this.cancelDrag(cx);
        else this.drag = null;
      }
    }
    let focusedPwireDeleted = false;
    if (this.pinnedWires) {
      for (const [wid, st] of Array.from(this.pinnedWires.entries())) {
        if (!liveWires.has(wid)) {
          if (st?.searchFocused) focusedPwireDeleted = true;
          this.pinnedWires.delete(wid);
          this.disposePinnedWireState(st, cx);
        }
      }
    }
    if (focusedPwireDeleted && cx && !this.activePinnedWireSearch()) {
      this.focusSelf(cx);
    }
    if (this.scopeScroll) {
      for (const k of Object.keys(this.scopeScroll)) {
        if (!liveNodes.has(Number(k))) delete this.scopeScroll[k];
      }
    }
    if (this.tapOpts) {
      for (const k of Object.keys(this.tapOpts)) {
        if (!liveNodes.has(Number(k))) delete this.tapOpts[k];
      }
    }
    // Only fire signal pulse beads when data/topology/execution changed (NEVER on pure MoveNode/ResizeNode!)
    if (cx && nextDataRev !== prevDataRev && nextDataRev !== this.lastPulseDataRev) {
      this.lastPulseDataRev = nextDataRev;
      if (prevDataRev > 0 && (view.wires || []).some(w => w.state === "active")) {
        this.triggerWirePulse(cx);
      }
    }

    const firstErr = (view.problems || []).find(p => p.severity === "error");
    if (firstErr) {
      this.statusMsg = { err: true, text: firstErr.message };
    } else if (this.statusMsg?.err) {
      this.statusMsg = null;
    }

    this.syncNvimState();
  },

  async dumpTempJson(path, obj) {
    if (typeof path !== "string" || !path.startsWith("/tmp/") || path.includes("..")) return;
    try {
      const prev = await readTextFile(path).catch(() => null);
      await writeTextFile(path, JSON.stringify(obj), prev);
    } catch (_) {}
  },

};
