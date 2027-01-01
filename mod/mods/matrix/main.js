// Root Matrix view — Option 2: UI-agnostic semantic Rust engine (`matrix-core`)
// + 4-view zero-leak local 60 FPS GPUI painter.
//   - Strict FIFO command queue (zero concurrent session-write races!)
//   - Exact Bitwig Grid scroll/zoom/pan model + OS grab/grabbing hand cursor
//   - Interactive viewport minimap, resizable inspector splitter, wire-only marquee,
//     and centered modal confirmation dialog for deleting custom nodes.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex, InputState, Input, EditorState, ScrollHandle } from "gpui-base";
import {
  shared, setShared, run, exec, nextCommand, home, spaces, checking, settings as hostSettings,
} from "herdr";
import {
  BG, HEADER_BG, PANEL_BG, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, RED, VIOLET, SKY,
  ICON_MATRIX, ICON_MODS, ICON_BASH, ICON_INSPECTOR, ICON_CLOSE, ICON_PLAY,
  GRID_UNIT, WIRE_SNAP_RADIUS, MIN_ZOOM, MAX_ZOOM, MIN_INSP_W, MAX_INSP_W,
  MATRIX_OPEN_KEY, MATRIX_DONE_KEY, MATRIX_SCRATCH_KEY, MATRIX_BAR_KEY, FILES_DRAG_KEY, HINT_KEY, KB_TOOK_KEY,
  KEY_CONTEXT, KEY_CONTEXT_EDIT, KEYS_BOUND_KEY, BINDINGS,
  uiZoom, matrixBin, alpha, clamp, gridSpecForZoom, snapGridUnits,
  screenToWorld, nodeScreenRect, findPortHighlightTarget, findInvalidPortTarget,
  findWireInsertTarget, findModuleDropTarget, hitTestWire, hitTestStage,
  marqueeHitTest, knifeTrailHitWires, previewCollisionShifts, previewRightwardShifts,
  kindsCompatible, minimapGeometry, portScreenPos, decodeB64UrlUtf8,
  sanitizeDroppedPaths, formatPathForCwd, safeText, truncate,
} from "./theme.js";
import { PaletteView } from "./palette.js";
import { CanvasView } from "./canvas.js";
import { OverlayView } from "./overlay.js";
import { InspectorView } from "./inspector.js";

const MAX_CMD_QUEUE = 16;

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
    this.floatingEditors = [];
    this.editorPrefs = new Map();
    this.expandedSections = new Set();
    this.lastEditorSize = { w: 560, h: 410 };
    this.editorPollRunning = false;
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
    this.liveOutTab = "output";
    this.scopeScroll = {};
    this.runHereConfirm = false;
    this.quickAdd = null;
    this.catEdit = null;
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
    this.floatingEditors = [];
    try { this.editorPrefs?.clear?.(); } catch (_) {}
    this.editorPrefs = null;
    try { this.expandedSections?.clear?.(); } catch (_) {}
    this.expandedSections = null;
    this.editorPollRunning = false;
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.tapOpts = {};
    this.pulseRunning = false;
    this.pulsePhase = 0;
    this.quickAdd = null;
    this.catEdit = null;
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
          this.focusSelf(c);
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

  notifyAll(cx) {
    if (!this.alive) return;
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.overlay) cx.notify(this.overlay); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    try { cx.notify(); } catch (_) {}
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
    this.quickAdd = null;
    this.catEdit = null;
    this.deleteModal = null;
    this.closeModal = null;
    this.openedRev = 0;
    this.cancelActiveTextEdit(cx, true);
    this.guardConfirm = false;
    this.runHereConfirm = false;
    this.scrollInspectorTo(0);
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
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

    if (view.problems && view.problems.length > 0) {
      this.statusMsg = { err: true, text: view.problems[0].message };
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
  }

  // ---- Automated Visual-Test IPC (100% isolated, zero wtype) ----------------

  async handleIpc(raw, cx) {
    const msg = safeJson(decodeB64UrlUtf8(raw)) || safeJson(raw);
    if (!msg) return;
    if (msg.action === "sync") {
      this.syncFromOpenShared(cx);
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
      if (typeof msg.inspectorWidth === "number") this.inspectorWidth = clamp(msg.inspectorWidth, MIN_INSP_W, MAX_INSP_W);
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
        await this.dispatchCmdAwait({ op: "set_solo", node_id: msg.gateNodeId === null ? null : Number(msg.gateNodeId) }, cx);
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
          this.closeAllFloatingEditors(cx, false);
        } else if (fe.newNode === true) {
          this.openNewKdlMaker(cx);
        } else if (fe.nodeId != null) {
          const node = (this.graph?.nodes || []).find(n => n.id === Number(fe.nodeId));
          if (node) {
            const hadCur = this.floatingEditors.some(e => e.nodeId === node.id);
            this.openFloatingEditor(node, {
              tab: fe.tab || (hadCur ? undefined : "bash"),
              keepOthers: Boolean(fe.keepOthers),
              split: typeof fe.split === "boolean" ? fe.split : undefined,
              error: fe.error || null,
            }, cx);
            const cur = this.floatingEditors.find(e => e.nodeId === node.id);
            if (cur) {
              if (typeof fe.w === "number") cur.w = clamp(Math.round(fe.w), 340, 1400);
              if (typeof fe.h === "number") cur.h = clamp(Math.round(fe.h), 220, 960);
              if (typeof fe.wx === "number") cur.wx = Math.round(fe.wx);
              if (typeof fe.wy === "number") cur.wy = Math.round(fe.wy);
              if (typeof fe.x === "number" || typeof fe.y === "number") {
                const z = this.camera.zoom || 1;
                if (typeof fe.x === "number") cur.wx = Math.round((fe.x - this.camera.panX) / z);
                if (typeof fe.y === "number") cur.wy = Math.round((fe.y - this.camera.panY) / z);
              }
              if (fe.focus === true) {
                this.focusFloatingEditor(cur.key, cx);
              }
              if (typeof fe.find === "string") {
                if (!cur.findOpen) this.toggleFloatingEditorFind(cur.key, cx, true);
                cur.findQuery = fe.find;
                cur.findIdx = 0;
                try { cur.findState?.set_value?.(fe.find); } catch (_) {}
                this.jumpFloatingEditorMatch(cur.key, 0, cx);
              } else if (fe.find === false && cur.findOpen) {
                this.toggleFloatingEditorFind(cur.key, cx, false);
              }
              if (typeof fe.replaceText === "string") {
                cur.replaceText = fe.replaceText;
                try { cur.replaceState?.set_value?.(fe.replaceText); } catch (_) {}
              }
              if (fe.replaceAction === "one") this.replaceFloatingEditorMatch(cur.key, false, cx);
              else if (fe.replaceAction === "all") this.replaceFloatingEditorMatch(cur.key, true, cx);
              if (typeof fe.editAction === "string") {
                this.floatingEditorEditLines(cur.key, fe.editAction, cx);
              }
              if (typeof fe.insertKdlChip === "string") {
                this.insertKdlSnippetIntoFloatingEditor(cur.key, fe.insertKdlChip, cx);
              }
              if (typeof fe.setBash === "string") {
                cur.bashText = fe.setBash;
                cur.dirty = true;
                this.rebuildFloatingEditorState(cur, "bash", cx);
              }
              if (typeof fe.setKdl === "string") {
                cur.kdlText = fe.setKdl;
                cur.dirty = true;
                this.rebuildFloatingEditorState(cur, "kdl", cx);
              }
              if (fe.save === true) {
                await this.saveFloatingEditorAwait(cur.key, cx, true);
              }
              if (fe.openExternal === true) {
                await this.openFloatingEditorInExternalEditorAwait(cur.key, cx);
              }
              if (typeof fe.dumpTo === "string" && fe.dumpTo.startsWith("/tmp/")) {
                let bVal = cur.bashText;
                let kVal = cur.kdlText;
                try { if (cur.bashState) bVal = cur.bashState.value(); } catch (_) {}
                try { if (cur.kdlState) kVal = cur.kdlState.value(); } catch (_) {}
                const z = this.camera.zoom || 1;
                const payload = JSON.stringify({
                  key: cur.key,
                  nodeType: cur.nodeType,
                  tab: cur.tab,
                  split: cur.split,
                  wrap: cur.wrap,
                  dirty: cur.dirty,
                  error: cur.error,
                  bundleDir: cur.bundleDir,
                  wx: cur.wx,
                  wy: cur.wy,
                  screenX: Math.round(cur.wx * z + this.camera.panX),
                  screenY: Math.round(cur.wy * z + this.camera.panY),
                  w: cur.w,
                  h: cur.h,
                  camera: this.camera,
                  bash: bVal,
                  kdl: kVal,
                });
                try {
                  await exec("sh", ["-c", 'printf "%s" "$2" > "$1"', "--", fe.dumpTo, payload], { timeout: 1000 });
                } catch (_) {}
              }
            }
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
    cx.notify();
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
    cx.notify();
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
      cx.notify();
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

  openNewKdlMaker(cx, family = null) {
    const cats = this.graph?.palette || [];
    const customCat = family
      ? cats.find(c => c.id === family && c.is_custom)
      : cats.find(c => c.id === this.activeCat && c.is_custom) || cats.find(c => c.is_custom);
    this.openFloatingEditor(null, {
      isNew: true,
      family: customCat?.id || "yours",
      tab: "bash",
      split: true,
      keepOthers: false,
    }, cx);
  }

  // ---- Floating Resizable Draggable Workbench (`run.sh` | `node.kdl` | `? Help`) ----

  hasWorldOverlays() {
    return (this.floatingEditors?.length > 0) || (this.pinnedWires?.size > 0) || Boolean(this.textEdit?.inline);
  }

  hasActiveFloatingEditor() {
    return Array.isArray(this.floatingEditors) && this.floatingEditors.length > 0;
  }

  hasFocusedFloatingEditor() {
    return Array.isArray(this.floatingEditors) && this.floatingEditors.some(e => Boolean(e.focused || e.findFocused || e.replaceFocused));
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
    // If an instance of this node type is already on the grid, edit that live node so micro-output streams!
    const liveMatch = (this.graph?.nodes || []).find(n => n.node_type === palNode.node_type);
    if (liveMatch) {
      this.openFloatingEditor(liveMatch, { tab: "bash", split: true }, cx);
      return;
    }
    this.openFloatingEditor({
      id: null,
      _palKey: `pal:${palNode.node_type}`,
      node_type: palNode.node_type,
      name: palNode.name || palNode.node_type,
      family: palNode.family || "yours",
      effect: palNode.effect || "pure",
      is_factory_override: Boolean(palNode.is_factory_override),
      has_factory_default: Boolean(palNode.has_factory_default),
      run_sh: palNode.run_sh || "",
      kdl_source: palNode.kdl_source || palNode.toml_source || "",
      readme_md: palNode.readme_md || "",
      bundle_dir: palNode.bundle_dir || null,
      controls: palNode.controls || [],
    }, { tab: "bash", split: true }, cx);
  }

  activePinnedWireSearch() {
    if (!this.pinnedWires) return null;
    for (const [wid, st] of this.pinnedWires.entries()) {
      if (st?.searchFocused) return { wid, st };
    }
    return null;
  }

  isTextEditing() {
    return Boolean(this.textEdit || this.quickAdd || this.catEdit || this.hasFocusedFloatingEditor() || this.activePinnedWireSearch());
  }

  topFloatingEditor() {
    if (!this.hasActiveFloatingEditor()) return null;
    return this.floatingEditors[this.floatingEditors.length - 1];
  }

  rememberEditorPref(ed) {
    if (!ed || ed.isNew || !this.editorPrefs) return;
    const node = ed.nodeId != null ? (this.graph?.nodes || []).find(n => n.id === ed.nodeId) : null;
    if (!node) return;
    const key = `node:${node.id}`;
    if (this.editorPrefs.size >= 64 && !this.editorPrefs.has(key)) {
      const oldest = this.editorPrefs.keys().next().value;
      if (oldest !== undefined) this.editorPrefs.delete(oldest);
    }
    this.editorPrefs.set(key, {
      dxW: Math.round(ed.wx - node.gx * GRID_UNIT),
      dyW: Math.round(ed.wy - node.gy * GRID_UNIT),
      w: Math.round(ed.w),
      h: Math.round(ed.h),
    });
  }

  focusFloatingEditor(key, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    const vw = Math.max(320, this.canvasSize.w || 960);
    const vh = Math.max(200, this.canvasSize.h || 520);
    const z = 1.0;
    const targetSx = ed.w >= vw - 24 ? 12 : Math.round((vw - ed.w) / 2);
    const targetSy = ed.h >= vh - 24 ? 12 : Math.round((vh - ed.h) / 2);
    this.camera.zoom = z;
    this.camera.panX = targetSx - Math.round(ed.wx * z);
    this.camera.panY = targetSy - Math.round(ed.wy * z);
    this.bringFloatingEditorToFront(key, cx);
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyOverlayOnly(cx);
    cx.notify();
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

  parseVarChipsFromKdl(ed) {
    const chips = [];
    const seen = new Set();
    // Strip `//` line comments so commented cheatsheet examples never appear until uncommented!
    const kdl = String(ed?.kdlText || "")
      .split("\n")
      .map(line => line.replace(/\/\/.*$/, ""))
      .join("\n");
    const re = /\b(text|text-input|glob-input|path|file-input|code|code-input|list|toggle|number|stepper|dropdown|select)\s+"([A-Za-z_][A-Za-z0-9_]*)"([^\n]*)/g;
    let m;
    while ((m = re.exec(kdl)) !== null) {
      const widget = m[1];
      const field = m[2];
      const rest = m[3] || "";
      if (seen.has(field)) continue;
      seen.add(field);
      const isFlagToggle = widget === "toggle" && /\bflag\s*=/.test(rest);
      chips.push({ name: field, isFlagToggle, widget });
    }
    if (chips.length === 0 && ed?.nodeId != null) {
      const node = (this.graph?.nodes || []).find(n => n.id === ed.nodeId);
      for (const c of (node?.controls || [])) {
        if (!c?.field || seen.has(c.field)) continue;
        seen.add(c.field);
        chips.push({ name: c.field, isFlagToggle: c.widget === "switch", widget: c.widget });
      }
    }
    return chips;
  }

  rebuildFloatingEditorState(ed, which, cx = null) {
    const makeOne = (kind, val) => {
      try {
        let monoFont;
        try { monoFont = hostSettings?.()?.font_family; } catch (_) {}
        const st = EditorState.new({
          // Herdr ships built-in `bash` and `js` grammars; `js` highlights KDL `//` comments, `{ }`, `"strings"`, numbers & booleans cleanly!
          language: kind === "bash" ? "bash" : "js",
          value: String(val ?? ""),
          ...(monoFont ? { font_family: monoFont } : {}),
          line_numbers: true,
          folding: true,
          tab_size: 2,
          hard_tabs: false,
          soft_wrap: Boolean(ed.wrap),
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
        st.on("focus", (_e, c) => {
          if (!this.alive || ed.closed) return;
          ed.focused = true;
          ed.activePane = kind;
          this.bringFloatingEditorToFront(ed.key, c);
          this.notifyOverlayOnly(c);
          c.notify();
        });
        st.on("blur", (_e, c) => {
          if (!this.alive || ed.closed) return;
          ed.focused = false;
          c.notify();
        });
        st.on("change", (_e, c) => {
          if (!this.alive || ed.closed) return;
          let next = "";
          try { next = st.value(); } catch (_) { return; }
          const prev = kind === "bash" ? ed.bashText : ed.kdlText;
          if (!ed._suppressHistory && prev !== next) {
            this.pushEditorHistory(ed, kind, prev);
          }
          if (kind === "bash") ed.bashText = next;
          else ed.kdlText = next;
          ed.dirty = true;
          this.notifyOverlayOnly(c);
          // Live debounced feedback (~360ms):
          //   - `node.kdl`: always live-morphs card UI (keeps previous valid UI on syntax error!)
          //   - `run.sh`: ONLY auto-previews for `pure` / `reads` nodes (NEVER auto-runs `changes`!)
          const safeAutoBash = ed.effect === "pure" || ed.effect === "reads";
          if (!ed.isNew && (kind === "kdl" || safeAutoBash)) {
            const seq = (ed.debSeq || 0) + 1;
            ed.debSeq = seq;
            c.spawn(async c2 => {
              await c2.sleep(360);
              if (!this.alive || ed.closed || ed.debSeq !== seq) return;
              await this.saveFloatingEditorAwait(ed.key, c2, false);
            });
          }
        });
        return st;
      } catch (_) {
        return null;
      }
    };
    if (which === "bash" || which === "both") {
      const old = ed.bashState;
      ed.bashState = makeOne("bash", ed.bashText);
      if (old) this.retireEditorState(old, cx);
    }
    if (which === "kdl" || which === "both") {
      const old = ed.kdlState;
      ed.kdlState = makeOne("kdl", ed.kdlText);
      if (old) this.retireEditorState(old, cx);
    }
  }

  openFloatingEditor(node, opts = {}, cx) {
    const isNew = Boolean(opts.isNew || !node);
    const key = isNew ? "__new__" : (node._palKey || `node:${node.id}`);
    const hasGridNode = !isNew && node && node.id != null && Number.isFinite(Number(node.gx));
    const existing = this.floatingEditors.find(e => e.key === key);
    if (existing) {
      if (opts.tab) {
        existing.tab = opts.tab;
        if (opts.tab === "kdl" || opts.tab === "bash") existing.activePane = opts.tab;
      }
      if (typeof opts.split === "boolean") existing.split = opts.split;
      if (opts.error) existing.error = opts.error;
      this.bringFloatingEditorToFront(key, cx);
      // If the world-space floating editor was panned out of view, smoothly frame it back!
      const cw = Math.max(420, this.canvasSize.w || 960);
      const ch = Math.max(280, this.canvasSize.h || 520);
      const z = this.camera.zoom || 1;
      const sx = existing.wx * z + this.camera.panX;
      const sy = existing.wy * z + this.camera.panY;
      if (sx + existing.w < 48 || sx > cw - 48 || sy + existing.h < 48 || sy > ch - 48) {
        this.focusFloatingEditor(key, cx);
      }
      try {
        if (existing.tab === "kdl" && !existing.split) {
          existing.focused = true;
          existing.kdlState?.focus?.();
        } else if (existing.tab === "bash" || existing.split) {
          existing.focused = true;
          existing.bashState?.focus?.();
        }
      } catch (_) {}
      this.notifyAll(cx);
      return;
    }

    if (!opts.keepOthers) {
      this.closeAllFloatingEditors(cx, true);
    } else if (this.floatingEditors.length >= 3) {
      const oldest = this.floatingEditors[0];
      if (oldest) this.closeFloatingEditor(oldest.key, cx, true);
    }

    if (this.textEdit) this.cancelActiveTextEdit(cx, true);
    this.closeQuickAdd(cx);

    const cw = Math.max(420, this.canvasSize.w || 960);
    const ch = Math.max(280, this.canvasSize.h || 520);
    const wantSplit = Boolean(opts.split);
    const pref = !isNew && node ? this.editorPrefs?.get(`node:${node.id}`) : null;
    const baseW = pref?.w ?? (wantSplit ? Math.max(660, this.lastEditorSize?.w || 560) : (this.lastEditorSize?.w || 560));
    const baseH = pref?.h ?? (this.lastEditorSize?.h || 410);
    const w = clamp(Math.round(baseW), 340, Math.max(360, cw - 24));
    const h = clamp(Math.round(baseH), 220, Math.max(240, ch - 24));

    // Anchor in true WORLD coordinates `(wx, wy)` on the infinite Matrix grid!
    // Never clamped once placed — moves freely anywhere on the grid and pans with the canvas.
    let wx = 0;
    let wy = 0;
    if (hasGridNode && pref) {
      wx = Math.round(node.gx * GRID_UNIT + pref.dxW);
      wy = Math.round(node.gy * GRID_UNIT + pref.dyW);
    } else if (hasGridNode) {
      const r = nodeScreenRect(node, this.camera);
      // Place cleanly beside the node on first open; nudge initial spawn into view without ever clamping later drags
      const prefSx = r.x + r.w + 18 + w <= cw - 12
        ? Math.round(r.x + r.w + 18)
        : clamp(Math.round(r.x), 12, Math.max(12, cw - w - 12));
      const prefSy = clamp(Math.round(r.y), 12, Math.max(12, ch - h - 12));
      const wpt = screenToWorld(prefSx, prefSy, this.camera);
      wx = Math.round(wpt.x);
      wy = Math.round(wpt.y);
    } else {
      const wpt = screenToWorld(Math.max(12, Math.round((cw - w) / 2)), Math.max(12, Math.round((ch - h) / 2)), this.camera);
      wx = Math.round(wpt.x);
      wy = Math.round(wpt.y);
    }

    const tab = opts.tab || "bash";
    const newFamily = String(opts.family || "yours");
    const starterKdl = String(this.graph?.starter_kdl || "").replace(/family="[^"]*"/, `family="${newFamily}"`);
    const ed = {
      key,
      isNew,
      nodeId: hasGridNode ? node.id : null,
      nodeType: isNew ? "my-node" : node.node_type,
      name: isNew ? "New Node" : (node.name || node.node_type),
      family: isNew ? newFamily : (node.family || "yours"),
      effect: isNew ? "pure" : (node.effect || "pure"),
      isFactoryOverride: isNew ? false : Boolean(node.is_factory_override),
      hasFactoryDefault: isNew ? false : Boolean(node.has_factory_default),
      tab,
      activePane: tab === "kdl" ? "kdl" : "bash",
      split: wantSplit && tab !== "help",
      wrap: false,
      focused: tab !== "help",
      findOpen: false,
      findQuery: "",
      replaceText: "",
      findCase: false,
      findRegex: false,
      findIdx: 0,
      findFocused: false,
      replaceFocused: false,
      findState: null,
      replaceState: null,
      history: { bash: { undo: [], redo: [] }, kdl: { undo: [], redo: [] } },
      wx,
      wy,
      w,
      h,
      bashText: isNew
        ? (this.graph?.starter_run_sh || "#!/usr/bin/env bash\nset -euo pipefail\ncat\n")
        : (node.run_sh || "#!/usr/bin/env bash\n# shellcheck source=.matrix_env.sh\nset -euo pipefail\ncat\n"),
      kdlText: isNew
        ? starterKdl
        : (node.kdl_source || node.toml_source || ""),
      readmeText: isNew
        ? (this.graph?.starter_readme_md || "# New Custom Node\n")
        : (node.readme_md || ""),
      bashState: null,
      kdlState: null,
      dirty: isNew,
      saving: false,
      error: opts.error || null,
      debSeq: 0,
      bundleDir: isNew ? null : (node.bundle_dir || null),
      bundlePaths: null,
      diskMtime: "",
      helpScroll: 0,
      lastCornerClickAt: 0,
      closed: false,
    };

    this.rebuildFloatingEditorState(ed, "both", cx);
    this.floatingEditors.push(ed);
    const focusTarget = () => {
      if (!this.alive || ed.closed) return;
      try {
        if (ed.tab === "kdl" && !ed.split) ed.kdlState?.focus?.();
        else if (ed.tab === "bash" || ed.split) ed.bashState?.focus?.();
      } catch (_) {}
    };
    focusTarget();
    try { cx?.timer?.after?.(25, focusTarget); } catch (_) {}
    this.notifyAll(cx);
  }

  bringFloatingEditorToFront(key, cx) {
    const idx = this.floatingEditors.findIndex(e => e.key === key);
    if (idx < 0 || idx === this.floatingEditors.length - 1) return;
    const [ed] = this.floatingEditors.splice(idx, 1);
    this.floatingEditors.push(ed);
    this.notifyOverlayOnly(cx);
  }

  closeFloatingEditor(key, cx, quiet = false) {
    const idx = this.floatingEditors.findIndex(e => e.key === key);
    if (idx < 0) return;
    const [ed] = this.floatingEditors.splice(idx, 1);
    ed.closed = true;
    this.retireEditorState(ed.bashState, cx);
    this.retireEditorState(ed.kdlState, cx);
    this.retireEditorState(ed.findState, cx);
    this.retireEditorState(ed.replaceState, cx);
    ed.bashState = null;
    ed.kdlState = null;
    ed.findState = null;
    ed.replaceState = null;
    if (!quiet) {
      if (this.floatingEditors.length === 0) this.focusSelf(cx);
      this.notifyAll(cx);
    }
  }

  closeAllFloatingEditors(cx = null, quiet = false) {
    if (!Array.isArray(this.floatingEditors) || this.floatingEditors.length === 0) return;
    const list = this.floatingEditors.splice(0, this.floatingEditors.length);
    for (const ed of list) {
      ed.closed = true;
      this.retireEditorState(ed.bashState, cx);
      this.retireEditorState(ed.kdlState, cx);
      this.retireEditorState(ed.findState, cx);
      this.retireEditorState(ed.replaceState, cx);
      ed.bashState = null;
      ed.kdlState = null;
      ed.findState = null;
      ed.replaceState = null;
    }
    if (!quiet && cx) {
      this.focusSelf(cx);
      this.notifyAll(cx);
    }
  }

  setFloatingEditorTab(key, tab, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    ed.tab = tab;
    if (tab === "help") {
      ed.split = false;
      ed.findOpen = false;
    } else {
      ed.activePane = tab === "kdl" ? "kdl" : "bash";
    }
    this.bringFloatingEditorToFront(key, cx);
    try {
      if (tab === "bash") ed.bashState?.focus?.();
      else if (tab === "kdl") ed.kdlState?.focus?.();
    } catch (_) {}
    this.notifyOverlayOnly(cx);
    cx.notify();
  }

  // ---- UI-Driven Code Editor Actions (Find/Replace, Comment, Indent, Move, Dup, KDL Chips) ----

  getFloatingEditorActive(ed) {
    if (!ed) return null;
    const kind = ed.split ? (ed.activePane === "kdl" ? "kdl" : "bash") : (ed.tab === "kdl" ? "kdl" : "bash");
    const state = kind === "kdl" ? ed.kdlState : ed.bashState;
    let text = kind === "kdl" ? String(ed.kdlText || "") : String(ed.bashText || "");
    try {
      if (state) text = state.value();
    } catch (_) {}
    return { kind, state, text };
  }

  getFloatingEditorCursorInfo(ed) {
    const active = this.getFloatingEditorActive(ed);
    if (!active) return { line: 1, col: 1, selLen: 0, totalLines: 1, lang: "Bash" };
    const { kind, state, text } = active;
    let range = { start: 0, end: 0 };
    try {
      if (state?.selected_range) range = state.selected_range();
    } catch (_) {}
    const pos = clamp(Number(range?.end ?? 0), 0, text.length);
    const start = clamp(Number(range?.start ?? pos), 0, text.length);
    const prefix = text.slice(0, pos);
    const linesBefore = prefix.split("\n");
    return {
      line: linesBefore.length,
      col: linesBefore[linesBefore.length - 1].length + 1,
      selLen: Math.abs(pos - start),
      totalLines: text ? text.split("\n").length : 1,
      lang: kind === "kdl" ? "KDL" : "Bash",
    };
  }

  pushEditorHistory(ed, kind, snapshot) {
    if (!ed?.history) return;
    const h = kind === "kdl" ? ed.history.kdl : ed.history.bash;
    if (h.undo[h.undo.length - 1] === snapshot) return;
    h.undo.push(snapshot);
    if (h.undo.length > 50) h.undo.shift();
    h.redo.length = 0;
  }

  applyFloatingEditorBufferEdit(ed, kind, nextText, nextSelRange = null, recordUndo = true) {
    const state = kind === "kdl" ? ed.kdlState : ed.bashState;
    const prevText = kind === "kdl" ? String(ed.kdlText || "") : String(ed.bashText || "");
    if (recordUndo && prevText !== nextText) {
      this.pushEditorHistory(ed, kind, prevText);
    }
    ed._suppressHistory = true;
    try {
      if (state) {
        state.set_value(nextText);
        if (nextSelRange && state.set_selected_range) {
          state.set_selected_range(nextSelRange);
        }
      }
    } catch (_) {
    } finally {
      ed._suppressHistory = false;
    }
    if (kind === "kdl") ed.kdlText = nextText;
    else ed.bashText = nextText;
    ed.dirty = true;
  }

  undoRedoFloatingEditor(key, isRedo, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    const active = this.getFloatingEditorActive(ed);
    if (!ed || !active || !ed.history) return;
    const { kind, text } = active;
    const h = kind === "kdl" ? ed.history.kdl : ed.history.bash;
    const src = isRedo ? h.redo : h.undo;
    const dst = isRedo ? h.undo : h.redo;
    if (src.length === 0) return;
    const nextText = src.pop();
    dst.push(text);
    if (dst.length > 50) dst.shift();
    this.applyFloatingEditorBufferEdit(ed, kind, nextText, null, false);
    this.notifyOverlayOnly(cx);
  }

  floatingEditorEditLines(key, action, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    const active = this.getFloatingEditorActive(ed);
    if (!ed || !active?.state) return;
    const { kind, state, text } = active;
    let range = { start: 0, end: 0 };
    try { range = state.selected_range(); } catch (_) {}
    const selStart = clamp(Math.min(range.start || 0, range.end || 0), 0, text.length);
    const selEnd = clamp(Math.max(range.start || 0, range.end || 0), 0, text.length);

    if (action === "undo") {
      this.undoRedoFloatingEditor(key, false, cx);
      return;
    }
    if (action === "redo") {
      this.undoRedoFloatingEditor(key, true, cx);
      return;
    }
    if (action === "select_all") {
      try {
        state.focus?.();
        state.set_selected_range({ start: 0, end: text.length });
      } catch (_) {}
      this.notifyOverlayOnly(cx);
      return;
    }

    const lineStart = text.lastIndexOf("\n", Math.max(0, selStart - 1)) + 1;
    const effEnd = selEnd > selStart && text[selEnd - 1] === "\n" ? selEnd - 1 : selEnd;
    const nextNl = text.indexOf("\n", effEnd);
    const lineEnd = nextNl < 0 ? text.length : nextNl;
    const block = text.slice(lineStart, lineEnd);
    const lines = block.split("\n");

    let replacement = block;
    let replaceFrom = lineStart;
    let replaceTo = lineEnd;
    let nextSelStart = lineStart;
    let nextSelEnd = lineEnd;

    if (action === "comment") {
      const prefix = kind === "kdl" ? "// " : "# ";
      const rawPrefix = kind === "kdl" ? "//" : "#";
      const allCommented = lines.every(l => !l.trim() || l.trimStart().startsWith(rawPrefix));
      const updated = lines.map(l => {
        if (!l.trim()) return l;
        if (allCommented) {
          return l.replace(kind === "kdl" ? /^(\s*)\/\/\s?/ : /^(\s*)#\s?/, "$1");
        }
        return l.replace(/^(\s*)/, `$1${prefix}`);
      });
      replacement = updated.join("\n");
      nextSelEnd = replaceFrom + replacement.length;
    } else if (action === "indent") {
      replacement = lines.map(l => `  ${l}`).join("\n");
      nextSelEnd = replaceFrom + replacement.length;
    } else if (action === "outdent") {
      replacement = lines.map(l => (l.startsWith("  ") ? l.slice(2) : l.startsWith("\t") || l.startsWith(" ") ? l.slice(1) : l)).join("\n");
      nextSelEnd = replaceFrom + replacement.length;
    } else if (action === "duplicate") {
      replacement = `${block}\n${block}`;
      nextSelStart = lineStart + block.length + 1;
      nextSelEnd = lineStart + replacement.length;
    } else if (action === "move_up") {
      if (lineStart === 0) return;
      const prevStart = text.lastIndexOf("\n", Math.max(0, lineStart - 2)) + 1;
      const prevLine = text.slice(prevStart, lineStart - 1);
      replaceFrom = prevStart;
      replaceTo = lineEnd;
      replacement = `${block}\n${prevLine}`;
      nextSelStart = prevStart;
      nextSelEnd = prevStart + block.length;
    } else if (action === "move_down") {
      if (nextNl < 0) return;
      const afterEnd = text.indexOf("\n", nextNl + 1);
      const nextLineEnd = afterEnd < 0 ? text.length : afterEnd;
      const nextLine = text.slice(nextNl + 1, nextLineEnd);
      replaceFrom = lineStart;
      replaceTo = nextLineEnd;
      replacement = `${nextLine}\n${block}`;
      nextSelStart = lineStart + nextLine.length + 1;
      nextSelEnd = nextSelStart + block.length;
    } else {
      return;
    }

    const nextText = text.slice(0, replaceFrom) + replacement + text.slice(replaceTo);
    this.applyFloatingEditorBufferEdit(ed, kind, nextText, { start: nextSelStart, end: nextSelEnd }, true);
    try { state.focus?.(); } catch (_) {}
    this.notifyOverlayOnly(cx);
  }

  insertKdlSnippetIntoFloatingEditor(key, chipKind, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    if (ed.tab === "help") ed.tab = "kdl";
    if (!ed.split) ed.tab = "kdl";
    ed.activePane = "kdl";
    const snippets = {
      text: '    row { text "query" label="Query" default="" placeholder="type here…" port=#true flex=1 }',
      toggle: '    row { toggle "flag" label="Flag" flag="-i" default=#false width="half" }',
      number: '    row { number "limit" label="Limit" default=10 min=1 max=500 step=1 port=#true }',
      dropdown: '    row { dropdown "mode" label="Mode" options="lines,words,chars" default="lines" }',
      path: '    row { path "file" label="File" kind="file" default="" placeholder="path…" port=#true flex=1 }',
      code: '    row { code "expr" label="Script" lang="jq" lines=3 default="." flex=1 }',
      section: '    section "Advanced" collapsed=#true {\n      row { text "extra" label="Extra" default="" flex=1 }\n    }',
      preview: '    preview lines=2',
      port: '    in "extra" kind="value" help="extra input"',
    };
    const snippet = snippets[chipKind];
    if (!snippet) return;
    const st = ed.kdlState;
    let cur = String(ed.kdlText || "");
    try { if (st) cur = st.value(); } catch (_) {}
    let pos = cur.length;
    try {
      const r = st?.selected_range?.();
      if (r && Number.isFinite(r.end) && r.end > 0) pos = clamp(r.end, 0, cur.length);
      else {
        // Smart default: insert right inside `layout { ... }` (or `ports { ... }` for `+port`)!
        const anchorRe = chipKind === "port" ? /ports\s*\{/ : /layout[^{]*\{/;
        const m = cur.match(anchorRe);
        if (m && m.index != null) pos = m.index + m[0].length;
      }
    } catch (_) {}
    const insertTxt = `\n${snippet}`;
    const nextText = cur.slice(0, pos) + insertTxt + cur.slice(pos);
    this.applyFloatingEditorBufferEdit(ed, "kdl", nextText, { start: pos + 1, end: pos + insertTxt.length }, true);
    try { st?.focus?.(); } catch (_) {}
    this.notifyOverlayOnly(cx);
  }

  toggleFloatingEditorFind(key, cx, forceOpen = null) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    const next = forceOpen === null ? !ed.findOpen : Boolean(forceOpen);
    ed.findOpen = next;
    if (next) {
      if (ed.tab === "help") ed.tab = "bash";
      if (!ed.findState) {
        try {
          const fs = InputState.new({ placeholder: "Find in buffer…", value: ed.findQuery || "" });
          fs.on("focus", (_e, c) => {
            if (!this.alive || ed.closed) return;
            ed.findFocused = true;
            this.notifyOverlayOnly(c);
            c.notify();
          });
          fs.on("blur", (_e, c) => {
            if (!this.alive || ed.closed) return;
            ed.findFocused = false;
            c.notify();
          });
          fs.on("change", (_e, c) => {
            if (!this.alive || ed.closed) return;
            try { ed.findQuery = fs.value(); } catch (_) {}
            ed.findIdx = 0;
            this.notifyOverlayOnly(c);
          });
          fs.on("submit", (ev, c) => {
            if (!this.alive || ed.closed) return;
            this.jumpFloatingEditorMatch(ed.key, ev?.shift ? -1 : 1, c);
          });
          ed.findState = fs;
        } catch (_) {}
      }
      if (!ed.replaceState) {
        try {
          const rs = InputState.new({ placeholder: "Replace with…", value: ed.replaceText || "" });
          rs.on("focus", (_e, c) => {
            if (!this.alive || ed.closed) return;
            ed.replaceFocused = true;
            this.notifyOverlayOnly(c);
            c.notify();
          });
          rs.on("blur", (_e, c) => {
            if (!this.alive || ed.closed) return;
            ed.replaceFocused = false;
            c.notify();
          });
          rs.on("change", (_e, c) => {
            if (!this.alive || ed.closed) return;
            try { ed.replaceText = rs.value(); } catch (_) {}
          });
          rs.on("submit", (_e, c) => {
            if (!this.alive || ed.closed) return;
            this.replaceFloatingEditorMatch(ed.key, false, c);
          });
          ed.replaceState = rs;
        } catch (_) {}
      }
      try { ed.findState?.focus?.(); } catch (_) {}
    } else {
      ed.findFocused = false;
      ed.replaceFocused = false;
      const active = this.getFloatingEditorActive(ed);
      try { active?.state?.focus?.(); } catch (_) {}
    }
    this.notifyOverlayOnly(cx);
    cx.notify();
  }

  computeFloatingEditorMatches(ed) {
    const q = String(ed?.findQuery || "");
    if (!q) return [];
    const active = this.getFloatingEditorActive(ed);
    const text = active?.text || "";
    if (!text) return [];
    const matches = [];
    if (ed.findRegex) {
      try {
        const re = new RegExp(q, ed.findCase ? "g" : "gi");
        let m;
        while ((m = re.exec(text)) !== null && matches.length < 500) {
          if (m[0].length === 0) {
            re.lastIndex++;
            continue;
          }
          matches.push({ start: m.index, end: m.index + m[0].length });
        }
      } catch (_) {
        return [];
      }
      return matches;
    }
    const hay = ed.findCase ? text : text.toLowerCase();
    const needle = ed.findCase ? q : q.toLowerCase();
    let pos = 0;
    while (pos <= hay.length - needle.length && matches.length < 500) {
      const idx = hay.indexOf(needle, pos);
      if (idx < 0) break;
      matches.push({ start: idx, end: idx + needle.length });
      pos = idx + Math.max(1, needle.length);
    }
    return matches;
  }

  jumpFloatingEditorMatch(key, delta, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    const matches = this.computeFloatingEditorMatches(ed);
    if (matches.length === 0) {
      ed.findIdx = 0;
      this.notifyOverlayOnly(cx);
      return;
    }
    ed.findIdx = ((ed.findIdx || 0) + delta + matches.length * 1000) % matches.length;
    const m = matches[ed.findIdx];
    const active = this.getFloatingEditorActive(ed);
    try {
      active?.state?.focus?.();
      active?.state?.set_selected_range?.({ start: m.start, end: m.end });
    } catch (_) {}
    this.notifyOverlayOnly(cx);
  }

  replaceFloatingEditorMatch(key, replaceAll, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    const active = this.getFloatingEditorActive(ed);
    if (!ed || !active?.state) return;
    const matches = this.computeFloatingEditorMatches(ed);
    if (matches.length === 0) return;
    const repl = String(ed.replaceText ?? "");
    const { kind, state, text } = active;
    let nextText = text;
    let nextRange = null;
    if (replaceAll) {
      let out = text;
      for (let i = matches.length - 1; i >= 0; i--) {
        out = out.slice(0, matches[i].start) + repl + out.slice(matches[i].end);
      }
      nextText = out;
      ed.findIdx = 0;
    } else {
      const idx = clamp(ed.findIdx || 0, 0, matches.length - 1);
      const m = matches[idx];
      nextText = text.slice(0, m.start) + repl + text.slice(m.end);
      nextRange = { start: m.start, end: m.start + repl.length };
    }
    this.applyFloatingEditorBufferEdit(ed, kind, nextText, nextRange, true);
    try { state.focus?.(); } catch (_) {}
    this.notifyOverlayOnly(cx);
  }

  toggleFloatingEditorSplit(key, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    ed.split = !ed.split;
    if (ed.split) {
      if (ed.tab === "help") ed.tab = "bash";
      const cw = Math.max(420, this.canvasSize.w || 960);
      if (ed.w < 680) {
        ed.w = Math.min(Math.max(360, cw - 32), 760);
      }
    }
    this.rememberEditorPref(ed);
    this.bringFloatingEditorToFront(key, cx);
    this.notifyOverlayOnly(cx);
  }

  toggleFloatingEditorWrap(key, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    ed.wrap = !ed.wrap;
    let usedNative = false;
    try {
      if (ed.bashState?.set_soft_wrap) { ed.bashState.set_soft_wrap(ed.wrap); usedNative = true; }
      if (ed.kdlState?.set_soft_wrap) { ed.kdlState.set_soft_wrap(ed.wrap); usedNative = true; }
    } catch (_) {
      usedNative = false;
    }
    if (!usedNative) {
      try { if (ed.bashState) ed.bashText = ed.bashState.value(); } catch (_) {}
      try { if (ed.kdlState) ed.kdlText = ed.kdlState.value(); } catch (_) {}
      this.rebuildFloatingEditorState(ed, "both", cx);
    }
    this.notifyOverlayOnly(cx);
  }

  insertVarIntoFloatingEditor(key, varName, isFlagToggle, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    const snippet = isFlagToggle ? `\${${varName}}` : `"$${varName}"`;
    if (ed.tab === "help") ed.tab = "bash";
    let inserted = false;
    try {
      if (ed.bashState?.replace) {
        ed.bashState.focus?.();
        ed.bashState.replace(snippet);
        ed.bashText = ed.bashState.value();
        inserted = true;
      }
    } catch (_) {
      inserted = false;
    }
    if (!inserted) {
      try { if (ed.bashState) ed.bashText = ed.bashState.value(); } catch (_) {}
      const cur = String(ed.bashText || "");
      const endsNl = cur.endsWith("\n");
      const base = endsNl ? cur.slice(0, -1) : cur;
      const sep = base.length === 0 || /\s$/.test(base) ? "" : " ";
      ed.bashText = `${base}${sep}${snippet}${endsNl ? "\n" : ""}`;
      this.rebuildFloatingEditorState(ed, "bash", cx);
      try { ed.bashState?.focus?.(); } catch (_) {}
    }
    ed.dirty = true;
    this.notifyOverlayOnly(cx);
  }

  startFloatingEditorMove(key, ev, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    this.bringFloatingEditorToFront(key, cx);
    const wp = this.winPt(ev);
    const sp = this.winToStage(wp);
    const wpt = screenToWorld(sp.x, sp.y, this.camera);
    this.drag = {
      kind: "float_ed_move",
      key,
      startWinX: wp.x,
      startWinY: wp.y,
      grabOffsetWx: wpt.x - ed.wx,
      grabOffsetWy: wpt.y - ed.wy,
    };
    cx.notify();
  }

  startFloatingEditorResize(key, edge, ev, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed) return;
    this.bringFloatingEditorToFront(key, cx);
    const now = Date.now();
    if (edge === "br" && now - (ed.lastCornerClickAt || 0) < 360) {
      ed.lastCornerClickAt = 0;
      const cw = Math.max(420, this.canvasSize.w || 960);
      const ch = Math.max(280, this.canvasSize.h || 520);
      ed.w = clamp(ed.split ? 740 : 560, 340, Math.max(760, cw - 24));
      ed.h = clamp(410, 220, Math.max(520, ch - 24));
      this.lastEditorSize = { w: ed.w, h: ed.h };
      this.rememberEditorPref(ed);
      this.notifyOverlayOnly(cx);
      return;
    }
    if (edge === "br") ed.lastCornerClickAt = now;
    const wp = this.winPt(ev);
    this.drag = {
      kind: "float_ed_resize",
      key,
      edge,
      startWinX: wp.x,
      startWinY: wp.y,
      origW: ed.w,
      origH: ed.h,
    };
    cx.notify();
  }

  saveFloatingEditor(key, cx, explicit = true) {
    cx.spawn(async c => {
      await this.saveFloatingEditorAwait(key, c, explicit);
    });
  }

  async saveFloatingEditorAwait(key, cx, explicit = true) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed || ed.closed || ed.saving) return;
    try { if (ed.bashState) ed.bashText = ed.bashState.value(); } catch (_) {}
    try { if (ed.kdlState) ed.kdlText = ed.kdlState.value(); } catch (_) {}
    if (!ed.kdlText.trim() || !ed.bashText.trim()) return;
    ed.saving = true;
    this.notifyOverlayOnly(cx);
    try {
      const view = await this.dispatchCmdAwait({
        op: "save_node_bundle",
        node_type: ed.isNew ? "custom" : ed.nodeType,
        kdl_source: ed.kdlText,
        run_sh: ed.bashText,
        readme_md: ed.isNew ? ed.readmeText : null,
        project_only: false,
      }, cx);
      if (!this.alive || ed.closed) return;
      if (view?.problems?.length) {
        ed.error = view.problems[0].message;
      } else {
        ed.error = null;
        ed.dirty = false;
        const idMatch = ed.kdlText.match(/\bnode\s+"([a-z0-9_-]+)"/);
        const savedId = idMatch ? idMatch[1] : ed.nodeType;
        const palMatch = (view?.palette || [])
          .flatMap(cat => cat.nodes || [])
          .find(pn => pn.node_type === savedId);
        const liveNode = ed.nodeId != null
          ? (view?.nodes || []).find(n => n.id === ed.nodeId)
          : null;
        const info = liveNode || palMatch;
        if (info) {
          ed.nodeType = info.node_type;
          ed.name = info.name || info.node_type;
          ed.family = info.family || ed.family;
          ed.effect = info.effect || ed.effect;
          ed.isFactoryOverride = Boolean(info.is_factory_override);
          ed.hasFactoryDefault = Boolean(info.has_factory_default);
          if (info.readme_md) ed.readmeText = info.readme_md;
          if (info.bundle_dir) ed.bundleDir = info.bundle_dir;
        }
        if (ed.isNew) {
          ed.isNew = false;
          this.activeCat = "yours";
          if (explicit) this.statusMsg = { err: false, text: `Saved ${ed.name} bundle → Yours!` };
        } else if (explicit) {
          this.statusMsg = { err: false, text: `Saved ${ed.name} (node.kdl + run.sh + .matrix_env.sh)` };
        }
      }
    } finally {
      ed.saving = false;
      this.notifyAll(cx);
    }
  }

  openFloatingEditorInExternalEditor(key, cx) {
    cx.spawn(async c => {
      await this.openFloatingEditorInExternalEditorAwait(key, c);
    });
  }

  async openFloatingEditorInExternalEditorAwait(key, cx) {
    const ed = this.floatingEditors.find(e => e.key === key);
    if (!ed || ed.closed) return false;
    try { if (ed.bashState) ed.bashText = ed.bashState.value(); } catch (_) {}
    try { if (ed.kdlState) ed.kdlText = ed.kdlState.value(); } catch (_) {}
    // Always materialize the live draft on disk (even if dirty or mid-syntax-error!)
    // so `$EDITOR` is always an instant escape hatch to edit `run.sh` + `node.kdl` in Neovim!
    const view = await this.dispatchCmdAwait({
      op: "materialize_node_bundle",
      node_type: ed.nodeType,
      kdl_source: ed.dirty || ed.isNew ? ed.kdlText : null,
      run_sh: ed.dirty || ed.isNew ? ed.bashText : null,
      readme_md: ed.isNew ? ed.readmeText : null,
    }, cx);
    const paths = view?.materialized_bundle;
    if (!paths || !paths.run_sh || !paths.node_kdl) {
      ed.error = "Failed to materialize node bundle on disk";
      this.notifyOverlayOnly(cx);
      return false;
    }
    ed.nodeType = paths.node_type || ed.nodeType;
    ed.bundleDir = paths.dir;
    ed.bundlePaths = paths;
    const originTab = this.openReq?.tab || "";
    let activeSpace = "";
    try {
      const spList = spaces();
      const act = Array.isArray(spList) ? spList.find(s => s.active) : null;
      if (act?.id) activeSpace = act.id;
    } catch (_) {}
    const sq = s => `'${String(s).replace(/'/g, "'\\''")}'`;
    // Base64URL of `{"action":"ui","reloadBundles":true}`
    const reloadPayload = "eyJhY3Rpb24iOiJ1aSIsInJlbG9hZEJ1bmRsZXMiOnRydWV9";
    const editorCmd = `\${VISUAL:-\${EDITOR:-nvim}}`;
    const returnCmd = originTab
      ? `herdr-app do tab.select --id ${sq(originTab)} >/dev/null 2>&1 || true; `
      : "";
    const restoreMatrixCmd =
      `herdr-app do layout.hide --id ram-terminals >/dev/null 2>&1 || true; ` +
      `herdr-app do layout.hide --id ram-comet-blocks >/dev/null 2>&1 || true; ` +
      `herdr-app do layout.show --id ram-matrix >/dev/null 2>&1 || true; ` +
      `herdr-app do layout.resize --id ram-matrix --weight 1 >/dev/null 2>&1 || true; ` +
      `herdr-app do matrix.focus >/dev/null 2>&1 || true; ` +
      `herdr-app do matrix.ipc:${reloadPayload} >/dev/null 2>&1 || true`;
    const shLine = `cd ${sq(paths.dir)} && ${editorCmd} -O ${sq(paths.run_sh)} ${sq(paths.node_kdl)}; ${returnCmd}${restoreMatrixCmd}`;
    try {
      const args = [
        "do", "tab.new",
        ...(activeSpace ? ["--space", activeSpace] : []),
        "--name", `edit ${ed.name}`,
        "--folder", paths.dir,
        "--argv", JSON.stringify(["exec", "sh", "-c", shLine]),
      ];
      const r = await exec("herdr-app", args, { timeout: 5000 });
      if (r?.code !== 0) {
        ed.error = `Could not launch $EDITOR: ${(r?.stderr || r?.stdout || "tab.new failed").trim()}`;
        this.notifyOverlayOnly(cx);
        return false;
      }
      // Explicitly reveal the Ghostty terminal slot for the new Neovim tab (works in both block & scratch modes!)
      try {
        run("layout.hide", { id: "ram-matrix" });
        run("layout.hide", { id: "ram-comet-blocks" });
        run("layout.show", { id: "ram-terminals" });
        run("layout.resize", { id: "ram-terminals", weight: 2 });
      } catch (_) {}
      ed.error = null;
      this.statusMsg = { err: false, text: `Opened ${ed.name} in $EDITOR — save (:w) to hot-reload live!` };
      this.notifyAll(cx);
      this.startBundleMtimePoll(ed, paths, cx);
      return true;
    } catch (err) {
      ed.error = `Could not launch $EDITOR: ${err?.message || err}`;
      this.notifyOverlayOnly(cx);
      return false;
    }
  }

  startBundleMtimePoll(ed, paths, cx) {
    if (!ed || !paths || this.editorPollRunning) return;
    this.editorPollRunning = true;
    cx.spawn(async c => {
      let lastStamp = "";
      let ticks = 0;
      try {
        while (this.alive && !ed.closed && ticks < 240) {
          ticks++;
          const st = await exec("stat", ["-c", "%Y:%s", paths.run_sh, paths.node_kdl], { timeout: 1000 });
          if (!this.alive || ed.closed) break;
          const stamp = String(st?.stdout || "").trim();
          if (stamp && lastStamp && stamp !== lastStamp) {
            // Debounce Neovim atomic save (~85ms) before hot-reloading!
            await c.sleep(85);
            if (!this.alive || ed.closed) break;
            await this.reloadOpenBundlesAwait(c);
          }
          if (stamp) lastStamp = stamp;
          await c.sleep(500);
        }
      } catch (_) {
      } finally {
        this.editorPollRunning = false;
      }
    });
  }

  async reloadOpenBundlesAwait(cx) {
    const view = await this.dispatchCmdAwait({ op: "reload_node_bundles" }, cx);
    if (!this.alive || !view) return;
    for (const ed of this.floatingEditors) {
      if (ed.closed || ed.isNew) continue;
      const liveNode = ed.nodeId != null
        ? (view.nodes || []).find(n => n.id === ed.nodeId)
        : null;
      const palMatch = (view.palette || [])
        .flatMap(cat => cat.nodes || [])
        .find(pn => pn.node_type === ed.nodeType);
      const info = liveNode || palMatch;
      if (!info) continue;
      let changed = false;
      if (typeof info.run_sh === "string" && info.run_sh !== ed.bashText) {
        ed.bashText = info.run_sh;
        this.rebuildFloatingEditorState(ed, "bash", cx);
        changed = true;
      }
      if (typeof info.kdl_source === "string" && info.kdl_source !== ed.kdlText) {
        ed.kdlText = info.kdl_source;
        this.rebuildFloatingEditorState(ed, "kdl", cx);
        changed = true;
      }
      if (typeof info.readme_md === "string") ed.readmeText = info.readme_md;
      ed.effect = info.effect || ed.effect;
      ed.isFactoryOverride = Boolean(info.is_factory_override);
      if (changed) {
        ed.dirty = false;
        ed.error = null;
      }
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

  toggleNodeBypass(nodeId, cx) {
    this.dispatchCmd({ op: "toggle_bypass", node_id: nodeId }, cx);
  }

  toggleNodeSolo(nodeId, cx) {
    this.dispatchCmd({ op: "set_solo", node_id: nodeId ?? null }, cx);
  }

  promotePreCord(nodeId, varName, cx) {
    this.dispatchCmd({ op: "promote_pre_cord", node_id: nodeId, var_name: varName }, cx);
  }

  diveSubGrid(nodeId, lane, cx) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "dive_subgrid", node_id: nodeId, lane: lane || null }, cx, () => {
      this.fitView();
    });
  }

  switchSubGridLane(lane, cx) {
    if (!lane) return;
    this.sel = { nodeIds: [], wireIds: [] };
    this.cancelActiveTextEdit(cx, true);
    this.dispatchCmd({ op: "switch_subgrid_lane", lane }, cx, () => {
      this.fitView();
    });
  }

  setSubGridIter(index, cx) {
    this.dispatchCmd({ op: "set_subgrid_iter", index: Math.max(0, Math.floor(Number(index) || 0)) }, cx);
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
      n => this.sel.nodeIds.includes(n.id) && n.node_type !== "probe"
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
    if (this.runHereConfirm) {
      return "Modifies files on disk · Click or press ^R again to confirm running in Matrix";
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

  runInMatrix(cx) {
    const hasMutating = this.graph?.solo_node_id == null && Boolean(this.graph?.guard_rail?.mutating_nodes?.length);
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
    cx.notify();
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
    cx.notify();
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
    if (!node || !Array.isArray(node.controls)) return null;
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
    const topChrome = 48 + (this.bashBarOpen ? 46 : 0) + (this.paletteOpen ? 200 : 0) + (this.graph?.subgrid ? 38 : 0);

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
      const node = target.node
        || (this.graph?.nodes || []).find(n => this.sel.nodeIds.includes(n.id))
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
    //   2) Otherwise spawn a fresh `cat` (`read-file`) node pre-filled with the path!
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
    const view = await this.dispatchCmdAwait({ op: "drop_node_on_canvas", node_type: "read-file", gx, gy }, cx);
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
    cx.notify();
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
    const left = this.inspectorOpen ? (this.inspectorWidth + 6) : 0;
    const top = 48
      + (this.bashBarOpen ? 46 : 0)
      + (this.paletteOpen ? 224 : 0)
      + (this.graph?.subgrid ? 38 : 0);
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
    cx.notify();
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
    cx.notify();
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
    cx.notify();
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
    cx.notify();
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
          gh: isLarge ? 13 : 24,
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

    // Bitwig multi-select group drag: if clicking a node already inside a multi-selection (without Shift),
    // preserve the whole selection so dragging moves the entire subgraph as a rigid unit!
    if (shift || !this.sel.nodeIds.includes(node.id)) {
      this.selectSingleNode(node.id, shift, cx);
      this.lastClickNodeId = node.id;
      this.lastClickAt = now;
    }
    const selIds = this.sel.nodeIds.includes(node.id) ? this.sel.nodeIds : [node.id];
    const allNodes = this.graph?.nodes || [];
    const draggedNodes = [];
    for (let i = 0; i < allNodes.length; i++) {
      const n = allNodes[i];
      if (selIds.includes(n.id)) {
        draggedNodes.push({
          id: n.id,
          origGx: n.gx,
          origGy: n.gy,
          gx: n.gx,
          gy: n.gy,
          gw: Math.max(14, n.gw || 16),
          gh: Math.max(8, n.gh || 9),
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
        gh: Math.max(8, node.gh || 9),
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
  }

  dropScopeQuick(cx) {
    const nodes = this.graph?.nodes || [];
    if (nodes.length > 0) {
      // Attach Scope directly onto the rightmost node with a stdout port!
      let target = null;
      for (let i = 0; i < nodes.length; i++) {
        const n = nodes[i];
        if (n.node_type !== "probe" && (n.ports_out || []).some(p => p.id === "out")) {
          if (!target || n.gx >= target.gx) target = n;
        }
      }
      if (target) {
        this.dispatchCmd({
          op: "drop_node_on_port",
          node_type: "probe",
          target_node: target.id,
          target_port: "out",
          target_side: "out",
          gx: target.gx + (target.gw || 16) + 4,
          gy: target.gy,
        }, cx, () => {
          this.fitView();
        });
        return;
      }
    }
    const c = screenToWorld((this.canvasSize.w || 960) / 2, (this.canvasSize.h || 520) / 2, this.camera);
    const gx = snapGridUnits((c.x - 11 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
    const gy = snapGridUnits((c.y - 6.5 * GRID_UNIT) / GRID_UNIT, this.camera.zoom);
    this.dispatchCmd({ op: "drop_node_on_canvas", node_type: "probe", gx, gy }, cx);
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
    cx?.notify?.();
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
      cx?.notify?.();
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
      const nextW = clamp(Math.round(d.origWidth + wdx), MIN_INSP_W, MAX_INSP_W);
      if (nextW !== this.inspectorWidth) {
        this.stageWinOrigin = {
          x: this.stageWinOrigin.x + (nextW - this.inspectorWidth),
          y: this.stageWinOrigin.y,
        };
        this.inspectorWidth = nextW;
        cx.notify();
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      }
      return;
    }

    if (d.kind === "float_ed_move") {
      const ed = this.floatingEditors.find(e => e.key === d.key);
      if (ed) {
        const sp = this.winToStage(wp);
        this.autoPanNearEdge(sp, cx);
        const wpt = screenToWorld(sp.x, sp.y, this.camera);
        ed.wx = Math.round(wpt.x - d.grabOffsetWx);
        ed.wy = Math.round(wpt.y - d.grabOffsetWy);
        this.notifyOverlayOnly(cx);
      }
      return;
    }

    if (d.kind === "float_ed_resize") {
      const ed = this.floatingEditors.find(e => e.key === d.key);
      if (ed) {
        const cw = Math.max(420, this.canvasSize.w || 960);
        const ch = Math.max(280, this.canvasSize.h || 520);
        const maxW = Math.max(1200, cw - 16);
        const maxH = Math.max(820, ch - 16);
        if (d.edge === "r" || d.edge === "br") {
          ed.w = clamp(Math.round(d.origW + wdx), 340, maxW);
        }
        if (d.edge === "b" || d.edge === "br") {
          ed.h = clamp(Math.round(d.origH + wdy), 220, maxH);
        }
        this.lastEditorSize = { w: ed.w, h: ed.h };
        this.notifyOverlayOnly(cx);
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
      const prev = d.scrollKey === "stdin" ? (this.stdinScroll || 0) : (this.liveOutScroll || 0);
      if (prev !== next) {
        if (d.scrollKey === "stdin") this.stdinScroll = next;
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
        const live = new Map();
        live.set(d.node.id, { gx: d.node.gx, gy: d.node.gy, gw: nextGw, gh: nextGh, role: "resize" });
        const pushMap = previewCollisionShifts(this.graph, [{ id: d.node.id, gx: d.node.gx, gy: d.node.gy, gw: nextGw, gh: nextGh }]);
        for (const [nid, sh] of pushMap.entries()) {
          live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
        }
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
        const pushMap = previewCollisionShifts(this.graph, [{ id: -1, gx: d.snapGx, gy: d.snapGy, gw: 18, gh: 10 }]);
        const live = new Map();
        for (const [nid, sh] of pushMap.entries()) {
          live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
        }
        d.livePositions = live.size > 0 ? live : null;
        const snapKey = `tb:${d.snapGx}:${d.snapGy}:${live.size}`;
        if (snapKey !== d.lastSnapKey) {
          d.lastSnapKey = snapKey;
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        }
      } else {
        d.snapGx = null;
        d.snapGy = null;
        if (d.livePositions) {
          d.livePositions = null;
          d.lastSnapKey = "";
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        }
      }
      this.notifyOverlayOnly(cx);
      return;
    }

    if (d.kind === "palette") {
      const sp = this.winToStage(wp);
      if (wdx * wdx + wdy * wdy >= 25) d.moved = true;
      d.sx = sp.x;
      d.sy = sp.y;
      if (d.moved && sp.y >= 0 && sp.x >= 0) {
        this.autoPanNearEdge(sp, cx);
        const gwU = d.paletteNode.default_gw || (d.paletteNode.node_type === "probe" ? 22 : d.paletteNode.mini_widget === "frame" || d.paletteNode.node_type === "script" ? 18 : 16);
        const ghU = d.paletteNode.default_gh || (d.paletteNode.node_type === "probe" ? 13 : d.paletteNode.mini_widget === "frame" || d.paletteNode.node_type === "script" ? 10 : 9);
        const suppressWire = Boolean(ev?.modifiers?.shift);
        const pIn = d.paletteNode.ports_in_info?.length ? d.paletteNode.ports_in_info : (d.paletteNode.ports_in || []);
        const pOut = d.paletteNode.ports_out_info?.length ? d.paletteNode.ports_out_info : (d.paletteNode.ports_out || []);

        // 1. Bitwig Module-on-Module Flush Docking (with 0.5-cell midpoint hysteresis!)
        d.dockTarget = findModuleDropTarget(this.graph, this.camera, sp.x, sp.y, {
          dragName: d.paletteNode.name,
          dragGw: gwU,
          dragGh: ghU,
          dragPortsIn: pIn,
          dragPortsOut: pOut,
          excludeNodeId: null,
          autoWire: !suppressWire,
          lastDockTargetId: d.lastDockTargetId || null,
          lastDockSide: d.lastDockSide || null,
        });
        d.lastDockTargetId = d.dockTarget?.targetNode?.id ?? null;
        d.lastDockSide = d.dockTarget?.side ?? null;

        const live = new Map();
        if (d.dockTarget) {
          const dt = d.dockTarget;
          d.snapGx = dt.targetGx;
          d.snapGy = dt.targetGy;
          d.highlight = null;
          d.wireTarget = null;
          const tn = dt.targetNode;
          const tw = Math.max(14, tn.gw || 16);
          const th = Math.max(8, tn.gh || 9);
          const anchors = dt.side === "left"
            ? [
                { id: -1, gx: dt.targetGx, gy: dt.targetGy, gw: gwU, gh: ghU },
                { id: tn.id, gx: clamp(dt.targetGx + gwU, -10000, 10000), gy: dt.targetGy, gw: tw, gh: th, node: tn },
              ]
            : [
                { id: tn.id, gx: tn.gx, gy: tn.gy, gw: tw, gh: th, node: tn },
                { id: -1, gx: dt.targetGx, gy: dt.targetGy, gw: gwU, gh: ghU },
              ];
          if (dt.side === "left") {
            live.set(tn.id, { gx: clamp(dt.targetGx + gwU, -10000, 10000), gy: dt.targetGy, role: "push" });
          }
          const pushMap = previewRightwardShifts(this.graph, anchors);
          for (const [nid, sh] of pushMap.entries()) {
            live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
          }
        } else {
          const wpt = screenToWorld(sp.x, sp.y, this.camera);
          d.snapGx = snapGridUnits((wpt.x - (gwU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
          d.snapGy = snapGridUnits((wpt.y - (ghU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
          d.highlight = findPortHighlightTarget(this.graph, this.camera, sp.x, sp.y, {
            wantSide: "either",
            sourceKindsIn: d.paletteNode.ports_in || [],
            sourceKindsOut: d.paletteNode.ports_out || [],
          });
          const canSplice = (d.paletteNode.ports_in || []).length > 0 && (d.paletteNode.ports_out || []).length > 0;
          d.wireTarget = !d.highlight && canSplice ? findWireInsertTarget(this.graph, this.camera, sp.x, sp.y, null) : null;
          const pushMap = !d.highlight && !d.wireTarget
            ? previewCollisionShifts(this.graph, [{ id: -1, gx: d.snapGx, gy: d.snapGy, gw: gwU, gh: ghU }])
            : new Map();
          for (const [nid, sh] of pushMap.entries()) {
            live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
          }
        }

        d.livePositions = live.size > 0 ? live : null;
        const dockKey = d.dockTarget ? `D:${d.dockTarget.targetNode.id}:${d.dockTarget.side}:${d.dockTarget.autoWire ? 1 : 0}` : "";
        const snapKey = `${d.snapGx}:${d.snapGy}:${dockKey}:${d.wireTarget?.wire?.id ?? ""}:${live.size}`;
        if (snapKey !== d.lastSnapKey) {
          d.lastSnapKey = snapKey;
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        }
      } else {
        d.snapGx = null;
        d.snapGy = null;
        d.dockTarget = null;
        d.highlight = null;
        d.wireTarget = null;
        if (d.livePositions) {
          d.livePositions = null;
          d.lastSnapKey = "";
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
      if (d.moved) {
        this.autoPanNearEdge(sp, cx);
        // Zoom-matched snapping: snap strictly onto the VISIBLE blueprint grid lines at the current zoom!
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
        d.snapGx = clamp(d.node.gx + d.dgx, -10000, 10000);
        d.snapGy = clamp(d.node.gy + d.dgy, -10000, 10000);
        for (let i = 0; i < d.draggedNodes.length; i++) {
          const dn = d.draggedNodes[i];
          dn.gx = clamp(dn.origGx + d.dgx, -10000, 10000);
          dn.gy = clamp(dn.origGy + d.dgy, -10000, 10000);
        }

        // Only auto-dock / auto-splice / port-highlight when dragging an UNCONNECTED single node!
        const single = d.draggedNodes.length === 1;
        const isUnwired = single && !(this.graph?.wires || []).some(
          w => w.from_node === d.node.id || w.to_node === d.node.id
        );
        const suppressWire = Boolean(ev?.modifiers?.shift);
        const nodeGw = Math.max(14, d.node.gw || 16);
        const nodeGh = Math.max(8, d.node.gh || 9);

        d.dockTarget = isUnwired
          ? findModuleDropTarget(this.graph, this.camera, sp.x, sp.y, {
              dragName: d.node.name,
              dragGw: nodeGw,
              dragGh: nodeGh,
              dragPortsIn: d.node.ports_in || [],
              dragPortsOut: d.node.ports_out || [],
              excludeNodeId: d.node.id,
              autoWire: !suppressWire,
              lastDockTargetId: d.lastDockTargetId || null,
              lastDockSide: d.lastDockSide || null,
            })
          : null;
        d.lastDockTargetId = d.dockTarget?.targetNode?.id ?? null;
        d.lastDockSide = d.dockTarget?.side ?? null;

        const live = new Map();
        if (d.dockTarget) {
          const dt = d.dockTarget;
          d.snapGx = dt.targetGx;
          d.snapGy = dt.targetGy;
          d.dgx = d.snapGx - d.node.gx;
          d.dgy = d.snapGy - d.node.gy;
          d.draggedNodes[0].gx = d.snapGx;
          d.draggedNodes[0].gy = d.snapGy;
          d.highlight = null;
          d.wireTarget = null;
          live.set(d.node.id, { gx: d.snapGx, gy: d.snapGy, role: "drag" });
          const tn = dt.targetNode;
          const tw = Math.max(14, tn.gw || 16);
          const th = Math.max(8, tn.gh || 9);
          const anchors = dt.side === "left"
            ? [
                { id: d.node.id, gx: dt.targetGx, gy: dt.targetGy, gw: nodeGw, gh: nodeGh },
                { id: tn.id, gx: clamp(dt.targetGx + nodeGw, -10000, 10000), gy: dt.targetGy, gw: tw, gh: th, node: tn },
              ]
            : [
                { id: tn.id, gx: tn.gx, gy: tn.gy, gw: tw, gh: th, node: tn },
                { id: d.node.id, gx: dt.targetGx, gy: dt.targetGy, gw: nodeGw, gh: nodeGh },
              ];
          if (dt.side === "left") {
            live.set(tn.id, { gx: clamp(dt.targetGx + nodeGw, -10000, 10000), gy: dt.targetGy, role: "push" });
          }
          const pushMap = previewRightwardShifts(this.graph, anchors);
          for (const [nid, sh] of pushMap.entries()) {
            live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
          }
        } else {
          d.highlight = isUnwired
            ? findPortHighlightTarget(this.graph, this.camera, sp.x, sp.y, {
                wantSide: "either",
                sourceKindsIn: (d.node.ports_in || []).map(p => p.kind),
                sourceKindsOut: (d.node.ports_out || []).map(p => p.kind),
                excludeNodeId: d.node.id,
              })
            : null;
          const canSplice = isUnwired && (d.node.ports_in || []).length > 0 && (d.node.ports_out || []).length > 0;
          d.wireTarget = !d.highlight && canSplice ? findWireInsertTarget(this.graph, this.camera, sp.x, sp.y, d.node.id) : null;

          // Live Bitwig grid-quantized positions + live auto-push neighbor slides + live flexing wires!
          const pushMap = !d.highlight && !d.wireTarget
            ? previewCollisionShifts(this.graph, d.draggedNodes)
            : new Map();
          for (let i = 0; i < d.draggedNodes.length; i++) {
            const dn = d.draggedNodes[i];
            live.set(dn.id, { gx: dn.gx, gy: dn.gy, role: "drag" });
          }
          for (const [nid, sh] of pushMap.entries()) {
            live.set(nid, { gx: sh.gx, gy: sh.gy, role: "push" });
          }
        }
        d.livePositions = live;

        const dockKey = d.dockTarget ? `D:${d.dockTarget.targetNode.id}:${d.dockTarget.side}:${d.dockTarget.autoWire ? 1 : 0}` : "";
        const snapKey = `${d.dgx}:${d.dgy}:${dockKey}:${d.wireTarget?.wire?.id ?? ""}:${d.highlight ? `${d.highlight.node.id}:${d.highlight.port.id}` : ""}`;
        if (snapKey !== d.lastSnapKey) {
          d.lastSnapKey = snapKey;
          try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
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

  onStageWindowUp(_ev, cx) {
    const d = this.drag;
    if (!d) return;
    // Optimistically apply final dragged/pushed positions BEFORE clearing `this.drag`
    // so nodes & wires NEVER flash back to their old position while `matrix-core` saves!
    if ((d.kind === "node" || d.kind === "resize_node" || (d.kind === "palette" && d.dockTarget)) && d.moved && d.livePositions && this.graph?.nodes) {
      for (let i = 0; i < this.graph.nodes.length; i++) {
        const gn = this.graph.nodes[i];
        const lp = d.livePositions.get(gn.id);
        if (lp) {
          gn.gx = lp.gx;
          gn.gy = lp.gy;
          if (lp.gw != null) gn.gw = lp.gw;
          if (lp.gh != null) gn.gh = lp.gh;
        }
      }
    }
    this.drag = null;
    if (d.kind === "scroll_tap" || d.kind === "scroll_insp_out" || d.kind === "scroll_pinned_wire") {
      this.hoveredScrollbar = null;
    }
    this.notifyOverlayOnly(cx);
    cx.notify();
    if (d.kind === "wire" || d.kind === "unplug" || d.kind === "knife" || d.kind === "node" || d.kind === "resize_node" || d.kind === "scroll_tap" || d.livePositions || d.wireTarget) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    if (d.kind === "scroll_insp_out") {
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }

    if (d.kind === "float_ed_move" || d.kind === "float_ed_resize") {
      const ed = this.floatingEditors.find(e => e.key === d.key);
      if (ed) this.rememberEditorPref(ed);
      this.notifyOverlayOnly(cx);
      return;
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
      if (d.moved && d.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: null,
          node_type: d.paletteNode.node_type,
          target_node: d.dockTarget.targetNode.id,
          side: d.dockTarget.side,
          auto_wire: Boolean(d.dockTarget.autoWire),
        }, cx);
      } else if (d.moved && d.highlight) {
        this.dispatchCmd({
          op: "drop_node_on_port",
          node_type: d.paletteNode.node_type,
          target_node: d.highlight.node.id,
          target_port: d.highlight.port.id,
          target_side: d.highlight.side,
          gx: d.snapGx ?? null,
          gy: d.snapGy ?? null,
        }, cx);
      } else if (d.moved && d.wireTarget) {
        this.dispatchCmd({
          op: "insert_node_on_wire",
          node_type: d.paletteNode.node_type,
          wire_id: d.wireTarget.wire.id,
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
      if (d.draggedNodes && d.draggedNodes.length > 1) {
        if (d.dgx !== 0 || d.dgy !== 0) {
          this.dispatchCmd({
            op: "move_nodes",
            moves: d.draggedNodes.map(dn => [dn.id, dn.gx, dn.gy]),
          }, cx);
        }
        return;
      }
      if (d.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: d.node.id,
          node_type: null,
          target_node: d.dockTarget.targetNode.id,
          side: d.dockTarget.side,
          auto_wire: Boolean(d.dockTarget.autoWire),
        }, cx);
      } else if (d.highlight) {
        this.dispatchCmd({
          op: "move_node_onto_port",
          node_id: d.node.id,
          target_node: d.highlight.node.id,
          target_port: d.highlight.port.id,
          target_side: d.highlight.side,
          gx: d.snapGx ?? null,
          gy: d.snapGy ?? null,
        }, cx);
      } else if (d.wireTarget) {
        this.dispatchCmd({
          op: "move_node_onto_wire",
          node_id: d.node.id,
          wire_id: d.wireTarget.wire.id,
          gx: d.snapGx ?? null,
          gy: d.snapGy ?? null,
        }, cx);
      } else if (d.snapGx != null && d.snapGy != null && (d.dgx !== 0 || d.dgy !== 0)) {
        this.dispatchCmd({ op: "move_node", node_id: d.node.id, gx: d.snapGx, gy: d.snapGy }, cx);
      }
      return;
    }

    if (d.kind === "wire") {
      if (d.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: d.node.id,
          node_type: null,
          target_node: d.dockTarget.targetNode.id,
          side: d.dockTarget.side,
          auto_wire: Boolean(d.dockTarget.autoWire),
        }, cx);
      } else if (d.highlight) {
        const from_node = d.fromSide === "out" ? d.fromNodeId : d.highlight.node.id;
        const from_port = d.fromSide === "out" ? d.fromPortId : d.highlight.port.id;
        const to_node = d.fromSide === "out" ? d.highlight.node.id : d.fromNodeId;
        const to_port = d.fromSide === "out" ? d.highlight.port.id : d.fromPortId;
        this.dispatchCmd({ op: "connect", from_node, from_port, to_node, to_port }, cx);
      } else if (Math.hypot(d.sx - d.originX, d.sy - d.originY) >= 28) {
        // Bitwig gesture: releasing a dragged wire in empty space opens Quick-Add & auto-wires!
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
      if (d.dockTarget) {
        this.dispatchCmd({
          op: "dock_module",
          node_id: d.node.id,
          node_type: null,
          target_node: d.dockTarget.targetNode.id,
          side: d.dockTarget.side,
          auto_wire: Boolean(d.dockTarget.autoWire),
        }, cx);
      } else if (d.highlight) {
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
    const needCanvas =
      this.drag.kind === "unplug" ||
      this.drag.kind === "pan" ||
      this.drag.kind === "wire" ||
      this.drag.kind === "knife" ||
      this.drag.kind === "node" ||
      Boolean(this.drag.livePositions) ||
      Boolean(this.drag.wireTarget);
    this.drag = null;
    this.notifyOverlayOnly(cx);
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
      family: "yours",
      project_only: false,
    }, cx);
  }

  resetFactoryNode(nodeType, cx) {
    this.dispatchCmd({ op: "reset_factory_node", node_type: nodeType }, cx, view => {
      if (!view?.problems?.length) {
        this.statusMsg = { err: false, text: `Factory reset restored ${nodeType} bundle` };
        for (const ed of this.floatingEditors) {
          if (ed.nodeType === nodeType) {
            const liveNode = ed.nodeId != null
              ? (view.nodes || []).find(n => n.id === ed.nodeId)
              : null;
            const palMatch = (view.palette || [])
              .flatMap(cat => cat.nodes || [])
              .find(pn => pn.node_type === nodeType);
            const info = liveNode || palMatch;
            if (info) {
              ed.bashText = info.run_sh || ed.bashText;
              ed.kdlText = info.kdl_source || ed.kdlText;
              ed.readmeText = info.readme_md || ed.readmeText;
              ed.isFactoryOverride = false;
              ed.dirty = false;
              ed.error = null;
              this.rebuildFloatingEditorState(ed, "both", cx);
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

    if (this.hasFocusedFloatingEditor()) {
      const top = this.topFloatingEditor();
      if (key === "escape" && top) {
        this.closeFloatingEditor(top.key, cx);
      } else if (ctrl && key === "s" && top) {
        this.saveFloatingEditor(top.key, cx, true);
      } else if (mod.alt && key === "z" && top) {
        this.toggleFloatingEditorWrap(top.key, cx);
      }
      return;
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
        if (node && node.node_type !== "start" && node.node_type !== "out") {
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
        this.paletteOpen = !this.paletteOpen;
        this.notifyAll(cx);
        return;
      }
      if (key === "i") {
        this.inspectorOpen = !this.inspectorOpen;
        this.notifyAll(cx);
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
          if (target && target.node_type !== "start") {
            this.toggleNodeSolo(target.id, cx);
            return;
          }
        }
        if (this.graph?.solo_node_id != null) {
          this.toggleNodeSolo(null, cx);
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

    const lr = g?.last_run || null;
    const curDataRev = g?.data_rev ?? g?.rev ?? 0;
    const lrFresh = Boolean(lr && (lr.data_rev || lr.rev || 0) >= curDataRev);
    const runOk = lrFresh ? lr.exit_code === 0 : null;
    const runCol = this.runHereConfirm
      ? ORANGE
      : runOk === true
        ? GREEN
        : runOk === false
          ? RED
          : CYAN;
    const runDotCol = this.runHereConfirm
      ? ORANGE
      : runOk === true
        ? GREEN
        : runOk === false
          ? RED
          : null;

    const header = h_flex()
      .id("mx-header")
      .w_full()
      .h(44)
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
              this.paletteOpen = !this.paletteOpen;
              this.notifyAll(cx);
            })
          )
          .child(
            iconToggleBtn("mx-btn-bash", ICON_BASH, this.bashBarOpen, "Toggle Bash input bar", "a", (_e, cx) => {
              this.bashBarOpen = !this.bashBarOpen;
              if (this.bashBarOpen) {
                this.beginTextEdit({ kind: "bash", value: this.graph?.bash || "", multiLine: false }, cx);
              } else {
                this.notifyAll(cx);
              }
            })
          )
          .child(
            iconToggleBtn("mx-btn-insp", ICON_INSPECTOR, this.inspectorOpen, "Toggle Inspector panel", "i", (_e, cx) => {
              this.inspectorOpen = !this.inspectorOpen;
              this.notifyAll(cx);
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
        // CENTER ZONE: Transport Run button (always dead center!)
        h_flex()
          .id("mx-btn-run-here")
          .flex_none()
          .h(28)
          .items_center()
          .gap(6)
          .px(14)
          .rounded(6)
          .bg(alpha(runCol, runOk === false ? 0.26 : 0.18))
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
          .child(svg(ICON_PLAY).size(11).text_color(runCol))
          .child(this.runHereConfirm ? "Confirm" : "Run")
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
      .h(46)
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
      .w(6)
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

      const rightControls = h_flex().flex_none().items_center().gap(6);
      if (Array.isArray(sg.available_lanes) && sg.available_lanes.length > 1) {
        const laneGroup = h_flex().flex_none().items_center().gap(4);
        for (let i = 0; i < sg.available_lanes.length; i++) {
          const ln = sg.available_lanes[i];
          const active = sg.lane === ln;
          const taken = sg.taken_lane === ln;
          const lnCol = ln === "then" ? GREEN : AMBER;
          laneGroup.child(
            div()
              .id(`mx-sg-lane-${ln}`)
              .flex_none()
              .px(9)
              .py(3.5)
              .rounded(5)
              .bg(active ? alpha(lnCol, 0.24) : INPUT_BG)
              .border(1)
              .border_color(active ? lnCol : taken ? alpha(lnCol, 0.55) : BORDER)
              .text_size(11.5)
              .font_weight(active ? 700 : 600)
              .text_color(active ? WHITE : taken ? lnCol : MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                if (!active) this.switchSubGridLane(ln, cx);
              })
              .child(taken ? `● ${ln.toUpperCase()}` : ln.toUpperCase())
          );
        }
        rightControls.child(laneGroup);
      }

      if (sg.iter_var) {
        const items = Array.isArray(sg.iter_items) ? sg.iter_items : [];
        if (items.length > 0) {
          const idx = clamp(sg.iter_index || 0, 0, items.length - 1);
          const curVal = items[idx] ?? "";
          rightControls.child(
            h_flex()
              .id("mx-sg-scrubber")
              .flex_none()
              .items_center()
              .gap(4)
              .px(6)
              .py(2.5)
              .rounded(5)
              .bg(INPUT_BG)
              .border(1)
              .border_color(alpha(CYAN, 0.6))
              .child(
                div()
                  .id("mx-sg-iter-prev")
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(idx > 0 ? alpha(CYAN, 0.16) : "#00000000")
                  .text_size(11.5)
                  .font_weight(700)
                  .text_color(idx > 0 ? CYAN : DIM)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    if (idx > 0) this.setSubGridIter(idx - 1, cx);
                  })
                  .child("◀")
              )
              .child(
                div()
                  .px(4)
                  .text_size(11.5)
                  .font_weight(700)
                  .text_color(AMBER)
                  .child(safeText(`$${sg.iter_var}`))
              )
              .child(div().text_size(11.5).text_color(DIM).child("="))
              .child(
                div()
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(alpha(CYAN, 0.12))
                  .text_size(11.5)
                  .font_weight(600)
                  .text_color(WHITE)
                  .child(safeText(`"${truncate(curVal, 22)}"`))
              )
              .child(
                div()
                  .px(4)
                  .text_size(11)
                  .text_color(MUTED)
                  .child(`(${idx + 1} / ${items.length})`)
              )
              .child(
                div()
                  .id("mx-sg-iter-next")
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(idx + 1 < items.length ? alpha(CYAN, 0.16) : "#00000000")
                  .text_size(11.5)
                  .font_weight(700)
                  .text_color(idx + 1 < items.length ? CYAN : DIM)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    if (idx + 1 < items.length) this.setSubGridIter(idx + 1, cx);
                  })
                  .child("▶")
              )
          );
        } else {
          rightControls.child(
            div()
              .px(8)
              .py(3)
              .rounded(4)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER_SUBTLE)
              .text_size(11.5)
              .text_color(DIM)
              .child(safeText(`$${sg.iter_var} · no sample items in cwd`))
          );
        }
      } else if (sg.node_type === "func-def") {
        rightControls.child(
          div()
            .px(8)
            .py(3)
            .rounded(4)
            .bg(alpha(VIOLET, 0.16))
            .border(1)
            .border_color(alpha(VIOLET, 0.45))
            .text_size(11.5)
            .font_weight(600)
            .text_color(VIOLET)
            .child(safeText(`fn body · folds into ${sg.label}`))
        );
      }

      subgridBar = h_flex()
        .id("mx-subgrid-bar")
        .w_full()
        .h(38)
        .flex_none()
        .px(10)
        .gap(8)
        .items_center()
        .justify_between()
        .bg("#130f22")
        .border_b(1)
        .border_color(alpha(VIOLET, 0.55))
        .child(crumbsRow)
        .child(rightControls);
    }

    let root = v_flex()
      .id("matrix-root")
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
        if (this.closeModal) {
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
          const top = this.topFloatingEditor();
          if (top) this.closeFloatingEditor(top.key, cx);
        } else if (this.textEdit) {
          this.cancelActiveTextEdit(cx);
        } else if (this.graph?.subgrid) {
          this.exitSubGrid(null, cx);
        } else {
          this.requestClose(cx);
        }
      })
      .on_action("matrix.save_edit", (_e, cx) => {
        if (this.hasActiveFloatingEditor()) {
          const top = this.topFloatingEditor();
          if (top) this.saveFloatingEditor(top.key, cx, true);
        } else if (this.textEdit) {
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
        } else if (this.hasFocusedFloatingEditor()) {
          const top = this.topFloatingEditor();
          if (top) this.saveFloatingEditor(top.key, cx, true);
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
        this.paletteOpen = !this.paletteOpen;
        this.notifyAll(cx);
      })
      .on_key_down((ev, cx) => this.onKeyDown(ev, cx))
      .child(header)
      .when(this.bashBarOpen, el => el.child(bashBar))
      .when(this.paletteOpen, el =>
        el.child(div().w_full().h(184).flex_none().child(this.palette))
      )
      .when(Boolean(subgridBar), el => el.child(subgridBar))
      .child(workspace);

    // Always attach lightweight window drag listeners at `matrix-root` (0 idle work when `!this.drag`)
    // so drags initiated from ANY child view (Palette, Inspector, Canvas, Splitter) NEVER lose capture,
    // AND Herdr Files drags (`ram.files.drag`) drop cleanly onto `cat` nodes, Inspector, or Canvas!
    root = root
      .on_mouse_move((ev, _cx) => {
        this.recordRootOrigin(ev);
      })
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
      });

    if (this.drag) {
      const dk = this.drag.kind;
      if (dk === "resize_inspector") root = root.cursor_col_resize();
      else if (dk === "resize_node") root = root.cursor_nwse_resize();
      else if (dk === "float_ed_resize" || dk === "pwire_resize") {
        root = this.drag.edge === "r" ? root.cursor_col_resize() : this.drag.edge === "b" ? root.cursor_ns_resize() : root.cursor_nwse_resize();
      }
      else if (dk === "scrub_stepper") root = root.cursor_ns_resize();
      else if (dk === "scroll_tap" || dk === "scroll_insp_out") root = root.cursor_grabbing();
      else if (dk === "wire" || dk === "unplug") {
        root = this.drag.invalidTarget ? root.cursor_not_allowed() : root.cursor_crosshair();
      } else if (dk === "pan" || dk === "node" || dk === "palette" || dk === "term_block" || dk === "minimap" || dk === "float_ed_move" || dk === "pwire_move") {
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
