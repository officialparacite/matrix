// Canvas camera, selection, path suggestions, external Files D&D, Quick-Add, and 60Hz drag state machine.
import { InputState } from "gpui-base";
import { shared, setShared, exec, home } from "herdr";
import {
  HEADER_H, BASH_BAR_H, PALETTE_H, SUBGRID_BAR_H, SPLITTER_W,
  GRID_UNIT, WIRE_SNAP_RADIUS, MIN_ZOOM, MAX_ZOOM, MIN_INSP_W, MAX_INSP_W,
  FILES_DRAG_KEY, uiZoom, matrixBin, clamp, gridSpecForZoom, snapGridUnits,
  screenToWorld, nodeScreenRect, nodeGridUnits, findPortHighlightTarget, findInvalidPortTarget,
  classifyDropIntent, hitTestWire, hitTestStage, marqueeHitTest, knifeTrailHitWires,
  kindsCompatible, minimapGeometry, portScreenPos, sanitizeDroppedPaths, formatPathForCwd, safeJson,
} from "./theme.js";

export const dragControllerMethods = {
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
        try { if (this.inspector) c.notify(this.inspector); } catch (_) {}
        this.notifyOverlayOnly(c);
      } catch (_) {}
    });
  },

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
    const nodeId = ed.nodeId;
    const field = ed.field;
    this.textEdit = null;
    this.pathSuggestions = [];
    this.retireTextEdit(ed, cx);
    this.dispatchCmd({ op: "set_field", node_id: nodeId, field, value: nextVal }, cx);
    this.focusSelf(cx);
    this.notifyAll(cx);
  },

  // ---- Herdr Files Drag-and-Drop into `cat` node, Inspector, or Canvas ----

  findPathFieldForNode(node) {
    if (!node) return null;
    if (node.node_type === "in") return "cwd";
    if (!Array.isArray(node.controls)) return null;
    const hit = node.controls.find(c => !c.wired && (c.widget === "file" || c.widget === "glob"))
      || node.controls.find(c => !c.wired && c.widget === "text");
    return hit ? hit.field : null;
  },

  activeFilesDrag() {
    const d = shared(FILES_DRAG_KEY);
    if (d && Array.isArray(d.paths) && d.paths.length > 0 && Date.now() - (Number(d.at) || 0) <= 120000) {
      return d;
    }
    return null;
  },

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
  },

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
  },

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
  },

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
    const joined = formatted.length === 1
      ? formatted[0]
      : formatted.map(p => (/[\s"'$`\\]/.test(p) ? `"${p.replace(/(["$\\`])/g, "\\$1")}"` : p)).join(" ");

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
      const node = target.node
        || selNode
        || (this.graph?.nodes || []).find(n => this.findPathFieldForNode(n) != null);
      if (node?.node_type === "in") {
        if (this.textEdit?.kind === "session_cwd") this.cancelActiveTextEdit(cx, true);
        await this.dispatchCmdAwait({ op: "set_session_cwd", cwd: accepted[0] }, cx);
        return;
      }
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
    //   2) Otherwise spawn a fresh `cat` node pre-filled with the path(s)!
    const gx = target?.gx ?? 18;
    const gy = target?.gy ?? 4;
    if (accepted.length === 1) {
      try {
        const checkDir = await exec("sh", ["-c", 'test -f "$1/node.kdl" && test -f "$1/run.sh"', "--", accepted[0]], { timeout: 1000 });
        if (!this.alive) return;
        if (checkDir?.code === 0) {
          const preIds = new Set((this.graph?.nodes || []).map(n => n.id));
          const impView = await this.dispatchCmdAwait({ op: "import_node_folder", folder_path: accepted[0], gx, gy }, cx);
          if (!this.alive) return;
          const addedNode = (impView?.nodes || []).find(n => !preIds.has(n.id));
          if (addedNode) {
            this.activeCat = addedNode.family || "yours";
            this.statusMsg = { err: false, text: `Imported node "${addedNode.name}" & spawned on canvas!` };
            this.notifyAll(cx);
            return;
          }
        }
      } catch (_) {}
    }
    if (!this.alive) return;
    const prevIds = new Set((this.graph?.nodes || []).map(n => n.id));
    const view = await this.dispatchCmdAwait({ op: "drop_node_on_canvas", node_type: "cat", gx, gy }, cx);
    if (!this.alive) return;
    const created = (view?.nodes || []).find(n => !prevIds.has(n.id));
    if (created) {
      this.sel = { nodeIds: [created.id], wireIds: [] };
      await this.dispatchCmdAwait({ op: "set_field", node_id: created.id, field: "paths", value: joined }, cx);
    }
  },

  setSelection(nodeIds, wireIds, cx) {
    this.scrollInspectorTo(0);
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
    this.stderrScroll = 0;
    this.commitActiveTextEdit(cx);
    this.sel = {
      nodeIds: Array.isArray(nodeIds) ? [...nodeIds] : [],
      wireIds: Array.isArray(wireIds) ? [...wireIds] : [],
    };
    this.notifyAll(cx);
  },

  selectSingleNode(nodeId, additive, cx) {
    this.scrollInspectorTo(0);
    this.liveOutScroll = 0;
    this.stdinScroll = 0;
    this.stderrScroll = 0;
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
  },

  setNodeField(nodeId, field, value, cx) {
    this.dispatchCmd({ op: "set_field", node_id: nodeId, field, value }, cx);
  },

  deleteSelection(cx) {
    if (this.sel.nodeIds.length === 0 && this.sel.wireIds.length === 0) return;
    const node_ids = [...this.sel.nodeIds];
    const wire_ids = [...this.sel.wireIds];
    this.sel = { nodeIds: [], wireIds: [] };
    this.dispatchCmd({ op: "delete_selection", node_ids, wire_ids }, cx);
  },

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
      const { gw, gh } = nodeGridUnits(n);
      const w = gw * GRID_UNIT;
      const h = gh * GRID_UNIT;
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
  },

  // ---- Bitwig Grid Exact Scroll / Zoom / Pan Model --------------------------

  zoomAt(nextZoom, anchorX, anchorY, cx) {
    const oldZ = this.camera.zoom || 1;
    const newZ = clamp(nextZoom, MIN_ZOOM, MAX_ZOOM);
    if (Math.abs(newZ - oldZ) < 0.0005) return;
    this.camera.panX = anchorX - ((anchorX - this.camera.panX) / oldZ) * newZ;
    this.camera.panY = anchorY - ((anchorY - this.camera.panY) / oldZ) * newZ;
    this.camera.zoom = newZ;
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  },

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

    const scale = Math.abs(dy) < 6 && Math.abs(dx) < 6 ? 42 : 1.0 / uiZoom();

    // Alt + Wheel -> horizontal scroll
    if (mod.alt) {
      const stepX = (Math.abs(dx) > Math.abs(dy) ? dx : dy) * scale;
      this.camera.panX += stepX;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      this.notifyWorldOverlays(cx);
      return;
    }

    // Unmodified wheel -> vertical scroll (plus horizontal for 2D trackpad swipes)
    this.camera.panX += dx * scale;
    this.camera.panY += dy * scale;
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyWorldOverlays(cx);
  },

  onModifiersChanged(ev, cx) {
    const mod = ev?.modifiers || {};
    const wantPan = Boolean(mod.alt || mod.shift);
    const nextAlt = Boolean(mod.alt);
    const nextShift = Boolean(mod.shift);
    const shiftChanged = nextShift !== this.shiftDown;
    this.shiftDown = nextShift;
    if (wantPan !== this.panReady || nextAlt !== this.altDown) {
      this.panReady = wantPan;
      this.altDown = nextAlt;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    // Live-reclassify active drag dropIntent immediately when Shift ("no wire") toggles mid-drag!
    const d = this.drag;
    if (shiftChanged && d && d.moved && (d.kind === "palette" || (d.kind === "node" && (!d.draggedNodes || d.draggedNodes.length <= 1))) && d.dropIntent) {
      this.reclassifyDragForShift(d, nextShift, cx);
    }
  },

  reclassifyDragForShift(d, suppressWire, cx) {
    if (!d || this.dragHoverCat) return;
    const isPal = d.kind === "palette";
    const dragName = isPal ? d.paletteNode.name : d.node.name;
    const dragNodeType = isPal ? d.paletteNode.node_type : d.node.node_type;
    const gwU = isPal
      ? (d.paletteNode.default_gw || (dragNodeType === "tap" ? 22 : dragNodeType === "script" ? 18 : 16))
      : nodeGridUnits(d.node).gw;
    const ghU = isPal
      ? (d.paletteNode.default_gh || (dragNodeType === "tap" ? 12 : dragNodeType === "script" ? 10 : 8))
      : nodeGridUnits(d.node).gh;
    const pIn = isPal
      ? (d.paletteNode.ports_in_view?.length ? d.paletteNode.ports_in_view : (d.paletteNode.ports_in || []))
      : (d.node.ports_in || []);
    const pOut = isPal
      ? (d.paletteNode.ports_out_view?.length ? d.paletteNode.ports_out_view : (d.paletteNode.ports_out || []))
      : (d.node.ports_out || []);
    const isUnwired = isPal || !(this.graph?.wires || []).some(w => w.from_node === d.node.id || w.to_node === d.node.id);
    const intent = classifyDropIntent(this.graph, this.camera, d.sx, d.sy, {
      dragName,
      dragNodeType,
      dragGx: d.snapGx,
      dragGy: d.snapGy,
      dragGw: gwU,
      dragGh: ghU,
      dragPortsIn: pIn,
      dragPortsOut: pOut,
      excludeNodeId: isPal ? null : d.node.id,
      autoWire: !suppressWire,
      allowSplice: isUnwired,
    });
    const prevWireId = d.wireTarget?.wire?.id ?? null;
    d.dropIntent = intent;
    d.dockTarget = intent.kind === "module_edge" ? intent.dockTarget : null;
    d.wireTarget = intent.kind === "wire_splice" ? intent.wireTarget : null;
    if (intent.kind === "empty_canvas" && intent.snapGx != null && intent.snapGy != null) {
      d.snapGx = intent.snapGx;
      d.snapGy = intent.snapGy;
      if (!isPal && d.node) {
        d.dgx = d.snapGx - d.node.gx;
        d.dgy = d.snapGy - d.node.gy;
        if (d.draggedNodes?.[0]) {
          d.draggedNodes[0].gx = d.snapGx;
          d.draggedNodes[0].gy = d.snapGy;
        }
      }
    }
    this.updateDragIntentHint(intent);
    if ((d.wireTarget?.wire?.id ?? null) !== prevWireId) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    this.notifyOverlayOnly(cx);
  },

  // ---- Local 60 FPS Drag Gestures (matrix-root owns window listeners!) ------

  winPt(ev) {
    const z = uiZoom();
    return {
      x: Number(ev?.position?.x ?? 0) / z,
      y: Number(ev?.position?.y ?? 0) / z,
    };
  },

  stageOffsetsFromRoot() {
    const left = this.inspectorOpen ? (this.inspectorWidth + SPLITTER_W) : 0;
    const top = HEADER_H
      + (this.bashBarOpen ? BASH_BAR_H : 0)
      + (this.paletteOpen ? PALETTE_H : 0)
      + (this.graph?.subgrid ? SUBGRID_BAR_H : 0);
    return { left: left + 1, top: top + 1 };
  },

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
  },

  recordStageOrigin(ev) {
    const z = uiZoom();
    if (ev?.bounds && Number.isFinite(ev.bounds.x) && Number.isFinite(ev.bounds.y)) {
      this.stageWinOrigin = { x: ev.bounds.x / z, y: ev.bounds.y / z };
      this.stageOriginValid = true;
      const off = this.stageOffsetsFromRoot();
      this.rootWinOrigin = { x: this.stageWinOrigin.x - off.left, y: this.stageWinOrigin.y - off.top };
      this.rootOriginValid = true;
    }
  },

  stageOriginNow() {
    if (this.rootOriginValid) {
      const off = this.stageOffsetsFromRoot();
      return { x: this.rootWinOrigin.x + off.left, y: this.rootWinOrigin.y + off.top };
    }
    return this.stageWinOrigin;
  },

  winToStage(wp) {
    const o = this.stageOriginNow();
    return { x: wp.x - o.x, y: wp.y - o.y };
  },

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
  },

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
  },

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
  },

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
  },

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
        else if (scrollKey === "stderr") this.stderrScroll = startS;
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
  },

  startStepperScrubDrag(node, field, cur, min, max, step, ev, cx) {
    this.commitActiveTextEdit(cx);
    this.focusSelf(cx);
    const wp = this.winPt(ev);
    const cleanStep = Number.isFinite(Number(step)) && Number(step) > 0 ? Number(step) : 1;
    this.drag = {
      kind: "scrub_stepper",
      nodeId: node.id,
      field,
      startWinY: wp.y,
      origVal: cur,
      lastVal: cur,
      min,
      max,
      step: cleanStep,
    };
    this.notifyRoot(cx);
  },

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
  },

  startMinimapDrag(ev, mmW, mmH, cx) {
    const z = uiZoom();
    const lp = ev?.local_position;
    const mx = lp ? lp.x / z : mmW / 2;
    const my = lp ? lp.y / z : mmH / 2;
    const wp = this.winPt(ev);
    const mm = minimapGeometry(this.graph, this.camera, this.canvasSize, mmW, mmH);
    this.drag = {
      kind: "minimap",
      mmW,
      mmH,
      mm,
      startWinX: wp.x,
      startWinY: wp.y,
      startMx: mx,
      startMy: my,
    };
    this.panToMinimapPoint(mx, my, mmW, mmH, mm);
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    this.notifyWorldOverlays(cx);
    this.notifyRoot(cx);
  },

  panToMinimapPoint(mx, my, mmW, mmH, frozenMm = null) {
    const mm = frozenMm || minimapGeometry(this.graph, this.camera, this.canvasSize, mmW, mmH);
    const pt = mm.fromMm(mx, my);
    this.camera.panX = (this.canvasSize.w || 960) / 2 - pt.wx * this.camera.zoom;
    this.camera.panY = (this.canvasSize.h || 520) / 2 - pt.wy * this.camera.zoom;
  },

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
  },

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
  },

  dropTerminalBlockWithSnapshot(tb, gx, gy, cx) {
    cx.spawn(async c => {
      let sp = tb.spool_path || null;
      // Always take an ANSI-stripped bounded snapshot for live terminal blocks (never leak raw 64 MiB .log!)
      if (tb.terminal && tb.id != null) {
        try {
          const cometBin = `${home()}/.local/bin/comet-core`;
          const args = ["block-snapshot", "--terminal", String(tb.terminal), "--id", String(tb.id)];
          if (tb.stage != null) args.push("--stage", String(tb.stage));
          const res = await exec(cometBin, args, { timeout: 2500 });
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
  },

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
  },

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
  },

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
  },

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
  },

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
  },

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
  },

  duplicateSelection(cx) {
    if (!this.sel.nodeIds.length) return;
    const prevIds = new Set((this.graph?.nodes || []).map(n => n.id));
    this.dispatchCmd({ op: "duplicate_selection", node_ids: [...this.sel.nodeIds] }, cx, view => {
      const added = (view?.nodes || []).filter(n => !prevIds.has(n.id)).map(n => n.id);
      if (added.length > 0) this.sel = { nodeIds: added, wireIds: [] };
    });
  },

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
      this.notifyWorldOverlays(cx);
    }
  },

  onStageRightDown(ev, cx) {
    this.commitActiveTextEdit(cx);
    this.closeQuickAdd(cx);
    this.focusSelf(cx);
    const sp = this.stagePtFromEvent(ev);
    const wp = this.winPt(ev);
    this.drag = {
      kind: "knife",
      button: "right",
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
  },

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
  },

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
  },

  onStageWindowMove(ev, cx) {
    const d = this.drag;
    if (!d) return;
    const expectedBtn = d.button || "left";
    if (ev?.pressed_button !== expectedBtn) {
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
        this.notifyWorldOverlays(cx);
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
        this.notifyPinnedWiresOnly(cx);
      }
      return;
    }

    if (d.kind === "pwire_resize") {
      const st = this.pinnedWires?.get(d.wireId);
      if (st) {
        const cw = Math.max(420, this.canvasSize.w || 960);
        const ch = Math.max(280, this.canvasSize.h || 520);
        const maxW = Math.round(Math.max(1200, cw - 16));
        const maxH = Math.round(Math.max(820, ch - 16));
        if (d.edge === "r" || d.edge === "br") {
          st.w = clamp(Math.round(d.origW + wdx), 340, maxW);
        }
        if (d.edge === "b" || d.edge === "br") {
          st.h = clamp(Math.round(d.origH + wdy), 210, maxH);
        }
        this.notifyPinnedWiresOnly(cx);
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
      const prevY = d.lastScrubY ?? d.startWinY;
      const dyStep = prevY - wp.y;
      d.lastScrubY = wp.y;
      d.scrubAccum = (d.scrubAccum || 0) + dyStep / pxPerStep;
      const ticks = Math.trunc(d.scrubAccum);
      if (ticks !== 0) {
        d.scrubAccum -= ticks;
        const step = d.step || 1;
        const base = d.lastVal ?? d.origVal;
        const next = clamp(Math.round((base + ticks * step) * 10000) / 10000, d.min, d.max);
        if (next !== d.lastVal) {
          d.lastVal = next;
          this.setNodeField(d.nodeId, d.field, next, cx);
        }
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
      this.panToMinimapPoint(d.startMx + wdx, d.startMy + wdy, d.mmW, d.mmH, d.mm);
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      this.notifyWorldOverlays(cx);
      return;
    }

    if (d.kind === "pan") {
      this.camera.panX = d.origPanX + wdx;
      this.camera.panY = d.origPanY + wdy;
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      this.notifyWorldOverlays(cx);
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
      const wasMoved = Boolean(d.moved);
      if (wdx * wdx + wdy * wdy >= 25) d.moved = true;
      if (d.moved && !wasMoved) {
        try { if (this.palette) cx.notify(this.palette); } catch (_) {}
      }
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
      const wasMoved = Boolean(d.moved);
      if (wdx * wdx + wdy * wdy >= 16) {
        d.moved = true;
        this.lastClickNodeId = null;
        this.lastClickAt = 0;
      }
      if (d.moved && !wasMoved) {
        try { if (this.palette) cx.notify(this.palette); } catch (_) {}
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
      const sp = this.winToStage(wp);
      d.sx = sp.x;
      d.sy = sp.y;
      this.autoPanNearEdge(sp, cx);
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
  },

  updateDragIntentHint(intent) {
    let key = "";
    let text = "";
    let badge = "";
    if (intent && intent.kind !== "empty_canvas") {
      if (intent.kind === "single_port") {
        text = `Connect ${intent.dragName} → ${intent.targetNode?.name || ""} [${intent.port?.label || intent.port?.id || ""}]`;
        badge = "Release";
        key = `sp:${text}`;
      } else if (intent.kind === "module_edge" && intent.dockTarget) {
        const dt = intent.dockTarget;
        const wp = dt.wirePreview;
        text = !dt.autoWire
          ? `Dock ${dt.side} of ${dt.targetNode?.name || ""} (flush, no wire)`
          : wp
            ? `Insert ${dt.side} of ${dt.targetNode?.name || ""} · ${wp.outLabel} → ${wp.inLabel}`
            : `Dock ${dt.side} of ${dt.targetNode?.name || ""}`;
        badge = "Shift = no wire";
        key = `me:${text}`;
      } else if (intent.kind === "module_body") {
        text = `Swap ${intent.targetNode?.name || ""} → ${intent.dragName} (preserves compatible wires)`;
        badge = "Release";
        key = `mb:${text}`;
      } else if (intent.kind === "wire_splice" && intent.wireTarget) {
        const wt = intent.wireTarget;
        text = `Splice ${intent.dragName} into ${wt.fromNode?.name || ""} → ${wt.toNode?.name || ""}`;
        badge = "Release";
        key = `ws:${text}`;
      }
    }
    if (key === this.lastDragHintKey) return;
    this.lastDragHintKey = key;
    this.setGlobalHint("mx-drag-intent", text, badge, Boolean(key));
  },

  onStageWindowUp(ev, cx, releasedButton = "left") {
    const d = this.drag;
    if (!d) return;
    const expectedBtn = d.button || "left";
    if (releasedButton && releasedButton !== expectedBtn) return;
    const shiftHeldOnUp = Boolean(ev?.modifiers?.shift ?? this.shiftDown);
    if (shiftHeldOnUp && d.dropIntent?.kind === "module_edge" && d.dropIntent.dockTarget?.autoWire) {
      d.dropIntent = {
        ...d.dropIntent,
        dockTarget: { ...d.dropIntent.dockTarget, autoWire: false },
      };
    }
    const dropCat = this.dragHoverCat;
    this.dragHoverCat = null;
    if (dropCat || d.kind === "palette" || d.kind === "node") {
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
    if (d.kind === "scroll_tap" || d.kind === "scroll_insp_out") {
      this.hoveredScrollbar = null;
    }
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
    const notifiedCanvas = d.kind === "wire" || d.kind === "unplug" || d.kind === "knife" || d.kind === "node" || d.kind === "resize_node" || d.kind === "scroll_tap" || Boolean(d.livePositions) || Boolean(d.wireTarget);
    if (notifiedCanvas) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    if (d.kind === "scroll_insp_out") {
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }

    if (d.kind === "pwire_move" || d.kind === "pwire_resize") {
      this.notifyPinnedWiresOnly(cx);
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
      if (!notifiedCanvas && d.kind !== "scroll_insp_out" && d.kind !== "scrub_stepper") {
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
      }
      return;
    }

    if (d.kind === "knife") {
      if (d.moved && (d.hitWireIds || []).length > 0) {
        this.dispatchCmd({ op: "delete_selection", node_ids: [], wire_ids: d.hitWireIds }, cx);
      }
      return;
    }

    if (d.kind === "term_block") {
      // If user dragged outside the canvas stage, cancel cleanly instead of spawning!
      if (d.moved && (d.snapGx == null || d.snapGy == null)) return;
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
        const cats = this.graph?.palette || [];
        const srcCat = cats.find(c => c.id === d.paletteNode?.family);
        if (dropCat.locked || srcCat?.locked || dropCat.id === d.paletteNode?.family) {
          return;
        }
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
      // If user dragged a palette card and released outside the canvas (e.g. back over browser/header), cancel!
      if (d.moved && !d.dropIntent && (d.snapGx == null || d.snapGy == null)) return;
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
        if (dropCat.locked) return;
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
  },

  cancelDrag(cx) {
    if (!this.drag) return;
    const kind = this.drag.kind;
    if (this.dragHoverCat || kind === "palette" || kind === "node") {
      this.dragHoverCat = null;
      try { if (this.palette) cx.notify(this.palette); } catch (_) {}
    }
    const clearedScrollbar = kind === "scroll_tap" || kind === "scroll_insp_out";
    if (clearedScrollbar) this.hoveredScrollbar = null;
    const needCanvas =
      kind === "unplug" ||
      kind === "pan" ||
      kind === "wire" ||
      kind === "knife" ||
      kind === "node" ||
      kind === "resize_node" ||
      kind === "scroll_tap" ||
      Boolean(this.drag.livePositions) ||
      Boolean(this.drag.wireTarget);
    this.drag = null;
    this.updateDragIntentHint(null);
    this.notifyOverlayOnly(cx);
    this.notifyRoot(cx);
    if (needCanvas) {
      try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
    }
    if (kind === "scroll_insp_out") {
      try { if (this.inspector) cx.notify(this.inspector); } catch (_) {}
    }
  },

};
