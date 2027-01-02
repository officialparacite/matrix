// Tap view options, clipboard copy helper, and world-space Pinned Wire Monitor state controller.
import { InputState, ScrollHandle } from "gpui-base";
import { clamp, screenToWorld, portScreenPos } from "./theme.js";

export const pinnedWireMethods = {
  getTapOpts(nodeId) {
    return this.tapOpts?.[nodeId] || { wrap: false, lineNums: false, copiedAt: 0 };
  },

  toggleTapWrap(nodeId, cx) {
    const cur = this.getTapOpts(nodeId);
    this.tapOpts[nodeId] = { ...cur, wrap: !cur.wrap };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  },

  toggleTapLineNums(nodeId, cx) {
    const cur = this.getTapOpts(nodeId);
    this.tapOpts[nodeId] = { ...cur, lineNums: !cur.lineNums };
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  },

  copyLinesToClipboard(lines, onFlash, cx, key = null) {
    const text = (Array.isArray(lines) ? lines : []).join("\n");
    try { cx?.write_to_clipboard?.(text); } catch (_) {}
    const stamp = Date.now();
    if (!this._copyFlashTokens) this._copyFlashTokens = new Map();
    const tokenKey = key || onFlash;
    const token = (this._copyFlashTokens.get(tokenKey) || 0) + 1;
    this._copyFlashTokens.set(tokenKey, token);
    if (onFlash) onFlash(stamp);
    cx.spawn(async c => {
      await c.sleep(1100);
      if (!this.alive) return;
      if (this._copyFlashTokens?.get(tokenKey) !== token) return;
      this._copyFlashTokens?.delete(tokenKey);
      if (onFlash) onFlash(0);
      try { if (this.canvas) c.notify(this.canvas); } catch (_) {}
      try { if (this.inspector) c.notify(this.inspector); } catch (_) {}
      this.notifyPinnedWiresOnly(c);
      this.notifyOverlayOnly(c);
    });
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    this.notifyPinnedWiresOnly(cx);
    this.notifyOverlayOnly(cx);
  },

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
  },

  clearPinnedWires(cx = null, quiet = false) {
    if (!this.pinnedWires || this.pinnedWires.size === 0) return;
    let hadFocused = false;
    for (const st of this.pinnedWires.values()) {
      if (st?.searchFocused) hadFocused = true;
      this.disposePinnedWireState(st, cx);
    }
    this.pinnedWires.clear();
    if (!quiet && cx) {
      if (hadFocused) this.focusSelf(cx);
      this.notifyPinnedWiresOnly(cx);
      this.notifyRoot(cx);
    }
  },

  isPinnedWireOffscreen(st) {
    if (!st || st.maximized) return false;
    const w = Math.max(120, this.canvasSize.w || 960);
    const hPx = Math.max(120, this.canvasSize.h || 520);
    const z = this.camera.zoom || 1;
    const monW = clamp(Math.round(st.w || 430), 340, Math.round(Math.max(1200, w - 16)));
    const monH = clamp(Math.round(st.h || 290), 210, Math.round(Math.max(820, hPx - 16)));
    const mx = Math.round((st.wx ?? 0) * z + this.camera.panX);
    const my = Math.round((st.wy ?? 0) * z + this.camera.panY);
    return mx + monW < 6 || mx > w - 6 || my + monH < 6 || my > hPx - 6;
  },

  blurOffscreenPinnedWireSearches(cx = null) {
    if (!this.pinnedWires || this.pinnedWires.size === 0) return;
    let blurredAny = false;
    for (const st of this.pinnedWires.values()) {
      if (st?.searchFocused && this.isPinnedWireOffscreen(st)) {
        st.searchFocused = false;
        try { st.searchState?.blur?.(); } catch (_) {}
        blurredAny = true;
      }
    }
    if (blurredAny && cx) {
      this.focusSelf(cx);
      this.notifyRoot(cx);
    }
  },

  getPinnedWireLines(wireId) {
    const wire = (this.graph?.wires || []).find(x => x.id === wireId);
    if (!wire) return [];
    const scopes = this.graph?.scopes || {};
    const srcSc = scopes[wire.from_node] || scopes[String(wire.from_node)];
    if (wire.kind === "stderr") return srcSc?.stderr_head || wire.peek_lines || [];
    if (wire.kind === "status" || wire.kind === "trigger") return wire.peek_lines || [];
    return (srcSc?.out_head?.length ? srcSc.out_head : wire.peek_lines) || [];
  },

  computePinnedWireSearch(lines, query, filterMode = true, st = null) {
    const rawQ = String(query || "").trim();
    const fMode = Boolean(filterMode);
    if (st?._searchCache && st._searchCache.lines === lines && st._searchCache.rawQ === rawQ && st._searchCache.filterMode === fMode) {
      return st._searchCache.result;
    }
    const q = rawQ.toLowerCase();
    const matchLineIndices = [];
    const displayRows = [];
    if (!q) {
      for (let i = 0; i < lines.length; i++) {
        displayRows.push({ lineIdx: i, text: lines[i] ?? "", isMatch: false, matchOrder: -1 });
      }
      const res = { query: rawQ, matchLineIndices, displayRows };
      if (st) st._searchCache = { lines, rawQ, filterMode: fMode, result: res };
      return res;
    }
    for (let i = 0; i < lines.length; i++) {
      const txt = String(lines[i] ?? "");
      const isMatch = txt.toLowerCase().includes(q);
      if (isMatch) {
        const order = matchLineIndices.length;
        matchLineIndices.push(i);
        displayRows.push({ lineIdx: i, text: txt, isMatch: true, matchOrder: order });
      } else if (!fMode) {
        displayRows.push({ lineIdx: i, text: txt, isMatch: false, matchOrder: -1 });
      }
    }
    const res = { query: rawQ, matchLineIndices, displayRows };
    if (st) st._searchCache = { lines, rawQ, filterMode: fMode, result: res };
    return res;
  },

  scrollPinnedWireToActiveMatch(wireId) {
    const st = this.pinnedWires?.get(wireId);
    if (!st || !st.scrollHandle) return;
    const lines = this.getPinnedWireLines(wireId);
    const meta = this.computePinnedWireSearch(lines, st.query, st.filterMode, st);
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
  },

  stepPinnedWireMatch(wireId, delta, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    const lines = this.getPinnedWireLines(wireId);
    const meta = this.computePinnedWireSearch(lines, st.query, st.filterMode, st);
    const total = meta.matchLineIndices.length;
    if (total === 0) return;
    st.activeMatch = ((st.activeMatch || 0) + delta + total * 1000) % total;
    this.scrollPinnedWireToActiveMatch(wireId);
    this.notifyPinnedWiresOnly(cx);
  },

  bringPinnedWireToFront(wireId, cx) {
    if (!this.pinnedWires || !this.pinnedWires.has(wireId)) return;
    const keys = Array.from(this.pinnedWires.keys());
    if (keys[keys.length - 1] === wireId) return;
    const st = this.pinnedWires.get(wireId);
    this.pinnedWires.delete(wireId);
    this.pinnedWires.set(wireId, st);
    if (cx) this.notifyPinnedWiresOnly(cx);
  },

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
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  },

  pinWire(wireId, cx, forcePin = false) {
    if (!this.pinnedWires) this.pinnedWires = new Map();
    if (!forcePin && this.pinnedWires.has(wireId)) {
      const old = this.pinnedWires.get(wireId);
      this.pinnedWires.delete(wireId);
      this.disposePinnedWireState(old, cx);
      if (old?.searchFocused && !this.activePinnedWireSearch()) this.focusSelf(cx);
      this.notifyPinnedWiresOnly(cx);
      this.notifyOverlayOnly(cx);
      this.notifyRoot(cx);
      return;
    }
    if (!this.pinnedWires.has(wireId) && this.pinnedWires.size >= 4) {
      const oldest = this.pinnedWires.keys().next().value;
      if (oldest !== undefined) {
        const old = this.pinnedWires.get(oldest);
        this.pinnedWires.delete(oldest);
        this.disposePinnedWireState(old, cx);
        if (old?.searchFocused && !this.activePinnedWireSearch()) this.focusSelf(cx);
      }
    }
    if (!this.pinnedWires.has(wireId)) {
      const nodes = this.graph?.nodes || [];
      const wire = (this.graph?.wires || []).find(x => x.id === wireId);
      if (!wire) return;
      const fn = nodes.find(n => n.id === wire.from_node);
      const tn = nodes.find(n => n.id === wire.to_node);
      const p0 = fn ? portScreenPos(fn, wire.from_port, "out", this.camera) : { x: 240, y: 180 };
      const p1 = tn ? portScreenPos(tn, wire.to_port, "in", this.camera) : { x: 420, y: 180 };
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
          this.notifyPinnedWiresOnly(c);
          this.notifyRoot(c);
        });
        searchState.on("blur", (_e, c) => {
          if (!this.alive || st.closed) return;
          st.searchFocused = false;
          this.notifyPinnedWiresOnly(c);
          this.notifyRoot(c);
        });
        searchState.on("change", (_e, c) => {
          if (!this.alive || st.closed) return;
          let next = "";
          try { next = searchState.value(); } catch (_) { return; }
          st.query = next;
          st.activeMatch = 0;
          this.scrollPinnedWireToActiveMatch(wireId);
          this.notifyPinnedWiresOnly(c);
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
    this.notifyPinnedWiresOnly(cx);
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
  },

  unpinWire(wireId, cx) {
    const old = this.pinnedWires?.get(wireId);
    if (this.pinnedWires?.delete?.(wireId)) {
      this.disposePinnedWireState(old, cx);
      if (old?.searchFocused && !this.activePinnedWireSearch()) this.focusSelf(cx);
      this.notifyPinnedWiresOnly(cx);
      this.notifyOverlayOnly(cx);
      this.notifyRoot(cx);
    }
  },

  togglePinnedWireWrap(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    st.wrap = !st.wrap;
    this.notifyPinnedWiresOnly(cx);
  },

  togglePinnedWireFilter(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    st.filterMode = !st.filterMode;
    this.scrollPinnedWireToActiveMatch(wireId);
    this.notifyPinnedWiresOnly(cx);
  },

  focusPinnedWireSearch(wireId, cx) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    // Pan monitor into viewport if it is currently offscreen (so its Input mounts & receives focus!)
    const wasOffscreen = this.isPinnedWireOffscreen(st);
    if (wasOffscreen) {
      this.focusPinnedWire(wireId, cx);
    }
    this.bringPinnedWireToFront(wireId, cx);
    st.searchFocused = true;
    try { st.searchState?.focus?.(); } catch (_) {}
    if (wasOffscreen) {
      try {
        cx?.timer?.after?.(20, () => {
          if (this.alive && !st.closed && st.searchFocused) {
            try { st.searchState?.focus?.(); } catch (_) {}
          }
        });
      } catch (_) {}
    }
    this.notifyPinnedWiresOnly(cx);
    this.notifyRoot(cx);
  },

  clearOrBlurPinnedWireSearch(wireId, cx, clearOnly = false) {
    const st = this.pinnedWires?.get(wireId);
    if (!st) return;
    if (st.query) {
      st.query = "";
      st.activeMatch = 0;
      try { st.searchState?.set_value?.(""); } catch (_) {}
      this.notifyPinnedWiresOnly(cx);
      return;
    }
    if (clearOnly) return;
    st.searchFocused = false;
    try { st.searchState?.blur?.(); } catch (_) {}
    this.focusSelf(cx);
    this.notifyPinnedWiresOnly(cx);
    this.notifyRoot(cx);
  },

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
    this.notifyPinnedWiresOnly(cx);
  },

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
  },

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
      this.notifyPinnedWiresOnly(cx);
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
  },

};
