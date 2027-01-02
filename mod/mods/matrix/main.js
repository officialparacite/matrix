// Root Matrix view — Option 2: UI-agnostic semantic Rust engine (`matrix-core`)
// + 4-view zero-leak local 60 FPS GPUI painter.
//   - Strict FIFO command queue (zero concurrent session-write races!)
//   - Exact Bitwig Grid scroll/zoom/pan model + OS grab/grabbing hand cursor
//   - Interactive viewport minimap, resizable inspector splitter, wire-only marquee,
//     and centered modal confirmation dialog for deleting custom nodes.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { shared, setShared, exec, nextCommand, checking, spaces, window } from "herdr";
import {
  BG, HEADER_BG, PANEL_BG, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, RED, VIOLET,
  ICON_MATRIX, ICON_MODS, ICON_BASH, ICON_INSPECTOR, ICON_CLOSE, ICON_PLAY, ICON_STEP, ICON_RESET, ICON_STOP, ICON_LOCK, ICON_UNLOCK,
  HEADER_H, BASH_BAR_H, PALETTE_H, SUBGRID_BAR_H, SPLITTER_W, GRID_UNIT,
  MATRIX_OPEN_KEY, MATRIX_DONE_KEY, MATRIX_BAR_KEY,
  FILES_DRAG_KEY, HINT_KEY, KB_TOOK_KEY,
  KEY_CONTEXT, KEY_CONTEXT_EDIT, KEYS_BOUND_KEY, BINDINGS,
  uiZoom, matrixBin, alpha, clamp, gridSpecForZoom, nodeGridUnits, safeText, truncate,
} from "./theme.js";
import { rpcMethods } from "./rpc.js";
import { ipcMethods } from "./ipc.js";
import { nvimEditorMethods } from "./nvim-editors.js";
import { runPtyMethods } from "./run-pty.js";
import { pinnedWireMethods } from "./pinned-wires.js";
import { dragControllerMethods } from "./drag-controller.js";
import { textEditMethods } from "./text-edit.js";
import { PaletteView } from "./palette.js";
import { CanvasView } from "./canvas.js";
import { OverlayView, renderRootModals } from "./overlay.js";
import { PinnedWiresView } from "./pinned-wire-monitor.js";
import { InspectorView } from "./inspector.js";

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
    this.windowSize = { w: 1280, h: 720 };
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
    this.nvimLaunchGen = 0;
    this.runPty = null;
    this.runPtyLaunching = false;
    this.runPtyLaunchGen = 0;
    this.expandedSections = new Set();
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.pathSuggestGen = 0;
    this.tapOpts = {};
    this.inspOutWrap = false;
    this.inspOutCopiedAt = {};
    this.altDown = false;
    this.shiftDown = false;
    this.panReady = false;
    this.lastDragHintKey = "";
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
    this.flagHintGen = 0;
    this.flagHintCache = new Map();
    this._childCleanups = [];
    this._copyFlashTokens = new Map();
    this._lastObservedTab = "";
    this._lastOpenSig = "";
    this._pollTick = 0;
    this._closing = false;
    this._drainingChromeReq = false;

    // `init(_p, cx)` receives MatrixView's own AsyncContext directly (no 0ms timer race!).
    this.rootCx = cx || null;
    this._pollTimer = null;

    // 5 retained nested child views (always wrapped in sized div()s!)
    // PinnedWiresView is isolated from OverlayView so 60 FPS drags NEVER rebuild pinned wire rows!
    this.palette = cx.new(PaletteView, { host: this });
    this.canvas = cx.new(CanvasView, { host: this });
    this.pinnedWiresView = cx.new(PinnedWiresView, { host: this });
    this.overlay = cx.new(OverlayView, { host: this });
    this.inspector = cx.new(InspectorView, { host: this });

    if (!checking()) {
      this.startCommandLoop(cx);
      this.syncFromOpenShared(cx);
      this._lastObservedTab = this.activeHerdrTabId();
      this._pollTimer = cx.timer.every(120, c => {
        if (!this.alive) return;
        const mOpen = shared(MATRIX_OPEN_KEY);
        const openNow = Boolean(mOpen);
        const hasEd = this.hasActiveFloatingEditor();
        const hasPty = Boolean(this.runPty && !this.runPty.closed);
        const creq = shared("matrix.chrome.req");
        // Short-circuit completely when Matrix is hidden/closed and no editors/PTY/chrome requests are active!
        if (!openNow && !hasEd && !hasPty && !creq) {
          if (this._matrixBarActive || shared(MATRIX_BAR_KEY)) {
            this._matrixBarActive = false;
            try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
          }
          return;
        }
        // Skip idle work when Herdr window is hidden/minimized and no active editors/PTY/requests need maintenance
        let winVisible = true;
        try { winVisible = window()?.visible !== false; } catch (_) {}
        if (!winVisible && !hasEd && !hasPty && !creq) return;

        this.syncHintBar();
        const vs = Number(shared("matrix.vis.sync") || 0);
        const curTab = this.activeHerdrTabId();
        const tabChanged = curTab !== this._lastObservedTab;
        if (tabChanged) this._lastObservedTab = curTab;
        const openSig = mOpen && typeof mOpen === "object" ? `${mOpen.tab || ""}:${mOpen.at || 0}` : "";
        const openChanged = openSig !== this._lastOpenSig;
        if (openChanged) this._lastOpenSig = openSig;
        this._pollTick = (this._pollTick + 1) % 6;
        if (vs !== (this._lastVisSync || 0) || ((tabChanged || openChanged || this._pollTick === 0) && (hasEd || hasPty))) {
          this._lastVisSync = vs;
          this.syncNvimTabVisibility(c);
          this.syncRunPtyTabVisibility(c);
        }
        if (creq && !this._drainingChromeReq) {
          const now = Date.now();
          const batch = Array.isArray(creq)
            ? creq.filter(x => x && x.payload && (now - Number(x.at || 0)) < 15000)
            : (typeof creq === "object" && creq.payload && (now - Number(creq.at || 0)) < 15000 ? [creq] : []);
          try { setShared("matrix.chrome.req", null); } catch (_) {}
          if (batch.length > 0) {
            this._drainingChromeReq = true;
            c.spawn(async c2 => {
              try {
                for (let i = 0; i < batch.length && this.alive; i++) {
                  await this.handleIpc(JSON.stringify(batch[i].payload), c2);
                }
              } finally {
                this._drainingChromeReq = false;
              }
            });
          }
        }
      });
    }
  }

  registerChildCleanup(fn) {
    if (typeof fn === "function" && Array.isArray(this._childCleanups)) {
      this._childCleanups.push(fn);
    }
  }

  close() {
    this.alive = false;
    try { this._pollTimer?.cancel?.(); } catch (_) {}
    this._pollTimer = null;
    this.clearGlobalHints();
    try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
    try { setShared("matrix.chrome.req", null); } catch (_) {}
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
    for (let i = 0; i < (this.cmdQueue || []).length; i++) {
      try { this.cmdQueue[i]?.resolve?.(null); } catch (_) {}
    }
    this.cmdQueue = [];
    try { this._copyFlashTokens?.clear?.(); } catch (_) {}
    this._copyFlashTokens = null;
    try { this.flagHintCache?.clear?.(); } catch (_) {}
    this.flagHintCache = null;
    this.flagHints = null;
    this.showFlagHints = false;
    for (let i = 0; i < (this._childCleanups || []).length; i++) {
      try { this._childCleanups[i](); } catch (_) {}
    }
    this._childCleanups = [];
    try { this.palette?.release?.(); } catch (_) {}
    try { this.canvas?.release?.(); } catch (_) {}
    try { this.pinnedWiresView?.release?.(); } catch (_) {}
    try { this.overlay?.release?.(); } catch (_) {}
    try { this.inspector?.release?.(); } catch (_) {}
    this.palette = null;
    this.canvas = null;
    this.pinnedWiresView = null;
    this.overlay = null;
    this.inspector = null;
  }

  // ---- Shared Matrix-wide host helpers (kept off nvim-editors mixin) --------

  hasWorldOverlays() {
    return (this.pinnedWires?.size > 0) || Boolean(this.textEdit?.inline);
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

  activePinnedWireSearch() {
    if (!this.pinnedWires) return null;
    for (const [wid, st] of this.pinnedWires.entries()) {
      if (st?.searchFocused && !this.isPinnedWireOffscreen?.(st)) return { wid, st };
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

  activeHerdrTabId() {
    try {
      const sp = (spaces() || []).find(s => s.active);
      const tb = (sp?.tabs || []).find(t => t.active);
      return tb?.id ? String(tb.id) : "";
    } catch (_) {
      return "";
    }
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

  setLiveOutTab(tab, cx) {
    this.liveOutTab = tab;
    this.liveOutScroll = 0;
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
  }

  setInspectorScroll(scrollKey, val, cx) {
    if (scrollKey === "stdin") this.stdinScroll = val;
    else if (scrollKey === "stderr") this.stderrScroll = val;
    else this.liveOutScroll = val;
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
  }

  toggleInspOutWrap(cx) {
    this.inspOutWrap = !this.inspOutWrap;
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
  }

  setInspOutCopiedAt(stamp, scrollKey = "live") {
    if (!this.inspOutCopiedAt || typeof this.inspOutCopiedAt !== "object") {
      this.inspOutCopiedAt = {};
    }
    if (stamp) this.inspOutCopiedAt[scrollKey] = stamp;
    else delete this.inspOutCopiedAt[scrollKey];
  }

  setHoveredScrollbar(sbKey, entering, cx) {
    const next = entering ? sbKey : (this.hoveredScrollbar === sbKey ? null : this.hoveredScrollbar);
    if (next !== this.hoveredScrollbar) {
      this.hoveredScrollbar = next;
      cx?.notify?.();
    }
  }

  setPaletteScrollX(nextX, cx = null) {
    if (this.paletteScrollX !== nextX) {
      this.paletteScrollX = nextX;
      if (cx) {
        try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      }
    }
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
          this.syncRunPtyTabVisibility(c);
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
    let wasFocused = false;
    try { wasFocused = Boolean(this.handle?.is_focused?.()); } catch (_) {}
    if (!wasFocused) {
      try { this.handle?.focus?.(); } catch (_) {}
      try { setShared(KB_TOOK_KEY, { at: Date.now(), n: "matrixN" }); } catch (_) {}
    }
    this.publishHintBar();
    cx?.notify?.();
  }

  publishHintBar() {
    if (checking()) return;
    if (this._matrixBarActive && shared(MATRIX_BAR_KEY)) return;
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
    this._matrixBarActive = true;
    try { setShared(MATRIX_BAR_KEY, bar); } catch (_) {}
  }

  syncHintBar() {
    if (!this.alive || checking()) return;
    const sideHasFocus = Boolean(shared("ram.files.bar") || shared("ram.rift.bar"));
    const focusedNow = Boolean(
      this.openReq && !sideHasFocus && (
        this.handle?.is_focused?.()
        || this.isTextEditing()
        || this.hasVisibleFloatingEditor()
      )
    );
    if (focusedNow) {
      if (!this._matrixBarActive || !shared(MATRIX_BAR_KEY)) this.publishHintBar();
    } else if (this._matrixBarActive || shared(MATRIX_BAR_KEY)) {
      this._matrixBarActive = false;
      try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
    }
  }

  notifyRoot(cx = null) {
    if (!this.alive) return;
    if (this.rootCx) {
      try { this.rootCx.notify(); } catch (_) {}
    }
    try { if (cx && cx !== this.rootCx) cx.notify(); } catch (_) {}
  }

  notifyAll(cx) {
    if (!this.alive) return;
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.pinnedWiresView) cx.notify(this.pinnedWiresView); } catch (_) {}
    try { if (this.overlay) cx.notify(this.overlay); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    this.notifyRoot(cx);
  }

  notifyOverlayOnly(cx) {
    if (!this.alive || !this.overlay) return;
    try { cx.notify(this.overlay); } catch (_) {}
  }

  notifyPinnedWiresOnly(cx) {
    if (!this.alive || !this.pinnedWiresView) return;
    try { cx.notify(this.pinnedWiresView); } catch (_) {}
  }

  notifyWorldOverlays(cx) {
    if (!this.alive) return;
    if (this.pinnedWires?.size > 0) {
      this.blurOffscreenPinnedWireSearches?.(cx);
      if (this.pinnedWiresView) {
        try { cx.notify(this.pinnedWiresView); } catch (_) {}
      }
    }
    if (this.textEdit?.inline && this.overlay) {
      try { cx.notify(this.overlay); } catch (_) {}
    }
  }

  handleAction(actionName, cx) {
    if (actionName === "matrix.escape") {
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
      } else if (this.textEdit) {
        this.cancelActiveTextEdit(cx);
      } else if (this.hasVisibleFloatingEditor()) {
        // Route through dirty-aware close rather than silently force-killing `:qa!`!
        cx.spawn(async c => {
          const topEd = this.resolveNvimEditor(null);
          if (topEd && !topEd.hiddenByTab) await this.requestCloseNvimEditorAwait(c, topEd.editorId);
        });
      } else if (this.graph?.subgrid) {
        this.exitSubGrid(null, cx);
      } else {
        this.requestClose(cx);
      }
      return true;
    }
    if (actionName === "matrix.save_edit") {
      if (this.textEdit) this.commitActiveTextEdit(cx);
      return true;
    }
    if (actionName === "matrix.run") {
      if (this.catEdit || this.activePinnedWireSearch()) return true;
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
      return true;
    }
    if (actionName === "matrix.run_here") {
      if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd) {
        this.runInMatrix(cx);
      }
      return true;
    }
    if (actionName === "matrix.undo") {
      if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd && this.graph?.can_undo) {
        this.dispatchCmd({ op: "undo" }, cx);
      }
      return true;
    }
    if (actionName === "matrix.redo") {
      if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd && this.graph?.can_redo) {
        this.dispatchCmd({ op: "redo" }, cx);
      }
      return true;
    }
    if (actionName === "matrix.backspace" || actionName === "matrix.delete") {
      if (this.deleteModal || this.closeModal || this.quickAdd || this.isTextEditing()) return true;
      this.deleteSelection(cx);
      return true;
    }
    if (actionName === "matrix.duplicate") {
      if (!this.isTextEditing() && !this.deleteModal && !this.closeModal && !this.quickAdd) {
        this.duplicateSelection(cx);
      }
      return true;
    }
    if (actionName === "matrix.select_all") {
      if (this.deleteModal || this.closeModal || this.quickAdd || this.isTextEditing()) return true;
      if (this.graph) {
        this.sel = {
          nodeIds: (this.graph.nodes || []).map(n => n.id),
          wireIds: (this.graph.wires || []).map(w => w.id),
        };
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
      }
      return true;
    }
    if (actionName === "matrix.toggle_palette") {
      if (this.deleteModal || this.closeModal || this.isTextEditing()) return true;
      this.togglePalette(cx);
      return true;
    }
    return false;
  }

  resetUiState(cx = null) {
    this.sel = { nodeIds: [], wireIds: [] };
    this.drag = null;
    this.hoverTarget = null;
    this.hoverKey = "";
    this.hoveredScrollbar = null;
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
    this.expandedSections?.clear?.();
    this.showFlagHints = false;
    this.flagHints = null;
    this.runBtnHovered = false;
    this.clearPinnedWires(cx, true);
    this.closeAllFloatingEditors(null, true);
    this.stopRunPtySync();
    this.externalFileDrag = null;
    this.pathSuggestions = [];
    this.lastPulseDataRev = 0;
    this.pulsePhase = 0;
    this.statusMsg = null;
    this._closing = false;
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
    const { gw, gh } = nodeGridUnits(node);
    const cxW = (node.gx + gw / 2) * GRID_UNIT;
    const cyW = (node.gy + gh / 2) * GRID_UNIT;
    this.camera.panX = Math.round(vw / 2 - cxW * z);
    this.camera.panY = Math.round(vh / 2 - cyW * z);
    this.notifyAll(cx);
  }

  // ---- Close / Apply / Discard handoff back to CATALYST ---------------------

  isDirty() {
    if (!this.graph) return false;
    return Boolean((this.graph.rev || 0) > (this.openedRev || 0));
  }

  requestClose(cx) {
    if (this.textEdit) {
      this.commitActiveTextEdit(cx);
    }
    // Protect dirty Neovim editors before showing close modal or discarding!
    if (this.hasActiveFloatingEditor()) {
      cx.spawn(async c => {
        for (const ed of [...(this.nvimEditors?.values() || [])]) {
          if (ed.closed) continue;
          const isDirty = await this.refreshNvimDirtyStateAwait(ed);
          if (isDirty) {
            ed.confirmClose = true;
            this.syncNvimState();
            this.statusMsg = { err: false, text: `Unsaved edits in ${ed.name || ed.nodeType} — save (:w) or discard first.` };
            this.notifyAll(c);
            return;
          }
        }
        if (!this.alive) return;
        if (!this.isDirty()) {
          this.closeKeepSession(c);
          return;
        }
        this.closeModal = {
          mode: this.openReq?.mode || this.graph?.mode || "scratch",
          blockId: this.openReq?.blockId ?? null,
          bash: (this.graph?.bash || "").trim(),
        };
        this.focusSelf(c);
        this.notifyWorldOverlays(c);
        this.notifyRoot(c);
      });
      return;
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
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  closeCloseModal(cx) {
    if (!this.closeModal) return;
    this.closeModal = null;
    this.focusSelf(cx);
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  closeKeepSession(cx) {
    this.clearGlobalHints();
    this.resetUiState(cx);
    try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
    try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
  }

  discardAndClose(cx) {
    if (this._closing) return;
    this._closing = true;
    const sid = this.sessionId;
    const openAt = this.lastOpenAt;
    this.closeModal = null;
    this.clearGlobalHints();
    this.cancelActiveTextEdit(cx, true);
    if (!sid) {
      this.closeKeepSession(cx);
      return;
    }
    // Explicit Discard deletes the saved session through `dispatchCmdAwait` (strict FIFO, no cmdQueue race!)
    cx.spawn(async c => {
      try {
        await this.closeAllFloatingEditorsAwait(c, true);
        if (!this.alive || this.lastOpenAt !== openAt) return;
        await this.dispatchCmdAwait({ op: "close_session" }, c);
        if (!this.alive || this.lastOpenAt !== openAt) return;
        this.closeKeepSession(c);
      } finally {
        if (this.lastOpenAt === openAt) this._closing = false;
      }
    });
  }

  finishAndClose(runNow, cx) {
    if (this._closing) return;
    this._closing = true;
    const openAt = this.lastOpenAt;
    // Refresh live Neovim dirty state asynchronously before finishing (matches requestClose)
    if (this.hasActiveFloatingEditor()) {
      cx.spawn(async c => {
        try {
          for (const ed of [...(this.nvimEditors?.values() || [])]) {
            if (ed.closed) continue;
            const isDirty = await this.refreshNvimDirtyStateAwait(ed);
            if (isDirty) {
              ed.confirmClose = true;
              this.syncNvimState();
              this.statusMsg = { err: false, text: `Unsaved edits in ${ed.name || ed.nodeType} — save (:w) or discard first.` };
              this._closing = false;
              this.notifyAll(c);
              return;
            }
          }
          if (!this.alive || this.lastOpenAt !== openAt) return;
          await this.finishAndCloseConfirmedAwait(runNow, c);
        } finally {
          if (this.lastOpenAt === openAt) this._closing = false;
        }
      });
      return;
    }
    cx.spawn(async c => {
      try {
        await this.finishAndCloseConfirmedAwait(runNow, c);
      } finally {
        if (this.lastOpenAt === openAt) this._closing = false;
      }
    });
  }

  async finishAndCloseConfirmedAwait(runNow, cx) {
    if (!this.alive) return;
    const req = this.openReq || shared(MATRIX_OPEN_KEY);
    const bash = (this.graph?.bash || "").trim();

    if (runNow && this.graph?.guard_rail?.mutating_nodes?.length && !this.guardConfirm) {
      this.guardConfirm = true;
      this.statusMsg = {
        err: false,
        text: `Modifies files (${this.graph.guard_rail.mutating_nodes.join(", ")}). Press ^Enter again to run.`,
      };
      this._closing = false;
      this.notifyAll(cx);
      return;
    }

    this.closeModal = null;
    await this.closeAllFloatingEditorsAwait(cx, true);
    if (!this.alive) return;
    this.stopRunPtySync();
    this.clearGlobalHints();
    await this.emitFinishAndCloseAwait(req, bash, runNow, cx);
  }

  async emitFinishAndCloseAwait(req, bash, runNow, cx) {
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
      this.resetUiState(cx);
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
      this.resetUiState(cx);
      try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
      try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
      return;
    }

    const openAt = this.lastOpenAt;
    if (bash) {
      await this.dispatchCmdAwait({ op: "write_scratch", name: null }, cx);
    }
    if (!this.alive || this.lastOpenAt !== openAt) return;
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
    this.resetUiState(cx);
    try { setShared(MATRIX_OPEN_KEY, null); } catch (_) {}
    try { setShared(MATRIX_BAR_KEY, null); } catch (_) {}
  }

  // ---- Modal Confirmation Dialog for Custom Node Deletion -------------------

  openDeleteModal(nodeType, name, cx) {
    this.deleteModal = { kind: "node", nodeType, name: name || nodeType };
    this.focusSelf(cx);
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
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
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  closeDeleteModal(cx) {
    if (!this.deleteModal) return;
    this.deleteModal = null;
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  confirmDeleteModal(cx) {
    const m = this.deleteModal;
    this.deleteModal = null;
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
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
    const ce = { mode: "create", catId: null, value: "", state: st, focused: true, done: false };
    this.catEdit = ce;
    if (st) {
      st.on("change", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        try { ce.value = st.value(); } catch (_) {}
      });
      st.on("focus", () => { ce.focused = true; });
      st.on("submit", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        this.commitCatEdit(c);
      });
      st.on("blur", (_e, c) => {
        ce.focused = false;
        c.spawn(async c2 => {
          await c2.sleep(110);
          if (!this.alive || ce.done || ce.focused || this.catEdit !== ce) return;
          this.cancelCatEdit(c2, true);
          try { if (this.palette) c2.notify(this.palette); } catch (_) {}
          this.notifyRoot(c2);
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
    const ce = { mode: "rename", catId, value: String(currentLabel || ""), state: st, focused: true, done: false };
    this.catEdit = ce;
    if (st) {
      st.on("change", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        try { ce.value = st.value(); } catch (_) {}
      });
      st.on("focus", () => { ce.focused = true; });
      st.on("submit", (_e, c) => {
        if (this.catEdit !== ce || ce.done) return;
        this.commitCatEdit(c);
      });
      st.on("blur", (_e, c) => {
        ce.focused = false;
        c.spawn(async c2 => {
          await c2.sleep(140);
          if (!this.alive || ce.done || ce.focused || this.catEdit !== ce) return;
          this.cancelCatEdit(c2, true);
          try { if (this.palette) c2.notify(this.palette); } catch (_) {}
          this.notifyRoot(c2);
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
      this.notifyRoot(cx);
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
    this.notifyRoot(cx);
  }

  setPaletteQuery(q, cx) {
    this.paletteQuery = String(q || "");
    this.paletteScrollX = 0;
    if (!q && this.textEdit?.kind === "palette_search") this.cancelActiveTextEdit(cx, true);
    try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    this.notifyRoot(cx);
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
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  closeCategoryMenu(cx, quiet = false) {
    if (!this.catMenu) return;
    this.catMenu = null;
    if (!quiet) {
      this.notifyWorldOverlays(cx);
      this.notifyRoot(cx);
    }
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
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  }

  closePaletteNodeMenu(cx, quiet = false) {
    if (!this.palNodeMenu) return;
    this.palNodeMenu = null;
    if (!quiet) {
      this.notifyWorldOverlays(cx);
      this.notifyRoot(cx);
    }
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
    if (!this.inspectorOpen && this.textEdit && ((this.textEdit.kind === "field" && !this.textEdit.inline) || this.textEdit.kind === "session_cwd" || this.textEdit.kind === "save_name")) {
      this.commitActiveTextEdit(cx, false);
    }
    this.camera.panX = Math.round(this.camera.panX + (this.inspectorOpen ? -shift : shift));
    this.notifyAll(cx);
  }

  togglePalette(cx) {
    const shift = PALETTE_H;
    this.paletteOpen = !this.paletteOpen;
    if (!this.paletteOpen) {
      if (this.catEdit) this.cancelCatEdit(cx, false);
      if (this.textEdit?.kind === "palette_search") this.cancelActiveTextEdit(cx, false);
    }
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
      if (this.textEdit?.kind === "bash") this.cancelActiveTextEdit(cx, false);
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
        .on_hover(entering => {
          this.setGlobalHint(id, tip, keyHint, entering);
        })
        .on_mouse_down("left", (e, cx) => {
          onClick(e, cx);
        })
        .child(svg(iconPath).size(14).text_color(active ? CYAN : MUTED));

    const dbg = g?.debug || null;
    const dbgActive = Boolean(dbg?.active);
    const ptyRunning = Boolean(this.runPty && !this.runPty.closed);
    const lr = g?.last_run || null;
    const staleCount = Number(g?.stale_count || 0);
    const cachedCount = Number(g?.cached_count || 0);
    const showRewind = dbgActive || cachedCount > 0 || Boolean(lr);
    const curDataRev = g?.data_rev ?? g?.rev ?? 0;
    const lrFresh = Boolean(lr && staleCount === 0 && (lr.data_rev || lr.rev || 0) >= curDataRev);
    const runOk = lrFresh ? lr.exit_code === 0 : null;
    const runCol = ptyRunning
      ? RED
      : this.runHereConfirm
        ? ORANGE
        : dbg?.paused_at_breakpoint
          ? GREEN
          : staleCount > 0
            ? AMBER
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
          : staleCount > 0
            ? AMBER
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
          : staleCount > 0
            ? `Play · ${staleCount}`
            : "Play";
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
        // CENTER ZONE: DAW Transport Bar — [ ↺ ] (left when cached/active) + [ ▶ Play / ■ Stop ] + [ ⏭ Step ]
        h_flex()
          .id("mx-transport-bar")
          .flex_none()
          .items_center()
          .gap(6)
          .when(showRewind, el =>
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
                .on_hover(entering => {
                  this.setGlobalHint("mx-btn-debug-reset", "Rewind · clear cached outputs & reset transport", "", entering);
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
              .on_hover(entering => {
                this.runBtnHovered = entering;
                this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", entering);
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
              .on_hover(entering => {
                this.setGlobalHint(
                  "mx-btn-debug-step",
                  "Step one node at a time (runs regardless of node effect)",
                  "",
                  entering
                );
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
              .on_hover(entering => {
                this.setGlobalHint("mx-btn-grid", this.showGrid ? "Hide snap grid" : "Show snap grid", "", entering);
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
              .on_hover(entering => {
                this.setGlobalHint("mx-btn-close", "Close Matrix", "Esc", entering);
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
          const nw = sz.width / z;
          const nh = sz.height / z;
          if (Math.abs(nw - this.canvasSize.w) > 0.5 || Math.abs(nh - this.canvasSize.h) > 0.5) {
            this.canvasSize = { w: nw, h: nh };
            try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
            try { if (this.pinnedWiresView) cx.notify(this.pinnedWiresView); } catch (_) {}
            try { if (this.overlay) cx.notify(this.overlay); } catch (_) {}
          }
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
        if (this.quickAdd) this.closeQuickAdd(cx, true);
        if (this.textEdit) this.commitActiveTextEdit(cx, true);
        const wp = this.winPt(ev);
        this.drag = {
          kind: "pan",
          button: "middle",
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
      .child(div().absolute().left(0).top(0).size_full().child(this.pinnedWiresView))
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

    const rootModalsOverlay = renderRootModals(this, this.windowSize?.w || 1280);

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
      .on_size_change(sz => {
        if (sz?.width && sz?.height) {
          const z = uiZoom();
          this.windowSize = { w: sz.width / z, h: sz.height / z };
        }
      })
      .on_modifiers_changed((ev, cx) => this.onModifiersChanged(ev, cx))
      .on_action("matrix.escape", (_e, cx) => this.handleAction("matrix.escape", cx))
      .on_action("matrix.save_edit", (_e, cx) => this.handleAction("matrix.save_edit", cx))
      .on_action("matrix.run", (_e, cx) => this.handleAction("matrix.run", cx))
      .on_action("matrix.run_here", (_e, cx) => this.handleAction("matrix.run_here", cx))
      .on_action("matrix.undo", (_e, cx) => this.handleAction("matrix.undo", cx))
      .on_action("matrix.redo", (_e, cx) => this.handleAction("matrix.redo", cx))
      .on_action("matrix.backspace", (_e, cx) => this.handleAction("matrix.backspace", cx))
      .on_action("matrix.delete", (_e, cx) => this.handleAction("matrix.delete", cx))
      .on_action("matrix.duplicate", (_e, cx) => this.handleAction("matrix.duplicate", cx))
      .on_action("matrix.select_all", (_e, cx) => this.handleAction("matrix.select_all", cx))
      .on_action("matrix.toggle_palette", (_e, cx) => this.handleAction("matrix.toggle_palette", cx))
      .on_key_down((ev, cx) => this.onKeyDown(ev, cx))
      .child(header)
      .when(this.bashBarOpen, el => el.child(bashBar))
      .when(this.paletteOpen, el =>
        el.child(div().w_full().h(PALETTE_H).flex_none().child(this.palette))
      )
      .when(Boolean(subgridBar), el => el.child(subgridBar))
      .child(workspace)
      .when(Boolean(catMenuOverlay), el => el.child(catMenuOverlay))
      .when(Boolean(palNodeMenuOverlay), el => el.child(palNodeMenuOverlay))
      .when(Boolean(rootModalsOverlay), el => el.child(rootModalsOverlay));

    // Attach global window drag listeners ONLY while a Matrix drag or Files sidebar drag is active!
    // (0 idle overhead across Herdr when not dragging!)
    root = root
      .on_mouse_move((ev, _cx) => {
        this.recordRootOrigin(ev);
      })
      .when(Boolean(this.drag || hasExtDrag), el =>
        el
          .on_window_mouse_move((ev, cx) => {
            this.recordRootOrigin(ev);
            if (this.drag) this.onStageWindowMove(ev, cx);
            else this.onExternalFilesMove(ev, cx);
          })
          .on_window_mouse_up("left", (ev, cx) => {
            this.recordRootOrigin(ev);
            if (this.drag) this.onStageWindowUp(ev, cx, "left");
            else this.onExternalFilesUp(ev, cx);
          })
          .on_window_mouse_up("middle", (ev, cx) => {
            if (this.drag) this.onStageWindowUp(ev, cx, "middle");
          })
          .on_window_mouse_up("right", (ev, cx) => {
            if (this.drag) this.onStageWindowUp(ev, cx, "right");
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


Object.assign(
  MatrixView.prototype,
  rpcMethods,
  ipcMethods,
  nvimEditorMethods,
  runPtyMethods,
  pinnedWireMethods,
  dragControllerMethods,
  textEditMethods,
);
