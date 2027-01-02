// Root Matrix view — Option 2: UI-agnostic semantic Rust engine (`matrix-core`)
// + 4-view zero-leak local 60 FPS GPUI painter.
//   - Strict FIFO command queue (zero concurrent session-write races!)
//   - Exact Bitwig Grid scroll/zoom/pan model + OS grab/grabbing hand cursor
//   - Interactive viewport minimap, resizable inspector splitter, wire-only marquee,
//     and centered modal confirmation dialog for deleting custom nodes.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex, InputState, Input, EditorState, ScrollHandle } from "gpui-base";
import {
  shared, setShared, run, exec, hc, openOverlay, closeOverlay, terminals,
  nextCommand, home, spaces, checking, settings as hostSettings,
} from "herdr";
import {
  BG, HEADER_BG, PANEL_BG, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, RED, VIOLET, SKY,
  ICON_MATRIX, ICON_MODS, ICON_BASH, ICON_INSPECTOR, ICON_CLOSE, ICON_PLAY, ICON_STEP, ICON_RESET, ICON_STOP, ICON_LOCK, ICON_UNLOCK,
  HEADER_H, BASH_BAR_H, PALETTE_H, SUBGRID_BAR_H, SPLITTER_W,
  GRID_UNIT, WIRE_SNAP_RADIUS, MIN_ZOOM, MAX_ZOOM, MIN_INSP_W, MAX_INSP_W,
  MATRIX_OPEN_KEY, MATRIX_DONE_KEY, MATRIX_SCRATCH_KEY, MATRIX_BAR_KEY, MATRIX_NVIM_STATE_KEY, MATRIX_RUN_PTY_KEY,
  FILES_DRAG_KEY, HINT_KEY, KB_TOOK_KEY,
  KEY_CONTEXT, KEY_CONTEXT_EDIT, KEYS_BOUND_KEY, BINDINGS,
  uiZoom, matrixBin, familyColor, alpha, clamp, gridSpecForZoom, snapGridUnits,
  screenToWorld, nodeScreenRect, findPortHighlightTarget, findInvalidPortTarget,
  findWireInsertTarget, findModuleDropTarget, classifyDropIntent, snapVerticalFlush, hitTestWire, hitTestStage,
  marqueeHitTest, knifeTrailHitWires, previewCollisionShifts, previewRightwardShifts,
  kindsCompatible, minimapGeometry, portScreenPos, decodeB64UrlUtf8,
  sanitizeDroppedPaths, formatPathForCwd, safeText, truncate,
} from "./theme.js";
import { PaletteView } from "./palette.js";
import { CanvasView } from "./canvas.js";
import { OverlayView } from "./overlay.js";
import { InspectorView } from "./inspector.js";

const MAX_CMD_QUEUE = 16;
const MAX_NVIM_EDITORS = 4;

export default class MatrixView extends View {
  init(_p, cx) {
    this.alive = true;
    this.handle = cx.focus_handle();

    if (!globalThis[KEYS_BOUND_KEY]) {
      try {
        cx.bind_keys(BINDINGS);
        globalThis[KEYS_BOUND_KEY] = true;
      } catch (_) {}
    }

    // Fixed scalar state — zero growing maps/arrays, zero polling loops
    this.graph = null;
    this.sessionId = "scratch";
    this.openReq = null;
    this.lastOpenAt = 0;
    this.camera = { panX: 48, panY: 42, zoom: 1.0 };
    this.canvasSize = { w: 960, h: 520 };
    this.rootWinOrigin = { x: 0, y: 0 };
    this.rootOriginValid = false;
    this.stageWinOrigin = { x: 382, y: 248 };
    this.stageOriginValid = false;
    this.inspectorWidth = 376;
    this.splitterHover = false;
    this.sel = { nodeIds: [], wireIds: [] };
    this.drag = null;
    this.hoverTarget = null;
    this.hoverKey = "";
    this.hoveredScrollbar = null;
    this.pinnedWires = new Map();
    this.nvimEditors = new Map();
    this.activeNvimId = null;
    this.nvimSeq = 0;
    this.nvimLaunching = false;
    this.runPty = null;
    this.expandedSections = new Set();
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.pathSuggestGen = 0;
    this.pathSuggestIdx = 0;
    this.tapOpts = {};
    this.inspOutWrap = false;
    this.inspOutCopiedAt = 0;
    this.altDown = false;
    this.panReady = false;
    this.pulseStartMs = 0;
    this.pulsePhase = 0;
    this.pulseRunning = false;
    this.lastPulseDataRev = 0;
    this.showGrid = true;
    this.inspScrollSeq = 0;
    this.inspScrollTarget = null;
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
    this.stderrScroll = 0;
    this.liveOutTab = "output";
    this.scopeScroll = {};
    this.runHereConfirm = false;
    this.quickAdd = null;
    this.catEdit = null;
    this.catMenu = null;
    this.palNodeMenu = null;
    this.dragHoverCat = null;
    this.lastEmptyClickAt = 0;
    this.lastEmptyClickPt = null;
    this.deleteModal = null;
    this.closeModal = null;
    this.openedRev = 0;
    this.textEdit = null;
    this.saveNodeNameDraft = "my-node";
    this.paletteOpen = true;
    this.paletteQuery = "";
    this.paletteScrollX = 0;
    this.inspectorOpen = true;
    this.bashBarOpen = false;
    this.activeCat = "all";
    this.lastClickNodeId = null;
    this.lastClickAt = 0;
    this.cmdQueue = [];
    this.cmdRunning = false;
    this.statusMsg = null;
    this.guardConfirm = false;
    this.showFlagHints = false;
    this.flagHints = null;
    this.flagHintCache = new Map();

    // Capture MatrixView's own root Task cx (via 0ms timer in init):
    // a Task cx's bare notify() redraws MatrixView even when invoked from child views
    // (PaletteView, CanvasView, OverlayView, InspectorView) whose own cx only redraws themselves!
    this.rootCx = null;
    this.rootNotifyPending = false;
    if (!checking()) {
      cx?.timer?.after?.(0, c => {
        if (!this.alive) return;
        this.rootCx = c;
        if (this.rootNotifyPending) {
          this.rootNotifyPending = false;
          try { c.notify(); } catch (_) {}
        }
      });
    }

    // 4 retained nested child views (always wrapped in sized div()s!)
    this.palette = cx.new(PaletteView, { host: this });
    this.canvas = cx.new(CanvasView, { host: this });
    this.overlay = cx.new(OverlayView, { host: this });
    this.inspector = cx.new(InspectorView, { host: this });

    if (!checking()) {
      this.startCommandLoop(cx);
      this.syncFromOpenShared(cx);
    }
  }

  close() {
    this.alive = false;
    this.clearGlobalHints();
    try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
    try { this.handle?.release?.(); } catch (_) {}
    try { this.textEdit?.state?.release?.(); } catch (_) {}
    try { this.quickAdd?.inputState?.release?.(); } catch (_) {}
    try { this.catEdit?.state?.release?.(); } catch (_) {}
    this.handle = null;
    this.graph = null;
    this.drag = null;
    this.hoverTarget = null;
    this.hoveredScrollbar = null;
    this.clearPinnedWires(null, true);
    this.pinnedWires = null;
    this.closeAllFloatingEditors(null, true);
    this.stopRunPtySync();
    try { this.nvimEditors?.clear?.(); } catch (_) {}
    this.nvimEditors = null;
    this.activeNvimId = null;
    try { this.expandedSections?.clear?.(); } catch (_) {}
    this.expandedSections = null;
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.tapOpts = {};
    this.pulseRunning = false;
    this.pulsePhase = 0;
    this.quickAdd = null;
    this.catEdit = null;
    this.catMenu = null;
    this.palNodeMenu = null;
    this.dragHoverCat = null;
    this.rootCx = null;
    this.rootNotifyPending = false;
    this.deleteModal = null;
    this.closeModal = null;
    this.textEdit = null;
    this.openReq = null;
    this.scopeScroll = {};
    this.cmdQueue = [];
    try { this.flagHintCache?.clear?.(); } catch (_) {}
    this.flagHintCache = null;
    this.flagHints = null;
    this.showFlagHints = false;
    this.palette = null;
    this.canvas = null;
    this.overlay = null;
    this.inspector = null;
  }

  setGlobalHint(id, text, key, on) {
    try {
      const now = shared(HINT_KEY) ?? [];
      const rest = Array.isArray(now) ? now.filter(x => x.id !== id) : [];
      const next = on
        ? [...rest, { id, text: String(text || ""), key: String(key || ""), depth: 1, overlay: null, from: "matrix" }]
        : rest;
      if (JSON.stringify(next) !== JSON.stringify(now)) {
        setShared(HINT_KEY, next);
      }
    } catch (_) {}
  }

  clearGlobalHints() {
    try {
      const now = shared(HINT_KEY) ?? [];
      if (Array.isArray(now) && now.some(x => x.from === "matrix")) {
        setShared(HINT_KEY, now.filter(x => x.from !== "matrix"));
      }
    } catch (_) {}
  }

  startCommandLoop(cx) {
    cx.spawn(async c => {
      while (this.alive) {
        let cmd;
        try {
          cmd = await nextCommand();
        } catch (_) {
          break;
        }
        if (!this.alive || !cmd) break;
        if (cmd === "focus") {
          this.syncFromOpenShared(c);
          this.syncNvimTabVisibility(c);
          // Don't steal focus away from a visible live embedded Neovim floating window!
          if (!this.hasVisibleFloatingEditor()) {
            this.focusSelf(c);
          } else {
            this.publishHintBar();
            c?.notify?.();
          }
        } else if (typeof cmd === "string" && cmd.startsWith("ipc:")) {
          await this.handleIpc(cmd.slice(4), c);
        }
      }
    });
  }

  focusSelf(cx) {
    try { this.handle?.focus?.(); } catch (_) {}
    try { setShared(KB_TOOK_KEY, Date.now()); } catch (_) {}
    this.publishHintBar();
    cx?.notify?.();
  }

  publishHintBar() {
    const mode = this.openReq?.mode || "scratch";
    const bar = {
      badge: "MATRIX",
      keys: [
        ["^r", "run here"],
        ["escape", "close"],
        ["m", "mute"],
        ["s", "gate"],
        ["/", "search"],
        ["ctrl+wheel", "zoom"],
        ["^d", "dup"],
        ["^z", "undo"],
      ],
    };
    try { setShared(MATRIX_BAR_KEY, bar); } catch (_) {}
  }

  notifyRoot(cx = null) {
    if (!this.alive) return;
    if (this.rootCx) {
      try { this.rootCx.notify(); } catch (_) {}
    } else {
      this.rootNotifyPending = true;
    }
    try { if (cx) cx.notify(); } catch (_) {}
  }

  notifyAll(cx) {
    if (!this.alive) return;
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.overlay) cx.notify(this.overlay); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    this.notifyRoot(cx);
  }

  notifyOverlayOnly(cx) {
    if (!this.alive || !this.overlay) return;
    try { cx.notify(this.overlay); } catch (_) {}
  }

  async loadFlagHintsAwait(nodeType, query, cx) {
    if (!this.alive || !nodeType) return;
    const q = String(query || "").trim();
    const key = `${nodeType}:${q}`;
    if (this.flagHintCache?.has(key)) {
      this.flagHints = { nodeType, query: q, items: this.flagHintCache.get(key) };
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      return;
    }
    try {
      const res = await exec(matrixBin(), ["flags", "--node-type", String(nodeType), "--query", q], { timeout: 1500 });
      if (!this.alive) return;
      const items = res?.code === 0 && res.stdout?.trim() ? (safeJson(res.stdout.trim()) || []) : [];
      const bounded = Array.isArray(items) ? items.slice(0, 24) : [];
      if (this.flagHintCache) {
        if (this.flagHintCache.size >= 8) {
          const firstKey = this.flagHintCache.keys().next().value;
          if (firstKey !== undefined) this.flagHintCache.delete(firstKey);
        }
        this.flagHintCache.set(key, bounded);
      }
      this.flagHints = { nodeType, query: q, items: bounded };
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    } catch (_) {}
  }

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
  }

  appendExtraFlag(node, flag, cx) {
    if (!node || !flag) return;
    const cur = String(node.extra_flags || "").trim();
    const parts = cur ? cur.split(/\s+/) : [];
    if (parts.includes(flag)) return;
    const next = cur ? `${cur} ${flag}` : flag;
    this.setNodeField(node.id, "extra_flags", next, cx);
  }

  focusNodeById(nodeId, cx) {
    const node = (this.graph?.nodes || []).find(n => n.id === nodeId);
    if (!node) return;
    this.sel = { nodeIds: [nodeId], wireIds: [] };
    this.inspectorOpen = true;
    this.scrollInspectorTo(0);
    const z = this.camera.zoom || 1;
    const vw = this.canvasSize.w || 960;
    const vh = this.canvasSize.h || 520;
    const cxW = (node.gx + (node.gw || 16) / 2) * GRID_UNIT;
    const cyW = (node.gy + (node.gh || 9) / 2) * GRID_UNIT;
    this.camera.panX = Math.round(vw / 2 - cxW * z);
    this.camera.panY = Math.round(vh / 2 - cyW * z);
    this.notifyAll(cx);
  }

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
    this.sel = { nodeIds: [], wireIds: [] };
    this.drag = null;
    this.closeQuickAdd(cx, true);
    this.cancelCatEdit(cx, true);
    this.catMenu = null;
    this.palNodeMenu = null;
    this.dragHoverCat = null;
    this.deleteModal = null;
    this.closeModal = null;
    this.openedRev = 0;
    this.cancelActiveTextEdit(cx, true);
    this.guardConfirm = false;
    this.runHereConfirm = false;
    this.scrollInspectorTo(0);
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
    this.stderrScroll = 0;
    this.liveOutTab = "output";
    this.scopeScroll = {};
    this.tapOpts = {};
    this.clearPinnedWires(cx, true);
    this.closeAllFloatingEditors(cx, true);
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.lastPulseDataRev = 0;
    this.statusMsg = null;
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
  }

  dispatchCmd(cmdObj, cx, onDone) {
    if (!this.alive) return;
    if (this.cmdQueue.length >= MAX_CMD_QUEUE) {
      this.cmdQueue.shift();
    }
    this.cmdQueue.push({ cmdObj, onDone });
    if (this.cmdRunning) return;
    this.drainCmdQueue(cx);
  }

  drainCmdQueue(cx) {
    if (!this.alive || this.cmdRunning || this.cmdQueue.length === 0) return;
    this.cmdRunning = true;
    cx.spawn(async c => {
      try {
        while (this.alive && this.cmdQueue.length > 0) {
          const item = this.cmdQueue.shift();
          const sid = this.sessionId || "scratch";
          try {
            const res = await exec(matrixBin(), ["cmd", "--session", sid, "--json", JSON.stringify(item.cmdObj)]);
            if (!this.alive) break;
            const parsed = safeJson(res?.stdout);
            if (!parsed || parsed.error) {
              this.statusMsg = { err: true, text: parsed?.message || res?.stderr || "matrix-core failed" };
            } else {
              this.applyGraphView(parsed, c);
              if (item.onDone) item.onDone(parsed);
            }
          } catch (err) {
            if (!this.alive) break;
            this.statusMsg = { err: true, text: String(err?.message || err) };
          }
          this.notifyAll(c);
        }
      } finally {
        this.cmdRunning = false;
      }
    });
  }

  async dispatchCmdAwait(cmdObj, cx) {
    // Wait briefly if queue is draining so IPC commands never race user clicks
    let waits = 0;
    while (this.cmdRunning && waits < 60) {
      if (cx?.sleep) await cx.sleep(15);
      else break;
      waits++;
    }
    if (!this.alive) return null;
    this.cmdRunning = true;
    try {
      const sid = this.sessionId || "scratch";
      const res = await exec(matrixBin(), ["cmd", "--session", sid, "--json", JSON.stringify(cmdObj)]);
      if (!this.alive) return null;
      const parsed = safeJson(res?.stdout);
      if (parsed && !parsed.error) {
        this.applyGraphView(parsed, cx);
        this.notifyAll(cx);
        return parsed;
      }
      this.statusMsg = { err: true, text: parsed?.message || res?.stderr || "command failed" };
      this.notifyAll(cx);
      return null;
    } finally {
      this.cmdRunning = false;
      if (this.alive && this.cmdQueue.length > 0) {
        this.drainCmdQueue(cx);
      }
    }
  }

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
          try { if (this.canvas) c.notify(this.canvas); } catch (_) {}
          await c.sleep(20);
        }
      } finally {
        this.pulsePhase = 0;
        this.pulseRunning = false;
        if (this.alive) {
          try { if (this.canvas) c.notify(this.canvas); } catch (_) {}
        }
      }
    });
  }

  applyGraphView(view, cx = null) {
    const prevDataRev = this.graph?.data_rev ?? this.graph?.rev ?? 0;
    const nextDataRev = view?.data_rev ?? view?.rev ?? 0;
    this.graph = view;
    this.guardConfirm = false;
    const liveNodes = new Set((view.nodes || []).map(n => n.id));
    const liveWires = new Set((view.wires || []).map(w => w.id));
    this.sel.nodeIds = this.sel.nodeIds.filter(id => liveNodes.has(id));
    this.sel.wireIds = this.sel.wireIds.filter(id => liveWires.has(id));
    if (this.hoverTarget?.kind === "node" && !liveNodes.has(this.hoverTarget.node?.id)) {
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
    if (this.pinnedWires) {
      for (const [wid, st] of Array.from(this.pinnedWires.entries())) {
        if (!liveWires.has(wid)) {
          this.pinnedWires.delete(wid);
          this.disposePinnedWireState(st, cx);
        }
      }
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

    if (view.scratch?.path) {
      try {
        setShared(MATRIX_SCRATCH_KEY, {
          path: view.scratch.path,
          name: view.scratch.name,
          rev: view.rev,
          bash: view.bash || "",
          at: Date.now(),
        });
      } catch (_) {}
    }
    this.syncNvimState();
  }

  // ---- Automated Visual-Test IPC (100% isolated, zero wtype) ----------------

  async handleIpc(raw, cx) {
    const msg = safeJson(decodeB64UrlUtf8(raw)) || safeJson(raw);
    if (!msg) return;
    if (msg.action === "sync") {
      this.syncFromOpenShared(cx);
      return;
    }
    if (msg.action === "run_pty") {
      if (msg.op === "stop") {
        await this.stopRunPtyAwait(cx);
      } else if (msg.op === "send_keys" && typeof msg.keys === "string" && this.runPty?.tid) {
        try { await hc(["send", this.runPty.tid, msg.keys]); } catch (_) {}
      }
      if (typeof msg.dumpTo === "string" && msg.dumpTo.startsWith("/tmp/")) {
        const rp = this.runPty;
        const payload = JSON.stringify(rp ? {
          running: !rp.closed,
          tid: rp.tid,
          overlayId: rp.overlayId,
          isStep: Boolean(rp.isStep),
          nodeId: rp.nodeId ?? null,
          title: rp.title,
        } : {
          running: false,
          lastRun: this.graph?.last_run || null,
          debug: this.graph?.debug || null,
        });
        try {
          await exec("sh", ["-c", 'printf "%s" "$2" > "$1"', "--", msg.dumpTo, payload], { timeout: 1000 });
        } catch (_) {}
      }
      return;
    }
    if (msg.action === "nvim_editor") {
      const targetId = typeof msg.editorId === "string" ? msg.editorId : null;
      if (msg.op === "tab" && msg.tab) {
        await this.switchNvimTabAwait(String(msg.tab), cx, targetId);
      } else if (msg.op === "toggle_split") {
        await this.toggleNvimSplitAwait(cx, targetId);
      } else if (msg.op === "toggle_fullscreen") {
        await this.toggleNvimFullscreenAwait(cx, targetId);
      } else if (msg.op === "resize") {
        await this.resizeNvimOverlayAwait(Number(msg.width), Number(msg.height), Boolean(msg.done), cx, targetId);
      } else if (msg.op === "send_keys" && typeof msg.keys === "string") {
        const ed = this.resolveNvimEditor(targetId);
        if (ed && !ed.closed) {
          try {
            await exec("nvim", ["--server", ed.sock, "--remote-send", msg.keys], { timeout: 1500 });
            if (cx?.sleep) await cx.sleep(160);
            await this.refreshNvimDirtyStateAwait(ed);
          } catch (_) {}
        }
      } else if (msg.op === "close") {
        await this.requestCloseNvimEditorAwait(cx, targetId);
      } else if (msg.op === "close_save") {
        await this.closeNvimEditorAwait(cx, { editorId: targetId, save: true, quiet: false });
      } else if (msg.op === "close_discard") {
        await this.closeNvimEditorAwait(cx, { editorId: targetId, save: false, discardNew: true, quiet: false });
      } else if (msg.op === "close_all") {
        await this.closeAllFloatingEditorsAwait(cx, false);
      } else if (msg.op === "cancel_close") {
        const ed = this.resolveNvimEditor(targetId);
        if (ed && !ed.closed) {
          ed.confirmClose = false;
          this.syncNvimState();
        }
      } else if (msg.op === "open") {
        if (msg.newNode === true) {
          const targetFamily = this.defaultUnlockedCategoryId(msg.family || null);
          await this.openNvimEditorAwait(null, { isNew: true, family: targetFamily, tab: msg.tab || "bash", split: Boolean(msg.split), fullscreen: Boolean(msg.fullscreen) }, cx);
        } else if (msg.nodeId != null) {
          const node = (this.graph?.nodes || []).find(n => n.id === Number(msg.nodeId));
          if (node) await this.openNvimEditorAwait(node, { tab: msg.tab || "bash", split: Boolean(msg.split), fullscreen: Boolean(msg.fullscreen) }, cx);
        }
      }
      if (typeof msg.dumpTo === "string" && msg.dumpTo.startsWith("/tmp/")) {
        const ed = this.resolveNvimEditor(targetId);
        const allOpen = this.nvimEditors ? [...this.nvimEditors.values()].filter(e => !e.closed) : [];
        const payload = JSON.stringify(ed ? {
          open: !ed.closed,
          openCount: allOpen.length,
          openEditors: allOpen.map(e => ({ editorId: e.editorId, nodeType: e.nodeType, tid: e.tid, dirty: Boolean(e.dirty), overlayId: e.overlayId })),
          editorId: ed.editorId,
          nodeId: ed.nodeId,
          nodeType: ed.nodeType,
          tab: ed.tab,
          split: Boolean(ed.split),
          fullscreen: Boolean(ed.fullscreen),
          dirty: Boolean(ed.dirty),
          confirmClose: Boolean(ed.confirmClose),
          hiddenByTab: Boolean(ed.hiddenByTab),
          width: ed.width,
          height: ed.height,
          tid: ed.tid,
          overlayId: ed.overlayId,
          dir: ed.paths?.dir || null,
          error: ed.error,
        } : { open: false, openCount: 0, openEditors: [] });
        try {
          await exec("sh", ["-c", 'printf "%s" "$2" > "$1"', "--", msg.dumpTo, payload], { timeout: 1000 });
        } catch (_) {}
      }
      return;
    }
    if (msg.action === "cmd" && msg.payload) {
      if (msg.payload.op === "open_session" && msg.payload.session_id) {
        this.sessionId = String(msg.payload.session_id);
        this.sel = { nodeIds: [], wireIds: [] };
      }
      await this.dispatchCmdAwait(msg.payload, cx);
      if (msg.fit) {
        this.fitView();
        this.notifyAll(cx);
      }
      return;
    }
    if (msg.action === "select") {
      this.sel = {
        nodeIds: Array.isArray(msg.node_ids) ? msg.node_ids : [],
        wireIds: Array.isArray(msg.wire_ids) ? msg.wire_ids : [],
      };
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "ui") {
      if (typeof msg.palette === "boolean") this.paletteOpen = msg.palette;
      if (typeof msg.inspector === "boolean") this.inspectorOpen = msg.inspector;
      if (typeof msg.cat === "string") this.activeCat = msg.cat;
      if (typeof msg.query === "string") {
        this.paletteQuery = msg.query;
        this.paletteScrollX = 0;
      }
      if (msg.fit) this.fitView();
      if (typeof msg.zoom === "number") this.camera.zoom = clamp(msg.zoom, MIN_ZOOM, MAX_ZOOM);
      if (msg.pan && typeof msg.pan === "object") {
        if (typeof msg.pan.x === "number") this.camera.panX = msg.pan.x;
        if (typeof msg.pan.y === "number") this.camera.panY = msg.pan.y;
        if (typeof msg.pan.dx === "number") this.camera.panX += msg.pan.dx;
        if (typeof msg.pan.dy === "number") this.camera.panY += msg.pan.dy;
      }
      if (typeof msg.inspectorWidth === "number") {
        const nextW = clamp(Math.round(msg.inspectorWidth), MIN_INSP_W, MAX_INSP_W);
        if (nextW !== this.inspectorWidth) {
          const deltaW = nextW - this.inspectorWidth;
          this.inspectorWidth = nextW;
          if (this.inspectorOpen) {
            this.camera.panX = Math.round(this.camera.panX - deltaW);
            this.stageWinOrigin = { x: this.stageWinOrigin.x + deltaW, y: this.stageWinOrigin.y };
          }
        }
      }
      if (typeof msg.bashBar === "boolean") this.bashBarOpen = msg.bashBar;
      if (typeof msg.showGrid === "boolean") this.showGrid = msg.showGrid;
      if (typeof msg.liveOutTab === "string") {
        this.liveOutTab = msg.liveOutTab;
        this.liveOutScroll = 0;
      }
      if (typeof msg.liveOutScroll === "number") this.liveOutScroll = Math.max(0, Math.round(msg.liveOutScroll));
      if (typeof msg.showFlagHints === "boolean") {
        this.showFlagHints = msg.showFlagHints;
        if (msg.showFlagHints) {
          const selNode = (this.graph?.nodes || []).find(n => this.sel.nodeIds.includes(n.id));
          if (selNode?.supports_extra_flags) {
            await this.loadFlagHintsAwait(selNode.node_type, "", cx);
          }
        }
      }
      if (msg.inspScrollTarget !== undefined) this.scrollInspectorTo(msg.inspScrollTarget);
      if (msg.runHere === true) {
        await this.dispatchCmdAwait({ op: "run_in_matrix", force: Boolean(msg.force) }, cx);
        this.sel = { nodeIds: [], wireIds: [] };
        this.inspectorOpen = true;
        this.scrollInspectorTo(0);
        this.liveOutScroll = 0;
      }
      if (msg.runInteractive === true) {
        this.runHereConfirm = Boolean(msg.force);
        this.runInMatrix(cx);
      }
      if (msg.toggleBreakpoint != null) {
        await this.dispatchCmdAwait({ op: "toggle_breakpoint", node_id: Number(msg.toggleBreakpoint) }, cx);
      }
      if (msg.debugStep === true) {
        await this.dispatchCmdAwait({ op: "debug_step" }, cx);
        this.handlePendingInteractiveStep(cx, false);
      }
      if (msg.debugContinue === true) {
        await this.dispatchCmdAwait({ op: "debug_continue" }, cx);
        this.handlePendingInteractiveStep(cx, true);
      }
      if (msg.debugReset === true) {
        await this.stopRunPtyAwait(cx);
        await this.dispatchCmdAwait({ op: "debug_reset" }, cx);
      }
      if (typeof msg.setSessionCwd === "string") {
        await this.dispatchCmdAwait({ op: "set_session_cwd", cwd: msg.setSessionCwd }, cx);
      }
      if (typeof msg.openPalNodeMenu === "string") {
        const allPal = (this.graph?.palette || []).flatMap(c => c.nodes || []);
        const pn = allPal.find(n => n.node_type === msg.openPalNodeMenu);
        if (pn) {
          this.openPaletteNodeMenu(pn, { position: { x: 320, y: 145 } }, cx);
        }
      } else if (msg.openPalNodeMenu === false) {
        this.closePaletteNodeMenu(cx);
      }
      if (typeof msg.dumpStateTo === "string" && msg.dumpStateTo.startsWith("/tmp/")) {
        const payload = JSON.stringify({
          cwd: this.graph?.cwd || "",
          orig_cwd: this.graph?.orig_cwd || "",
          bash: this.graph?.bash || "",
          has_interactive: Boolean(this.graph?.has_interactive),
          has_breakpoints: Boolean(this.graph?.has_breakpoints),
          debug: this.graph?.debug || null,
          last_run: this.graph?.last_run || null,
          zoom: this.camera?.zoom ?? 1,
          nodes: (this.graph?.nodes || []).map(n => ({
            id: n.id,
            node_type: n.node_type,
            breakpoint: Boolean(n.breakpoint),
            debug_state: n.debug_state || null,
          })),
        });
        try {
          await exec("sh", ["-c", 'printf "%s" "$2" > "$1"', "--", msg.dumpStateTo, payload], { timeout: 1000 });
        } catch (_) {}
      }
      if (typeof msg.centerNodeId === "number") {
        const cn = (this.graph?.nodes || []).find(n => n.id === msg.centerNodeId);
        if (cn) {
          const z = this.camera.zoom || 1;
          const cxW = (cn.gx + (cn.gw || 16) / 2) * GRID_UNIT;
          const cyW = (cn.gy + (cn.gh || 9) / 2) * GRID_UNIT;
          this.camera.panX = Math.round((this.canvasSize.w || 960) / 2 - cxW * z);
          this.camera.panY = Math.round((this.canvasSize.h || 520) / 2 - cyW * z);
        }
      }
      if (msg.gateNodeId !== undefined) {
        await this.dispatchCmdAwait({ op: "set_gate", node_id: msg.gateNodeId === null ? null : Number(msg.gateNodeId) }, cx);
      }
      if (msg.toggleCategoryLock && typeof msg.toggleCategoryLock === "object") {
        await this.dispatchCmdAwait({
          op: "toggle_category_lock",
          id: String(msg.toggleCategoryLock.id || ""),
          locked: Boolean(msg.toggleCategoryLock.locked),
        }, cx);
      }
      if (msg.moveNodeToCategory && typeof msg.moveNodeToCategory === "object") {
        await this.dispatchCmdAwait({
          op: "move_node_to_category",
          node_type: String(msg.moveNodeToCategory.nodeType || ""),
          target_category: String(msg.moveNodeToCategory.targetCategory || ""),
        }, cx);
      }
      if (msg.copyNodeToCategory && typeof msg.copyNodeToCategory === "object") {
        await this.dispatchCmdAwait({
          op: "copy_node_to_category",
          node_id: Number(msg.copyNodeToCategory.nodeId),
          target_category: String(msg.copyNodeToCategory.targetCategory || ""),
        }, cx);
      }
      if (typeof msg.inspectorOpen === "boolean" && msg.inspectorOpen !== this.inspectorOpen) {
        this.toggleInspector(cx);
      }
      if (msg.previewPaletteGhost && typeof msg.previewPaletteGhost === "object") {
        const pg = msg.previewPaletteGhost;
        if (pg.clear) {
          this.drag = null;
        } else {
          const allPal = (this.graph?.palette || []).flatMap(c => c.nodes || []);
          const pNode = allPal.find(n => n.node_type === pg.nodeType) || allPal[0];
          if (pNode) {
            const gwU = pNode.default_gw || 16;
            const ghU = pNode.default_gh || 8;
            let rawGx = Number(pg.gx ?? 22);
            let rawGy = Number(pg.gy ?? 14);
            let sx = Math.round((rawGx + gwU / 2) * GRID_UNIT * (this.camera.zoom || 1) + this.camera.panX);
            let sy = Math.round((rawGy + ghU / 2) * GRID_UNIT * (this.camera.zoom || 1) + this.camera.panY);
            if (pg.targetNodeId != null) {
              const tn = (this.graph?.nodes || []).find(n => n.id === Number(pg.targetNodeId));
              if (tn) {
                const r = nodeScreenRect(tn, this.camera);
                if (pg.mode === "port" && pg.portId) {
                  const pt = portScreenPos(tn, String(pg.portId), pg.portSide === "out" ? "out" : "in", this.camera);
                  sx = pt.x;
                  sy = pt.y;
                } else if (pg.mode === "edge") {
                  sx = pg.side === "left" ? r.x + 2 : r.x + r.w - 2;
                  sy = r.y + r.h / 2;
                } else if (pg.mode === "body") {
                  sx = r.x + r.w / 2;
                  sy = r.y + r.h / 2;
                }
                const wpt = screenToWorld(sx, sy, this.camera);
                rawGx = snapGridUnits((wpt.x - (gwU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
                rawGy = snapGridUnits((wpt.y - (ghU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
              }
            }
            const intent = classifyDropIntent(this.graph, this.camera, sx, sy, {
              dragName: pNode.name,
              dragNodeType: pNode.node_type,
              dragGx: rawGx,
              dragGy: rawGy,
              dragGw: gwU,
              dragGh: ghU,
              dragPortsIn: pNode.ports_in_view || pNode.ports_in || [],
              dragPortsOut: pNode.ports_out_view || pNode.ports_out || [],
              excludeNodeId: null,
              autoWire: pg.shift ? false : true,
              allowSplice: true,
            });
            const dockTarget = intent.kind === "module_edge" ? intent.dockTarget : null;
            const snapGx = intent.kind === "empty_canvas" ? intent.snapGx : (dockTarget ? dockTarget.targetGx : rawGx);
            const snapGy = intent.kind === "empty_canvas" ? intent.snapGy : (dockTarget ? dockTarget.targetGy : rawGy);
            this.drag = {
              kind: "palette",
              paletteNode: pNode,
              moved: true,
              sx,
              sy,
              snapGx,
              snapGy,
              dropIntent: intent,
              dockTarget,
              highlight: null,
              wireTarget: intent.kind === "wire_splice" ? intent.wireTarget : null,
              livePositions: null,
            };
            if (typeof pg.dumpTo === "string" && pg.dumpTo.startsWith("/tmp/")) {
              const info = JSON.stringify({
                stageOff: this.stageOffsetsFromRoot(),
                intentKind: intent.kind,
                snapGx,
                snapGy,
                docked: intent.kind === "module_edge",
                dockSide: dockTarget?.side || null,
                targetNodeId: intent.targetNode?.id ?? null,
                targetPort: intent.port?.id ?? null,
                vSnapped: Boolean(intent.vSnapped),
                livePushCount: 0,
              });
              try {
                await exec("sh", ["-c", 'printf "%s" "$1" > "$2"', "--", info, pg.dumpTo], { timeout: 1000 });
              } catch (_) {}
            }
          }
        }
      }
      if (typeof msg.dumpCameraTo === "string" && msg.dumpCameraTo.startsWith("/tmp/")) {
        const payload = JSON.stringify({
          panX: this.camera.panX,
          panY: this.camera.panY,
          zoom: this.camera.zoom,
          inspectorWidth: this.inspectorWidth,
          inspectorOpen: this.inspectorOpen,
          paletteOpen: this.paletteOpen,
        });
        try {
          await exec("sh", ["-c", 'printf "%s" "$1" > "$2"', "--", payload, msg.dumpCameraTo], { timeout: 1000 });
        } catch (_) {}
      }
      if (msg.newKdl === true) {
        this.openNewKdlMaker(cx);
        return;
      }
      if (msg.hover && typeof msg.hover === "object") {
        if (msg.hover.kind === "wire" && msg.hover.wireId != null) {
          const w = (this.graph?.wires || []).find(x => x.id === msg.hover.wireId);
          if (w) {
            const fn = (this.graph?.nodes || []).find(n => n.id === w.from_node) || null;
            const tn = (this.graph?.nodes || []).find(n => n.id === w.to_node) || null;
            const p0 = fn ? portScreenPos(fn, w.from_port, "out", this.camera) : { x: 240, y: 180 };
            const p1 = tn ? portScreenPos(tn, w.to_port, "in", this.camera) : { x: 420, y: 180 };
            this.hoverTarget = { kind: "wire", wire: w, fromNode: fn, toNode: tn, x: (p0.x + p1.x) / 2, y: (p0.y + p1.y) / 2 };
            this.hoverKey = `wire:${w.id}`;
          }
        } else if (msg.hover.kind === "node" && msg.hover.nodeId != null) {
          const n = (this.graph?.nodes || []).find(x => x.id === msg.hover.nodeId);
          if (n) {
            this.hoverTarget = { kind: "node", node: n };
            this.hoverKey = `node:${n.id}`;
            this.altDown = Boolean(msg.hover.alt);
          }
        } else {
          this.hoverTarget = null;
          this.hoverKey = "";
          this.altDown = false;
        }
      } else if (msg.hover === null) {
        this.hoverTarget = null;
        this.hoverKey = "";
        this.altDown = false;
      }
      if (msg.pinWire !== undefined) {
        if (msg.pinWire === null) {
          this.clearPinnedWires(cx, true);
        } else {
          this.pinWire(Number(msg.pinWire), cx, true);
        }
      }
      if (msg.pinWireOpts && typeof msg.pinWireOpts === "object") {
        const po = msg.pinWireOpts;
        const wid = Number(po.wireId);
        if (wid) {
          if (!this.pinnedWires?.has(wid)) this.pinWire(wid, cx, true);
          const st = this.pinnedWires?.get(wid);
          if (st) {
            if (typeof po.w === "number") st.w = clamp(Math.round(po.w), 340, Math.max(1200, (this.canvasSize.w || 960) - 16));
            if (typeof po.h === "number") st.h = clamp(Math.round(po.h), 210, Math.max(820, (this.canvasSize.h || 520) - 16));
            if (typeof po.wx === "number") st.wx = Math.round(po.wx);
            if (typeof po.wy === "number") st.wy = Math.round(po.wy);
            if (typeof po.wrap === "boolean") st.wrap = po.wrap;
            if (typeof po.filterMode === "boolean") st.filterMode = po.filterMode;
            if (typeof po.maximized === "boolean") {
              if (po.maximized !== st.maximized) this.togglePinnedWireMaximize(wid, cx);
            }
            if (typeof po.query === "string") {
              st.query = po.query;
              st.activeMatch = 0;
              try { st.searchState?.set_value?.(po.query); } catch (_) {}
              this.scrollPinnedWireToActiveMatch(wid);
            }
            if (po.focusSearch === true) {
              this.focusPinnedWireSearch(wid, cx);
            }
            if (typeof po.scrollToItem === "number") {
              try { st.scrollHandle?.scroll_to_item?.(Math.max(0, Math.round(po.scrollToItem))); } catch (_) {}
            }
            if (typeof po.stepMatch === "number" && po.stepMatch !== 0) {
              this.stepPinnedWireMatch(wid, po.stepMatch, cx);
            }
            if (typeof po.dumpTo === "string" && po.dumpTo.startsWith("/tmp/")) {
              let qVal = st.query || "";
              try { if (st.searchState) qVal = st.searchState.value(); } catch (_) {}
              let scrollOff = { x: 0, y: 0 };
              let contentSz = { width: 0, height: 0 };
              let vpSz = { width: 0, height: 0 };
              try {
                if (st.scrollHandle) {
                  scrollOff = st.scrollHandle.offset();
                  contentSz = st.scrollHandle.content_size();
                  vpSz = st.scrollHandle.viewport_size();
                }
              } catch (_) {}
              const lines = this.getPinnedWireLines(wid);
              const meta = this.computePinnedWireSearch(lines, qVal, st.filterMode);
              const payload = JSON.stringify({
                wireId: wid,
                wx: st.wx,
                wy: st.wy,
                w: st.w,
                h: st.h,
                maximized: st.maximized,
                wrap: st.wrap,
                filterMode: st.filterMode,
                query: qVal,
                searchFocused: Boolean(st.searchFocused),
                totalLines: lines.length,
                matchCount: meta.matchLineIndices.length,
                displayCount: meta.displayRows.length,
                activeMatch: st.activeMatch,
                scrollOffset: scrollOff,
                contentSize: contentSz,
                viewportSize: vpSz,
              });
              try {
                await exec("sh", ["-c", 'printf "%s" "$2" > "$1"', "--", po.dumpTo, payload], { timeout: 1000 });
              } catch (_) {}
            }
          }
        }
      }
      if (msg.tapOpts && typeof msg.tapOpts === "object") {
        const nid = Number(msg.tapOpts.nodeId);
        if (nid) {
          const cur = this.getTapOpts(nid);
          this.tapOpts[nid] = {
            ...cur,
            ...(typeof msg.tapOpts.wrap === "boolean" ? { wrap: msg.tapOpts.wrap } : {}),
            ...(typeof msg.tapOpts.lineNums === "boolean" ? { lineNums: msg.tapOpts.lineNums } : {}),
          };
        }
      }
      if (typeof msg.inspOutWrap === "boolean") {
        this.inspOutWrap = msg.inspOutWrap;
      }
      if (msg.dropExternalFile && typeof msg.dropExternalFile === "object") {
        await this.applyExternalFileDrop(
          msg.dropExternalFile.paths || [],
          msg.dropExternalFile.targetNodeId != null
            ? { kind: "node", node: (this.graph?.nodes || []).find(n => n.id === msg.dropExternalFile.targetNodeId) }
            : { kind: "inspector" },
          cx
        );
      }
      if (typeof msg.hoverRun === "boolean") {
        this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", msg.hoverRun);
      }
      if (msg.inlineEdit && typeof msg.inlineEdit === "object") {
        const node = (this.graph?.nodes || []).find(n => n.id === msg.inlineEdit.nodeId);
        if (node) this.beginInlineFieldEdit(node, msg.inlineEdit.field, cx);
      } else if (msg.inlineEdit === false && this.textEdit?.inline) {
        this.cancelActiveTextEdit(cx);
      }
      if (msg.floatingEditor && typeof msg.floatingEditor === "object") {
        const fe = msg.floatingEditor;
        if (fe.close === true) {
          await this.closeNvimEditorAwait(cx, false);
        } else if (fe.newNode === true) {
          const cats = this.graph?.palette || [];
          const targetCat = cats.find(c => c.id === this.activeCat && !c.locked) || cats.find(c => !c.locked);
          await this.openNvimEditorAwait(null, { isNew: true, family: targetCat?.id || "yours", tab: fe.tab || "bash" }, cx);
        } else if (fe.nodeId != null) {
          const node = (this.graph?.nodes || []).find(n => n.id === Number(fe.nodeId));
          if (node) {
            await this.openNvimEditorAwait(node, { tab: fe.tab || "bash", fullscreen: Boolean(fe.fullscreen) }, cx);
          }
        }
      }
      if (msg.reloadBundles === true) {
        await this.reloadOpenBundlesAwait(cx);
      }
      if (msg.closeModal === true) {
        this.closeModal = {
          mode: this.openReq?.mode || this.graph?.mode || "block",
          bash: (this.graph?.bash || "").trim(),
        };
      } else if (msg.closeModal === false) {
        this.closeModal = null;
      }
      if (msg.deleteModal) this.deleteModal = msg.deleteModal;
      else if (msg.deleteModal === null) this.deleteModal = null;
      if (typeof msg.openCatMenu === "string") {
        const cat = (this.graph?.palette || []).find(c => c.id === msg.openCatMenu);
        if (cat) {
          this.openCategoryMenu(
            {
              id: cat.id,
              label: cat.label,
              isCustom: Boolean(cat.is_custom),
              locked: Boolean(cat.locked),
              count: (cat.nodes || []).length,
              virtual: false,
            },
            { position: { x: 110, y: 120 } },
            cx
          );
        }
      } else if (msg.openCatMenu === false) {
        this.closeCategoryMenu(cx);
      }
      if (typeof msg.createCategory === "string" && msg.createCategory.trim()) {
        await this.dispatchCmdAwait({ op: "create_category", name: msg.createCategory.trim() }, cx);
      }
      if (msg.renameCategory && typeof msg.renameCategory === "object") {
        await this.dispatchCmdAwait({ op: "rename_category", id: String(msg.renameCategory.id || ""), name: String(msg.renameCategory.name || "") }, cx);
      }
      if (msg.deleteCategory && typeof msg.deleteCategory === "object") {
        await this.dispatchCmdAwait({ op: "delete_category", id: String(msg.deleteCategory.id || ""), delete_nodes: Boolean(msg.deleteCategory.deleteNodes) }, cx);
      }
      if (msg.quickAdd === true) {
        this.openQuickAdd(Math.round((this.canvasSize.w || 960) * 0.45), Math.round((this.canvasSize.h || 520) * 0.32), null, cx);
        return;
      } else if (msg.quickAdd === false) {
        this.closeQuickAdd(cx);
      }
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "disconnect_to_node" && msg.node_id != null) {
      const targetId = Number(msg.node_id);
      const wires = (this.graph?.wires || []).filter(w => w.to_node === targetId);
      for (const w of wires) {
        await this.dispatchCmdAwait({ op: "disconnect_wire", wire_id: w.id }, cx);
      }
      if (msg.fit) this.fitView();
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "close_keep") {
      this.closeKeepSession(cx);
      return;
    }
    if (msg.action === "done") {
      this.finishAndClose(Boolean(msg.run), cx);
    }
  }

  // ---- Close / Apply / Discard handoff back to CATALYST ---------------------

  isDirty() {
    if (!this.graph) return false;
    return Boolean((this.graph.rev || 0) > (this.openedRev || 0));
  }

  requestClose(cx) {
    if (this.hasActiveFloatingEditor()) {
      this.closeAllFloatingEditors(cx, true);
    }

    if (this.textEdit) {
      if (this.textEdit.kind === "toml") this.cancelActiveTextEdit(cx);
      else this.commitActiveTextEdit(cx);
    }
    if (!this.isDirty()) {
      this.closeKeepSession(cx);
      return;
    }
    this.closeModal = {
      mode: this.openReq?.mode || this.graph?.mode || "scratch",
      blockId: this.openReq?.blockId ?? null,
      bash: (this.graph?.bash || "").trim(),
    };
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
  }

  closeCloseModal(cx) {
    if (!this.closeModal) return;
    this.closeModal = null;
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
  }

  closeKeepSession(cx) {
    this.closeModal = null;
    this.closeAllFloatingEditors(cx, true);
    this.stopRunPtySync();
    this.clearGlobalHints();
    this.cancelActiveTextEdit(cx, true);
    try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
    try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
  }

  discardAndClose(cx) {
    const sid = this.sessionId;
    this.closeModal = null;
    this.clearGlobalHints();
    this.cancelActiveTextEdit(cx, true);
    if (!sid) {
      this.closeKeepSession(cx);
      return;
    }
    // Explicit Discard deletes the saved session BEFORE closing so re-opening starts fresh with zero race!
    cx.spawn(async c => {
      try {
        await exec(matrixBin(), ["cmd", "--session", sid, "--json", JSON.stringify({ op: "close_session" })]);
      } catch (_) {}
      this.closeKeepSession(c);
    });
  }

  finishAndClose(runNow, cx) {
    this.closeModal = null;
    this.closeAllFloatingEditors(cx, true);
    this.clearGlobalHints();
    const req = this.openReq || shared(MATRIX_OPEN_KEY);
    const bash = (this.graph?.bash || "").trim();

    if (runNow && this.graph?.guard_rail?.mutating_nodes?.length && !this.guardConfirm) {
      this.guardConfirm = true;
      this.statusMsg = {
        err: false,
        text: `Modifies files (${this.graph.guard_rail.mutating_nodes.join(", ")}). Press ^Enter again to run.`,
      };
      this.notifyAll(cx);
      return;
    }

    if (req?.mode === "container") {
      try {
        setShared(MATRIX_DONE_KEY, {
          mode: "container",
          tab: req.tab || "",
          terminal: req.terminal || "",
          blockId: req.blockId ?? null,
          bash,
          sessionId: this.sessionId,
          editStage: req.editStage ?? null,
          baseStage: req.baseStage ?? 0,
          baseSpoolPath: req.spoolPath || "",
          baseCmd: req.cmd || "",
          at: Date.now(),
        });
      } catch (_) {}
      try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
      try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
      return;
    }

    if (req?.mode === "block") {
      try {
        setShared(MATRIX_DONE_KEY, {
          mode: "block",
          tab: req.tab || "",
          terminal: req.terminal || "",
          bash,
          runNow: Boolean(runNow),
          spoolPath: req.spoolPath || "",
          at: Date.now(),
        });
      } catch (_) {}
      try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
      try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
      return;
    }

    cx.spawn(async c => {
      if (bash) {
        await this.dispatchCmdAwait({ op: "write_scratch", name: null }, c);
      }
      if (req?.terminal && bash) {
        try {
          setShared(MATRIX_DONE_KEY, {
            mode: "scratch",
            tab: req.tab || "",
            terminal: req.terminal || "",
            bash,
            runNow: Boolean(runNow),
            at: Date.now(),
          });
        } catch (_) {}
      }
      try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
      try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
    });
  }

  // ---- Modal Confirmation Dialog for Custom Node Deletion -------------------

  openDeleteModal(nodeType, name, cx) {
    this.deleteModal = { kind: "node", nodeType, name: name || nodeType };
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
  }

  requestDeleteCategory(catId, label, count, cx) {
    if (!catId) return;
    if (!count || count <= 0) {
      if (this.activeCat === catId) this.activeCat = "all";
      this.dispatchCmd({ op: "delete_category", id: catId, delete_nodes: false }, cx);
      return;
    }
    this.deleteModal = { kind: "category", catId, name: label || catId, count };
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
  }

  closeDeleteModal(cx) {
    if (!this.deleteModal) return;
    this.deleteModal = null;
    this.notifyOverlayOnly(cx);
  }

  confirmDeleteModal(cx) {
    const m = this.deleteModal;
    this.deleteModal = null;
    this.notifyOverlayOnly(cx);
    if (!m) return;
    if (m.kind === "category") {
      if (this.activeCat === m.catId) this.activeCat = "all";
      this.dispatchCmd({ op: "delete_category", id: m.catId, delete_nodes: true }, cx);
    } else {
      this.dispatchCmd({ op: "delete_user_node", node_type: m.nodeType }, cx);
    }
  }

  // ---- Palette & Inspector helpers ------------------------------------------

  setActiveCategory(catId, cx) {
    this.activeCat = catId;
    this.paletteQuery = "";
    this.paletteScrollX = 0;
    this.cancelCatEdit(cx, true);
    if (this.textEdit?.kind === "palette_search") this.cancelActiveTextEdit(cx, true);
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
  }

  beginCreateCategory(cx) {
    this.cancelCatEdit(cx, true);
    if (this.textEdit) this.cancelActiveTextEdit(cx, true);
    let st = null;
    try {
      st = InputState.new({ value: "", placeholder: "Category name…" });
    } catch (_) {
      st = null;
    }
    const ce = { mode: "create", catId: null, value: "", state: st, done: false };
    this.catEdit = ce;
    if (st) {
      st.on("change", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        try { ce.value = st.value(); } catch (_) {}
      });
      st.on("submit", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        this.commitCatEdit(c);
      });
      st.on("blur", (_e, c) => {
        c.spawn(async c2 => {
          await c2.sleep(110);
          if (!this.alive || ce.done || this.catEdit !== ce) return;
          this.cancelCatEdit(c2, false);
        });
      });
      try { st.focus(); } catch (_) {}
    }
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    this.notifyRoot(cx);
  }

  beginRenameCategory(catId, currentLabel, cx) {
    this.cancelCatEdit(cx, true);
    if (this.textEdit) this.cancelActiveTextEdit(cx, true);
    let st = null;
    try {
      st = InputState.new({ value: String(currentLabel || ""), placeholder: "Rename category…" });
    } catch (_) {
      st = null;
    }
    const ce = { mode: "rename", catId, value: String(currentLabel || ""), state: st, done: false };
    this.catEdit = ce;
    if (st) {
      st.on("change", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        try { ce.value = st.value(); } catch (_) {}
      });
      st.on("submit", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        this.commitCatEdit(c);
      });
      st.on("blur", (_e, c) => {
        c.spawn(async c2 => {
          await c2.sleep(140);
          if (!this.alive || ce.done || this.catEdit !== ce) return;
          this.cancelCatEdit(c2, false);
        });
      });
      try { st.focus(); } catch (_) {}
    }
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    this.notifyRoot(cx);
  }

  cancelCatEdit(cx, quiet = false) {
    const ce = this.catEdit;
    if (!ce) return;
    ce.done = true;
    this.catEdit = null;
    const st = ce.state;
    ce.state = null;
    if (st) this.retireEditorState(st, cx);
    if (!quiet) {
      this.focusSelf(cx);
      try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      this.notifyRoot(cx);
    }
  }

  commitCatEdit(cx) {
    const ce = this.catEdit;
    if (!ce) return;
    let val = ce.value;
    try { if (ce.state) val = ce.state.value(); } catch (_) {}
    val = String(val || "").trim();
    ce.done = true;
    this.catEdit = null;
    const st = ce.state;
    ce.state = null;
    if (st) this.retireEditorState(st, cx);
    this.focusSelf(cx);
    if (!val) {
      try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      cx.notify();
      return;
    }
    if (ce.mode === "create") {
      const prevIds = new Set((this.graph?.palette || []).map(c => c.id));
      this.dispatchCmd({ op: "create_category", name: val }, cx, view => {
        const added = (view?.palette || []).find(c => c.is_custom && !prevIds.has(c.id));
        if (added) this.activeCat = added.id;
      });
    } else if (ce.mode === "rename" && ce.catId) {
      this.dispatchCmd({ op: "rename_category", id: ce.catId, name: val }, cx);
    }
  }

  setPaletteQuery(q, cx) {
    this.paletteQuery = String(q || "");
    this.paletteScrollX = 0;
    if (!q && this.textEdit?.kind === "palette_search") this.cancelActiveTextEdit(cx, true);
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
  }

  scrollInspectorTo(target) {
    this.inspScrollTarget = target;
    this.inspScrollSeq = (this.inspScrollSeq || 0) + 1;
  }

  openCategoryMenu(item, ev, cx) {
    if (!item || item.virtual) return;
    this.palNodeMenu = null;
    const wp = this.winPt(ev);
    const rx = Math.round(wp.x - (this.rootWinOrigin?.x || 0));
    const ry = Math.round(wp.y - (this.rootWinOrigin?.y || 0));
    this.catMenu = {
      catId: item.id,
      label: item.label,
      isCustom: Boolean(item.isCustom),
      locked: Boolean(item.locked),
      count: item.count || 0,
      x: clamp(rx, 8, 320),
      y: clamp(ry, 48, 220),
    };
    this.notifyRoot(cx);
  }

  closeCategoryMenu(cx, quiet = false) {
    if (!this.catMenu) return;
    this.catMenu = null;
    if (!quiet) this.notifyRoot(cx);
  }

  openPaletteNodeMenu(palNode, ev, cx) {
    if (!palNode || palNode.node_type === "in" || palNode.node_type === "out") return;
    this.catMenu = null;
    const wp = this.winPt(ev);
    const rx = Math.round(wp.x - (this.rootWinOrigin?.x || 0));
    const ry = Math.round(wp.y - (this.rootWinOrigin?.y || 0));
    const maxX = Math.max(240, (this.canvasSize.w || 960) + (this.inspectorOpen ? this.inspectorWidth : 0) - 210);
    const cats = this.graph?.palette || [];
    const ownerCat = cats.find(c => c.id === palNode.family);
    const catLocked = Boolean(ownerCat?.locked);
    this.palNodeMenu = {
      node: palNode,
      nodeType: palNode.node_type,
      name: palNode.name || palNode.node_type,
      family: palNode.family || "",
      catLocked,
      canDelete: Boolean(palNode.can_delete && !catLocked),
      isFactoryOverride: Boolean(palNode.is_factory_override),
      x: clamp(rx, 8, maxX),
      y: clamp(ry, 48, 220),
    };
    this.notifyRoot(cx);
  }

  closePaletteNodeMenu(cx, quiet = false) {
    if (!this.palNodeMenu) return;
    this.palNodeMenu = null;
    if (!quiet) this.notifyRoot(cx);
  }

  toggleCategoryLock(catId, locked, cx) {
    this.closeCategoryMenu(cx, true);
    this.dispatchCmd({ op: "toggle_category_lock", id: catId, locked: Boolean(locked) }, cx);
  }

  setDragHoverCategory(item, cx) {
    const nextId = item?.id ?? null;
    if ((this.dragHoverCat?.id ?? null) === nextId) return;
    this.dragHoverCat = item || null;
    if (this.drag && item) {
      this.drag.dockTarget = null;
      this.drag.highlight = null;
      this.drag.wireTarget = null;
      if (this.drag.livePositions) {
        this.drag.livePositions = null;
        this.drag.lastSnapKey = "";
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      }
      this.notifyOverlayOnly(cx);
    }
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
  }

  toggleInspector(cx) {
    const shift = this.inspectorWidth + SPLITTER_W;
    this.inspectorOpen = !this.inspectorOpen;
    this.camera.panX = Math.round(this.camera.panX + (this.inspectorOpen ? -shift : shift));
    this.notifyAll(cx);
  }

  togglePalette(cx) {
    const shift = PALETTE_H;
    this.paletteOpen = !this.paletteOpen;
    this.camera.panY = Math.round(this.camera.panY + (this.paletteOpen ? -shift : shift));
    this.notifyAll(cx);
  }

  toggleBashBar(cx) {
    const shift = BASH_BAR_H;
    this.bashBarOpen = !this.bashBarOpen;
    this.camera.panY = Math.round(this.camera.panY + (this.bashBarOpen ? -shift : shift));
    if (this.bashBarOpen) {
      this.beginTextEdit({ kind: "bash", value: this.graph?.bash || "", multiLine: false }, cx);
    } else {
      this.notifyAll(cx);
    }
  }

  defaultUnlockedCategoryId(preferred = null) {
    const cats = this.graph?.palette || [];
    if (preferred) {
      const p = cats.find(c => c.id === preferred && !c.locked);
      if (p) return p.id;
    }
    const cur = cats.find(c => c.id === this.activeCat && !c.locked);
    if (cur) return cur.id;
    const first = cats.find(c => c.is_custom && !c.locked) || cats.find(c => !c.locked);
    return first?.id || "uncategorized";
  }

  swapMatchedNode(nodeId, targetType, cx) {
    if (!targetType) return;
    this.dispatchCmd({ op: "swap_matched_node", node_id: nodeId, target_type: targetType }, cx);
  }

  openNewKdlMaker(cx, family = null) {
    const targetFamily = this.defaultUnlockedCategoryId(family);
    this.openFloatingEditor(null, {
      isNew: true,
      family: targetFamily,
      tab: "bash",
      split: true,
      keepOthers: false,
    }, cx);
  }

  // ---- Embedded Chromeless Neovim Floating Window (`openOverlay kind: "window"`) ----

  hasWorldOverlays() {
    return (this.pinnedWires?.size > 0) || Boolean(this.textEdit?.inline);
  }

  hasActiveFloatingEditor() {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return false;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed) return true;
    }
    return false;
  }

  hasVisibleFloatingEditor() {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return false;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed && !ed.hiddenByTab) return true;
    }
    return false;
  }

  isNvimEditorOpenForNode(nodeId, tab = null) {
    if (!this.nvimEditors || this.nvimEditors.size === 0 || nodeId == null) return false;
    for (const ed of this.nvimEditors.values()) {
      if (ed.closed) continue;
      if (ed.nodeId === nodeId && (!tab || ed.tab === tab)) return true;
    }
    return false;
  }

  resolveNvimEditor(editorId = null) {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return null;
    if (editorId) {
      const exact = this.nvimEditors.get(editorId);
      if (exact && !exact.closed) return exact;
    }
    if (this.activeNvimId) {
      const act = this.nvimEditors.get(this.activeNvimId);
      if (act && !act.closed) return act;
    }
    let last = null;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed) last = ed;
    }
    return last;
  }

  allocateNvimSlot() {
    const used = new Set();
    if (this.nvimEditors) {
      for (const ed of this.nvimEditors.values()) {
        if (!ed.closed) used.add(ed.slot);
      }
    }
    for (let s = 0; s < MAX_NVIM_EDITORS; s++) {
      if (!used.has(s)) return s;
    }
    return 0;
  }

  toggleCardSection(secKey, cx) {
    if (!this.expandedSections) this.expandedSections = new Set();
    if (this.expandedSections.has(secKey)) {
      this.expandedSections.delete(secKey);
    } else {
      if (this.expandedSections.size >= 64) {
        const first = this.expandedSections.values().next().value;
        if (first !== undefined) this.expandedSections.delete(first);
      }
      this.expandedSections.add(secKey);
    }
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  }

  openFloatingEditorForPaletteNode(palNode, cx) {
    if (!palNode) return;
    const liveMatch = (this.graph?.nodes || []).find(n => n.node_type === palNode.node_type);
    if (liveMatch) {
      this.openFloatingEditor(liveMatch, { tab: "bash" }, cx);
      return;
    }
    this.openFloatingEditor({
      id: null,
      node_type: palNode.node_type,
      name: palNode.name || palNode.node_type,
      family: palNode.family || "yours",
      effect: palNode.effect || "pure",
      run_sh: palNode.run_sh || "",
      kdl_source: palNode.kdl_source || "",
      readme_md: palNode.readme_md || "",
    }, { tab: "bash" }, cx);
  }

  activePinnedWireSearch() {
    if (!this.pinnedWires) return null;
    for (const [wid, st] of this.pinnedWires.entries()) {
      if (st?.searchFocused) return { wid, st };
    }
    return null;
  }

  isTextEditing() {
    return Boolean(this.textEdit || this.quickAdd || this.catEdit || this.activePinnedWireSearch());
  }

  retireEditorState(st, cx = null) {
    if (!st) return;
    if (cx?.timer?.after) {
      cx.timer.after(0, () => {
        try { st.release(); } catch (_) {}
      });
    } else {
      try { st.release(); } catch (_) {}
    }
  }

  pickUniqueNewNodeSlug() {
    const used = new Set();
    for (const cat of (this.graph?.palette || [])) {
      for (const n of (cat.nodes || [])) used.add(n.node_type);
    }
    if (!used.has("my-node")) return "my-node";
    for (let i = 2; i <= 99; i++) {
      const cand = `my-node-${i}`;
      if (!used.has(cand)) return cand;
    }
    return `my-node-${Date.now() % 10000}`;
  }

  activeHerdrTabId() {
    try {
      const sp = (spaces() || []).find(s => s.active);
      const tb = (sp?.tabs || []).find(t => t.active);
      return tb?.id ? String(tb.id) : "";
    } catch (_) {
      return "";
    }
  }

  openNvimOverlayWindow(ed) {
    const isFull = Boolean(ed.fullscreen);
    const isSplit = Boolean(ed.split);
    const slot = Number(ed.slot) || 0;
    const w = clamp(Math.round(Number(ed.width) || (isSplit ? 1040 : 740)), 460, 1680);
    const h = clamp(Math.round(Number(ed.height) || (isSplit ? 620 : 490)), 300, 980);
    const key = isFull
      ? "matrix-nvim-full"
      : isSplit
        ? (slot === 0 ? "matrix-nvim-split" : `matrix-nvim-split-${slot}`)
        : (slot === 0 ? "matrix-nvim-float" : `matrix-nvim-float-${slot}`);
    return openOverlay({
      kind: "window",
      key,
      width: isFull ? 0.96 : w,
      height: isFull ? 0.94 : h,
      layout: {
        type: "column",
        children: [
          { type: "block", size: { px: 34 }, content: { mod: "matrix-editor-chrome", props: { role: "titlebar", editorId: ed.editorId } } },
          { type: "block", content: { terminal: ed.tid } },
          { type: "block", size: { px: 66 }, content: { mod: "matrix-editor-chrome", props: { role: "footer", editorId: ed.editorId } } },
        ],
      },
    });
  }

  async reattachNvimOverlayAwait(ed, cx = null) {
    if (!ed || ed.closed || ed.hiddenByTab) return;
    ed.isTogglingFullscreen = true;
    const oldOv = ed.overlayId;
    try {
      if (oldOv) closeOverlay(oldOv);
    } catch (_) {}
    try {
      ed.overlayId = this.openNvimOverlayWindow(ed);
    } catch (_) {}
    this.syncNvimState();
    if (cx?.sleep) await cx.sleep(60);
    ed.isTogglingFullscreen = false;
  }

  async readNvimStateFileAwait(ed) {
    if (!ed || ed.closed || !ed.stateFile) return null;
    try {
      const res = await exec("cat", [ed.stateFile], { timeout: 600 });
      if (res?.code !== 0) return null;
      const parts = String(res.stdout || "").trim().split(/\s+/);
      if (parts.length < 2) return null;
      return { dirty: parts[0] === "1", saveSeq: Number(parts[1]) || 0 };
    } catch (_) {
      return null;
    }
  }

  async refreshNvimDirtyStateAwait(ed) {
    if (!ed || ed.closed) return false;
    const st = await this.readNvimStateFileAwait(ed);
    if (!st || ed.closed) return Boolean(ed.dirty);
    const changed = Boolean(ed.dirty) !== st.dirty;
    ed.dirty = st.dirty;
    if (!st.dirty && ed.confirmClose) ed.confirmClose = false;
    if (changed) this.syncNvimState();
    return st.dirty;
  }

  findEditorError(ed, problems) {
    if (!ed) return null;
    const ntPrefix = ed.nodeType ? `${ed.nodeType}/` : "";
    const ntSlash = ed.nodeType ? `/${ed.nodeType}/` : "";
    const prob = (problems || []).find(p => {
      if (p.severity !== "error") return false;
      if (ed.nodeId != null && p.node_id === ed.nodeId) return true;
      if (ntPrefix && String(p.message || "").startsWith(ntPrefix)) return true;
      if (ntSlash && String(p.help || "").includes(ntSlash)) return true;
      return false;
    });
    return prob ? prob.message : null;
  }

  buildNvimSnapshot(ed) {
    const g = this.graph;
    const liveNode = ed.nodeId != null
      ? (g?.nodes || []).find(n => n.id === ed.nodeId)
      : (g?.nodes || []).find(n => n.node_type === ed.nodeType);
    const scope = liveNode
      ? (g?.scopes?.[liveNode.id] || g?.scopes?.[String(liveNode.id)])
      : null;
    const errText = ed.error || this.findEditorError(ed, g?.problems);
    return {
      editorId: ed.editorId,
      slot: ed.slot,
      nodeId: liveNode?.id ?? ed.nodeId ?? null,
      nodeType: ed.nodeType,
      name: liveNode?.name || ed.name || ed.nodeType,
      accent: familyColor(liveNode?.family || ed.family || "yours"),
      tab: ed.tab || "bash",
      split: Boolean(ed.split),
      fullscreen: Boolean(ed.fullscreen),
      dirty: Boolean(ed.dirty),
      confirmClose: Boolean(ed.confirmClose),
      width: ed.width,
      height: ed.height,
      overlayId: ed.overlayId || null,
      ownerTab: ed.ownerTab || null,
      error: errText,
      exitCode: scope?.exit_code ?? null,
      durMs: scope?.duration_ms ?? null,
      outLines: (scope?.out_head || []).slice(0, 2),
      errLines: (scope?.stderr_head || []).slice(0, 2),
      statusText: scope?.status_text || (ed.isNew ? "New node · run :w to save & add to Mods" : "Explicit save: run :w to apply edits live"),
    };
  }

  syncNvimState() {
    const openList = this.nvimEditors ? [...this.nvimEditors.values()].filter(e => !e.closed) : [];
    if (openList.length === 0) {
      this.activeNvimId = null;
      try { setShared(MATRIX_NVIM_STATE_KEY, null); } catch (_) {}
      return;
    }
    const byId = {};
    const overlayIds = [];
    for (let i = 0; i < openList.length; i++) {
      const ed = openList[i];
      byId[ed.editorId] = this.buildNvimSnapshot(ed);
      if (ed.overlayId) overlayIds.push(ed.overlayId);
    }
    const activeEd = this.resolveNvimEditor(null) || openList[openList.length - 1];
    this.activeNvimId = activeEd.editorId;
    const activeSnap = byId[activeEd.editorId];
    try {
      setShared(MATRIX_NVIM_STATE_KEY, {
        ...activeSnap,
        activeId: activeEd.editorId,
        count: openList.length,
        overlayIds,
        byId,
        at: Date.now(),
      });
    } catch (_) {}
  }

  openFloatingEditor(node, opts = {}, cx) {
    if (!cx?.spawn) return;
    cx.spawn(async c => {
      await this.openNvimEditorAwait(node, opts, c);
    });
  }

  async openNvimEditorAwait(node, opts = {}, cx) {
    if (!this.alive || this.nvimLaunching) return null;
    const isNew = Boolean(opts.isNew || !node);
    const tab = opts.tab === "kdl" ? "kdl" : opts.tab === "help" ? "help" : "bash";

    // If this exact node is ALREADY open in any floating editor, focus & switch its tab instead of duplicating!
    if (!isNew && node && this.nvimEditors) {
      for (const existing of this.nvimEditors.values()) {
        if (!existing.closed && existing.nodeType === node.node_type) {
          this.activeNvimId = existing.editorId;
          if (opts.error) existing.error = opts.error;
          await this.switchNvimTabAwait(tab, cx, existing.editorId);
          return existing;
        }
      }
    }

    this.nvimLaunching = true;
    try {
      if (this.textEdit) this.cancelActiveTextEdit(cx, true);
      this.closeQuickAdd(cx, true);

      // Enforce bounded multi-editor cap (`MAX_NVIM_EDITORS = 4`): recycle oldest clean window if full
      if (this.nvimEditors && this.nvimEditors.size >= MAX_NVIM_EDITORS) {
        const cleanVictim = [...this.nvimEditors.values()].find(e => !e.closed && !e.dirty);
        if (cleanVictim) {
          await this.closeNvimEditorAwait(cx, { editorId: cleanVictim.editorId, save: false, quiet: true });
        } else {
          this.statusMsg = { err: true, text: `Max ${MAX_NVIM_EDITORS} node editors open with unsaved edits — save or close one first.` };
          this.notifyAll(cx);
          return null;
        }
      }

      const newFamily = String(opts.family || this.defaultUnlockedCategoryId());
      const nodeType = isNew ? this.pickUniqueNewNodeSlug() : String(node.node_type || "custom");
      let draftKdl = null;
      let draftSh = null;
      let draftMd = null;
      if (isNew) {
        draftKdl = String(this.graph?.starter_kdl || "")
          .replace(/node\s+"[^"]*"/, `node "${nodeType}"`)
          .replace(/family="[^"]*"/, `family="${newFamily}"`);
        draftSh = String(this.graph?.starter_run_sh || "#!/usr/bin/env bash\nset -euo pipefail\ncat\n");
        draftMd = String(this.graph?.starter_readme_md || `# ${nodeType}\n`);
      }

      const view = await this.dispatchCmdAwait({
        op: "materialize_node_bundle",
        node_type: nodeType,
        kdl_source: draftKdl,
        run_sh: draftSh,
        readme_md: draftMd,
      }, cx);
      if (!this.alive) return null;
      const paths = view?.materialized_bundle;
      if (!paths || !paths.dir) {
        this.statusMsg = { err: true, text: "Could not materialize node bundle for Neovim" };
        this.notifyAll(cx);
        return null;
      }

      const editorId = `ed${++this.nvimSeq}`;
      const slot = this.allocateNvimSlot();
      const stamp = Date.now();
      const sock = `/tmp/mx_nvim_${paths.node_type}_${editorId}_${stamp}.sock`;
      const stateFile = `/tmp/mx_nvim_${paths.node_type}_${editorId}_${stamp}.state`;
      const luaPath = `${home()}/.config/matrix/nvim_embed.lua`;
      const wantSplit = Boolean(opts.split);
      const fileOrder = wantSplit
        ? ["-O", paths.run_sh, paths.node_kdl]
        : tab === "kdl"
          ? [paths.node_kdl, paths.run_sh, paths.readme_md]
          : tab === "help"
            ? [paths.readme_md, paths.run_sh, paths.node_kdl]
            : [paths.run_sh, paths.node_kdl, paths.readme_md];

      let hcRes = null;
      try {
        hcRes = await hc([
          "run", "--bg", "--no-parent", "--no-notify", "--rm", "--json",
          "--cwd", paths.dir, "--",
          "env", `MATRIX_NVIM_STATE_FILE=${stateFile}`,
          "nvim", "-n", "--listen", sock, "-u", luaPath, ...fileOrder,
        ]);
      } catch (_) {
        hcRes = null;
      }
      if (!this.alive) return null;
      const spawned = safeJson(hcRes?.stdout);
      const tid = spawned?.address ? String(spawned.address) : null;
      if (!tid) {
        this.statusMsg = { err: true, text: "Failed to launch embedded Neovim (is nvim installed?)" };
        this.notifyAll(cx);
        return null;
      }

      const ownerTab = String(this.openReq?.tab || this.activeHerdrTabId() || "");
      const ed = {
        editorId,
        slot,
        key: isNew ? `new:${paths.node_type}` : (node.id != null ? `node:${node.id}` : `pal:${paths.node_type}`),
        isNew,
        everSaved: false,
        nodeId: (!isNew && node?.id != null) ? node.id : null,
        nodeType: paths.node_type,
        name: isNew ? paths.node_type : (node.name || paths.node_type),
        family: isNew ? newFamily : (node.family || this.defaultUnlockedCategoryId()),
        tab,
        split: wantSplit,
        fullscreen: Boolean(opts.fullscreen),
        userResized: false,
        width: wantSplit ? 1040 : 740,
        height: wantSplit ? 620 : 490,
        dirty: false,
        confirmClose: false,
        ownerTab,
        hiddenByTab: false,
        isTogglingFullscreen: false,
        overlayId: null,
        tid,
        sock,
        stateFile,
        paths,
        error: opts.error || null,
        closed: false,
      };
      if (!this.nvimEditors) this.nvimEditors = new Map();
      this.nvimEditors.set(editorId, ed);
      this.activeNvimId = editorId;
      try {
        ed.overlayId = this.openNvimOverlayWindow(ed);
      } catch (_) {}
      this.syncNvimState();
      this.notifyAll(cx);
      this.startNvimEditorPoll(ed, cx);
      return ed;
    } finally {
      this.nvimLaunching = false;
    }
  }

  async switchNvimTabAwait(tab, cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed) return;
    this.activeNvimId = ed.editorId;
    const nextTab = tab === "kdl" ? "kdl" : tab === "help" ? "help" : "bash";
    const targetFile = nextTab === "kdl"
      ? ed.paths.node_kdl
      : nextTab === "help"
        ? ed.paths.readme_md
        : ed.paths.run_sh;
    const wasSplit = Boolean(ed.split);
    ed.tab = nextTab;
    ed.split = false;
    ed.confirmClose = false;
    if (wasSplit && !ed.fullscreen && !ed.userResized) {
      ed.width = 740;
      ed.height = 490;
      await this.reattachNvimOverlayAwait(ed, cx);
    } else {
      this.syncNvimState();
    }
    const luaStr = s => JSON.stringify(String(s || ""));
    // Explicit-save-only (`set hidden`): switch buffers WITHOUT `:wa`!
    try {
      await exec("nvim", [
        "--server", ed.sock,
        "--remote-send", `<C-\\><C-n>:lua _G.MatrixSwitchTab(${luaStr(targetFile)})<CR>`,
      ], { timeout: 1500 });
    } catch (_) {}
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  }

  async toggleNvimSplitAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.isTogglingFullscreen) return;
    this.activeNvimId = ed.editorId;
    const nextSplit = !Boolean(ed.split);
    ed.split = nextSplit;
    ed.confirmClose = false;
    if (nextSplit && ed.tab === "help") ed.tab = "bash";
    if (!ed.fullscreen && !ed.userResized) {
      ed.width = nextSplit ? 1040 : 740;
      ed.height = nextSplit ? 620 : 490;
      await this.reattachNvimOverlayAwait(ed, cx);
    } else {
      this.syncNvimState();
    }
    const luaStr = s => JSON.stringify(String(s || ""));
    const activeFile = ed.tab === "kdl" ? ed.paths.node_kdl : ed.paths.run_sh;
    const cmd = nextSplit
      ? `<C-\\><C-n>:lua _G.MatrixOpenSplit(${luaStr(ed.paths.run_sh)},${luaStr(ed.paths.node_kdl)})<CR>`
      : `<C-\\><C-n>:lua _G.MatrixSwitchTab(${luaStr(activeFile)})<CR>`;
    try {
      await exec("nvim", ["--server", ed.sock, "--remote-send", cmd], { timeout: 1500 });
    } catch (_) {}
    cx?.notify?.();
  }

  async toggleNvimFullscreenAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.isTogglingFullscreen) return;
    this.activeNvimId = ed.editorId;
    ed.fullscreen = !ed.fullscreen;
    await this.reattachNvimOverlayAwait(ed, cx);
    if (ed.split) {
      try {
        await exec("nvim", ["--server", ed.sock, "--remote-send", "<C-\\><C-n>:wincmd =<CR>"], { timeout: 1000 });
      } catch (_) {}
    }
    cx?.notify?.();
  }

  async resizeNvimOverlayAwait(width, height, done, cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.hiddenByTab || !Number.isFinite(width) || !Number.isFinite(height)) return;
    this.activeNvimId = ed.editorId;
    const nextW = clamp(Math.round(width), 460, 1680);
    const nextH = clamp(Math.round(height), 300, 980);
    if (nextW === ed.width && nextH === ed.height && !done) return;
    ed.width = nextW;
    ed.height = nextH;
    ed.fullscreen = false;
    ed.userResized = true;
    await this.reattachNvimOverlayAwait(ed, cx);
    if (done && ed.split) {
      try {
        await exec("nvim", ["--server", ed.sock, "--remote-send", "<C-\\><C-n>:wincmd =<CR>"], { timeout: 1000 });
      } catch (_) {}
    }
  }

  async requestCloseNvimEditorAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed) return;
    const isDirty = await this.refreshNvimDirtyStateAwait(ed);
    if (isDirty) {
      ed.confirmClose = true;
      this.syncNvimState();
      return;
    }
    await this.closeNvimEditorAwait(cx, {
      editorId: ed.editorId,
      save: false,
      discardNew: Boolean(ed.isNew && !ed.everSaved),
      quiet: false,
    });
  }

  herdrTabExists(tabId) {
    if (!tabId) return true;
    try {
      const spList = spaces() || [];
      if (spList.length === 0) return true;
      return spList.some(sp => (sp?.tabs || []).some(t => String(t.id) === String(tabId)));
    } catch (_) {
      return true;
    }
  }

  syncNvimTabVisibility(cx = null) {
    this.syncRunPtyTabVisibility();
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    const curTab = this.activeHerdrTabId();
    const mOpen = shared(MATRIX_OPEN_KEY);
    let changed = false;
    for (const ed of [...this.nvimEditors.values()]) {
      if (ed.closed) continue;
      if (ed.ownerTab && !this.herdrTabExists(ed.ownerTab)) {
        if (cx?.spawn) {
          cx.spawn(async c => {
            await this.closeNvimEditorAwait(c, {
              editorId: ed.editorId,
              save: false,
              discardNew: Boolean(ed.isNew && !ed.everSaved),
              quiet: true,
            });
          });
        } else {
          this.closeSingleEditorSync(ed);
        }
        continue;
      }
      const matrixVisibleOnOwner = Boolean(
        mOpen && typeof mOpen === "object"
        && (!ed.ownerTab || !curTab || (curTab === ed.ownerTab && (!mOpen.tab || mOpen.tab === ed.ownerTab)))
      );
      if (!matrixVisibleOnOwner) {
        if (!ed.hiddenByTab) {
          ed.hiddenByTab = true;
          const ov = ed.overlayId;
          ed.overlayId = null;
          try { if (ov) closeOverlay(ov); } catch (_) {}
          changed = true;
        }
      } else if (ed.hiddenByTab) {
        ed.hiddenByTab = false;
        try { ed.overlayId = this.openNvimOverlayWindow(ed); } catch (_) {}
        changed = true;
      }
    }
    if (changed) this.syncNvimState();
  }

  syncRunPtyTabVisibility() {
    const rp = this.runPty;
    if (!rp || rp.closed) return;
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
  }

  openBrokenBundleEditor(bb, cx) {
    if (!bb || !bb.folder) return;
    this.openFloatingEditor({
      id: null,
      node_type: bb.folder,
      name: bb.folder,
      family: "custom",
      effect: "pure",
      run_sh: "",
      kdl_source: "",
      readme_md: "",
    }, { tab: "kdl", isNew: false }, cx);
  }

  deleteBrokenBundle(folder, cx) {
    if (!folder) return;
    this.dispatchCmd({ op: "delete_broken_bundle", folder: String(folder) }, cx);
  }

  closeSingleEditorSync(ed) {
    if (!ed || ed.closed) return;
    ed.closed = true;
    this.nvimEditors?.delete(ed.editorId);
    if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
    try { if (ed.overlayId) closeOverlay(ed.overlayId); } catch (_) {}
    try { hc(["kill", ed.tid]); } catch (_) {}
    try { exec("rm", ["-f", ed.sock, ed.stateFile || ""], { timeout: 400 }); } catch (_) {}
    if (ed.isNew && !ed.everSaved && ed.paths?.dir) {
      const userRoot = `${home()}/.config/matrix/nodes/`;
      if (ed.paths.dir.startsWith(userRoot) && ed.paths.dir.length > userRoot.length) {
        try { exec("rm", ["-rf", ed.paths.dir], { timeout: 600 }); } catch (_) {}
      }
    }
  }

  async closeAllFloatingEditorsAwait(cx, quiet = false) {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    const all = [...this.nvimEditors.values()];
    for (let i = 0; i < all.length; i++) {
      await this.closeNvimEditorAwait(cx, {
        editorId: all[i].editorId,
        save: false,
        discardNew: Boolean(all[i].isNew && !all[i].everSaved),
        quiet: quiet || i < all.length - 1,
      });
    }
  }

  closeAllFloatingEditors(cx = null, quiet = false) {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    if (cx?.spawn) {
      cx.spawn(async c => {
        await this.closeAllFloatingEditorsAwait(c, quiet);
      });
    } else {
      for (const ed of [...this.nvimEditors.values()]) {
        this.closeSingleEditorSync(ed);
      }
      this.syncNvimState();
    }
  }

  async closeNvimEditorAwait(cx, opts = {}) {
    const save = typeof opts === "boolean" ? false : Boolean(opts.save);
    const discardNew = typeof opts === "boolean" ? false : Boolean(opts.discardNew);
    const quiet = typeof opts === "boolean" ? opts : Boolean(opts.quiet);
    const targetId = typeof opts === "object" ? (opts.editorId || null) : null;
    const ed = this.resolveNvimEditor(targetId);
    if (!ed || ed.closed) return;
    ed.closed = true;
    this.nvimEditors?.delete(ed.editorId);
    if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
    this.syncNvimState();

    // Explicit-save-only: ONLY write (`:wa`) when user explicitly chose "Save & Close"!
    const quitCmd = save ? "<C-\\><C-n>:silent! wa<CR>:qa!<CR>" : "<C-\\><C-n>:qa!<CR>";
    try {
      await exec("nvim", ["--server", ed.sock, "--remote-send", quitCmd], { timeout: 900 });
    } catch (_) {}
    if (cx?.sleep) await cx.sleep(save ? 140 : 80);
    try { if (ed.overlayId) closeOverlay(ed.overlayId); } catch (_) {}
    try { await hc(["kill", ed.tid]); } catch (_) {}
    try { await exec("rm", ["-f", ed.sock, ed.stateFile || ""], { timeout: 500 }); } catch (_) {}

    // If discarding a brand-new `+ New Node` draft that was never explicitly saved, clean up the draft folder!
    if (discardNew && ed.isNew && !ed.everSaved && ed.paths?.dir) {
      const userRoot = `${home()}/.config/matrix/nodes/`;
      if (ed.paths.dir.startsWith(userRoot) && ed.paths.dir.length > userRoot.length) {
        try { await exec("rm", ["-rf", ed.paths.dir], { timeout: 800 }); } catch (_) {}
      }
    }

    if (this.alive && !quiet) {
      await this.reloadOpenBundlesAwait(cx);
      const curTab = this.activeHerdrTabId();
      if (!this.hasVisibleFloatingEditor() && (!ed.ownerTab || !curTab || curTab === ed.ownerTab)) {
        this.focusSelf(cx);
      }
      this.notifyAll(cx);
    }
  }

  startNvimEditorPoll(ed, cx) {
    cx.spawn(async c => {
      let lastSaveSeq = 0;
      let seenLive = false;
      let missCount = 0;
      let ticks = 0;
      try {
        while (this.alive && this.nvimEditors?.get(ed.editorId) === ed && !ed.closed) {
          ticks += 1;

          // 1. Tab-scoped visibility across all open editors
          this.syncNvimTabVisibility(c);
          if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;

          // 2. Check if user exited Neovim directly via `:q` / `:wq`
          if (!ed.isTogglingFullscreen) {
            const liveTerms = terminals() || [];
            const inTerms = liveTerms.some(t => (t.id === ed.tid || t.address === ed.tid) && t.state !== "exited");
            if (inTerms) {
              seenLive = true;
              missCount = 0;
            } else if (seenLive || ticks >= 8) {
              missCount += 1;
              if (missCount >= 2) {
                let reallyLive = false;
                try {
                  const res = await hc(["ls", "--json"]);
                  const parsed = safeJson(res?.stdout);
                  const arr = Array.isArray(parsed?.terminals) ? parsed.terminals : [];
                  reallyLive = arr.some(t => t.address === ed.tid && t.state === "live");
                } catch (_) {
                  reallyLive = true;
                }
                if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
                if (reallyLive) {
                  seenLive = true;
                  missCount = 0;
                } else {
                  ed.closed = true;
                  this.nvimEditors?.delete(ed.editorId);
                  if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
                  try { if (ed.overlayId) closeOverlay(ed.overlayId); } catch (_) {}
                  this.syncNvimState();
                  try { await exec("rm", ["-f", ed.sock, ed.stateFile || ""], { timeout: 500 }); } catch (_) {}
                  if (ed.isNew && !ed.everSaved && ed.paths?.dir) {
                    const userRoot = `${home()}/.config/matrix/nodes/`;
                    if (ed.paths.dir.startsWith(userRoot) && ed.paths.dir.length > userRoot.length) {
                      try { await exec("rm", ["-rf", ed.paths.dir], { timeout: 800 }); } catch (_) {}
                    }
                  }
                  await this.reloadOpenBundlesAwait(c);
                  const nowTab = this.activeHerdrTabId();
                  if (!this.hasVisibleFloatingEditor() && (!ed.ownerTab || !nowTab || nowTab === ed.ownerTab)) {
                    this.focusSelf(c);
                  }
                  this.notifyAll(c);
                  break;
                }
              }
            }
          }

          // 3. Event-driven dirty (`● unsaved`) & explicit `:w` save detection via tiny state file!
          if (!ed.hiddenByTab) {
            const st = await this.readNvimStateFileAwait(ed);
            if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
            if (st) {
              if (st.dirty !== Boolean(ed.dirty)) {
                ed.dirty = st.dirty;
                if (!st.dirty && ed.confirmClose) ed.confirmClose = false;
                this.syncNvimState();
              }
              if (st.saveSeq > lastSaveSeq) {
                lastSaveSeq = st.saveSeq;
                ed.everSaved = true;
                ed.confirmClose = false;
                await c.sleep(60);
                if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
                await this.reloadOpenBundlesAwait(c);
              }
            }
          }
          await c.sleep(360);
        }
      } catch (_) {}
    });
  }

  async reloadOpenBundlesAwait(cx) {
    const view = await this.dispatchCmdAwait({ op: "reload_node_bundles" }, cx);
    if (!this.alive || !view) return;
    if (this.nvimEditors && this.nvimEditors.size > 0) {
      for (const ed of this.nvimEditors.values()) {
        if (!ed.closed) ed.error = this.findEditorError(ed, view.problems);
      }
      this.syncNvimState();
    }
    this.notifyAll(cx);
  }

  jumpToNodeError(prob, cx) {
    if (!prob || prob.node_id == null) return;
    const node = (this.graph?.nodes || []).find(n => n.id === prob.node_id);
    if (!node) return;
    this.focusNodeById(node.id, cx);
    const msg = String(prob.message || "");
    const wantKdl = /kdl|layout|widget|port/i.test(msg);
    this.openFloatingEditor(node, {
      tab: wantKdl ? "kdl" : "bash",
      error: msg,
    }, cx);
  }

  toggleNodeGate(nodeId, cx) {
    this.dispatchCmd({ op: "set_gate", node_id: nodeId ?? null }, cx);
  }

  diveSubGrid(nodeId, lane, cx) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "dive_subgrid", node_id: nodeId, lane: lane || null }, cx, () => {
      this.fitView();
    });
  }

  exitSubGrid(toDepth, cx) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "exit_subgrid", to_depth: toDepth == null ? null : toDepth }, cx, () => {
      this.fitView();
    });
  }

  setNodesBypass(nodeIds, bypassed, cx) {
    if (!Array.isArray(nodeIds) || nodeIds.length === 0) return;
    this.dispatchCmd({ op: "set_bypass", node_ids: nodeIds, bypassed: Boolean(bypassed) }, cx);
  }

  toggleSelectionMute(cx) {
    const nodes = (this.graph?.nodes || []).filter(
      n => this.sel.nodeIds.includes(n.id) && n.node_type !== "tap"
    );
    if (nodes.length === 0) return;
    const allMuted = nodes.every(n => Boolean(n.bypassed));
    this.setNodesBypass(nodes.map(n => n.id), !allMuted, cx);
  }

  scrollScopeCard(nodeId, dy, maxS, cx) {
    const cur = this.scopeScroll?.[nodeId] || 0;
    const next = clamp(cur + (dy < 0 ? 2 : -2), 0, maxS);
    if (next !== cur) {
      if (next === 0) delete this.scopeScroll[nodeId];
      else this.scopeScroll[nodeId] = next;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
  }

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
  }

  toggleBreakpoint(nodeId, cx) {
    if (nodeId == null) return;
    this.dispatchCmd({ op: "toggle_breakpoint", node_id: Number(nodeId) }, cx);
  }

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
  }

  debugStep(cx) {
    if (this.runPty && !this.runPty.closed) return;
    this.runHereConfirm = false;
    this.statusMsg = null;
    this.dispatchCmd({ op: "debug_step" }, cx, () => {
      this.handlePendingInteractiveStep(cx, false);
    });
  }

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
  }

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
  }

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
  }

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
        exec("rm", ["-f", `${rp.prefix}.sh`, `${rp.prefix}.out`, `${rp.prefix}.err`, `${rp.prefix}.rc`, `${rp.prefix}.ofifo`, `${rp.prefix}.efifo`], { timeout: 500 });
      } catch (_) {}
    }
  }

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
        await exec("rm", ["-f", `${rp.prefix}.sh`, `${rp.prefix}.out`, `${rp.prefix}.err`, `${rp.prefix}.rc`, `${rp.prefix}.ofifo`, `${rp.prefix}.efifo`], { timeout: 800 });
      } catch (_) {}
    }
    if (cx) {
      this.focusSelf(cx);
      this.notifyAll(cx);
    }
  }

  launchRunPty(opts, cx) {
    if (this.runPty && !this.runPty.closed) return;
    cx.spawn(async c => {
      await this.launchRunPtyAwait(opts, c);
    });
  }

  async launchRunPtyAwait(opts, cx) {
    const cmd = String(opts?.cmd || "").trim();
    if (!cmd) {
      this.statusMsg = { err: false, text: "Nothing to run — wire a node first." };
      this.notifyAll(cx);
      return;
    }
    const cwd = String(opts?.cwd || this.graph?.cwd || ".");
    const stamp = `${Date.now()}_${Math.floor(Math.random() * 100000)}`;
    const prefix = `/tmp/mx_pty_${stamp}`;
    const scriptFile = `${prefix}.sh`;
    const outFile = `${prefix}.out`;
    const errFile = `${prefix}.err`;
    const rcFile = `${prefix}.rc`;
    const outFifo = `${prefix}.ofifo`;
    const errFifo = `${prefix}.efifo`;
    const stdinFile = String(opts?.stdinFile || "");

    const wr = await exec(
      "sh",
      ["-c", 'umask 077; printf "%s\\n" "$2" > "$1"', "--", scriptFile, cmd],
      { timeout: 2000 }
    );
    if (wr?.code !== 0) {
      this.statusMsg = { err: true, text: "Failed to prepare interactive script" };
      this.notifyAll(cx);
      return;
    }

    const wrapper = [
      'S="$1"; O="$2"; E="$3"; R="$4"; IN="$5"; OF="$6"; EF="$7"',
      'umask 077; : > "$O"; : > "$E"; rc=0',
      'if [ -n "$IN" ] && [ -f "$IN" ]; then',
      '  mkfifo "$OF" "$EF"',
      '  tee "$O" < "$OF" & t1=$!',
      '  tee "$E" < "$EF" >&2 & t2=$!',
      '  bash "$S" < "$IN" > "$OF" 2> "$EF"; rc=$?',
      '  wait "$t1" "$t2" 2>/dev/null || true; rm -f "$OF" "$EF"',
      'elif grep -Eq \'(^|[;&|[:space:]])(nvim|vim|vi|less|more|htop|btop|top|lazygit|ranger|yazi|mc)([[:space:]]|$)\' "$S"; then',
      '  bash "$S"; rc=$?',
      'else',
      '  mkfifo "$OF" "$EF"',
      '  tee "$O" < "$OF" & t1=$!',
      '  tee "$E" < "$EF" >&2 & t2=$!',
      '  bash "$S" > "$OF" 2> "$EF"; rc=$?',
      '  wait "$t1" "$t2" 2>/dev/null || true; rm -f "$OF" "$EF"',
      'fi',
      'printf "%d" "$rc" > "$R"',
    ].join("\n");

    let tid = null;
    try {
      const sp = await hc([
        "run", "--bg", "--no-parent", "--no-notify", "--rm", "--json",
        "--cwd", cwd, "--",
        "bash", "-c", wrapper, "--", scriptFile, outFile, errFile, rcFile, stdinFile, outFifo, errFifo,
      ]);
      const parsed = safeJson(typeof sp === "string" ? sp : sp?.stdout);
      tid = (parsed?.address || parsed?.id) ? String(parsed.address || parsed.id) : null;
    } catch (_) {}

    if (!tid) {
      try { await exec("rm", ["-f", scriptFile, outFile, errFile, rcFile, outFifo, errFifo], { timeout: 500 }); } catch (_) {}
      this.statusMsg = { err: true, text: "Failed to launch interactive terminal" };
      this.notifyAll(cx);
      return;
    }

    const rp = {
      tid,
      prefix,
      cmd,
      cwd,
      title: String(opts?.title || "Interactive Run"),
      isStep: Boolean(opts?.isStep),
      nodeId: opts?.nodeId ?? null,
      continueAfter: Boolean(opts?.continueAfter),
      ownerTab: this.activeHerdrTabId(),
      overlayId: null,
      hiddenByTab: false,
      closed: false,
      stopped: false,
      startedAt: Date.now(),
    };
    this.runPty = rp;
    try {
      rp.overlayId = this.openRunPtyOverlay(rp);
    } catch (_) {}
    this.syncRunPtyState();
    this.notifyAll(cx);

    let exitCode = 0;
    let seenLive = false;
    let missCount = 0;
    let ticks = 0;
    try {
      while (this.alive && !rp.closed) {
        if (cx?.sleep) await cx.sleep(120);
        if (!this.alive || rp.closed) break;
        ticks += 1;
        this.syncRunPtyTabVisibility();
        const rcCheck = await exec("sh", ["-c", '[ -f "$1" ] && cat "$1"', "--", rcFile], { timeout: 800 });
        if (rcCheck?.code === 0 && String(rcCheck.stdout || "").trim() !== "") {
          exitCode = parseInt(String(rcCheck.stdout).trim(), 10);
          if (!Number.isFinite(exitCode)) exitCode = 0;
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
            // One last re-check in case rcFile was written milliseconds before exit
            const rcLate = await exec("sh", ["-c", '[ -f "$1" ] && cat "$1"', "--", rcFile], { timeout: 500 });
            if (rcLate?.code === 0 && String(rcLate.stdout || "").trim() !== "") {
              exitCode = parseInt(String(rcLate.stdout).trim(), 10);
              if (!Number.isFinite(exitCode)) exitCode = 0;
            }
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

      if (this.alive && !wasStopped) {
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
          this.sel = { nodeIds: [], wireIds: [] };
          this.inspectorOpen = true;
          this.scrollInspectorTo(0);
          this.liveOutScroll = 0;
        }
      }

      try {
        await exec("rm", ["-f", scriptFile, outFile, errFile, rcFile, outFifo, errFifo], { timeout: 800 });
      } catch (_) {}

      if (this.alive) {
        this.focusSelf(cx);
        this.notifyAll(cx);
        // Seamless multi-prompt auto-resume when running with breakpoints / Continue!
        if (!wasStopped && rp.isStep && rp.continueAfter && exitCode === 0) {
          const dbg = this.graph?.debug;
          if (dbg?.active && dbg.next_node_id != null && !dbg.paused_at_breakpoint) {
            await this.dispatchCmdAwait({ op: "debug_continue" }, cx);
            this.handlePendingInteractiveStep(cx, true);
          }
        }
      }
    }
  }

  runInMatrix(cx) {
    if (this.runPty && !this.runPty.closed) {
      cx.spawn(async c => { await this.stopRunPtyAwait(c); });
      return;
    }

    // 1. If mid-step OR active breakpoints exist, `Run` drives `DebugContinue` (pausing at breakpoints & interactive TUIs!)
    if (this.graph?.debug?.active || this.graph?.has_breakpoints) {
      this.runHereConfirm = false;
      this.statusMsg = null;
      this.dispatchCmd({ op: "debug_continue" }, cx, () => {
        this.handlePendingInteractiveStep(cx, true);
        if (!this.graph?.debug?.paused_at_breakpoint && !this.graph?.debug?.pending_interactive && this.graph?.last_run) {
          this.sel = { nodeIds: [], wireIds: [] };
          this.inspectorOpen = true;
          this.scrollInspectorTo(0);
          this.liveOutScroll = 0;
        }
      });
      return;
    }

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
      // Refresh run status hint immediately if pointer is hovering Run button
      this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", Boolean(this.runBtnHovered));
    });
  }

  getTapOpts(nodeId) {
    return this.tapOpts?.[nodeId] || { wrap: false, lineNums: false, copiedAt: 0 };
  }

  toggleTapWrap(nodeId, cx) {
    const cur = this.getTapOpts(nodeId);
    this.tapOpts[nodeId] = { ...cur, wrap: !cur.wrap };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  }

  toggleTapLineNums(nodeId, cx) {
    const cur = this.getTapOpts(nodeId);
    this.tapOpts[nodeId] = { ...cur, lineNums: !cur.lineNums };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  }

  copyLinesToClipboard(lines, onFlash, cx) {
    const text = (Array.isArray(lines) ? lines : []).join("\n");
    try { cx?.write_to_clipboard?.(text); } catch (_) {}
    const stamp = Date.now();
    if (onFlash) onFlash(stamp);
    cx.spawn(async c => {
      await c.sleep(1100);
      if (!this.alive) return;
      if (onFlash) onFlash(0);
      try { if (this.canvas) c.notify(this.canvas); } catch (_) {}
      try { if (this.inspector) c.notify(this.inspector); } catch (_) {}
      this.notifyOverlayOnly(c);
    });
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    this.notifyOverlayOnly(cx);
  }

  // ---- Pinned Wire Monitors (world-space draggable, resizable, searchable, native scrollbar!) ----

  disposePinnedWireState(st, cx = null) {
    if (!st) return;
    st.closed = true;
    const ss = st.searchState;
    const sh = st.scrollHandle;
    st.searchState = null;
    st.scrollHandle = null;
    const cleanup = () => {
      try { ss?.release?.(); } catch (_) {}
      try { sh?.release?.(); } catch (_) {}
    };
    if (cx?.timer?.after) cx.timer.after(0, cleanup);
    else cleanup();
  }

  clearPinnedWires(cx = null, quiet = false) {
    if (!this.pinnedWires || this.pinnedWires.size === 0) return;
    for (const st of this.pinnedWires.values()) {
      this.disposePinnedWireState(st, cx);
    }
    this.pinnedWires.clear();
    if (!quiet && cx) {
      this.notifyOverlayOnly(cx);
      cx.notify();
    }
  }

  getPinnedWireLines(wireId) {
    const wire = (this.graph?.wires || []).find(x => x.id === wireId);
    if (!wire) return [];
    const scopes = this.graph?.scopes || {};
    const srcSc = scopes[wire.from_node] || scopes[String(wire.from_node)];
    if (wire.kind === "stderr") return srcSc?.stderr_head || wire.peek_lines || [];
    if (wire.kind === "status" || wire.kind === "trigger") return wire.peek_lines || [];
    return (srcSc?.out_head?.length ? srcSc.out_head : wire.peek_lines) || [];
  }

  computePinnedWireSearch(lines, query, filterMode = true) {
    const rawQ = String(query || "").trim();
    const q = rawQ.toLowerCase();
    const matchLineIndices = [];
    const displayRows = [];
    if (!q) {
      for (let i = 0; i < lines.length; i++) {
        displayRows.push({ lineIdx: i, text: lines[i] ?? "", isMatch: false, matchOrder: -1 });
      }
      return { query: rawQ, matchLineIndices, displayRows };
    }
    for (let i = 0; i < lines.length; i++) {
      const txt = String(lines[i] ?? "");
      const isMatch = txt.toLowerCase().includes(q);
      if (isMatch) {
        const order = matchLineIndices.length;
        matchLineIndices.push(i);
        displayRows.push({ lineIdx: i, text: txt, isMatch: true, matchOrder: order });
      } else if (!filterMode) {
        displayRows.push({ lineIdx: i, text: txt, isMatch: false, matchOrder: -1 });
      }
    }
    return { query: rawQ, matchLineIndices, displayRows };
  }

  scrollPinnedWireToActiveMatch(wireId) {
    const st = this.pinnedWires?.get(wireId);
    if (!st || !st.scrollHandle) return;
    const lines = this.getPinnedWireLines(wireId);
    const meta = this.computePinnedWireSearch(lines, st.query, st.filterMode);
    if (meta.matchLineIndices.length === 0) {
      st.activeMatch = 0;
      return;
    }
    st.activeMatch = clamp(st.activeMatch || 0, 0, meta.matchLineIndices.length - 1);
    const targetLineIdx = meta.matchLineIndices[st.activeMatch];
    const displayIdx = meta.displayRows.findIndex(r => r.lineIdx === targetLineIdx);
    if (displayIdx >= 0) {
      try { st.scrollHandle.scroll_to_item(displayIdx); } catch (_) {}
    }
  }

  stepPinnedWireMatch(wireId, delta, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    const lines = this.getPinnedWireLines(wireId);
    const meta = this.computePinnedWireSearch(lines, st.query, st.filterMode);
    const total = meta.matchLineIndices.length;
    if (total === 0) return;
    st.activeMatch = ((st.activeMatch || 0) + delta + total * 1000) % total;
    this.scrollPinnedWireToActiveMatch(wireId);
    this.notifyOverlayOnly(cx);
  }

  bringPinnedWireToFront(wireId, cx) {
    if (!this.pinnedWires || !this.pinnedWires.has(wireId)) return;
    const keys = Array.from(this.pinnedWires.keys());
    if (keys[keys.length - 1] === wireId) return;
    const st = this.pinnedWires.get(wireId);
    this.pinnedWires.delete(wireId);
    this.pinnedWires.set(wireId, st);
    if (cx) this.notifyOverlayOnly(cx);
  }

  focusPinnedWire(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    const vw = Math.max(320, this.canvasSize.w || 960);
    const vh = Math.max(200, this.canvasSize.h || 520);
    const z = 1.0;
    const targetSx = st.w >= vw - 24 ? 12 : Math.round((vw - st.w) / 2);
    const targetSy = st.h >= vh - 24 ? 12 : Math.round((vh - st.h) / 2);
    this.camera.zoom = z;
    this.camera.panX = targetSx - Math.round(st.wx * z);
    this.camera.panY = targetSy - Math.round(st.wy * z);
    this.bringPinnedWireToFront(wireId, cx);
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    cx.notify();
  }

  pinWire(wireId, cx, forcePin = false) {
    if (!this.pinnedWires) this.pinnedWires = new Map();
    if (!forcePin && this.pinnedWires.has(wireId)) {
      const old = this.pinnedWires.get(wireId);
      this.pinnedWires.delete(wireId);
      this.disposePinnedWireState(old, cx);
      this.notifyOverlayOnly(cx);
      cx.notify();
      return;
    }
    if (!this.pinnedWires.has(wireId) && this.pinnedWires.size >= 4) {
      const oldest = this.pinnedWires.keys().next().value;
      if (oldest !== undefined) {
        const old = this.pinnedWires.get(oldest);
        this.pinnedWires.delete(oldest);
        this.disposePinnedWireState(old, cx);
      }
    }
    if (!this.pinnedWires.has(wireId)) {
      const nodes = this.graph?.nodes || [];
      const wire = (this.graph?.wires || []).find(x => x.id === wireId);
      const fn = wire ? nodes.find(n => n.id === wire.from_node) : null;
      const tn = wire ? nodes.find(n => n.id === wire.to_node) : null;
      const p0 = wire && fn ? portScreenPos(fn, wire.from_port, "out", this.camera) : { x: 240, y: 180 };
      const p1 = wire && tn ? portScreenPos(tn, wire.to_port, "in", this.camera) : { x: 420, y: 180 };
      const cw = Math.max(420, this.canvasSize.w || 960);
      const ch = Math.max(280, this.canvasSize.h || 520);
      const monW = 430;
      const monH = 290;
      const idx = this.pinnedWires.size;
      const initSx = clamp(Math.round((p0.x + p1.x) / 2 - monW / 2 + idx * 24), 12, Math.max(12, cw - monW - 12));
      const initSy = clamp(Math.round((p0.y + p1.y) / 2 + 22 + idx * 22), 12, Math.max(12, ch - monH - 12));
      const initWpt = screenToWorld(initSx, initSy, this.camera);

      let searchState = null;
      let scrollHandle = null;
      try {
        searchState = InputState.new({ placeholder: "Search stream… (Enter: next)" });
      } catch (_) {}
      try {
        scrollHandle = ScrollHandle.new();
      } catch (_) {}

      const st = {
        wx: Math.round(initWpt.x),
        wy: Math.round(initWpt.y),
        w: monW,
        h: monH,
        maximized: false,
        prevRect: null,
        wrap: false,
        copiedAt: 0,
        query: "",
        filterMode: true,
        activeMatch: 0,
        searchFocused: false,
        searchState,
        scrollHandle,
        lastCornerClickAt: 0,
        closed: false,
      };
      if (searchState) {
        searchState.on("focus", (_e, c) => {
          if (!this.alive || st.closed) return;
          st.searchFocused = true;
          this.bringPinnedWireToFront(wireId, c);
          this.notifyOverlayOnly(c);
          c.notify();
        });
        searchState.on("blur", (_e, c) => {
          if (!this.alive || st.closed) return;
          st.searchFocused = false;
          this.notifyOverlayOnly(c);
          c.notify();
        });
        searchState.on("change", (_e, c) => {
          if (!this.alive || st.closed) return;
          let next = "";
          try { next = searchState.value(); } catch (_) { return; }
          st.query = next;
          st.activeMatch = 0;
          this.scrollPinnedWireToActiveMatch(wireId);
          this.notifyOverlayOnly(c);
        });
        searchState.on("submit", (ev, c) => {
          if (!this.alive || st.closed) return;
          this.stepPinnedWireMatch(wireId, ev?.shift ? -1 : 1, c);
        });
      }
      this.pinnedWires.set(wireId, st);
    } else {
      this.bringPinnedWireToFront(wireId, cx);
    }
    this.notifyOverlayOnly(cx);
  }

  unpinWire(wireId, cx) {
    const old = this.pinnedWires?.get(wireId);
    if (this.pinnedWires?.delete?.(wireId)) {
      this.disposePinnedWireState(old, cx);
      this.notifyOverlayOnly(cx);
      cx.notify();
    }
  }

  togglePinnedWireWrap(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    st.wrap = !st.wrap;
    this.notifyOverlayOnly(cx);
  }

  togglePinnedWireFilter(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    st.filterMode = !st.filterMode;
    this.scrollPinnedWireToActiveMatch(wireId);
    this.notifyOverlayOnly(cx);
  }

  focusPinnedWireSearch(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    this.bringPinnedWireToFront(wireId, cx);
    st.searchFocused = true;
    try { st.searchState?.focus?.(); } catch (_) {}
    this.notifyOverlayOnly(cx);
    cx.notify();
  }

  clearOrBlurPinnedWireSearch(wireId, cx, clearOnly = false) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    if (st.query) {
      st.query = "";
      st.activeMatch = 0;
      try { st.searchState?.set_value?.(""); } catch (_) {}
      if (!clearOnly) {
        this.notifyOverlayOnly(cx);
        return;
      }
      this.notifyOverlayOnly(cx);
      return;
    }
    st.searchFocused = false;
    try { st.searchState?.blur?.(); } catch (_) {}
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
    cx.notify();
  }

  togglePinnedWireMaximize(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    this.bringPinnedWireToFront(wireId, cx);
    if (st.maximized) {
      st.maximized = false;
      if (st.prevRect) {
        st.wx = st.prevRect.wx;
        st.wy = st.prevRect.wy;
        st.w = st.prevRect.w;
        st.h = st.prevRect.h;
        st.prevRect = null;
      }
    } else {
      st.prevRect = { wx: st.wx, wy: st.wy, w: st.w, h: st.h };
      st.maximized = true;
    }
    this.notifyOverlayOnly(cx);
  }

  startPinnedWireMove(wireId, ev, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    this.bringPinnedWireToFront(wireId, cx);
    const wp = this.winPt(ev);
    const sp = this.winToStage(wp);
    if (st.maximized) {
      // Dragging the header of a maximized monitor seamlessly detaches it into world-space!
      const cw = Math.max(420, this.canvasSize.w || 960);
      const ch = Math.max(280, this.canvasSize.h || 520);
      const curW = Math.max(420, cw - 36);
      const curH = Math.max(280, ch - 36);
      const curWpt = screenToWorld(18, 18, this.camera);
      st.wx = Math.round(curWpt.x);
      st.wy = Math.round(curWpt.y);
      st.w = curW;
      st.h = curH;
      st.maximized = false;
      st.prevRect = null;
    }
    const wpt = screenToWorld(sp.x, sp.y, this.camera);
    this.drag = {
      kind: "pwire_move",
      wireId,
      startWinX: wp.x,
      startWinY: wp.y,
      grabOffsetWx: wpt.x - st.wx,
      grabOffsetWy: wpt.y - st.wy,
    };
    this.notifyRoot(cx);
  }

  startPinnedWireResize(wireId, edge, ev, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    this.bringPinnedWireToFront(wireId, cx);
    const now = Date.now();
    if (edge === "br" && now - (st.lastCornerClickAt || 0) < 360) {
      st.lastCornerClickAt = 0;
      st.maximized = false;
      st.prevRect = null;
      st.w = 430;
      st.h = 290;
      this.notifyOverlayOnly(cx);
      return;
    }
    if (edge === "br") st.lastCornerClickAt = now;
    if (st.maximized) {
      const cw = Math.max(420, this.canvasSize.w || 960);
      const ch = Math.max(280, this.canvasSize.h || 520);
      const curWpt = screenToWorld(18, 18, this.camera);
      st.wx = Math.round(curWpt.x);
      st.wy = Math.round(curWpt.y);
      st.w = Math.max(420, cw - 36);
      st.h = Math.max(280, ch - 36);
      st.maximized = false;
      st.prevRect = null;
    }
    const wp = this.winPt(ev);
    this.drag = {
      kind: "pwire_resize",
      wireId,
      edge,
      startWinX: wp.x,
      startWinY: wp.y,
      origW: st.w,
      origH: st.h,
    };
    this.notifyRoot(cx);
  }

  // ---- Path Suggestions for `cat` / `file-input` / `glob-input` ----

  queryPathSuggestions(query, cx) {
    if (!this.alive) return;
    const gen = ++this.pathSuggestGen;
    const cwd = this.graph?.cwd || home() || ".";
    const q = String(query || "");
    cx.spawn(async c => {
      await c.sleep(45);
      if (!this.alive || gen !== this.pathSuggestGen || !this.textEdit?.suggestPaths) return;
      try {
        const res = await exec(matrixBin(), ["paths", "--cwd", cwd, "--query", q, "--limit", "10"], { timeout: 1200 });
        if (!this.alive || gen !== this.pathSuggestGen || !this.textEdit?.suggestPaths) return;
        const parsed = res?.code === 0 ? safeJson(res.stdout?.trim()) : null;
        this.pathSuggestions = Array.isArray(parsed) ? parsed.slice(0, 10) : [];
        this.pathSuggestIdx = 0;
        try { if (this.inspector) c.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(c);
      } catch (_) {}
    });
  }

  pickPathSuggestion(item, cx) {
    const ed = this.textEdit;
    if (!ed || !item?.path) return;
    const nextVal = String(item.path);
    ed.value = nextVal;
    if (ed.kind === "session_cwd") {
      this.pathSuggestions = [];
      this.textEdit = null;
      this.retireTextEdit(ed, cx);
      this.dispatchCmd({ op: "set_session_cwd", cwd: nextVal }, cx);
      this.focusSelf(cx);
      this.notifyAll(cx);
      return;
    }
    if (item.is_dir) {
      // Directory picked: drill into folder smoothly and refresh suggestions!
      ed.focused = true;
      try { ed.state?.set_value?.(nextVal); } catch (_) {}
      try { ed.state?.focus?.(); } catch (_) {}
      this.queryPathSuggestions(nextVal, cx);
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      this.notifyOverlayOnly(cx);
      return;
    }
    this.pathSuggestions = [];
    const nodeId = ed.nodeId;
    const field = ed.field;
    this.textEdit = null;
    this.pathSuggestions = [];
    this.retireTextEdit(ed, cx);
    this.dispatchCmd({ op: "set_field", node_id: nodeId, field, value: nextVal }, cx);
    this.focusSelf(cx);
    this.notifyAll(cx);
  }

  // ---- Herdr Files Drag-and-Drop into `cat` node, Inspector, or Canvas ----

  findPathFieldForNode(node) {
    if (!node) return null;
    if (node.node_type === "in") return "cwd";
    if (!Array.isArray(node.controls)) return null;
    const hit = node.controls.find(c => !c.wired && (c.widget === "file" || c.widget === "glob"))
      || node.controls.find(c => !c.wired && c.widget === "text");
    return hit ? hit.field : null;
  }

  activeFilesDrag() {
    const d = shared(FILES_DRAG_KEY);
    if (d && Array.isArray(d.paths) && d.paths.length > 0 && Date.now() - (Number(d.at) || 0) <= 120000) {
      return d;
    }
    return null;
  }

  resolveExternalFileTarget(wp) {
    const rootX = this.rootOriginValid ? this.rootWinOrigin.x : 0;
    const rootY = this.rootOriginValid ? this.rootWinOrigin.y : 0;
    const relX = wp.x - rootX;
    const relY = wp.y - rootY;
    const topChrome = HEADER_H
      + (this.bashBarOpen ? BASH_BAR_H : 0)
      + (this.paletteOpen ? PALETTE_H : 0)
      + (this.graph?.subgrid ? SUBGRID_BAR_H : 0);

    // 1. Over Left Inspector? Drop onto selected node's path/text field!
    if (this.inspectorOpen && relX >= 0 && relX <= this.inspectorWidth && relY >= topChrome) {
      const selNode = (this.graph?.nodes || []).find(n => this.sel.nodeIds.includes(n.id))
        || (this.graph?.nodes || []).find(n => this.findPathFieldForNode(n) != null);
      if (selNode) {
        const field = this.findPathFieldForNode(selNode);
        if (field) return { kind: "inspector", node: selNode, field };
      }
    }

    // 2. Over Canvas Stage? Check hovered node first, else empty canvas -> new `cat` node!
    const sp = this.winToStage(wp);
    if (sp.x >= 0 && sp.y >= 0 && sp.x <= (this.canvasSize.w || 960) && sp.y <= (this.canvasSize.h || 520)) {
      const nodes = this.graph?.nodes || [];
      for (let i = nodes.length - 1; i >= 0; i--) {
        const n = nodes[i];
        const r = nodeScreenRect(n, this.camera);
        if (sp.x >= r.x && sp.x <= r.x + r.w && sp.y >= r.y && sp.y <= r.y + r.h) {
          const field = this.findPathFieldForNode(n);
          if (field) return { kind: "node", node: n, field, x: sp.x, y: sp.y };
          break;
        }
      }
      const wpt = screenToWorld(sp.x, sp.y, this.camera);
      const gx = snapGridUnits((wpt.x - 8 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
      const gy = snapGridUnits((wpt.y - 4.5 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
      return { kind: "canvas", gx, gy, x: sp.x, y: sp.y };
    }
    return null;
  }

  onExternalFilesMove(ev, cx) {
    const d = this.activeFilesDrag();
    if (!d) {
      if (this.externalFileDrag) {
        this.externalFileDrag = null;
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }
    if (ev?.pressed_button !== "left") {
      try { setShared(FILES_DRAG_KEY, null); } catch (_) {}
      if (this.externalFileDrag) {
        this.externalFileDrag = null;
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }
    const px = Number(ev?.position?.x ?? 0);
    const py = Number(ev?.position?.y ?? 0);
    const dx = px - (Number(d.fromX) || 0);
    const dy = py - (Number(d.fromY) || 0);
    if (dx * dx + dy * dy < 16) return;
    const wp = this.winPt(ev);
    const target = this.resolveExternalFileTarget(wp);
    const prevKey = this.externalFileDrag?.key || "";
    const nextKey = target ? `${target.kind}:${target.node?.id ?? ""}:${target.gx ?? ""}:${target.gy ?? ""}` : "";
    if (!target) {
      if (this.externalFileDrag) {
        this.externalFileDrag = null;
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }
    this.externalFileDrag = { paths: d.paths, target, key: nextKey, x: target.x ?? 0, y: target.y ?? 0 };
    if (nextKey !== prevKey) {
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }
    this.notifyOverlayOnly(cx);
  }

  onExternalFilesUp(ev, cx) {
    const d = this.activeFilesDrag();
    const curExt = this.externalFileDrag;
    this.externalFileDrag = null;
    if (!d) {
      if (curExt) {
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }
    const px = Number(ev?.position?.x ?? 0);
    const py = Number(ev?.position?.y ?? 0);
    const dx = px - (Number(d.fromX) || 0);
    const dy = py - (Number(d.fromY) || 0);
    if (dx * dx + dy * dy < 16) return;
    const target = this.resolveExternalFileTarget(this.winPt(ev)) || curExt?.target || null;
    if (!target) {
      if (curExt) {
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }
    try { setShared(FILES_DRAG_KEY, null); } catch (_) {}
    cx.spawn(async c => {
      await this.applyExternalFileDrop(d.paths, target, c);
    });
  }

  async applyExternalFileDrop(rawPaths, target, cx) {
    const { accepted, refused } = sanitizeDroppedPaths(rawPaths);
    if (accepted.length === 0) {
      if (refused > 0) {
        this.statusMsg = { err: true, text: "Refused dropped path with control characters" };
        this.notifyAll(cx);
      }
      return;
    }
    const cwd = this.graph?.cwd || home() || ".";
    const formatted = accepted.map(p => formatPathForCwd(p, cwd));
    const joined = formatted[0];

    if (target?.kind === "node" && target.node) {
      if (target.node.node_type === "in") {
        if (this.textEdit?.kind === "session_cwd") this.cancelActiveTextEdit(cx, true);
        this.sel = { nodeIds: [target.node.id], wireIds: [] };
        await this.dispatchCmdAwait({ op: "set_session_cwd", cwd: accepted[0] }, cx);
        return;
      }
      const field = target.field || this.findPathFieldForNode(target.node);
      if (field) {
        if (this.textEdit?.kind === "field" && this.textEdit.nodeId === target.node.id && this.textEdit.field === field) {
          this.cancelActiveTextEdit(cx, true);
        }
        this.sel = { nodeIds: [target.node.id], wireIds: [] };
        await this.dispatchCmdAwait({ op: "set_field", node_id: target.node.id, field, value: joined }, cx);
        return;
      }
    }

    if (target?.kind === "inspector") {
      const selNode = (this.graph?.nodes || []).find(n => this.sel.nodeIds.includes(n.id));
      if (selNode?.node_type === "in") {
        if (this.textEdit?.kind === "session_cwd") this.cancelActiveTextEdit(cx, true);
        await this.dispatchCmdAwait({ op: "set_session_cwd", cwd: accepted[0] }, cx);
        return;
      }
      const node = target.node
        || selNode
        || (this.graph?.nodes || []).find(n => this.findPathFieldForNode(n) != null);
      const field = target.field || (node ? this.findPathFieldForNode(node) : null);
      if (node && field) {
        if (this.textEdit?.kind === "field" && this.textEdit.nodeId === node.id && this.textEdit.field === field) {
          this.cancelActiveTextEdit(cx, true);
        }
        this.sel = { nodeIds: [node.id], wireIds: [] };
        await this.dispatchCmdAwait({ op: "set_field", node_id: node.id, field, value: joined }, cx);
        return;
      }
    }

    // Dropped onto empty canvas:
    //   1) If the dropped path is a Matrix node folder (`node.kdl` + `run.sh`), import & spawn it!
    //   2) Otherwise spawn a fresh `cat` node pre-filled with the path!
    const gx = target?.gx ?? 18;
    const gy = target?.gy ?? 4;
    try {
      const checkDir = await exec("sh", ["-c", 'test -f "$1/node.kdl" && test -f "$1/run.sh"', "--", accepted[0]], { timeout: 1000 });
      if (checkDir?.code === 0) {
        const impView = await this.dispatchCmdAwait({ op: "import_node_folder", folder_path: accepted[0], gx, gy }, cx);
        if (!impView?.problems?.length) {
          this.activeCat = "yours";
          this.statusMsg = { err: false, text: "Imported node folder → Yours & spawned on canvas!" };
          this.notifyAll(cx);
          return;
        }
      }
    } catch (_) {}
    const prevIds = new Set((this.graph?.nodes || []).map(n => n.id));
    const view = await this.dispatchCmdAwait({ op: "drop_node_on_canvas", node_type: "cat", gx, gy }, cx);
    const created = (view?.nodes || []).find(n => !prevIds.has(n.id));
    if (created) {
      this.sel = { nodeIds: [created.id], wireIds: [] };
      await this.dispatchCmdAwait({ op: "set_field", node_id: created.id, field: "paths", value: joined }, cx);
    }
  }

  selectSingleNode(nodeId, additive, cx) {
    this.scrollInspectorTo(0);
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
    this.commitActiveTextEdit(cx);

    if (additive) {
      const has = this.sel.nodeIds.includes(nodeId);
      this.sel.nodeIds = has
        ? this.sel.nodeIds.filter(id => id !== nodeId)
        : [...this.sel.nodeIds, nodeId];
    } else {
      this.sel = { nodeIds: [nodeId], wireIds: [] };
    }
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
  }

  setNodeField(nodeId, field, value, cx) {
    this.dispatchCmd({ op: "set_field", node_id: nodeId, field, value }, cx);
  }

  setNodeFields(nodeId, fields, cx) {
    if (!fields || typeof fields !== "object") return;
    this.dispatchCmd({ op: "set_fields", node_id: nodeId, fields }, cx);
  }

  deleteSelection(cx) {
    if (this.sel.nodeIds.length === 0 && this.sel.wireIds.length === 0) return;
    const node_ids = [...this.sel.nodeIds];
    const wire_ids = [...this.sel.wireIds];
    this.sel = { nodeIds: [], wireIds: [] };
    this.dispatchCmd({ op: "delete_selection", node_ids, wire_ids }, cx);
  }

  fitView() {
    const nodes = this.graph?.nodes || [];
    if (nodes.length === 0) {
      this.camera = { panX: 48, panY: 42, zoom: 1.0 };
      return;
    }
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      const x = n.gx * GRID_UNIT;
      const y = n.gy * GRID_UNIT;
      const w = Math.max(14, n.gw || 16) * GRID_UNIT;
      const h = Math.max(8, n.gh || 9) * GRID_UNIT;
      if (x < minX) minX = x;
      if (y < minY) minY = y;
      if (x + w > maxX) maxX = x + w;
      if (y + h > maxY) maxY = y + h;
    }
    const pad = 42;
    const bw = Math.max(260, maxX - minX);
    const bh = Math.max(160, maxY - minY);
    const vw = Math.max(320, this.canvasSize.w || 960);
    const vh = Math.max(200, this.canvasSize.h || 520);
    const fitZ = Math.min((vw - pad * 2) / bw, (vh - pad * 2) / bh, 1.0);
    const z = clamp(fitZ, MIN_ZOOM, 1.0);
    this.camera = {
      zoom: z,
      panX: (vw - bw * z) / 2 - minX * z,
      panY: (vh - bh * z) / 2 - minY * z,
    };
  }

  // ---- Bitwig Grid Exact Scroll / Zoom / Pan Model --------------------------

  zoomAt(nextZoom, anchorX, anchorY, cx) {
    const oldZ = this.camera.zoom || 1;
    const newZ = clamp(nextZoom, MIN_ZOOM, MAX_ZOOM);
    if (Math.abs(newZ - oldZ) < 0.0005) return;
    this.camera.panX = anchorX - ((anchorX - this.camera.panX) / oldZ) * newZ;
    this.camera.panY = anchorY - ((anchorY - this.camera.panY) / oldZ) * newZ;
    this.camera.zoom = newZ;
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  onCanvasWheel(ev, cx) {
    cx.stop_propagation();
    const dx = Number(ev?.delta?.x ?? 0);
    const dy = Number(ev?.delta?.y ?? 0);
    if (dx === 0 && dy === 0) return;
    const mod = ev?.modifiers || {};

    // Ctrl (or Cmd) + Wheel -> cursor-anchored smooth zoom (15%–300%)
    if (mod.control || mod.platform) {
      const factor = dy > 0 ? 1.12 : 0.89;
      const sp = this.stagePtFromEvent(ev, { x: this.canvasSize.w / 2, y: this.canvasSize.h / 2 });
      this.zoomAt(this.camera.zoom * factor, sp.x, sp.y, cx);
      return;
    }

    const scale = Math.abs(dy) < 6 && Math.abs(dx) < 6 ? 42 : 1.0;

    // Alt + Wheel -> horizontal scroll
    if (mod.alt) {
      const stepX = (Math.abs(dx) > Math.abs(dy) ? dx : dy) * scale;
      this.camera.panX += stepX;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
      return;
    }

    // Unmodified wheel -> vertical scroll (plus horizontal for 2D trackpad swipes)
    this.camera.panX += dx * scale;
    this.camera.panY += dy * scale;
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
  }

  onModifiersChanged(ev, cx) {
    const mod = ev?.modifiers || {};
    const wantPan = Boolean(mod.alt || mod.shift);
    const nextAlt = Boolean(mod.alt);
    if (wantPan !== this.panReady || nextAlt !== this.altDown) {
      this.panReady = wantPan;
      this.altDown = nextAlt;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
  }

  // ---- Local 60 FPS Drag Gestures (matrix-root owns window listeners!) ------

  winPt(ev) {
    const z = uiZoom();
    return {
      x: Number(ev?.position?.x ?? 0) / z,
      y: Number(ev?.position?.y ?? 0) / z,
    };
  }

  stageOffsetsFromRoot() {
    const left = this.inspectorOpen ? (this.inspectorWidth + SPLITTER_W) : 0;
    const top = HEADER_H
      + (this.bashBarOpen ? BASH_BAR_H : 0)
      + (this.paletteOpen ? PALETTE_H : 0)
      + (this.graph?.subgrid ? SUBGRID_BAR_H : 0);
    return { left: left + 1, top: top + 1 };
  }

  recordRootOrigin(ev) {
    const z = uiZoom();
    if (ev?.bounds && Number.isFinite(ev.bounds.x) && Number.isFinite(ev.bounds.y)) {
      this.rootWinOrigin = { x: ev.bounds.x / z, y: ev.bounds.y / z };
      this.rootOriginValid = true;
      if (!this.stageOriginValid) {
        const off = this.stageOffsetsFromRoot();
        this.stageWinOrigin = { x: this.rootWinOrigin.x + off.left, y: this.rootWinOrigin.y + off.top };
      }
    }
  }

  recordStageOrigin(ev) {
    const z = uiZoom();
    if (ev?.bounds && Number.isFinite(ev.bounds.x) && Number.isFinite(ev.bounds.y)) {
      this.stageWinOrigin = { x: ev.bounds.x / z, y: ev.bounds.y / z };
      this.stageOriginValid = true;
      const off = this.stageOffsetsFromRoot();
      this.rootWinOrigin = { x: this.stageWinOrigin.x - off.left, y: this.stageWinOrigin.y - off.top };
      this.rootOriginValid = true;
    }
  }

  stageOriginNow() {
    if (this.rootOriginValid) {
      const off = this.stageOffsetsFromRoot();
      return { x: this.rootWinOrigin.x + off.left, y: this.rootWinOrigin.y + off.top };
    }
    return this.stageWinOrigin;
  }

  winToStage(wp) {
    const o = this.stageOriginNow();
    return { x: wp.x - o.x, y: wp.y - o.y };
  }

  /**
   * ONLY call from handlers attached directly to `#mx-stage` (NEVER from `matrix-root` window listeners!).
   */
  stagePtFromEvent(ev, fallback) {
    const z = uiZoom();
    this.recordStageOrigin(ev);
    if (ev?.local_position && Number.isFinite(ev.local_position.x) && Number.isFinite(ev.local_position.y)) {
      return {
        x: ev.local_position.x / z,
        y: ev.local_position.y / z,
      };
    }
    if (ev?.position && Number.isFinite(ev.position.x) && Number.isFinite(ev.position.y)) {
      return this.winToStage({ x: ev.position.x / z, y: ev.position.y / z });
    }
    return fallback || { x: 0, y: 0 };
  }

  onStageHoverMove(ev, cx) {
    const sp = this.stagePtFromEvent(ev);
    if (this.drag || this.quickAdd || this.deleteModal || this.closeModal || this.textEdit) {
      return;
    }
    const next = hitTestStage(this.graph, this.camera, sp.x, sp.y, this.canvasSize);
    const nextKey = next.kind === "wire"
      ? `wire:${next.wire.id}`
      : next.kind === "port"
        ? `port:${next.node.id}:${next.side}:${next.port.id}`
        : next.kind === "node" || next.kind === "resize"
          ? `${next.kind}:${next.node.id}`
          : next.kind;
    const prev = this.hoverTarget;
    if (nextKey !== this.hoverKey) {
      this.hoverTarget = next.kind === "empty" ? null : next;
      this.hoverKey = nextKey;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      this.notifyOverlayOnly(cx);
    } else if (next.kind === "wire" && prev?.kind === "wire") {
      if (Math.hypot(next.x - prev.x, next.y - prev.y) >= 10) {
        this.hoverTarget = next;
        this.notifyOverlayOnly(cx);
      }
    }
  }

  startNodeResizeDrag(node, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const wp = this.winPt(ev);
    const gw = Math.max(16, node.gw || 22);
    const gh = Math.max(10, node.gh || 13);
    const live = new Map();
    live.set(node.id, { gx: node.gx, gy: node.gy, gw, gh, role: "resize" });
    this.drag = {
      kind: "resize_node",
      node,
      startWinX: wp.x,
      startWinY: wp.y,
      origGw: gw,
      origGh: gh,
      previewGw: gw,
      previewGh: gh,
      moved: false,
      livePositions: live,
      lastSnapKey: `${gw}:${gh}`,
    };
    this.hoverTarget = null;
    this.hoverKey = "";
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  startTapScrollDrag(nodeId, curS, maxS, trackH, thumbH, ev, cx) {
    if (maxS <= 0) return;
    const wp = this.winPt(ev);
    const z = uiZoom();
    let startS = curS;
    if (ev?.local_position && Number.isFinite(ev.local_position.y)) {
      const ly = ev.local_position.y / z;
      const avail = Math.max(12, trackH - thumbH);
      const curThumbY = (curS / maxS) * avail;
      if (ly < curThumbY || ly > curThumbY + thumbH) {
        startS = clamp(Math.round(((ly - thumbH / 2) / avail) * maxS), 0, maxS);
        if (startS === 0) delete this.scopeScroll[nodeId];
        else this.scopeScroll[nodeId] = startS;
      }
    }
    this.drag = {
      kind: "scroll_tap",
      nodeId,
      startWinY: wp.y,
      origS: startS,
      maxS,
      availPx: Math.max(12, trackH - thumbH),
    };
    this.hoveredScrollbar = `tap:${nodeId}`;
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyRoot(cx);
  }

  startInspectorOutputScrollDrag(scrollKey, curS, maxS, trackH, thumbH, ev, cx) {
    if (maxS <= 0) return;
    const wp = this.winPt(ev);
    const z = uiZoom();
    let startS = curS;
    if (ev?.local_position && Number.isFinite(ev.local_position.y)) {
      const ly = ev.local_position.y / z;
      const avail = Math.max(12, trackH - thumbH);
      const curThumbY = (curS / maxS) * avail;
      if (ly < curThumbY || ly > curThumbY + thumbH) {
        startS = clamp(Math.round(((ly - thumbH / 2) / avail) * maxS), 0, maxS);
        if (scrollKey === "stdin") this.stdinScroll = startS;
        else this.liveOutScroll = startS;
      }
    }
    this.drag = {
      kind: "scroll_insp_out",
      scrollKey,
      startWinY: wp.y,
      origS: startS,
      maxS,
      availPx: Math.max(12, trackH - thumbH),
    };
    this.hoveredScrollbar = `insp:${scrollKey}`;
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    this.notifyRoot(cx);
  }

  startStepperScrubDrag(node, field, cur, min, max, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "scrub_stepper",
      nodeId: node.id,
      field,
      startWinY: wp.y,
      origVal: cur,
      lastVal: cur,
      min,
      max,
    };
    this.notifyRoot(cx);
  }

  startInspectorResize(ev, cx) {
    const wp = this.winPt(ev);
    this.drag = {
      kind: "resize_inspector",
      startWinX: wp.x,
      origWidth: this.inspectorWidth,
    };
    this.hoverTarget = null;
    this.hoverKey = "";
    cx.notify();
  }

  startMinimapDrag(ev, mmW, mmH, cx) {
    const z = uiZoom();
    const lp = ev?.local_position;
    const mx = lp ? lp.x / z : mmW / 2;
    const my = lp ? lp.y / z : mmH / 2;
    const wp = this.winPt(ev);
    this.drag = {
      kind: "minimap",
      mmW,
      mmH,
      startWinX: wp.x,
      startWinY: wp.y,
      startMx: mx,
      startMy: my,
    };
    this.panToMinimapPoint(mx, my, mmW, mmH);
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  panToMinimapPoint(mx, my, mmW, mmH) {
    const mm = minimapGeometry(this.graph, this.camera, this.canvasSize, mmW, mmH);
    const pt = mm.fromMm(mx, my);
    this.camera.panX = (this.canvasSize.w || 960) / 2 - pt.wx * this.camera.zoom;
    this.camera.panY = (this.canvasSize.h || 520) / 2 - pt.wy * this.camera.zoom;
  }

  startPaletteDrag(paletteNode, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "palette",
      paletteNode,
      startWinX: wp.x,
      startWinY: wp.y,
      sx: -100,
      sy: -100,
      snapGx: null,
      snapGy: null,
      moved: false,
      highlight: null,
      livePositions: null,
      lastSnapKey: "",
    };
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  startTerminalBlockDrag(termBlock, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "term_block",
      termBlock,
      startWinX: wp.x,
      startWinY: wp.y,
      sx: -100,
      sy: -100,
      snapGx: null,
      snapGy: null,
      moved: false,
      highlight: null,
      livePositions: null,
      lastSnapKey: "",
    };
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  dropTerminalBlockWithSnapshot(tb, gx, gy, cx) {
    cx.spawn(async c => {
      let sp = tb.spool_path || null;
      if (!sp && tb.terminal && tb.id != null) {
        try {
          const cometBin = `${home()}/.local/bin/comet-core`;
          const res = await exec(cometBin, ["block-snapshot", "--terminal", String(tb.terminal), "--id", String(tb.id)], { timeout: 2500 });
          if (res?.code === 0 && res.stdout?.trim()) {
            const ans = safeJson(res.stdout.trim());
            if (ans?.kind === "block_snapshot" && ans.path) sp = ans.path;
          }
        } catch (_) {}
      }
      if (!this.alive) return;
      await this.dispatchCmdAwait({
        op: "drop_terminal_block",
        block_id: Number(tb.id || 0),
        cmd: String(tb.cmd || ""),
        cwd: String(tb.cwd || this.graph?.cwd || home() || "."),
        spool_path: sp,
        gx,
        gy,
      }, c);
    });
  }

  startNodeDrag(node, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const shift = Boolean(ev?.modifiers?.shift);
    const now = Date.now();

    // Check double-click FIRST (even if `node` is already selected!) so double-clicking Tap,
    // Script, or Sub-Grid ALWAYS triggers reliably!
    if (!shift && this.lastClickNodeId === node.id && now - this.lastClickAt < 420) {
      this.lastClickNodeId = null;
      this.lastClickAt = 0;
      if (node.resizable) {
        const isLarge = (node.gw || 22) >= 32 || (node.gh || 13) >= 20;
        this.dispatchCmd({
          op: "resize_node",
          node_id: node.id,
          gw: isLarge ? 22 : 38,
          gh: isLarge ? 12 : 24,
        }, cx);
        return;
      }
      if (node.can_split) {
        this.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
        return;
      }
      if (node.can_dive) {
        this.diveSubGrid(node.id, null, cx);
        return;
      }
    }
    this.lastClickNodeId = node.id;
    this.lastClickAt = now;

    if (shift || !this.sel.nodeIds.includes(node.id)) {
      this.selectSingleNode(node.id, shift, cx);
      this.lastClickNodeId = node.id;
      this.lastClickAt = now;
    }
    if (node.locked || node.node_type === "container") {
      return;
    }
    const selIds = this.sel.nodeIds.includes(node.id) ? this.sel.nodeIds : [node.id];
    const allNodes = this.graph?.nodes || [];
    const draggedNodes = [];
    for (let i = 0; i < allNodes.length; i++) {
      const n = allNodes[i];
      if (selIds.includes(n.id) && !n.locked && n.node_type !== "container") {
        draggedNodes.push({
          id: n.id,
          origGx: n.gx,
          origGy: n.gy,
          gx: n.gx,
          gy: n.gy,
          gw: Math.max(14, n.gw || 16),
          gh: Math.max(8, n.gh || 8),
        });
      }
    }
    if (draggedNodes.length === 0) {
      draggedNodes.push({
        id: node.id,
        origGx: node.gx,
        origGy: node.gy,
        gx: node.gx,
        gy: node.gy,
        gw: Math.max(14, node.gw || 16),
        gh: Math.max(8, node.gh || 8),
      });
    }
    const initialLive = new Map();
    for (let i = 0; i < draggedNodes.length; i++) {
      const dn = draggedNodes[i];
      initialLive.set(dn.id, { gx: dn.gx, gy: dn.gy, role: "drag" });
    }

    const wp = this.winPt(ev);
    const r = nodeScreenRect(node, this.camera);
    this.drag = {
      kind: "node",
      node,
      draggedNodes,
      startWinX: wp.x,
      startWinY: wp.y,
      startPanX: this.camera.panX,
      startPanY: this.camera.panY,
      startX: r.x + r.w / 2,
      startY: r.y + r.h / 2,
      sx: r.x + r.w / 2,
      sy: r.y + r.h / 2,
      snapGx: node.gx,
      snapGy: node.gy,
      dgx: 0,
      dgy: 0,
      moved: false,
      dockTarget: null,
      highlight: null,
      wireTarget: null,
      livePositions: initialLive,
      lastSnapKey: "0:0::",
    };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  openQuickAdd(sx, sy, pendingWire, cx) {
    this.commitActiveTextEdit(cx);
    this.closeQuickAdd(cx, true);
    const wpt = screenToWorld(sx, sy, this.camera);
    const gx = snapGridUnits((wpt.x - 8 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
    const gy = snapGridUnits((wpt.y - 4.5 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
    let inputState = null;
    try {
      inputState = InputState.new({ value: "", placeholder: "Search nodes…" });
    } catch (_) {
      inputState = null;
    }
    const qa = {
      x: sx,
      y: sy,
      gx,
      gy,
      query: "",
      selectedIdx: 0,
      pendingWire: pendingWire || null,
      inputState,
      closed: false,
    };
    this.quickAdd = qa;
    if (inputState) {
      inputState.on("change", (_e, c) => {
        if (this.quickAdd !== qa || qa.closed) return;
        let val = "";
        try { val = inputState.value(); } catch (_) {}
        qa.query = val;
        qa.selectedIdx = 0;
        this.notifyOverlayOnly(c);
      });
      inputState.on("submit", (_e, c) => {
        if (this.quickAdd !== qa || qa.closed) return;
        const items = this.getQuickAddItems();
        const pick = items[clamp(qa.selectedIdx || 0, 0, Math.max(0, items.length - 1))];
        if (pick) this.commitQuickAdd(pick, c);
        else this.closeQuickAdd(c);
      });
      try { inputState.focus(); } catch (_) {}
      try { cx?.timer?.after?.(20, () => { if (this.alive && this.quickAdd === qa && !qa.closed) { try { inputState.focus(); } catch (_) {} } }); } catch (_) {}
    } else {
      this.focusSelf(cx);
    }
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  closeQuickAdd(cx, quiet = false) {
    const qa = this.quickAdd;
    if (!qa) return;
    qa.closed = true;
    this.quickAdd = null;
    const st = qa.inputState;
    qa.inputState = null;
    if (st) this.retireEditorState(st, cx);
    if (!quiet) {
      this.focusSelf(cx);
      this.notifyOverlayOnly(cx);
      this.notifyRoot(cx);
    }
  }

  getQuickAddItems() {
    const qa = this.quickAdd;
    const cats = this.graph?.palette || [];
    const all = [];
    for (let i = 0; i < cats.length; i++) {
      const list = cats[i].nodes || [];
      for (let j = 0; j < list.length; j++) all.push(list[j]);
    }
    let filtered = all;
    if (qa?.pendingWire) {
      const pw = qa.pendingWire;
      filtered = filtered.filter(n => {
        if (pw.fromSide === "out") {
          return (n.ports_in || []).some(k => kindsCompatible(pw.wireKind, k));
        }
        return (n.ports_out || []).some(k => kindsCompatible(k, pw.wireKind));
      });
    }
    const q = (qa?.query || "").trim().toLowerCase();
    if (q) {
      filtered = filtered.filter(n => {
        const hay = [n.name, n.node_type, n.summary, n.cmd_hint, n.family, ...(n.words || [])].join(" ").toLowerCase();
        return hay.includes(q);
      });
    }
    return filtered.slice(0, 8);
  }

  commitQuickAdd(item, cx) {
    const qa = this.quickAdd;
    if (!qa || !item) return;
    this.closeQuickAdd(cx, true);
    this.focusSelf(cx);
    this.notifyOverlayOnly(cx);
    if (qa.pendingWire) {
      const pw = qa.pendingWire;
      this.dispatchCmd({
        op: "drop_node_on_port",
        node_type: item.node_type,
        target_node: pw.fromNodeId,
        target_port: pw.fromPortId,
        target_side: pw.fromSide,
        gx: qa.gx,
        gy: qa.gy,
      }, cx);
    } else {
      this.dispatchCmd({
        op: "drop_node_on_canvas",
        node_type: item.node_type,
        gx: qa.gx,
        gy: qa.gy,
      }, cx);
    }
  }

  nudgeSelection(dxUnits, dyUnits, cx) {
    if (!this.sel.nodeIds.length || !this.graph?.nodes) return;
    const moves = [];
    for (let i = 0; i < this.graph.nodes.length; i++) {
      const n = this.graph.nodes[i];
      if (this.sel.nodeIds.includes(n.id)) {
        moves.push([n.id, n.gx + dxUnits, n.gy + dyUnits]);
      }
    }
    if (moves.length > 0) {
      this.dispatchCmd({ op: "move_nodes", moves }, cx);
    }
  }

  duplicateSelection(cx) {
    if (!this.sel.nodeIds.length) return;
    const prevIds = new Set((this.graph?.nodes || []).map(n => n.id));
    this.dispatchCmd({ op: "duplicate_selection", node_ids: [...this.sel.nodeIds] }, cx, view => {
      const added = (view?.nodes || []).filter(n => !prevIds.has(n.id)).map(n => n.id);
      if (added.length > 0) this.sel = { nodeIds: added, wireIds: [] };
    });
  }

  autoPanNearEdge(sp, cx) {
    const w = this.canvasSize.w || 960;
    const hPx = this.canvasSize.h || 520;
    const margin = 42;
    let pdx = 0;
    let pdy = 0;
    if (sp.x > 0 && sp.x < margin) pdx = Math.round(((margin - sp.x) / margin) * 12);
    else if (sp.x > w - margin && sp.x < w) pdx = -Math.round(((sp.x - (w - margin)) / margin) * 12);
    if (sp.y > 0 && sp.y < margin) pdy = Math.round(((margin - sp.y) / margin) * 12);
    else if (sp.y > hPx - margin && sp.y < hPx) pdy = -Math.round(((sp.y - (hPx - margin)) / margin) * 12);
    if (pdx !== 0 || pdy !== 0) {
      this.camera.panX += pdx;
      this.camera.panY += pdy;
      if (this.drag && (this.drag.kind === "wire" || this.drag.kind === "unplug")) {
        this.drag.originX += pdx;
        this.drag.originY += pdy;
      }
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
    }
  }

  onStageRightDown(ev, cx) {
    this.commitActiveTextEdit(cx);
    this.closeQuickAdd(cx);
    this.focusSelf(cx);
    const sp = this.stagePtFromEvent(ev);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "knife",
      startWinX: wp.x,
      startWinY: wp.y,
      startX: sp.x,
      startY: sp.y,
      sx: sp.x,
      sy: sp.y,
      trail: [{ x: sp.x, y: sp.y }],
      moved: false,
      hitWireIds: [],
    };
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  onPortMouseDown(node, port, side, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.closeQuickAdd(cx);
    this.focusSelf(cx);

    if (side === "in" && Boolean(ev?.modifiers?.control)) {
      const existing = (this.graph?.wires || []).find(
        w => w.to_node === node.id && w.to_port === port.id
      );
      if (existing) {
        const srcNode = (this.graph?.nodes || []).find(n => n.id === existing.from_node);
        if (srcNode) {
          const orig = portScreenPos(srcNode, existing.from_port, "out", this.camera);
          const cur = portScreenPos(node, port.id, "in", this.camera);
          const wp = this.winPt(ev);
          this.drag = {
            kind: "unplug",
            wireId: existing.id,
            fromNodeId: existing.from_node,
            fromPortId: existing.from_port,
            fromSide: "out",
            wireKind: existing.kind,
            originX: orig.x,
            originY: orig.y,
            startWinX: wp.x,
            startWinY: wp.y,
            startX: cur.x,
            startY: cur.y,
            sx: cur.x,
            sy: cur.y,
            moved: true,
            highlight: null,
          };
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          this.notifyOverlayOnly(cx);
          this.notifyRoot(cx);
          return;
        }
      }
    }

    const orig = portScreenPos(node, port.id, side, this.camera);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "wire",
      fromNodeId: node.id,
      fromPortId: port.id,
      fromSide: side,
      wireKind: port.kind,
      originX: orig.x,
      originY: orig.y,
      startWinX: wp.x,
      startWinY: wp.y,
      startX: orig.x,
      startY: orig.y,
      sx: orig.x,
      sy: orig.y,
      moved: true,
      highlight: null,
    };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  onStageMouseDown(ev, cx) {
    this.commitActiveTextEdit(cx);
    this.closeQuickAdd(cx);
    this.focusSelf(cx);
    const sp = this.stagePtFromEvent(ev);
    const wp = this.winPt(ev);
    const mod = ev?.modifiers || {};

    // Bitwig hand-pan: Alt or Shift + LMB drag on empty canvas pans freely in 2D!
    if (mod.alt || mod.shift) {
      this.drag = {
        kind: "pan",
        startWinX: wp.x,
        startWinY: wp.y,
        origPanX: this.camera.panX,
        origPanY: this.camera.panY,
      };
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      this.notifyOverlayOnly(cx);
      this.notifyRoot(cx);
      return;
    }

    // Hit-test wires first (plain click pins scrollable Wire Monitor + selects wire;
    // LMB-hold marquee NEVER pins!)
    const hitWire = hitTestWire(this.graph, this.camera, sp.x, sp.y);
    if (hitWire) {
      this.sel = { nodeIds: [], wireIds: [hitWire.id] };
      this.lastEmptyClickAt = 0;
      this.drag = {
        kind: "wire_click",
        wireId: hitWire.id,
        startWinX: wp.x,
        startWinY: wp.y,
        moved: false,
      };
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      this.notifyRoot(cx);
      return;
    }

    // Double-click empty canvas -> Contextual Quick-Add Fuzzy Popup right at cursor!
    const now = Date.now();
    if (
      now - this.lastEmptyClickAt < 340 &&
      this.lastEmptyClickPt &&
      Math.hypot(sp.x - this.lastEmptyClickPt.x, sp.y - this.lastEmptyClickPt.y) < 18
    ) {
      this.lastEmptyClickAt = 0;
      this.openQuickAdd(sp.x, sp.y, null, cx);
      return;
    }
    this.lastEmptyClickAt = now;
    this.lastEmptyClickPt = { x: sp.x, y: sp.y };

    // Empty canvas click: clear selection and start marquee (supports wire-only OR node marquee!)
    this.sel = { nodeIds: [], wireIds: [] };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}

    this.drag = {
      kind: "marquee",
      startWinX: wp.x,
      startWinY: wp.y,
      startX: sp.x,
      startY: sp.y,
      sx: sp.x,
      sy: sp.y,
      moved: false,
    };
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  }

  onStageWindowMove(ev, cx) {
    const d = this.drag;
    if (!d) return;
    if (ev?.pressed_button !== "left" && ev?.pressed_button !== "middle" && ev?.pressed_button !== "right") {
      this.cancelDrag(cx);
      return;
    }

    const wp = this.winPt(ev);
    const wdx = wp.x - d.startWinX;
    const wdy = wp.y - d.startWinY;

    if (d.kind === "resize_inspector") {
      // Left-side Inspector: dragging right widens Inspector, dragging left narrows it!
      // Compensate `camera.panX` by `-deltaW` so the canvas grid stays 100% visually pinned in place!
      const nextW = clamp(Math.round(d.origWidth + wdx), MIN_INSP_W, MAX_INSP_W);
      if (nextW !== this.inspectorWidth) {
        const deltaW = nextW - this.inspectorWidth;
        this.stageWinOrigin = {
          x: this.stageWinOrigin.x + deltaW,
          y: this.stageWinOrigin.y,
        };
        this.camera.panX = Math.round(this.camera.panX - deltaW);
        this.inspectorWidth = nextW;
        cx.notify();
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
      }
      return;
    }

    if (d.kind === "pwire_move") {
      const st = this.pinnedWires?.get(d.wireId);
      if (st) {
        const sp = this.winToStage(wp);
        this.autoPanNearEdge(sp, cx);
        const wpt = screenToWorld(sp.x, sp.y, this.camera);
        st.wx = Math.round(wpt.x - d.grabOffsetWx);
        st.wy = Math.round(wpt.y - d.grabOffsetWy);
        this.notifyOverlayOnly(cx);
      }
      return;
    }

    if (d.kind === "pwire_resize") {
      const st = this.pinnedWires?.get(d.wireId);
      if (st) {
        const cw = Math.max(420, this.canvasSize.w || 960);
        const ch = Math.max(280, this.canvasSize.h || 520);
        const maxW = Math.max(1200, cw - 16);
        const maxH = Math.max(820, ch - 16);
        if (d.edge === "r" || d.edge === "br") {
          st.w = clamp(Math.round(d.origW + wdx), 340, maxW);
        }
        if (d.edge === "b" || d.edge === "br") {
          st.h = clamp(Math.round(d.origH + wdy), 210, maxH);
        }
        this.notifyOverlayOnly(cx);
      }
      return;
    }

    if (d.kind === "wire_click") {
      if (wdx * wdx + wdy * wdy >= 25) d.moved = true;
      return;
    }

    if (d.kind === "scroll_tap") {
      const next = clamp(Math.round(d.origS + (wdy / d.availPx) * d.maxS), 0, d.maxS);
      if ((this.scopeScroll?.[d.nodeId] || 0) !== next) {
        if (next === 0) delete this.scopeScroll[d.nodeId];
        else this.scopeScroll[d.nodeId] = next;
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      }
      return;
    }

    if (d.kind === "scroll_insp_out") {
      const next = clamp(Math.round(d.origS + (wdy / d.availPx) * d.maxS), 0, d.maxS);
      const prev = d.scrollKey === "stdin"
        ? (this.stdinScroll || 0)
        : d.scrollKey === "stderr"
          ? (this.stderrScroll || 0)
          : (this.liveOutScroll || 0);
      if (prev !== next) {
        if (d.scrollKey === "stdin") this.stdinScroll = next;
        else if (d.scrollKey === "stderr") this.stderrScroll = next;
        else this.liveOutScroll = next;
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      }
      return;
    }

    if (d.kind === "scrub_stepper") {
      const fine = Boolean(ev?.modifiers?.shift);
      const pxPerStep = fine ? 24 : 8;
      const next = clamp(Math.round(d.origVal - wdy / pxPerStep), d.min, d.max);
      if (next !== d.lastVal) {
        d.lastVal = next;
        this.setNodeField(d.nodeId, d.field, next, cx);
      }
      return;
    }

    if (d.kind === "resize_node") {
      const z = this.camera.zoom || 1;
      const step = Math.max(1, gridSpecForZoom(z).snapUnits);
      const duX = wdx / (z * GRID_UNIT);
      const duY = wdy / (z * GRID_UNIT);
      const nextGw = clamp(Math.round((d.origGw + duX) / step) * step, 16, 64);
      const nextGh = clamp(Math.round((d.origGh + duY) / step) * step, 10, 42);
      if (nextGw !== d.previewGw || nextGh !== d.previewGh) {
        d.previewGw = nextGw;
        d.previewGh = nextGh;
        d.moved = true;
        // Commit-on-drop: resize ONLY the active node live; push neighbors once on MouseUp!
        const live = new Map();
        live.set(d.node.id, { gx: d.node.gx, gy: d.node.gy, gw: nextGw, gh: nextGh, role: "resize" });
        d.livePositions = live;
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        this.notifyOverlayOnly(cx);
      }
      return;
    }

    if (d.kind === "minimap") {
      this.panToMinimapPoint(d.startMx + wdx, d.startMy + wdy, d.mmW, d.mmH);
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "pan") {
      this.camera.panX = d.origPanX + wdx;
      this.camera.panY = d.origPanY + wdy;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "knife") {
      d.sx = d.startX + wdx;
      d.sy = d.startY + wdy;
      if (Math.hypot(wdx, wdy) >= 6) d.moved = true;
      if (d.moved) {
        const last = d.trail[d.trail.length - 1];
        if (!last || Math.hypot(d.sx - last.x, d.sy - last.y) >= 6) {
          d.trail.push({ x: d.sx, y: d.sy });
          if (d.trail.length > 64) d.trail.shift();
        }
      }
      const hits = d.moved ? knifeTrailHitWires(this.graph, this.camera, d.trail) : [];
      const changed = hits.length !== (d.hitWireIds || []).length || hits.some((id, idx) => id !== d.hitWireIds[idx]);
      d.hitWireIds = hits;
      if (changed) {
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      }
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "marquee") {
      d.sx = d.startX + wdx;
      d.sy = d.startY + wdy;
      if (Math.hypot(wdx, wdy) >= 4) d.moved = true;
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "term_block") {
      const sp = this.winToStage(wp);
      if (wdx * wdx + wdy * wdy >= 25) d.moved = true;
      d.sx = sp.x;
      d.sy = sp.y;
      if (d.moved && sp.y >= 0 && sp.x >= 0) {
        this.autoPanNearEdge(sp, cx);
        const wpt = screenToWorld(sp.x, sp.y, this.camera);
        d.snapGx = snapGridUnits((wpt.x - (18 * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
        d.snapGy = snapGridUnits((wpt.y - (10 * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
        d.livePositions = null;
      } else {
        d.snapGx = null;
        d.snapGy = null;
        d.livePositions = null;
      }
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "palette") {
      const sp = this.winToStage(wp);
      if (wdx * wdx + wdy * wdy >= 25) d.moved = true;
      d.sx = sp.x;
      d.sy = sp.y;
      if (this.dragHoverCat && sp.y >= 0) {
        this.dragHoverCat = null;
        try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      }
      if (d.moved && !this.dragHoverCat && sp.y >= 0 && sp.x >= 0) {
        this.autoPanNearEdge(sp, cx);
        const gwU = d.paletteNode.default_gw || (d.paletteNode.node_type === "tap" ? 22 : d.paletteNode.node_type === "script" ? 18 : 16);
        const ghU = d.paletteNode.default_gh || (d.paletteNode.node_type === "tap" ? 12 : d.paletteNode.node_type === "script" ? 10 : 8);
        const suppressWire = Boolean(ev?.modifiers?.shift);
        const pIn = d.paletteNode.ports_in_view?.length ? d.paletteNode.ports_in_view : (d.paletteNode.ports_in || []);
        const pOut = d.paletteNode.ports_out_view?.length ? d.paletteNode.ports_out_view : (d.paletteNode.ports_out || []);

        const wpt = screenToWorld(sp.x, sp.y, this.camera);
        const rawGx = snapGridUnits((wpt.x - (gwU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
        const rawGy = snapGridUnits((wpt.y - (ghU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);

        // Bitwig commit-on-drop 4-mode DropIntent (ZERO stationary node pushing during drag!)
        const intent = classifyDropIntent(this.graph, this.camera, sp.x, sp.y, {
          dragName: d.paletteNode.name,
          dragNodeType: d.paletteNode.node_type,
          dragGx: rawGx,
          dragGy: rawGy,
          dragGw: gwU,
          dragGh: ghU,
          dragPortsIn: pIn,
          dragPortsOut: pOut,
          excludeNodeId: null,
          autoWire: !suppressWire,
          allowSplice: true,
        });
        d.dropIntent = intent;
        this.updateDragIntentHint(intent);
        d.dockTarget = intent.kind === "module_edge" ? intent.dockTarget : null;
        d.wireTarget = intent.kind === "wire_splice" ? intent.wireTarget : null;
        d.highlight = null;
        d.snapGx = intent.kind === "empty_canvas" ? intent.snapGx : rawGx;
        d.snapGy = intent.kind === "empty_canvas" ? intent.snapGy : rawGy;
        d.livePositions = null;

        const wireId = d.wireTarget?.wire?.id ?? "";
        if (wireId !== d.lastWireKey) {
          d.lastWireKey = wireId;
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        }
      } else {
        d.snapGx = null;
        d.snapGy = null;
        d.dropIntent = null;
        this.updateDragIntentHint(null);
        d.dockTarget = null;
        d.highlight = null;
        d.wireTarget = null;
        d.livePositions = null;
        if (d.lastWireKey) {
          d.lastWireKey = "";
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        }
      }
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "node") {
      if (wdx * wdx + wdy * wdy >= 16) {
        d.moved = true;
        this.lastClickNodeId = null;
        this.lastClickAt = 0;
      }
      const sp = this.winToStage(wp);
      d.sx = sp.x;
      d.sy = sp.y;
      if (this.dragHoverCat && sp.y >= 0) {
        this.dragHoverCat = null;
        try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      }
      if (d.moved && this.dragHoverCat) {
        d.dropIntent = null;
        this.updateDragIntentHint(null);
        d.dockTarget = null;
        d.highlight = null;
        d.wireTarget = null;
        d.livePositions = null;
        this.notifyOverlayOnly(cx);
        return;
      }
      if (d.moved) {
        this.autoPanNearEdge(sp, cx);
        const snapUnits = gridSpecForZoom(this.camera.zoom).snapUnits;
        const panDx = (d.startPanX ?? this.camera.panX) - this.camera.panX;
        const panDy = (d.startPanY ?? this.camera.panY) - this.camera.panY;
        const deltaUnitsX = (wdx + panDx) / (this.camera.zoom * GRID_UNIT);
        const deltaUnitsY = (wdy + panDy) / (this.camera.zoom * GRID_UNIT);
        const targetGx = Math.abs(deltaUnitsX) < snapUnits * 0.4
          ? d.node.gx
          : snapGridUnits(d.node.gx + deltaUnitsX, this.camera.zoom);
        const targetGy = Math.abs(deltaUnitsY) < snapUnits * 0.4
          ? d.node.gy
          : snapGridUnits(d.node.gy + deltaUnitsY, this.camera.zoom);
        d.dgx = targetGx - d.node.gx;
        d.dgy = targetGy - d.node.gy;
        const rawGx = clamp(d.node.gx + d.dgx, -10000, 10000);
        const rawGy = clamp(d.node.gy + d.dgy, -10000, 10000);
        for (let i = 0; i < d.draggedNodes.length; i++) {
          const dn = d.draggedNodes[i];
          dn.gx = clamp(dn.origGx + d.dgx, -10000, 10000);
          dn.gy = clamp(dn.origGy + d.dgy, -10000, 10000);
        }

        const single = d.draggedNodes.length === 1;
        if (single && d.node.node_type !== "container") {
          const isUnwired = !(this.graph?.wires || []).some(
            w => w.from_node === d.node.id || w.to_node === d.node.id
          );
          const suppressWire = Boolean(ev?.modifiers?.shift);
          const nodeGw = Math.max(14, d.node.gw || 16);
          const nodeGh = Math.max(8, d.node.gh || 8);

          // Bitwig commit-on-drop 4-mode DropIntent: stationary nodes stay 100% frozen!
          const intent = classifyDropIntent(this.graph, this.camera, sp.x, sp.y, {
            dragName: d.node.name,
            dragNodeType: d.node.node_type,
            dragGx: rawGx,
            dragGy: rawGy,
            dragGw: nodeGw,
            dragGh: nodeGh,
            dragPortsIn: d.node.ports_in || [],
            dragPortsOut: d.node.ports_out || [],
            excludeNodeId: d.node.id,
            autoWire: !suppressWire,
            allowSplice: isUnwired,
          });
          d.dropIntent = intent;
          this.updateDragIntentHint(intent);
          d.dockTarget = intent.kind === "module_edge" ? intent.dockTarget : null;
          d.wireTarget = intent.kind === "wire_splice" ? intent.wireTarget : null;
          d.highlight = null;
          d.snapGx = intent.kind === "empty_canvas" ? intent.snapGx : rawGx;
          d.snapGy = intent.kind === "empty_canvas" ? intent.snapGy : rawGy;
          d.dgx = d.snapGx - d.node.gx;
          d.dgy = d.snapGy - d.node.gy;
          d.draggedNodes[0].gx = d.snapGx;
          d.draggedNodes[0].gy = d.snapGy;

          // Keep origin node softly dimmed in place; ZERO stationary push entries!
          const live = new Map();
          live.set(d.node.id, { gx: d.node.gx, gy: d.node.gy, role: "origin" });
          d.livePositions = live;

          const canvasKey = `orig:${d.node.id}:${d.wireTarget?.wire?.id ?? ""}`;
          if (canvasKey !== d.lastSnapKey) {
            d.lastSnapKey = canvasKey;
            try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          }
        } else {
          // Multi-select drag: move ONLY the dragged selection, ZERO stationary node pushing!
          d.dropIntent = null;
          d.dockTarget = null;
          d.wireTarget = null;
          d.highlight = null;
          d.snapGx = rawGx;
          d.snapGy = rawGy;
          const live = new Map();
          for (let i = 0; i < d.draggedNodes.length; i++) {
            const dn = d.draggedNodes[i];
            live.set(dn.id, { gx: dn.gx, gy: dn.gy, role: "drag" });
          }
          d.livePositions = live;
          const snapKey = `multi:${d.dgx}:${d.dgy}`;
          if (snapKey !== d.lastSnapKey) {
            d.lastSnapKey = snapKey;
            try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          }
        }
      }
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "wire" || d.kind === "unplug") {
      d.sx = d.startX + wdx;
      d.sy = d.startY + wdy;
      this.autoPanNearEdge({ x: d.sx, y: d.sy }, cx);
      const wantSide = d.fromSide === "out" ? "in" : "out";
      const fromCyc = d.fromSide === "out" ? d.fromNodeId : null;
      const toCyc = d.fromSide === "in" ? d.fromNodeId : null;
      d.highlight = findPortHighlightTarget(this.graph, this.camera, d.sx, d.sy, {
        wantSide,
        wireKind: d.wireKind,
        excludeNodeId: d.fromNodeId,
        fromNodeForCycle: fromCyc,
        toNodeForCycle: toCyc,
        radius: WIRE_SNAP_RADIUS,
      });
      const prevInv = Boolean(d.invalidTarget);
      d.invalidTarget = !d.highlight
        ? findInvalidPortTarget(this.graph, this.camera, d.sx, d.sy, {
            wantSide,
            wireKind: d.wireKind,
            excludeNodeId: d.fromNodeId,
            fromNodeForCycle: fromCyc,
            toNodeForCycle: toCyc,
            radius: 24,
          })
        : null;
      if (Boolean(d.invalidTarget) !== prevInv) cx.notify();
      this.notifyOverlayOnly(cx);
    }
  }

  updateDragIntentHint(intent) {
    if (!intent || intent.kind === "empty_canvas") {
      this.setGlobalHint("mx-drag-intent", "", "", false);
      return;
    }
    if (intent.kind === "single_port") {
      this.setGlobalHint(
        "mx-drag-intent",
        `Connect ${intent.dragName} → ${intent.targetNode?.name || ""} [${intent.port?.label || intent.port?.id || ""}]`,
        "Release",
        true
      );
    } else if (intent.kind === "module_edge" && intent.dockTarget) {
      const dt = intent.dockTarget;
      const wp = dt.wirePreview;
      const txt = !dt.autoWire
        ? `Dock ${dt.side} of ${dt.targetNode?.name || ""} (flush, no wire)`
        : wp
          ? `Insert ${dt.side} of ${dt.targetNode?.name || ""} · ${wp.outLabel} → ${wp.inLabel}`
          : `Dock ${dt.side} of ${dt.targetNode?.name || ""}`;
      this.setGlobalHint("mx-drag-intent", txt, "Shift = no wire", true);
    } else if (intent.kind === "module_body") {
      this.setGlobalHint(
        "mx-drag-intent",
        `Swap ${intent.targetNode?.name || ""} → ${intent.dragName} (preserves compatible wires)`,
        "Release",
        true
      );
    } else if (intent.kind === "wire_splice" && intent.wireTarget) {
      const wt = intent.wireTarget;
      this.setGlobalHint(
        "mx-drag-intent",
        `Splice ${intent.dragName} into ${wt.fromNode?.name || ""} → ${wt.toNode?.name || ""}`,
        "Release",
        true
      );
    }
  }

  onStageWindowUp(_ev, cx) {
    const d = this.drag;
    if (!d) return;
    const dropCat = this.dragHoverCat;
    this.dragHoverCat = null;
    if (dropCat) {
      try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    }
    // Optimistically apply ONLY multi-select drag / resize positions before clearing `this.drag`
    // (single-node / palette commit-on-drop lets matrix-core resolve final positions atomically!)
    if (!dropCat && (d.kind === "resize_node" || (d.kind === "node" && d.draggedNodes && d.draggedNodes.length > 1)) && d.moved && d.livePositions && this.graph?.nodes) {
      for (let i = 0; i < this.graph.nodes.length; i++) {
        const gn = this.graph.nodes[i];
        const lp = d.livePositions.get(gn.id);
        if (lp && lp.role !== "origin") {
          gn.gx = lp.gx;
          gn.gy = lp.gy;
          if (lp.gw != null) gn.gw = lp.gw;
          if (lp.gh != null) gn.gh = lp.gh;
        }
      }
    }
    this.drag = null;
    this.updateDragIntentHint(null);
    if (d.kind === "scroll_tap" || d.kind === "scroll_insp_out" || d.kind === "scroll_pinned_wire") {
      this.hoveredScrollbar = null;
    }
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
    if (d.kind === "wire" || d.kind === "unplug" || d.kind === "knife" || d.kind === "node" || d.kind === "resize_node" || d.kind === "scroll_tap" || d.livePositions || d.wireTarget) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    if (d.kind === "scroll_insp_out") {
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }

    if (d.kind === "pwire_move" || d.kind === "pwire_resize") {
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "wire_click") {
      if (!d.moved) {
        this.pinWire(d.wireId, cx);
      }
      return;
    }

    if (d.kind === "resize_node") {
      if (d.moved && (d.previewGw !== d.origGw || d.previewGh !== d.origGh)) {
        this.dispatchCmd({ op: "resize_node", node_id: d.node.id, gw: d.previewGw, gh: d.previewGh }, cx);
      }
      return;
    }

    if (d.kind === "pan" || d.kind === "minimap" || d.kind === "resize_inspector" || d.kind === "scroll_tap" || d.kind === "scroll_insp_out" || d.kind === "scrub_stepper") {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      return;
    }

    if (d.kind === "knife") {
      if (d.moved && (d.hitWireIds || []).length > 0) {
        this.dispatchCmd({ op: "delete_selection", node_ids: [], wire_ids: d.hitWireIds }, cx);
      }
      return;
    }

    if (d.kind === "term_block") {
      let gx = 2;
      let gy = 2;
      if (d.moved && d.snapGx != null && d.snapGy != null) {
        gx = d.snapGx;
        gy = d.snapGy;
      } else {
        const nodes = this.graph?.nodes || [];
        if (nodes.length === 0) {
          const c = screenToWorld((this.canvasSize.w || 960) / 2, (this.canvasSize.h || 520) / 2, this.camera);
          gx = snapGridUnits((c.x - 9 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
          gy = snapGridUnits((c.y - 5 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
        } else {
          let maxRight = -Infinity;
          let refY = nodes[0].gy;
          for (let i = 0; i < nodes.length; i++) {
            const r = nodes[i].gx + (nodes[i].gw || 16) + 4;
            if (r > maxRight) {
              maxRight = r;
              refY = nodes[i].gy;
            }
          }
          gx = maxRight;
          gy = refY;
        }
      }
      this.dropTerminalBlockWithSnapshot(d.termBlock, gx, gy, cx);
      return;
    }

    if (d.kind === "palette") {
      if (d.moved && dropCat) {
        this.dispatchCmd({
          op: "move_node_to_category",
          node_type: d.paletteNode.node_type,
          target_category: dropCat.id,
        }, cx, view => {
          const movedCat = (view?.palette || []).find(c => c.id === dropCat.id && !c.locked);
          if (movedCat && (movedCat.nodes || []).some(n => n.node_type === d.paletteNode.node_type)) {
            this.activeCat = dropCat.id;
          }
        });
        return;
      }
      const intent = d.moved ? d.dropIntent : null;
      if (intent?.kind === "single_port") {
        this.dispatchCmd({
          op: "drop_node_on_port",
          node_type: d.paletteNode.node_type,
          target_node: intent.targetNode.id,
          target_port: intent.port.id,
          target_side: intent.side,
          gx: null,
          gy: null,
        }, cx);
      } else if (intent?.kind === "module_edge" && intent.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: null,
          node_type: d.paletteNode.node_type,
          target_node: intent.dockTarget.targetNode.id,
          side: intent.dockTarget.side,
          auto_wire: Boolean(intent.dockTarget.autoWire),
        }, cx);
      } else if (intent?.kind === "module_body") {
        this.dispatchCmd({
          op: "replace_node",
          node_id: null,
          node_type: d.paletteNode.node_type,
          target_node: intent.targetNode.id,
        }, cx);
      } else if (intent?.kind === "wire_splice" && intent.wireTarget) {
        this.dispatchCmd({
          op: "insert_node_on_wire",
          node_type: d.paletteNode.node_type,
          wire_id: intent.wireTarget.wire.id,
          gx: d.snapGx ?? null,
          gy: d.snapGy ?? null,
        }, cx);
      } else {
        let gx = 2;
        let gy = 2;
        if (d.moved && d.snapGx != null && d.snapGy != null) {
          gx = d.snapGx;
          gy = d.snapGy;
        } else {
          const nodes = this.graph?.nodes || [];
          if (nodes.length === 0) {
            const c = screenToWorld((this.canvasSize.w || 960) / 2, (this.canvasSize.h || 520) / 2, this.camera);
            gx = snapGridUnits((c.x - 8 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
            gy = snapGridUnits((c.y - 4.5 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
          } else {
            let maxRight = -Infinity;
            let refY = nodes[0].gy;
            for (let i = 0; i < nodes.length; i++) {
              const r = nodes[i].gx + (nodes[i].gw || 16) + 4;
              if (r > maxRight) {
                maxRight = r;
                refY = nodes[i].gy;
              }
            }
            gx = maxRight;
            gy = refY;
          }
        }
        this.dispatchCmd({
          op: "drop_node_on_canvas",
          node_type: d.paletteNode.node_type,
          gx,
          gy,
        }, cx);
      }
      return;
    }

    if (d.kind === "node") {
      if (!d.moved) return;
      if (dropCat && (!d.draggedNodes || d.draggedNodes.length <= 1)) {
        this.dispatchCmd({
          op: "copy_node_to_category",
          node_id: d.node.id,
          target_category: dropCat.id,
        }, cx, view => {
          const dst = (view?.palette || []).find(c => c.id === dropCat.id && !c.locked);
          if (dst) this.activeCat = dropCat.id;
        });
        return;
      }
      if (d.draggedNodes && d.draggedNodes.length > 1) {
        if (d.dgx !== 0 || d.dgy !== 0) {
          this.dispatchCmd({
            op: "move_nodes",
            moves: d.draggedNodes.map(dn => [dn.id, dn.gx, dn.gy]),
          }, cx);
        }
        return;
      }
      const intent = d.dropIntent;
      if (intent?.kind === "single_port") {
        this.dispatchCmd({
          op: "move_node_onto_port",
          node_id: d.node.id,
          target_node: intent.targetNode.id,
          target_port: intent.port.id,
          target_side: intent.side,
          gx: null,
          gy: null,
        }, cx);
      } else if (intent?.kind === "module_edge" && intent.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: d.node.id,
          node_type: null,
          target_node: intent.dockTarget.targetNode.id,
          side: intent.dockTarget.side,
          auto_wire: Boolean(intent.dockTarget.autoWire),
        }, cx);
      } else if (intent?.kind === "module_body") {
        this.dispatchCmd({
          op: "replace_node",
          node_id: d.node.id,
          node_type: null,
          target_node: intent.targetNode.id,
        }, cx);
      } else if (intent?.kind === "wire_splice" && intent.wireTarget) {
        this.dispatchCmd({
          op: "move_node_onto_wire",
          node_id: d.node.id,
          wire_id: intent.wireTarget.wire.id,
          gx: d.snapGx ?? null,
          gy: d.snapGy ?? null,
        }, cx);
      } else if (d.snapGx != null && d.snapGy != null && (d.dgx !== 0 || d.dgy !== 0)) {
        this.dispatchCmd({ op: "move_node", node_id: d.node.id, gx: d.snapGx, gy: d.snapGy }, cx);
      }
      return;
    }

    if (d.kind === "wire") {
      if (d.highlight) {
        const from_node = d.fromSide === "out" ? d.fromNodeId : d.highlight.node.id;
        const from_port = d.fromSide === "out" ? d.fromPortId : d.highlight.port.id;
        const to_node = d.fromSide === "out" ? d.highlight.node.id : d.fromNodeId;
        const to_port = d.fromSide === "out" ? d.highlight.port.id : d.fromPortId;
        this.dispatchCmd({ op: "connect", from_node, from_port, to_node, to_port }, cx);
      } else if (Math.hypot(d.sx - d.originX, d.sy - d.originY) >= 28) {
        // Releasing a dragged wire in empty space opens Quick-Add & auto-wires!
        this.openQuickAdd(d.sx, d.sy, {
          fromNodeId: d.fromNodeId,
          fromPortId: d.fromPortId,
          fromSide: d.fromSide,
          wireKind: d.wireKind,
        }, cx);
      }
      return;
    }

    if (d.kind === "unplug") {
      if (d.highlight) {
        this.dispatchCmd({
          op: "move_wire",
          wire_id: d.wireId,
          to_node: d.highlight.node.id,
          to_port: d.highlight.port.id,
        }, cx);
      } else {
        this.dispatchCmd({ op: "disconnect_wire", wire_id: d.wireId }, cx);
      }
      return;
    }

    if (d.kind === "marquee") {
      if (!d.moved) return;
      const x0 = Math.min(d.startX, d.sx);
      const y0 = Math.min(d.startY, d.sy);
      const x1 = Math.max(d.startX, d.sx);
      const y1 = Math.max(d.startY, d.sy);
      // Supports WIRE-ONLY selection if marquee touches wires and zero nodes!
      this.sel = marqueeHitTest(this.graph, this.camera, x0, y0, x1, y1);
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }
  }

  cancelDrag(cx) {
    if (!this.drag) return;
    if (this.dragHoverCat) {
      this.dragHoverCat = null;
      try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    }
    const needCanvas =
      this.drag.kind === "unplug" ||
      this.drag.kind === "pan" ||
      this.drag.kind === "wire" ||
      this.drag.kind === "knife" ||
      this.drag.kind === "node" ||
      Boolean(this.drag.livePositions) ||
      Boolean(this.drag.wireTarget);
    this.drag = null;
    this.updateDragIntentHint(null);
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
    if (needCanvas) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
  }

  // ---- Native GPUI Input / Editor text editing (LMB drag-select, copy, paste!) ----

  retireTextEdit(ed, cx = null) {
    if (!ed || ed.done) return;
    ed.done = true;
    const st = ed.state;
    ed.state = null;
    if (!st) return;
    if (cx?.timer?.after) {
      cx.timer.after(0, () => {
        try { st.release(); } catch (_) {}
      });
    } else {
      try { st.release(); } catch (_) {}
    }
  }

  beginInCwdEdit(node, inline, cx) {
    if (!node) return;
    this.sel = { nodeIds: [node.id], wireIds: [] };
    this.beginTextEdit({
      kind: "session_cwd",
      nodeId: node.id,
      field: "cwd",
      value: String(this.graph?.cwd || ""),
      placeholder: "Directory path (empty to reset)…",
      multiLine: false,
      inline: Boolean(inline),
      suggestPaths: true,
    }, cx);
  }

  setSessionCwd(cwd, cx) {
    this.dispatchCmd({ op: "set_session_cwd", cwd: String(cwd ?? "") }, cx);
  }

  beginInlineFieldEdit(node, fieldName, cx) {
    if (!node) return;
    const ctrl = (node.controls || []).find(c => c.field === fieldName);
    if (!ctrl || ctrl.wired) return;
    const isMulti = (node.node_type === "script" || node.node_type === "block") && fieldName === "code";
    this.sel = { nodeIds: [node.id], wireIds: [] };
    if (isMulti) {
      this.inspectorOpen = true;
    }
    this.beginTextEdit({
      kind: "field",
      nodeId: node.id,
      field: fieldName,
      value: String(ctrl.value ?? ""),
      placeholder: ctrl.help || ctrl.label || "",
      multiLine: isMulti,
      inline: !isMulti,
      suggestPaths: ctrl.widget === "file" || ctrl.widget === "glob",
    }, cx);
  }

  beginTextEdit(spec, cx) {
    if (this.textEdit) {
      this.commitActiveTextEdit(cx, true);
    }
    const val = String(spec.value ?? "");
    const isMulti = Boolean(spec.multiLine);
    let state = null;
    try {
      if (isMulti) {
        state = EditorState.new({
          language: "bash",
          value: val,
          line_numbers: true,
          folding: false,
          soft_wrap: true,
          syntax: {
            keyword: CYAN,
            string: GREEN,
            comment: DIM,
            function: AMBER,
            type: VIOLET,
            number: ORANGE,
            constant: SKY,
            variable: AMBER,
          },
        });
      } else {
        state = InputState.new({
          value: val,
          placeholder: spec.placeholder || "",
        });
      }
    } catch (_) {
      state = null;
    }

    const ed = {
      ...spec,
      value: val,
      state,
      focused: true,
      done: false,
    };
    this.textEdit = ed;
    this.pathSuggestions = [];

    if (state) {
      state.on("change", (_e, c) => {
        if (this.textEdit !== ed || ed.done) return;
        let next = ed.value;
        try { next = state.value(); } catch (_) {}
        ed.value = next;
        if (ed.kind === "palette_search") {
          this.paletteQuery = next;
          this.paletteScrollX = 0;
          try { if (this.palette) c.notify(this.palette); } catch (_) {}
        } else if (ed.suggestPaths) {
          this.queryPathSuggestions(next, c);
        } else if (ed.kind === "field" && ed.field === "extra_flags") {
          const toks = String(next || "").split(/\s+/);
          const lastTok = toks[toks.length - 1] || "";
          const liveNode = (this.graph?.nodes || []).find(n => n.id === ed.nodeId);
          if (liveNode && lastTok.startsWith("-")) {
            this.showFlagHints = true;
            const ntype = liveNode.node_type;
            c.spawn(async c2 => {
              await this.loadFlagHintsAwait(ntype, lastTok, c2);
            });
          }
        }
      });
      state.on("focus", () => { ed.focused = true; });
      if (!isMulti) {
        state.on("submit", (_e, c) => {
          if (this.textEdit !== ed || ed.done) return;
          if (ed.kind === "save_name") {
            this.commitSaveAsNode(ed.nodeIds, ed.scriptNodeId, c);
          } else {
            this.commitActiveTextEdit(c, false);
          }
        });
        state.on("blur", (_e, c) => {
          ed.focused = false;
          c.spawn(async c2 => {
            await c2.sleep(90);
            if (!this.alive || ed.done || ed.focused || this.textEdit !== ed) return;
            this.commitActiveTextEdit(c2, true);
          });
        });
      }
      try { state.focus(); } catch (_) {}
      if (ed.suggestPaths) {
        this.queryPathSuggestions(val, cx);
      }
    } else {
      this.focusSelf(cx);
    }
    this.notifyAll(cx);
  }

  cancelActiveTextEdit(cx, quiet = false) {
    const ed = this.textEdit;
    if (!ed) return;
    this.textEdit = null;
    this.pathSuggestions = [];
    if (ed.kind === "palette_search" && !quiet) {
      this.paletteQuery = "";
      this.paletteScrollX = 0;
    }
    this.retireTextEdit(ed, cx);
    if (!quiet) {
      this.focusSelf(cx);
      this.notifyAll(cx);
    }
  }

  commitActiveTextEdit(cx, quietFocus = false) {
    const ed = this.textEdit;
    if (!ed) return;
    let val = ed.value;
    try {
      if (ed.state) val = ed.state.value();
    } catch (_) {}
    this.textEdit = null;
    this.pathSuggestions = [];
    this.retireTextEdit(ed, cx);
    if (ed.kind === "palette_search") {
      this.paletteQuery = val;
      this.paletteScrollX = 0;
    } else if (ed.kind === "field") {
      this.dispatchCmd({
        op: "set_field",
        node_id: ed.nodeId,
        field: ed.field,
        value: val,
      }, cx);
    } else if (ed.kind === "session_cwd") {
      this.dispatchCmd({ op: "set_session_cwd", cwd: val }, cx);
    } else if (ed.kind === "bash") {
      if (val.trim()) {
        this.dispatchCmd({ op: "parse_bash_line", text: val, commit: true }, cx, () => {
          this.fitView();
        });
      }
    } else if (ed.kind === "save_name") {
      this.saveNodeNameDraft = val.trim() || "my-node";
    }
    if (!quietFocus) this.focusSelf(cx);
    this.notifyAll(cx);
  }

  commitSaveAsNode(nodeIds, scriptNodeId, cx) {
    if (this.textEdit?.kind === "save_name") {
      let val = this.textEdit.value;
      try { if (this.textEdit.state) val = this.textEdit.state.value(); } catch (_) {}
      this.saveNodeNameDraft = val.trim() || "my-node";
      const prev = this.textEdit;
      this.textEdit = null;
      this.retireTextEdit(prev, cx);
    }
    const name = this.saveNodeNameDraft || "my-node";
    this.focusSelf(cx);
    this.dispatchCmd({
      op: "save_as_node",
      node_ids: nodeIds || [],
      script_node_id: scriptNodeId ?? null,
      name,
      family: this.defaultUnlockedCategoryId(),
      project_only: false,
    }, cx);
  }

  resetFactoryNode(nodeType, cx) {
    this.dispatchCmd({ op: "reset_factory_node", node_type: nodeType }, cx, view => {
      if (!view?.problems?.length) {
        this.statusMsg = { err: false, text: `Factory reset restored ${nodeType} bundle` };
        if (this.nvimEditors) {
          for (const ed of [...this.nvimEditors.values()]) {
            if (!ed.closed && ed.nodeType === nodeType) {
              cx.spawn(async c => this.closeNvimEditorAwait(c, { editorId: ed.editorId, save: false, quiet: true }));
            }
          }
        }
      }
    });
  }

  // ---- Keyboard handling ----------------------------------------------------

  onKeyDown(ev, cx) {
    const key = String(ev?.key || "");
    const mod = ev?.modifiers || {};
    const ctrl = Boolean(mod.control);

    if (this.closeModal) {
      if (key === "escape") {
        this.closeCloseModal(cx);
      } else if (key === "enter") {
        this.finishAndClose(ctrl, cx);
      } else if (key === "d" && !ctrl && !mod.alt) {
        this.discardAndClose(cx);
      }
      return;
    }

    if (this.deleteModal) {
      if (key === "escape") {
        this.closeDeleteModal(cx);
      } else if (key === "enter") {
        this.confirmDeleteModal(cx);
      }
      return;
    }

    if (this.quickAdd) {
      const qa = this.quickAdd;
      const items = this.getQuickAddItems();
      if (key === "escape") {
        this.closeQuickAdd(cx);
        return;
      }
      if (key === "enter") {
        const pick = items[clamp(qa.selectedIdx || 0, 0, Math.max(0, items.length - 1))];
        if (pick) this.commitQuickAdd(pick, cx);
        else this.closeQuickAdd(cx);
        return;
      }
      if (key === "up") {
        qa.selectedIdx = Math.max(0, (qa.selectedIdx || 0) - 1);
        this.notifyOverlayOnly(cx);
        return;
      }
      if (key === "down") {
        qa.selectedIdx = Math.min(Math.max(0, items.length - 1), (qa.selectedIdx || 0) + 1);
        this.notifyOverlayOnly(cx);
        return;
      }
      if (key === "backspace") {
        qa.query = (qa.query || "").slice(0, -1);
        qa.selectedIdx = 0;
        this.notifyOverlayOnly(cx);
        return;
      }
      const ch = typeof ev?.key_char === "string" && ev.key_char.length > 0
        ? ev.key_char
        : (key === "space" ? " " : key.length === 1 ? key : "");
      if (ch && !ctrl && !mod.alt && !mod.platform) {
        qa.query = (qa.query || "") + ch;
        qa.selectedIdx = 0;
        this.notifyOverlayOnly(cx);
      }
      return;
    }

    const activeSearch = this.activePinnedWireSearch();
    if (activeSearch) {
      if (key === "escape") {
        this.clearOrBlurPinnedWireSearch(activeSearch.wid, cx);
      }
      return;
    }

    if (ctrl && key === "f" && this.pinnedWires?.size > 0 && !this.hasFocusedFloatingEditor() && !this.textEdit) {
      const keys = Array.from(this.pinnedWires.keys());
      const topWid = keys[keys.length - 1];
      if (topWid != null) {
        this.focusPinnedWireSearch(topWid, cx);
        return;
      }
    }

    if (this.textEdit) {
      // Native GPUI Input/Editor handles all editing, selection, copy/paste, and undo natively!
      if (key === "escape") {
        this.cancelActiveTextEdit(cx);
      }
      return;
    }

    if (!ctrl && !mod.alt) {
      if (key === "/" || ev?.key_char === "/") {
        this.paletteOpen = true;
        this.beginTextEdit({
          kind: "palette_search",
          value: this.paletteQuery || "",
          multiLine: false,
        }, cx);
        return;
      }
      if (key === "a") {
        this.bashBarOpen = true;
        this.beginTextEdit({
          kind: "bash",
          value: this.graph?.bash || "",
          multiLine: false,
        }, cx);
        return;
      }
      if (key === "e" && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node && node.node_type !== "in" && node.node_type !== "out") {
          this.openFloatingEditor(node, { tab: "bash" }, cx);
          return;
        }
      }
      if ((key === "f1" || ev?.key_char === "?") && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node) {
          this.openFloatingEditor(node, { tab: "help" }, cx);
          return;
        }
      }
      if (key === "p") {
        this.togglePalette(cx);
        return;
      }
      if (key === "i") {
        this.toggleInspector(cx);
        return;
      }
      if (key === "f") {
        this.fitView();
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        if (this.hasWorldOverlays()) this.notifyOverlayOnly(cx);
        cx.notify();
        return;
      }
      if (key === "m" && this.sel.nodeIds.length > 0) {
        this.toggleSelectionMute(cx);
        return;
      }
      if (key === "s") {
        if (this.sel.nodeIds.length === 1) {
          const target = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
          if (target && target.node_type !== "in") {
            this.toggleNodeGate(target.id, cx);
            return;
          }
        }
        if (this.graph?.gate_node_id != null) {
          this.toggleNodeGate(null, cx);
          return;
        }
      }
      if (key === "left" || key === "right" || key === "up" || key === "down") {
        if (this.sel.nodeIds.length > 0) {
          const step = gridSpecForZoom(this.camera.zoom).snapUnits;
          const dx = key === "left" ? -step : key === "right" ? step : 0;
          const dy = key === "up" ? -step : key === "down" ? step : 0;
          this.nudgeSelection(dx, dy, cx);
          return;
        }
      }
      if (key === "enter" && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node?.can_split) {
          this.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
          return;
        }
        if (node?.can_dive) {
          this.diveSubGrid(node.id, null, cx);
          return;
        }
      }
    }
  }

  // ---- Main render ----------------------------------------------------------

  render() {
    const g = this.graph;
    const mode = this.openReq?.mode || g?.mode || "scratch";
    const zoomPct = Math.round((this.camera.zoom || 1) * 100);
    const gridSpec = gridSpecForZoom(this.camera.zoom || 1);
    const bashBarEditing = Boolean(this.textEdit?.kind === "bash" && this.textEdit.state);
    const bashBarText = g?.bash || "Type or paste any bash pipeline and press Enter…";

    const vSep = () => div().w(1).h(18).flex_none().bg(BORDER_SUBTLE);

    const iconToggleBtn = (id, iconPath, active, tip, keyHint, onClick) =>
      div()
        .id(id)
        .w(28)
        .h(28)
        .flex_none()
        .rounded(5)
        .flex()
        .items_center()
        .justify_center()
        .bg(active ? alpha(CYAN, 0.18) : "#00000000")
        .border(1)
        .border_color(active ? CYAN : BORDER_SUBTLE)
        .cursor_pointer()
        .on_hover((entering, cx) => {
          this.setGlobalHint(id, tip, keyHint, entering);
          if (entering) cx.notify();
        })
        .on_mouse_down("left", (e, cx) => {
          onClick(e, cx);
        })
        .child(svg(iconPath).size(14).text_color(active ? CYAN : MUTED));

    const dbg = g?.debug || null;
    const dbgActive = Boolean(dbg?.active);
    const ptyRunning = Boolean(this.runPty && !this.runPty.closed);
    const lr = g?.last_run || null;
    const curDataRev = g?.data_rev ?? g?.rev ?? 0;
    const lrFresh = Boolean(lr && (lr.data_rev || lr.rev || 0) >= curDataRev);
    const runOk = lrFresh ? lr.exit_code === 0 : null;
    const runCol = ptyRunning
      ? RED
      : this.runHereConfirm
        ? ORANGE
        : dbg?.paused_at_breakpoint
          ? GREEN
          : g?.has_interactive
            ? VIOLET
            : runOk === true
              ? GREEN
              : runOk === false
                ? RED
                : CYAN;
    const runDotCol = ptyRunning
      ? RED
      : this.runHereConfirm
        ? ORANGE
        : dbg?.paused_at_breakpoint
          ? RED
          : runOk === true
            ? GREEN
            : runOk === false
              ? RED
              : null;
    const runLabel = ptyRunning
      ? "Stop"
      : this.runHereConfirm
        ? "Confirm"
        : dbg?.paused_at_breakpoint
          ? "Continue"
          : "Run";
    const stepLabel = dbgActive ? `${dbg.done_count}/${dbg.total_count}` : "Step";

    const header = h_flex()
      .id("mx-header")
      .w_full()
      .h(HEADER_H)
      .flex_none()
      .px(10)
      .gap(8)
      .items_center()
      .justify_between()
      .bg(HEADER_BG)
      .border_b(1)
      .border_color(BORDER)
      .child(
        // LEFT ZONE: Identity + panel toggle icons (Mods, Bash, Inspector)
        h_flex()
          .flex_1()
          .min_w(0)
          .overflow_hidden()
          .items_center()
          .gap(6)
          .child(
            h_flex()
              .flex_none()
              .items_center()
              .gap(5)
              .child(svg(ICON_MATRIX).size(15).text_color(CYAN))
              .child(div().text_size(13.5).font_weight(700).text_color(WHITE).child("MATRIX"))
          )
          .child(
            div()
              .flex_none()
              .px(6)
              .py(2)
              .rounded(4)
              .bg(alpha(CYAN, 0.14))
              .border(1)
              .border_color(alpha(CYAN, 0.36))
              .text_size(11)
              .font_weight(600)
              .text_color(CYAN)
              .child(
                mode === "container" || mode === "block"
                  ? `#${this.openReq?.blockId ?? ""}`
                  : "Prompt"
              )
          )
          .child(vSep())
          .child(
            iconToggleBtn("mx-btn-pal", ICON_MODS, this.paletteOpen, "Toggle Mods browser", "Tab", (_e, cx) => {
              this.togglePalette(cx);
            })
          )
          .child(
            iconToggleBtn("mx-btn-bash", ICON_BASH, this.bashBarOpen, "Toggle Bash input bar", "a", (_e, cx) => {
              this.toggleBashBar(cx);
            })
          )
          .child(
            iconToggleBtn("mx-btn-insp", ICON_INSPECTOR, this.inspectorOpen, "Toggle Inspector panel", "i", (_e, cx) => {
              this.toggleInspector(cx);
            })
          )
          .when(Boolean(this.statusMsg), el =>
            el.child(
              div()
                .flex_1()
                .min_w(0)
                .max_w(200)
                .truncate()
                .px(7)
                .py(2)
                .rounded(4)
                .bg(this.statusMsg.err ? alpha(RED, 0.2) : alpha(AMBER, 0.18))
                .border(1)
                .border_color(this.statusMsg.err ? RED : AMBER)
                .text_size(11)
                .text_color(WHITE)
                .child(truncate(this.statusMsg.text, 36))
            )
          )
      )
      .child(
        // CENTER ZONE: Transport Bar — [ ↺ ] (left when mid-step) + [ ▶ Run / ■ Stop ] + [ ⏭ Step ]
        h_flex()
          .id("mx-transport-bar")
          .flex_none()
          .items_center()
          .gap(6)
          .when(dbgActive, el =>
            el.child(
              div()
                .id("mx-btn-debug-reset")
                .w(28)
                .h(28)
                .flex_none()
                .rounded(6)
                .flex()
                .items_center()
                .justify_center()
                .bg(INPUT_BG)
                .border(1)
                .border_color(alpha(AMBER, 0.55))
                .cursor_pointer()
                .hover(s => s.bg(alpha(AMBER, 0.18)))
                .on_hover((entering, cx) => {
                  this.setGlobalHint("mx-btn-debug-reset", "Reset step debugger back to start", "", entering);
                  if (entering) cx.notify();
                })
                .on_mouse_down("left", (_e, cx) => {
                  this.debugReset(cx);
                })
                .child(svg(ICON_RESET).size(13).text_color(AMBER))
            )
          )
          .child(
            h_flex()
              .id("mx-btn-run-here")
              .flex_none()
              .h(28)
              .items_center()
              .gap(6)
              .px(13)
              .rounded(6)
              .bg(alpha(runCol, ptyRunning || runOk === false ? 0.26 : 0.18))
              .border(1)
              .border_color(runCol)
              .text_size(12.5)
              .font_weight(700)
              .text_color(WHITE)
              .cursor_pointer()
              .on_hover((entering, cx) => {
                this.runBtnHovered = entering;
                this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", entering);
                cx.notify();
              })
              .on_mouse_down("left", (_e, cx) => {
                this.runInMatrix(cx);
              })
              .when(Boolean(runDotCol), el =>
                el.child(div().w(7).h(7).flex_none().rounded_full().bg(runDotCol))
              )
              .child(svg(ptyRunning ? ICON_STOP : ICON_PLAY).size(11).text_color(runCol))
              .child(runLabel)
          )
          .child(
            h_flex()
              .id("mx-btn-debug-step")
              .flex_none()
              .h(28)
              .items_center()
              .gap(5)
              .px(11)
              .rounded(6)
              .bg(dbgActive ? alpha(CYAN, 0.2) : INPUT_BG)
              .border(1)
              .border_color(ptyRunning ? BORDER_SUBTLE : dbgActive ? CYAN : BORDER)
              .text_size(12)
              .font_weight(600)
              .text_color(ptyRunning ? DIM : WHITE)
              .cursor_pointer()
              .hover(s => ptyRunning ? s : s.bg(alpha(CYAN, 0.16)).border_color(CYAN))
              .on_hover((entering, cx) => {
                this.setGlobalHint(
                  "mx-btn-debug-step",
                  "Step one node at a time (runs regardless of node effect)",
                  "",
                  entering
                );
                if (entering) cx.notify();
              })
              .on_mouse_down("left", (_e, cx) => {
                this.debugStep(cx);
              })
              .child(svg(ICON_STEP).size(12).text_color(ptyRunning ? DIM : CYAN))
              .child(stepLabel)
          )
      )
      .child(
        // RIGHT ZONE: Canvas controls + single crisp Close icon
        h_flex()
          .flex_1()
          .min_w(0)
          .justify_end()
          .items_center()
          .gap(5)
          .child(
            div()
              .id("mx-btn-grid")
              .flex_none()
              .h(28)
              .px(7)
              .rounded(5)
              .flex()
              .items_center()
              .bg(this.showGrid ? INPUT_BG : "#00000000")
              .border(1)
              .border_color(this.showGrid ? BORDER_SUBTLE : DIM)
              .text_size(11)
              .text_color(this.showGrid ? MUTED : DIM)
              .cursor_pointer()
              .on_hover((entering, cx) => {
                this.setGlobalHint("mx-btn-grid", this.showGrid ? "Hide snap grid" : "Show snap grid", "", entering);
                if (entering) cx.notify();
              })
              .on_mouse_down("left", (_e, cx) => {
                this.showGrid = !this.showGrid;
                this.notifyAll(cx);
              })
              .child(this.showGrid ? gridSpec.label : "Off")
          )
          .child(
            headerBtn("mx-btn-undo", "↶", false, (_e, cx) => {
              if (this.graph?.can_undo) this.dispatchCmd({ op: "undo" }, cx);
            }, !g?.can_undo)
          )
          .child(
            headerBtn("mx-btn-redo", "↷", false, (_e, cx) => {
              if (this.graph?.can_redo) this.dispatchCmd({ op: "redo" }, cx);
            }, !g?.can_redo)
          )
          .child(
            h_flex()
              .flex_none()
              .h(28)
              .items_center()
              .gap(1)
              .px(5)
              .rounded(5)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER_SUBTLE)
              .child(
                div()
                  .id("mx-zoom-out")
                  .px(4)
                  .text_size(13)
                  .text_color(MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    this.zoomAt(this.camera.zoom * 0.82, this.canvasSize.w / 2, this.canvasSize.h / 2, cx);
                  })
                  .child("−")
              )
              .child(
                div()
                  .id("mx-zoom-reset")
                  .px(3)
                  .text_size(11.5)
                  .text_color(FG)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    this.zoomAt(1.0, this.canvasSize.w / 2, this.canvasSize.h / 2, cx);
                  })
                  .child(`${zoomPct}%`)
              )
              .child(
                div()
                  .id("mx-zoom-in")
                  .px(4)
                  .text_size(13)
                  .text_color(MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    this.zoomAt(this.camera.zoom * 1.22, this.canvasSize.w / 2, this.canvasSize.h / 2, cx);
                  })
                  .child("+")
              )
              .child(
                div()
                  .id("mx-zoom-fit")
                  .px(4)
                  .text_size(11)
                  .font_weight(600)
                  .text_color(CYAN)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    this.fitView();
                    this.notifyAll(cx);
                  })
                  .child("Fit")
              )
          )
          .child(vSep())
          .child(
            div()
              .id("mx-btn-close")
              .w(28)
              .h(28)
              .flex_none()
              .rounded(5)
              .flex()
              .items_center()
              .justify_center()
              .bg(alpha(CYAN, 0.14))
              .border(1)
              .border_color(alpha(CYAN, 0.7))
              .cursor_pointer()
              .on_hover((entering, cx) => {
                this.setGlobalHint("mx-btn-close", "Close Matrix", "Esc", entering);
                if (entering) cx.notify();
              })
              .on_mouse_down("left", (_e, cx) => {
                this.requestClose(cx);
              })
              .child(svg(ICON_CLOSE).size(13).text_color(WHITE))
          )
      );

    const bashBar = h_flex()
      .id("mx-bash-bar")
      .w_full()
      .h(BASH_BAR_H)
      .flex_none()
      .px(12)
      .gap(8)
      .items_center()
      .bg(PANEL_BG)
      .border_b(1)
      .border_color(BORDER)
      .child(div().text_size(13).font_weight(700).text_color(CYAN).child("bash $"))
      .child(
        bashBarEditing
          ? div()
              .id("mx-bash-input")
              .flex_1()
              .h(32)
              .px(10)
              .flex()
              .items_center()
              .rounded(5)
              .bg(INPUT_BG)
              .border(1.5)
              .border_color(CYAN)
              .cursor_text()
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(Input.new(this.textEdit.state).w_full().h_full().text_size(13.5).text_color(WHITE))
          : div()
              .id("mx-bash-input")
              .flex_1()
              .px(10)
              .py(6)
              .rounded(5)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER)
              .text_size(13.5)
              .text_color(g?.bash ? FG : DIM)
              .cursor_text()
              .on_mouse_down("left", (_e, cx) => {
                this.beginTextEdit({
                  kind: "bash",
                  value: this.graph?.bash || "",
                  placeholder: "Type or paste any bash pipeline…",
                  multiLine: false,
                }, cx);
              })
              .child(truncate(bashBarText, 140))
      )
      .child(
        div()
          .id("mx-bash-apply")
          .px(11)
          .py(6)
          .rounded(5)
          .bg(alpha(GREEN, 0.22))
          .border(1)
          .border_color(GREEN)
          .text_size(12.5)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            this.commitActiveTextEdit(cx);
          })
          .child("Parse -> Graph [↵]")
      );

    const stage = div()
      .id("mx-stage")
      .relative()
      .flex_1()
      .h_full()
      .min_w(0)
      .overflow_hidden()
      .on_size_change((sz, cx) => {
        if (sz?.width && sz?.height) {
          const z = uiZoom();
          this.canvasSize = { w: sz.width / z, h: sz.height / z };
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          try { if (this.overlay) cx.notify(this.overlay); } catch (_) {}
        }
      })
      .on_mouse_move((ev, cx) => this.onStageHoverMove(ev, cx))
      .on_hover((entering, cx) => {
        if (!entering && this.hoverTarget) {
          this.hoverTarget = null;
          this.hoverKey = "";
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          this.notifyOverlayOnly(cx);
        }
      })
      .on_mouse_down("middle", (ev, cx) => {
        const wp = this.winPt(ev);
        this.drag = {
          kind: "pan",
          startWinX: wp.x,
          startWinY: wp.y,
          origPanX: this.camera.panX,
          origPanY: this.camera.panY,
        };
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        this.notifyOverlayOnly(cx);
        cx.notify();
      })
      .child(div().absolute().left(0).top(0).size_full().child(this.canvas))
      .child(div().absolute().left(0).top(0).size_full().child(this.overlay));

    // Left-side Inspector + draggable vertical splitter (Bitwig layout: [Inspector | Splitter | Stage]!)
    const resizingInsp = this.drag?.kind === "resize_inspector";
    const splitter = div()
      .id("mx-insp-splitter")
      .w(SPLITTER_W)
      .h_full()
      .flex_none()
      .bg(resizingInsp || this.splitterHover ? alpha(CYAN, 0.35) : PANEL_BG)
      .border_r(1)
      .border_color(resizingInsp || this.splitterHover ? CYAN : BORDER)
      .cursor_col_resize()
      .on_hover((entering, cx) => {
        if (this.splitterHover !== entering) {
          this.splitterHover = entering;
          cx.notify();
        }
      })
      .on_mouse_down("left", (ev, cx) => {
        cx.stop_propagation();
        this.startInspectorResize(ev, cx);
      });

    const workspace = h_flex()
      .flex_1()
      .w_full()
      .min_h(0)
      .overflow_hidden()
      .when(this.inspectorOpen, el =>
        el
          .child(div().w(this.inspectorWidth).h_full().flex_none().child(this.inspector))
          .child(splitter)
      )
      .child(stage);

    const sg = g?.subgrid || null;
    let subgridBar = null;
    if (sg) {
      const crumbsRow = h_flex()
        .flex_1()
        .min_w(0)
        .overflow_hidden()
        .items_center()
        .gap(5)
        .child(
          div()
            .id("mx-sg-up")
            .flex_none()
            .px(8)
            .py(3.5)
            .rounded(5)
            .bg(alpha(VIOLET, 0.24))
            .border(1)
            .border_color(alpha(VIOLET, 0.8))
            .text_size(12)
            .font_weight(700)
            .text_color(WHITE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              this.exitSubGrid(null, cx);
            })
            .child("← Up [Esc]")
        );
      const crumbs = Array.isArray(sg.breadcrumbs) ? sg.breadcrumbs : [];
      for (let i = 0; i < crumbs.length; i++) {
        const cr = crumbs[i];
        const isCurrent = cr.depth === sg.depth;
        if (i > 0) {
          crumbsRow.child(div().flex_none().text_size(12).text_color(DIM).child("›"));
        }
        const label = cr.lane ? `${cr.label} [${cr.lane.toUpperCase()}]` : cr.label;
        crumbsRow.child(
          div()
            .id(`mx-sg-crumb-${cr.depth}`)
            .flex_none()
            .px(7)
            .py(2.5)
            .rounded(4)
            .bg(isCurrent ? alpha(VIOLET, 0.2) : INPUT_BG)
            .border(1)
            .border_color(isCurrent ? VIOLET : BORDER_SUBTLE)
            .text_size(11.5)
            .font_weight(isCurrent ? 700 : 500)
            .text_color(isCurrent ? WHITE : MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              if (!isCurrent) this.exitSubGrid(cr.depth, cx);
            })
            .child(safeText(truncate(label, 28)))
        );
      }

      subgridBar = h_flex()
        .id("mx-subgrid-bar")
        .w_full()
        .h(SUBGRID_BAR_H)
        .flex_none()
        .px(10)
        .gap(8)
        .items_center()
        .justify_between()
        .bg("#130f22")
        .border_b(1)
        .border_color(alpha(VIOLET, 0.55))
        .child(crumbsRow);
    }

    const cm = this.catMenu;
    const catMenuOverlay = cm
      ? div()
          .id("mx-cat-menu-backdrop")
          .absolute()
          .inset_0()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            this.closeCategoryMenu(cx);
          })
          .on_mouse_down("right", (_e, cx) => {
            cx.stop_propagation();
            this.closeCategoryMenu(cx);
          })
          .child(
            v_flex()
              .id("mx-cat-menu")
              .absolute()
              .left(cm.x)
              .top(cm.y)
              .w(176)
              .p(5)
              .gap(3)
              .rounded(7)
              .bg("#0e1913")
              .border(1)
              .border_color(BORDER_HI)
              .shadow_lg()
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                div()
                  .px(7)
                  .py(3)
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(MUTED)
                  .truncate()
                  .child(safeText(cm.label))
              )
              .child(
                h_flex()
                  .id("mx-cat-menu-lock")
                  .w_full()
                  .px(7)
                  .py(5)
                  .gap(6)
                  .rounded(4)
                  .items_center()
                  .cursor_pointer()
                  .hover(st => st.bg(alpha(CYAN, 0.16)))
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    this.toggleCategoryLock(cm.catId, !cm.locked, cx);
                  })
                  .child(svg(cm.locked ? ICON_UNLOCK : ICON_LOCK).size(12).text_color(cm.locked ? GREEN : AMBER))
                  .child(
                    div()
                      .text_size(12)
                      .font_weight(600)
                      .text_color(WHITE)
                      .child(cm.locked ? "Unlock Category" : "Lock Category")
                  )
              )
              .when(cm.isCustom && !cm.locked, el =>
                el
                  .child(
                    div()
                      .id("mx-cat-menu-rename")
                      .w_full()
                      .px(7)
                      .py(5)
                      .rounded(4)
                      .text_size(12)
                      .text_color(FG)
                      .cursor_pointer()
                      .hover(st => st.bg(alpha(CYAN, 0.16)))
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        this.closeCategoryMenu(cx, true);
                        this.beginRenameCategory(cm.catId, cm.label, cx);
                      })
                      .child("Rename Category")
                  )
                  .child(
                    div()
                      .id("mx-cat-menu-delete")
                      .w_full()
                      .px(7)
                      .py(5)
                      .rounded(4)
                      .text_size(12)
                      .text_color(RED)
                      .cursor_pointer()
                      .hover(st => st.bg(alpha(RED, 0.18)))
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        this.closeCategoryMenu(cx, true);
                        this.requestDeleteCategory(cm.catId, cm.label, cm.count, cx);
                      })
                      .child("Delete Category")
                  )
              )
          )
      : null;

    const hasExtDrag = Boolean(shared(FILES_DRAG_KEY));

    const pm = this.palNodeMenu;
    const palNodeMenuOverlay = pm
      ? div()
          .id("mx-palnode-menu-backdrop")
          .absolute()
          .inset_0()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            this.closePaletteNodeMenu(cx);
          })
          .on_mouse_down("right", (_e, cx) => {
            cx.stop_propagation();
            this.closePaletteNodeMenu(cx);
          })
          .child(
            v_flex()
              .id("mx-palnode-menu")
              .absolute()
              .left(pm.x)
              .top(pm.y)
              .w(196)
              .p(5)
              .gap(3)
              .rounded(7)
              .bg("#0e1913")
              .border(1)
              .border_color(BORDER_HI)
              .shadow_lg()
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                div()
                  .px(7)
                  .py(3)
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(MUTED)
                  .truncate()
                  .child(safeText(pm.name))
              )
              .child(
                div()
                  .id("mx-palnode-menu-edit")
                  .w_full()
                  .px(7)
                  .py(5)
                  .rounded(4)
                  .text_size(12)
                  .font_weight(600)
                  .text_color(CYAN)
                  .cursor_pointer()
                  .hover(st => st.bg(alpha(CYAN, 0.16)))
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    const nd = pm.node;
                    this.closePaletteNodeMenu(cx, true);
                    this.openFloatingEditorForPaletteNode(nd, cx);
                  })
                  .child("✎ Edit run.sh · node.kdl")
              )
              .when(pm.isFactoryOverride, el =>
                el.child(
                  div()
                    .id("mx-palnode-menu-reset")
                    .w_full()
                    .px(7)
                    .py(5)
                    .rounded(4)
                    .text_size(12)
                    .text_color(AMBER)
                    .cursor_pointer()
                    .hover(st => st.bg(alpha(AMBER, 0.16)))
                    .on_mouse_down("left", (_e, cx) => {
                      cx.stop_propagation();
                      const nt = pm.nodeType;
                      this.closePaletteNodeMenu(cx, true);
                      this.resetFactoryNode(nt, cx);
                    })
                    .child("↺ Reset to Default")
                )
              )
              .when(pm.canDelete, el =>
                el.child(
                  div()
                    .id("mx-palnode-menu-del")
                    .w_full()
                    .px(7)
                    .py(5)
                    .rounded(4)
                    .text_size(12)
                    .text_color(RED)
                    .cursor_pointer()
                    .hover(st => st.bg(alpha(RED, 0.18)))
                    .on_mouse_down("left", (_e, cx) => {
                      cx.stop_propagation();
                      const nt = pm.nodeType;
                      const nm = pm.name;
                      this.closePaletteNodeMenu(cx, true);
                      this.openDeleteModal(nt, nm, cx);
                    })
                    .child("Delete Node")
                )
              )
              .when(!pm.canDelete && pm.catLocked, el =>
                el.child(
                  div()
                    .px(7)
                    .py(4)
                    .text_size(10.5)
                    .text_color(DIM)
                    .child("Category locked · unlock to delete")
                )
              )
          )
      : null;

    let root = v_flex()
      .id("matrix-root")
      .relative()
      .size_full()
      .bg(BG)
      .border(1)
      .border_color(BORDER_HI)
      .rounded(2)
      .overflow_hidden()
      .key_context(this.isTextEditing() ? KEY_CONTEXT_EDIT : KEY_CONTEXT)
      .track_focus(this.handle)
      .on_modifiers_changed((ev, cx) => this.onModifiersChanged(ev, cx))
      .on_action("matrix.escape", (_e, cx) => {
        const activeSearch = this.activePinnedWireSearch();
        if (this.catMenu) {
          this.closeCategoryMenu(cx);
        } else if (this.palNodeMenu) {
          this.closePaletteNodeMenu(cx);
        } else if (this.closeModal) {
          this.closeCloseModal(cx);
        } else if (this.deleteModal) {
          this.closeDeleteModal(cx);
        } else if (this.catEdit) {
          this.cancelCatEdit(cx);
        } else if (this.quickAdd) {
          this.closeQuickAdd(cx);
        } else if (this.drag) {
          this.cancelDrag(cx);
        } else if (activeSearch) {
          this.clearOrBlurPinnedWireSearch(activeSearch.wid, cx);
        } else if (this.hasActiveFloatingEditor()) {
          this.closeAllFloatingEditors(cx, false);
        } else if (this.textEdit) {
          this.cancelActiveTextEdit(cx);
        } else if (this.graph?.subgrid) {
          this.exitSubGrid(null, cx);
        } else {
          this.requestClose(cx);
        }
      })
      .on_action("matrix.save_edit", (_e, cx) => {
        if (this.textEdit) {
          this.commitActiveTextEdit(cx);
        }
      })
      .on_action("matrix.run", (_e, cx) => {
        if (this.closeModal) {
          this.finishAndClose(true, cx);
        } else if (this.deleteModal) {
          this.confirmDeleteModal(cx);
        } else if (this.quickAdd) {
          const items = this.getQuickAddItems();
          const pick = items[clamp(this.quickAdd.selectedIdx || 0, 0, Math.max(0, items.length - 1))];
          if (pick) this.commitQuickAdd(pick, cx);
        } else if (this.textEdit) {
          this.commitActiveTextEdit(cx);
        } else {
          this.finishAndClose(true, cx);
        }
      })
      .on_action("matrix.run_here", (_e, cx) => {
        if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd) {
          this.runInMatrix(cx);
        }
      })
      .on_action("matrix.undo", (_e, cx) => {
        if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd && this.graph?.can_undo) this.dispatchCmd({ op: "undo" }, cx);
      })
      .on_action("matrix.redo", (_e, cx) => {
        if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd && this.graph?.can_redo) this.dispatchCmd({ op: "redo" }, cx);
      })
      .on_action("matrix.backspace", (_e, cx) => {
        if (this.deleteModal || this.closeModal || this.isTextEditing()) return;
        if (this.quickAdd) {
          this.onKeyDown({ key: "backspace", modifiers: {} }, cx);
        } else {
          this.deleteSelection(cx);
        }
      })
      .on_action("matrix.delete", (_e, cx) => {
        if (this.deleteModal || this.closeModal || this.quickAdd || this.isTextEditing()) return;
        this.deleteSelection(cx);
      })
      .on_action("matrix.duplicate", (_e, cx) => {
        if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd) {
          this.duplicateSelection(cx);
        }
      })
      .on_action("matrix.select_all", (_e, cx) => {
        if (this.deleteModal || this.closeModal || this.quickAdd || this.isTextEditing()) return;
        if (this.graph) {
          this.sel = {
            nodeIds: (this.graph.nodes || []).map(n => n.id),
            wireIds: (this.graph.wires || []).map(w => w.id),
          };
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
          try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
        }
      })
      .on_action("matrix.toggle_palette", (_e, cx) => {
        if (this.deleteModal || this.closeModal || this.isTextEditing()) return;
        this.togglePalette(cx);
      })
      .on_key_down((ev, cx) => this.onKeyDown(ev, cx))
      .child(header)
      .when(this.bashBarOpen, el => el.child(bashBar))
      .when(this.paletteOpen, el =>
        el.child(div().w_full().h(PALETTE_H).flex_none().child(this.palette))
      )
      .when(Boolean(subgridBar), el => el.child(subgridBar))
      .child(workspace)
      .when(Boolean(catMenuOverlay), el => el.child(catMenuOverlay))
      .when(Boolean(palNodeMenuOverlay), el => el.child(palNodeMenuOverlay));

    // Attach global window drag listeners ONLY while a Matrix drag or Files sidebar drag is active!
    // (0 idle overhead across Herdr when not dragging!)
    root = root
      .on_mouse_move((ev, _cx) => {
        this.recordRootOrigin(ev);
      })
      .when(Boolean(this.drag || hasExtDrag), el =>
        el
          .on_window_mouse_move((ev, cx) => {
            if (this.drag) this.onStageWindowMove(ev, cx);
            else this.onExternalFilesMove(ev, cx);
          })
          .on_window_mouse_up("left", (ev, cx) => {
            if (this.drag) this.onStageWindowUp(ev, cx);
            else this.onExternalFilesUp(ev, cx);
          })
          .on_window_mouse_up("middle", (ev, cx) => {
            if (this.drag) this.onStageWindowUp(ev, cx);
          })
          .on_window_mouse_up("right", (ev, cx) => {
            if (this.drag) this.onStageWindowUp(ev, cx);
          })
      );

    if (this.drag) {
      const dk = this.drag.kind;
      if (dk === "resize_inspector") root = root.cursor_col_resize();
      else if (dk === "resize_node") root = root.cursor_nwse_resize();
      else if (dk === "pwire_resize") {
        root = this.drag.edge === "r" ? root.cursor_col_resize() : this.drag.edge === "b" ? root.cursor_ns_resize() : root.cursor_nwse_resize();
      }
      else if (dk === "scrub_stepper") root = root.cursor_ns_resize();
      else if (dk === "scroll_tap" || dk === "scroll_insp_out") root = root.cursor_grabbing();
      else if (dk === "wire" || dk === "unplug") {
        root = this.drag.invalidTarget ? root.cursor_not_allowed() : root.cursor_crosshair();
      } else if (dk === "pan" || dk === "node" || dk === "palette" || dk === "term_block" || dk === "minimap" || dk === "pwire_move") {
        root = root.cursor_grabbing();
      }
    }
    return root;
  }
}

function headerBtn(id, label, active, onClick, disabled = false) {
  return div()
    .id(id)
    .h(28)
    .flex_none()
    .px(7)
    .rounded(5)
    .flex()
    .items_center()
    .justify_center()
    .bg(active ? alpha(CYAN, 0.18) : "#00000000")
    .border(1)
    .border_color(active ? CYAN : BORDER_SUBTLE)
    .text_size(12.5)
    .font_weight(active ? 600 : 500)
    .text_color(disabled ? DIM : active ? WHITE : MUTED)
    .cursor_pointer()
    .on_mouse_down("left", (e, cx) => {
      if (!disabled) onClick(e, cx);
    })
    .child(label);
}

function safeJson(raw) {
  if (!raw || typeof raw !== "string") return null;
  try {
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}
