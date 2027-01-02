// Main modular canvas view — Bitwig Grid Vector Canvas + Shared WYSIWYG NodeCard:
//   - Wires render ABOVE module bodies (translucent idle, 100% spotlight + glow on hover/select,
//     click-through passive GPU paths!) with Focus Spotlight dimming & Alt full-chain BFS trace
//   - 200ms traveling glowing signal pulse beads (0% idle CPU once settled) & trigger/empty dash hints
//   - Uses ONE shared `renderUnifiedNodeCard` from `./nodecard.js` (100% WYSIWYG parity with Mods Browser!)
//   - Complete unified Cursor State Matrix across every target & gesture
import { View, div, PathBuilder } from "gpui-kit";
import { v_flex } from "gpui-base";
import {
  CANVAS_BG, BORDER, GRID_FINE, GRID_MINOR, GRID_MAJOR, MUTE_ACCENT,
  MUTED, DIM, WHITE, CYAN, AMBER, RED, GRID_UNIT,
  sigColor, familyColor, alpha, gridSpecForZoom, nodeWorldRect, nodeScreenRect,
  cardPortMetrics, staticPortsForNode, portScreenPos, wireControlPoints, isFlushDocked,
  kindsCompatible, isForbiddenPair, bezierPointAndTangent, arrowTriangle,
  computeSpotlightState, minimapGeometry, safeText,
} from "./theme.js";
import { renderUnifiedNodeCard } from "./nodecard.js";

const MM_W = 204;
const MM_H = 118;

export class CanvasView extends View {
  init(p) {
    this.host = p.host;
    this._gridCache = null;
    this.host?.registerChildCleanup?.(() => {
      this._gridCache = null;
    });
  }

  close() {
    this._gridCache = null;
  }

  render() {
    const h = this.host;
    const g = h.graph;
    const cam = h.camera;
    const w = Math.max(120, h.canvasSize.w || 960);
    const hPx = Math.max(120, h.canvasSize.h || 560);
    const rawNodes = g?.nodes || [];
    const wires = g?.wires || [];
    const isPanning = h.drag?.kind === "pan";
    const isDraggingNodes = h.drag?.kind === "node";
    const isResizingNode = h.drag?.kind === "resize_node";
    const panCursor = isPanning || h.panReady;
    const livePos = h.drag?.livePositions || null;
    const spotlight = computeSpotlightState(g, h.hoverTarget, h.sel, h.altDown);
    const selNodeSet = new Set(h.sel.nodeIds || []);
    const portMetrics = cardPortMetrics(cam);

    // Build effective node view with LIVE grid-quantized drag, resize & auto-push positions
    const effNodes = [];
    const nodeMap = new Map();
    for (let i = 0; i < rawNodes.length; i++) {
      const n = rawNodes[i];
      const lp = livePos ? livePos.get(n.id) : null;
      const eff = lp
        ? { ...n, gx: lp.gx, gy: lp.gy, gw: lp.gw ?? n.gw, gh: lp.gh ?? n.gh }
        : n;
      effNodes.push(eff);
      nodeMap.set(eff.id, eff);
    }

    const layers = [];

    // 1. 4-tier adaptive blueprint snap grid
    if (h.showGrid !== false) {
      const gridEls = this.buildAdaptiveGrid(w, hPx, cam);
      for (let i = 0; i < gridEls.length; i++) layers.push(gridEls[i]);
    }

    // 2. Module bodies (lifted/resized cards paint above other cards)
    const liftedCards = [];
    for (let i = 0; i < effNodes.length; i++) {
      const n = effNodes[i];
      const r = nodeScreenRect(n, cam);
      if (r.x + r.w < -180 || r.x > w + 180 || r.y + r.h < -180 || r.y > hPx + 180) {
        continue;
      }
      const dragRole = livePos ? (livePos.get(n.id)?.role || null) : null;
      const card = this.renderNodeCard(n, r, cam, dragRole, spotlight, selNodeSet, portMetrics);
      if (dragRole === "drag" || dragRole === "resize") liftedCards.push(card);
      else layers.push(card);
    }
    for (let i = 0; i < liftedCards.length; i++) layers.push(liftedCards[i]);

    // 3. Patch cords rendered ABOVE module bodies (Bitwig Z-Order, 100% click-through GPU paths!)
    const wireEls = this.buildWireLayers(wires, nodeMap, w, hPx, cam, h, spotlight, portMetrics);
    for (let i = 0; i < wireEls.length; i++) layers.push(wireEls[i]);

    // 4. Empty-canvas welcome
    if (effNodes.length === 0) {
      layers.push(
        div()
          .absolute()
          .left(0)
          .top(0)
          .w(w)
          .h(hPx)
          .flex()
          .items_center()
          .justify_center()
          .child(
            v_flex()
              .items_center()
              .gap(10)
              .px(30)
              .py(24)
              .rounded(11)
              .bg(alpha("#0f1914", 0.92))
              .border(1)
              .border_color(BORDER)
              .child(div().text_size(17).font_weight(700).text_color(WHITE).child("Empty Matrix Canvas"))
              .child(
                div()
                  .text_size(13.5)
                  .text_color(MUTED)
                  .child("Drag cat, grep, or Tap from the Mods Browser above · Click + New Node to design custom nodes")
              )
          )
      );
    }

    // 5. Floating live interactive Viewport Minimap (bottom-right)
    if (w >= 340 && hPx >= 200) {
      layers.push(this.renderMinimap(effNodes, cam, w, hPx, selNodeSet));
    }

    // 6. Subtle Hand-Pan / Alt-Trace indicator pill
    if (panCursor) {
      layers.push(
        div()
          .absolute()
          .left(14)
          .bottom(14)
          .px(12)
          .py(5)
          .rounded(6)
          .bg(alpha("#0d1a14", 0.92))
          .border(1)
          .border_color(CYAN)
          .text_size(12.5)
          .font_weight(600)
          .text_color(CYAN)
          .child(
            isPanning
              ? "✋ Panning canvas"
              : h.altDown && h.hoverTarget?.kind === "node"
                ? "⚡ Tracing full upstream/downstream chain"
                : "✋ Drag to pan · Alt+hover node = full chain"
          )
      );
    }

    const root = div()
      .id("mx-canvas-layer")
      .relative()
      .size_full()
      .bg(CANVAS_BG)
      .overflow_hidden()
      .on_mouse_down("left", (ev, cx) => h.onStageMouseDown(ev, cx))
      .on_mouse_down("right", (ev, cx) => h.onStageRightDown(ev, cx))
      .on_scroll_wheel((ev, cx) => h.onCanvasWheel(ev, cx))
      .children(layers);

    if (isResizingNode) return root.cursor_nwse_resize();
    if (isPanning || isDraggingNodes) return root.cursor_grabbing();
    if (panCursor) return root.cursor_grab();
    if (h.hoverTarget?.kind === "wire") return root.cursor_pointer();
    if (h.hoverTarget?.kind === "port") return root.cursor_crosshair();
    if (h.hoverTarget?.kind === "resize") return root.cursor_nwse_resize();
    return root.cursor_default();
  }

  buildAdaptiveGrid(w, hPx, cam) {
    const out = [];
    const spec = gridSpecForZoom(cam.zoom);
    const cacheKey = `${Math.round(w)}:${Math.round(hPx)}:${cam.zoom.toFixed(4)}`;
    if (!this._gridCache || this._gridCache.key !== cacheKey) {
      const tiers = [];
      const addTier = (units, color) => {
        if (!units) return;
        const step = units * GRID_UNIT * cam.zoom;
        if (step < 10) return;
        const pw = w + step * 2;
        const ph = hPx + step * 2;
        const pb = PathBuilder.stroke(1);
        let any = false;
        for (let x = 0; x <= pw; x += step) {
          pb.move_to(x, 0).line_to(x, ph);
          any = true;
        }
        for (let y = 0; y <= ph; y += step) {
          pb.move_to(0, y).line_to(pw, y);
          any = true;
        }
        const path = any ? pb.build() : null;
        if (path) tiers.push({ step, pw, ph, color, path });
      };
      if (spec.fineUnits) addTier(spec.fineUnits, GRID_FINE);
      addTier(spec.minorUnits, GRID_MINOR);
      addTier(spec.majorUnits, GRID_MAJOR);
      this._gridCache = { key: cacheKey, tiers };
    }
    const tiers = this._gridCache.tiers;
    for (let i = 0; i < tiers.length; i++) {
      const t = tiers[i];
      const ox = (((cam.panX % t.step) + t.step) % t.step) - t.step;
      const oy = (((cam.panY % t.step) + t.step) % t.step) - t.step;
      out.push(window.paint_path(t.path, t.color).absolute().left(ox).top(oy).w(t.pw).h(t.ph));
    }
    return out;
  }

  buildWireLayers(wires, nodeMap, w, hPx, cam, h, spotlight, portMetrics = null) {
    const out = [];
    const z = cam.zoom;
    const unpluggedId = h.drag?.kind === "unplug" ? h.drag.wireId : null;
    const insertWireId = h.drag?.wireTarget?.wire?.id ?? null;
    const knifeHitSet = h.drag?.kind === "knife" ? new Set(h.drag.hitWireIds || []) : null;
    const hoveredWireId = h.hoverTarget?.kind === "wire" ? h.hoverTarget.wire?.id : null;
    const selWireSet = new Set(h.sel.wireIds || []);
    const pulseT = h.pulsePhase || 0;

    const baseStrokeW = Math.max(1.1, 2.8 * z);
    const fgStrokeW = baseStrokeW + Math.max(0.6, 1.0 * z);
    const arrowSz = Math.max(2.6, 7.8 * z);

    const bgStrokes = new Map();
    const bgFills = new Map();
    const bgCasingPb = PathBuilder.stroke(baseStrokeW + Math.max(2.0, 3.0 * z));
    let hasBgCasing = false;
    // Batched foreground wire builders (4 shared layers total instead of 4 per wire!)
    const fgCasingPb = PathBuilder.stroke(fgStrokeW + Math.max(2.4, 3.4 * z));
    let hasFgCasing = false;
    const fgHalos = new Map();
    const fgCores = new Map();
    const fgFills = new Map();
    const adapterPills = [];
    const flushBridges = [];
    const pulseBeads = [];

    for (let i = 0; i < wires.length; i++) {
      const wire = wires[i];
      if (wire.id === unpluggedId) continue;
      const fn = nodeMap.get(wire.from_node);
      const tn = nodeMap.get(wire.to_node);
      if (!fn || !tn) continue;

      const p0 = portScreenPos(fn, wire.from_port, "out", cam);
      const p1 = portScreenPos(tn, wire.to_port, "in", cam);
      const flush = isFlushDocked(fn, tn, p0, p1, z);
      const ctrl = flush ? null : wireControlPoints(p0, p1, z);

      // Control-point-aware culling so backward-looping wires (`dx < 0`) never falsely cull!
      const minX = (ctrl ? Math.min(p0.x, p1.x, ctrl.c1x, ctrl.c2x) : Math.min(p0.x, p1.x)) - 48;
      const maxX = (ctrl ? Math.max(p0.x, p1.x, ctrl.c1x, ctrl.c2x) : Math.max(p0.x, p1.x)) + 48;
      const minY = (ctrl ? Math.min(p0.y, p1.y, ctrl.c1y, ctrl.c2y) : Math.min(p0.y, p1.y)) - 48;
      const maxY = (ctrl ? Math.max(p0.y, p1.y, ctrl.c1y, ctrl.c2y) : Math.max(p0.y, p1.y)) + 48;
      if (maxX < 0 || minX > w || maxY < 0 || minY > hPx) continue;

      const isKnifeCut = Boolean(knifeHitSet && knifeHitSet.has(wire.id));
      const isInsertTarget = wire.id === insertWireId;
      const isHovered = wire.id === hoveredWireId;
      const selected = selWireSet.has(wire.id);
      const isSpot = spotlight.active && spotlight.wireIds.has(wire.id);
      const isDimmed = spotlight.active && !isSpot && !isKnifeCut && !isInsertTarget && !selected && !isHovered;

      const wState = wire.state || (wire.gated ? "gated" : wire.active ? "active" : "idle");
      const mutedWire = Boolean(fn.bypassed || tn.bypassed);
      const gatedWire = wState === "gated" || Boolean(wire.gated);
      const needsRun = wState === "needs_run";
      const ranEmpty = wState === "empty";
      const baseColor = needsRun ? AMBER : sigColor(wire.kind);

      if (flush) {
        const hiCol = isKnifeCut ? RED : isInsertTarget ? CYAN : selected || isHovered ? WHITE : baseColor;
        const pillAlpha = isSpot || selected || isHovered || isKnifeCut || isInsertTarget
          ? 1.0
          : isDimmed
            ? 0.2
            : gatedWire
              ? 0.22
              : mutedWire
                ? 0.36
                : 0.82;
        const bx = Math.min(p0.x, p1.x);
        const bw = Math.max(8, Math.abs(p1.x - p0.x));
        const bh = Math.max(4, Math.round(7.5 * z));
        const by = Math.round((p0.y + p1.y) / 2 - bh / 2);
        flushBridges.push(
          div()
            .absolute()
            .left(Math.round(bx))
            .top(by)
            .w(Math.round(bw))
            .h(bh)
            .rounded_full()
            .bg(alpha(hiCol, pillAlpha))
            .border(Math.max(0.75, 1.2 * z))
            .border_color(selected || isHovered || isKnifeCut ? WHITE : alpha(WHITE, pillAlpha * 0.65))
        );
      } else {
        const { c1x, c1y, c2x, c2y } = ctrl;
        const isForeground = isKnifeCut || isInsertTarget || selected || isHovered || isSpot;

        if (isForeground) {
          const hiCol = isKnifeCut ? RED : isInsertTarget ? CYAN : selected ? WHITE : baseColor;
          fgCasingPb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);
          hasFgCasing = true;

          const haloCol = alpha(hiCol, isHovered || selected ? 0.28 : 0.18);
          let hb = fgHalos.get(haloCol);
          if (!hb) {
            hb = PathBuilder.stroke(Math.max(3.0, fgStrokeW * 2.5));
            fgHalos.set(haloCol, hb);
          }
          hb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);

          let cb = fgCores.get(hiCol);
          if (!cb) {
            cb = PathBuilder.stroke(fgStrokeW);
            fgCores.set(hiCol, cb);
          }
          if (needsRun || ranEmpty) {
            appendDashedBezier(cb, p0, c1x, c1y, c2x, c2y, p1, 14);
          } else {
            cb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);
          }

          let fb = fgFills.get(hiCol);
          if (!fb) {
            fb = PathBuilder.fill();
            fgFills.set(hiCol, fb);
          }
          const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.54);
          fb.add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, Math.max(3.0, arrowSz * 1.12)), true);
        } else {
          const wireAlpha = isDimmed
            ? 0.15
            : gatedWire
              ? 0.16
              : mutedWire
                ? 0.28
                : ranEmpty
                  ? 0.32
                  : needsRun
                    ? 0.65
                    : wState === "active"
                      ? 0.72
                      : 0.58;
          const color = alpha(baseColor, wireAlpha);

          if (!isDimmed && !gatedWire && !needsRun && !ranEmpty) {
            bgCasingPb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);
            hasBgCasing = true;
          }
          let sb = bgStrokes.get(color);
          if (!sb) {
            sb = PathBuilder.stroke(baseStrokeW);
            bgStrokes.set(color, sb);
          }
          if (needsRun || ranEmpty) {
            appendDashedBezier(sb, p0, c1x, c1y, c2x, c2y, p1, 14);
          } else {
            sb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);
          }

          let fb = bgFills.get(color);
          if (!fb) {
            fb = PathBuilder.fill();
            bgFills.set(color, fb);
          }
          const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.54);
          fb.add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, arrowSz), true);
        }
      }

      if (pulseT > 0 && pulseT < 1 && wState === "active" && !mutedWire && !gatedWire && !isDimmed) {
        const bp = flush
          ? { x: p0.x + (p1.x - p0.x) * pulseT, y: p0.y + (p1.y - p0.y) * pulseT }
          : bezierPointAndTangent(p0.x, p0.y, ctrl.c1x, ctrl.c1y, ctrl.c2x, ctrl.c2y, p1.x, p1.y, pulseT);
        const beadR = Math.max(4, 7.5 * z);
        pulseBeads.push(
          div()
            .absolute()
            .left(Math.round(bp.x - beadR * 1.6))
            .top(Math.round(bp.y - beadR * 1.6))
            .w(Math.round(beadR * 3.2))
            .h(Math.round(beadR * 3.2))
            .rounded_full()
            .bg(alpha(baseColor, 0.35))
            .flex()
            .items_center()
            .justify_center()
            .child(
              div()
                .w(Math.round(beadR * 1.5))
                .h(Math.round(beadR * 1.5))
                .rounded_full()
                .bg(WHITE)
                .border(Math.max(1, 1.5 * z))
                .border_color(baseColor)
            )
        );
      }

      if (wire.adapter_label && z >= 0.44 && !isDimmed) {
        const bp = flush
          ? { x: (p0.x + p1.x) / 2, y: (p0.y + p1.y) / 2 - 10 * z }
          : bezierPointAndTangent(p0.x, p0.y, ctrl.c1x, ctrl.c1y, ctrl.c2x, ctrl.c2y, p1.x, p1.y, 0.36);
        const bFs = Math.max(2.8, 10.5 * z);
        adapterPills.push(
          div()
            .absolute()
            .left(Math.round(bp.x - 16 * z))
            .top(Math.round(bp.y - 10 * z))
            .px(Math.max(2, 5.5 * z))
            .py(Math.max(0.5, 1.2 * z))
            .rounded(Math.max(2, 4.5 * z))
            .bg("#0b1712e8")
            .border(Math.max(0.5, 1.0 * z))
            .border_color(alpha(AMBER, gatedWire ? 0.3 : 0.72))
            .text_size(bFs)
            .font_weight(600)
            .text_color(gatedWire ? DIM : AMBER)
            .child(safeText(wire.adapter_label))
        );
      }
    }

    if (hasBgCasing) {
      const cPath = bgCasingPb.build();
      if (cPath) out.push(window.paint_path(cPath, alpha("#030604", 0.78)).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, sb] of bgStrokes.entries()) {
      const path = sb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, fb] of bgFills.entries()) {
      const path = fb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    if (hasFgCasing) {
      const p = fgCasingPb.build();
      if (p) out.push(window.paint_path(p, alpha("#030604", 0.82)).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, hb] of fgHalos.entries()) {
      const p = hb.build();
      if (p) out.push(window.paint_path(p, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, cb] of fgCores.entries()) {
      const p = cb.build();
      if (p) out.push(window.paint_path(p, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, fb] of fgFills.entries()) {
      const p = fb.build();
      if (p) out.push(window.paint_path(p, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (let i = 0; i < flushBridges.length; i++) out.push(flushBridges[i]);
    for (let i = 0; i < pulseBeads.length; i++) out.push(pulseBeads[i]);
    for (let i = 0; i < adapterPills.length; i++) out.push(adapterPills[i]);

    if (spotlight.portKeys && spotlight.portKeys.size > 0) {
      const { dotSize } = portMetrics || cardPortMetrics(cam);
      const ringSz = Math.max(dotSize + 6, Math.round((22 * z) / 2) * 2);
      const ringBorder = Math.max(1, Math.round(2 * z));
      for (const pk of spotlight.portKeys) {
        const parts = pk.split(":");
        const nid = Number(parts[0]);
        const side = parts[1];
        const pid = parts.slice(2).join(":");
        const n = nodeMap.get(nid);
        if (!n) continue;
        const p = staticPortsForNode(n, side).find(x => x.id === pid);
        if (!p) continue;
        const pos = portScreenPos(n, pid, side, cam);
        const col = sigColor(p.kind);
        out.push(
          div()
            .absolute()
            .left(Math.round(pos.x) - ringSz / 2)
            .top(Math.round(pos.y) - ringSz / 2)
            .w(ringSz)
            .h(ringSz)
            .rounded_full()
            .bg(alpha(col, 0.24))
            .border(ringBorder)
            .border_color(WHITE)
        );
      }
    }

    return out;
  }

  portWireState(node, port, side, spotlight) {
    const h = this.host;
    const d = h.drag;
    if (d && (d.kind === "wire" || d.kind === "unplug")) {
      if (d.fromNodeId === node.id) return "dim";
      const wantSide = d.fromSide === "out" ? "in" : "out";
      if (side !== wantSide) return "dim";
      const ok = side === "in"
        ? kindsCompatible(d.wireKind, port.kind) && !isForbiddenPair(h.graph, d.fromNodeId, node.id)
        : kindsCompatible(port.kind, d.wireKind) && !isForbiddenPair(h.graph, node.id, d.fromNodeId);
      return ok ? "valid" : "dim";
    }
    if (spotlight?.portKeys?.has(`${node.id}:${side}:${port.id}`)) {
      return "valid";
    }
    return "normal";
  }

  renderNodeCard(node, rect, cam, dragRole = null, spotlight = null, selNodeSet = null, portMetrics = null) {
    return renderUnifiedNodeCard({
      host: this.host,
      node,
      mode: "canvas",
      rect,
      cam,
      dragRole,
      spotlight,
      selNodeSet,
      portMetrics,
      portWireStateFn: (n, p, side, spot) => this.portWireState(n, p, side, spot),
    });
  }

  renderMinimap(nodes, cam, canvasW, canvasH, selNodeSet = null) {
    const h = this.host;
    const mm = minimapGeometry({ nodes }, cam, { w: canvasW, h: canvasH }, MM_W, MM_H);
    const items = [];

    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      const wr = nodeWorldRect(n);
      const p0 = mm.toMm(wr.x, wr.y);
      const p1 = mm.toMm(wr.x + wr.w, wr.y + wr.h);
      const sel = selNodeSet ? selNodeSet.has(n.id) : h.sel.nodeIds.includes(n.id);
      const col = n.bypassed ? MUTE_ACCENT : familyColor(n.family);
      items.push(
        div()
          .absolute()
          .left(Math.round(p0.x))
          .top(Math.round(p0.y))
          .w(Math.max(5, Math.round(p1.x - p0.x)))
          .h(Math.max(3, Math.round(p1.y - p0.y)))
          .rounded(2)
          .bg(alpha(col, sel ? 0.95 : 0.68))
          .when(sel, el => el.border(1).border_color(WHITE))
      );
    }

    items.push(
      div()
        .absolute()
        .left(Math.round(mm.vp.x))
        .top(Math.round(mm.vp.y))
        .w(Math.round(mm.vp.w))
        .h(Math.round(mm.vp.h))
        .rounded(2)
        .bg(alpha(CYAN, 0.12))
        .border(1.5)
        .border_color(CYAN)
    );

    const mmEl = div()
      .id("mx-minimap")
      .absolute()
      .right(14)
      .bottom(14)
      .w(MM_W)
      .h(MM_H)
      .rounded(8)
      .bg("#09120de8")
      .border(1)
      .border_color(BORDER)
      .overflow_hidden()
      .on_mouse_down("left", (ev, cx) => {
        cx.stop_propagation();
        h.startMinimapDrag(ev, MM_W, MM_H, cx);
      })
      .on_mouse_down("right", (_ev, cx) => cx.stop_propagation())
      .on_scroll_wheel((_ev, cx) => cx.stop_propagation())
      .children(items);

    return h.drag?.kind === "minimap" ? mmEl.cursor_grabbing() : mmEl.cursor_grab();
  }
}

function appendDashedBezier(pb, p0, c1x, c1y, c2x, c2y, p1, dashes = 14) {
  const segs = Math.max(6, dashes);
  for (let s = 0; s < segs; s += 2) {
    const t0 = s / segs;
    const t1 = Math.min(1, (s + 1.15) / segs);
    const a = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, t0);
    const b = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, t1);
    pb.move_to(a.x, a.y).line_to(b.x, b.y);
  }
}
