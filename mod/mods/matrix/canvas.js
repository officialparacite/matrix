// Main modular canvas view — Bitwig Grid Vector Canvas + Shared WYSIWYG NodeCard:
//   - Wires render ABOVE module bodies (translucent idle, 100% spotlight + glow on hover/select,
//     click-through passive GPU paths!) with Focus Spotlight dimming & Alt full-chain BFS trace
//   - 200ms traveling glowing signal pulse beads (0% idle CPU once settled) & trigger/empty dash hints
//   - Uses ONE shared `renderUnifiedNodeCard` from `./nodecard.js` (100% WYSIWYG parity with Mods Browser!)
//   - Complete unified Cursor State Matrix across every target & gesture
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  CANVAS_BG, BORDER, GRID_FINE, GRID_MINOR, GRID_MAJOR,
  MUTED, DIM, WHITE, CYAN, AMBER, RED, GRID_UNIT,
  sigColor, familyColor, alpha, gridSpecForZoom, nodeWorldRect, nodeScreenRect,
  cardPortMetrics, staticPortsForNode, portScreenPos, wireControlPoints, isFlushDocked,
  kindsCompatible, isForbiddenPair, bezierPointAndTangent, arrowTriangle,
  computeSpotlightState, minimapGeometry, safeText,
} from "./theme.js";
import { renderUnifiedNodeCard } from "./nodecard.js";

const MM_W = 204;
const MM_H = 118;
const MUTE_ACCENT = "#49544f";

export class CanvasView extends View {
  init(p) {
    this.host = p.host;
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

    // 2. Module bodies (cards + clickable Pre-Cord stubs; lifted/resized cards paint above other cards)
    const liftedCards = [];
    const preCordStubs = [];
    for (let i = 0; i < effNodes.length; i++) {
      const n = effNodes[i];
      const r = nodeScreenRect(n, cam);
      if (r.x + r.w < -180 || r.x > w + 180 || r.y + r.h < -180 || r.y > hPx + 180) {
        continue;
      }
      const dragRole = livePos ? (livePos.get(n.id)?.role || null) : null;
      const card = this.renderNodeCard(n, r, cam, dragRole, spotlight);
      if (dragRole === "drag" || dragRole === "resize") liftedCards.push(card);
      else layers.push(card);

      if (!n.bypassed && !dragRole && cam.zoom >= 0.30 && Array.isArray(n.pre_cords) && n.pre_cords.length > 0 && r.y > 16) {
        const pcH = Math.max(12, Math.round(18 * cam.zoom));
        const pcRow = h_flex()
          .absolute()
          .left(Math.round(r.x + Math.max(4, 8 * cam.zoom)))
          .top(Math.round(r.y - pcH - 2))
          .gap(Math.max(3, 5 * cam.zoom))
          .items_center();
        for (let j = 0; j < n.pre_cords.length; j++) {
          const v = n.pre_cords[j];
          pcRow.child(
            div()
              .id(`mx-pc-${n.id}-${j}`)
              .px(Math.max(3.5, 6 * cam.zoom))
              .py(Math.max(0.5, 1.5 * cam.zoom))
              .rounded(Math.max(2.5, 4 * cam.zoom))
              .bg(alpha("#16140c", 0.94))
              .border(1)
              .border_color(alpha(AMBER, 0.62))
              .text_size(Math.max(7, 10.5 * cam.zoom))
              .font_weight(600)
              .text_color(AMBER)
              .cursor_pointer()
              .on_mouse_down("left", (_ev, cx) => {
                cx.stop_propagation();
                h.promotePreCord(n.id, v, cx);
              })
              .child(safeText(`╌ ${v}`))
          );
        }
        preCordStubs.push(pcRow);
      }
    }
    for (let i = 0; i < preCordStubs.length; i++) layers.push(preCordStubs[i]);
    for (let i = 0; i < liftedCards.length; i++) layers.push(liftedCards[i]);

    // 3. Patch cords rendered ABOVE module bodies (Bitwig Z-Order, 100% click-through GPU paths!)
    const wireEls = this.buildWireLayers(wires, nodeMap, w, hPx, cam, h, spotlight);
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
      layers.push(this.renderMinimap(effNodes, cam, w, hPx));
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
    const drawPitch = (units, color) => {
      if (!units) return;
      const step = units * GRID_UNIT * cam.zoom;
      if (step < 10) return;
      const pb = PathBuilder.stroke(1);
      let any = false;
      const startCol = Math.floor(-cam.panX / step) - 1;
      const endCol = Math.ceil((w - cam.panX) / step) + 1;
      const startRow = Math.floor(-cam.panY / step) - 1;
      const endRow = Math.ceil((hPx - cam.panY) / step) + 1;
      for (let c = startCol; c <= endCol; c++) {
        const x = c * step + cam.panX;
        if (x >= 0 && x <= w) {
          pb.move_to(x, 0).line_to(x, hPx);
          any = true;
        }
      }
      for (let r = startRow; r <= endRow; r++) {
        const y = r * step + cam.panY;
        if (y >= 0 && y <= hPx) {
          pb.move_to(0, y).line_to(w, y);
          any = true;
        }
      }
      if (any) {
        const p = pb.build();
        if (p) out.push(window.paint_path(p, color).absolute().left(0).top(0).w(w).h(hPx));
      }
    };

    if (spec.fineUnits) drawPitch(spec.fineUnits, GRID_FINE);
    drawPitch(spec.minorUnits, GRID_MINOR);
    drawPitch(spec.majorUnits, GRID_MAJOR);
    return out;
  }

  buildWireLayers(wires, nodeMap, w, hPx, cam, h, spotlight) {
    const out = [];
    const z = cam.zoom;
    const unpluggedId = h.drag?.kind === "unplug" ? h.drag.wireId : null;
    const insertWireId = h.drag?.wireTarget?.wire?.id ?? null;
    const knifeHitIds = h.drag?.kind === "knife" ? (h.drag.hitWireIds || []) : [];
    const hoveredWireId = h.hoverTarget?.kind === "wire" ? h.hoverTarget.wire?.id : null;
    const selWires = h.sel.wireIds;
    const pulseT = h.pulsePhase || 0;

    const bgStrokes = new Map();
    const bgFills = new Map();
    const fgLayers = [];
    const adapterPills = [];
    const flushBridges = [];
    const pulseBeads = [];

    const baseStrokeW = Math.max(1.1, 2.8 * z);
    const arrowSz = Math.max(2.6, 7.8 * z);

    for (let i = 0; i < wires.length; i++) {
      const wire = wires[i];
      if (wire.id === unpluggedId) continue;
      const fn = nodeMap.get(wire.from_node);
      const tn = nodeMap.get(wire.to_node);
      if (!fn || !tn) continue;

      const p0 = portScreenPos(fn, wire.from_port, "out", cam);
      const p1 = portScreenPos(tn, wire.to_port, "in", cam);

      const minX = Math.min(p0.x, p1.x) - 100;
      const maxX = Math.max(p0.x, p1.x) + 100;
      const minY = Math.min(p0.y, p1.y) - 100;
      const maxY = Math.max(p0.y, p1.y) + 100;
      if (maxX < 0 || minX > w || maxY < 0 || minY > hPx) continue;

      const isKnifeCut = knifeHitIds.includes(wire.id);
      const isInsertTarget = wire.id === insertWireId;
      const isHovered = wire.id === hoveredWireId;
      const selected = selWires.includes(wire.id);
      const isSpot = spotlight.active && spotlight.wireIds.has(wire.id);
      const isDimmed = spotlight.active && !isSpot && !isKnifeCut && !isInsertTarget && !selected && !isHovered;

      const wState = wire.state || (wire.gated ? "gated" : wire.active ? "active" : "idle");
      const mutedWire = Boolean(fn.bypassed || tn.bypassed);
      const gatedWire = wState === "gated" || Boolean(wire.gated);
      const needsRun = wState === "needs_run";
      const ranEmpty = wState === "empty";
      const baseColor = needsRun ? AMBER : sigColor(wire.kind);

      if (isFlushDocked(fn, tn, p0, p1, z)) {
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
        continue;
      }

      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, z);
      const isForeground = isKnifeCut || isInsertTarget || selected || isHovered || isSpot;

      if (isForeground) {
        const hiCol = isKnifeCut ? RED : isInsertTarget ? CYAN : selected ? WHITE : baseColor;
        const fgStrokeW = baseStrokeW + Math.max(0.6, 1.0 * z);

        const halo = PathBuilder.stroke(Math.max(3.0, fgStrokeW * 2.6))
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (halo) fgLayers.push(window.paint_path(halo, alpha(hiCol, isHovered || selected ? 0.36 : 0.22)).absolute().left(0).top(0).w(w).h(hPx));

        const corePb = PathBuilder.stroke(fgStrokeW);
        if (needsRun || ranEmpty) {
          appendDashedBezier(corePb, p0, c1x, c1y, c2x, c2y, p1, 14);
        } else {
          corePb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);
        }
        const core = corePb.build();
        if (core) fgLayers.push(window.paint_path(core, hiCol).absolute().left(0).top(0).w(w).h(hPx));

        const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.54);
        const tri = PathBuilder.fill()
          .add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, Math.max(3.0, arrowSz * 1.12)), true)
          .build();
        if (tri) fgLayers.push(window.paint_path(tri, hiCol).absolute().left(0).top(0).w(w).h(hPx));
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

      if (pulseT > 0 && pulseT < 1 && wState === "active" && !mutedWire && !gatedWire && !isDimmed) {
        const bp = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, pulseT);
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
        const bp = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.36);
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

    for (const [color, sb] of bgStrokes.entries()) {
      const path = sb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, fb] of bgFills.entries()) {
      const path = fb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (let i = 0; i < fgLayers.length; i++) out.push(fgLayers[i]);
    for (let i = 0; i < flushBridges.length; i++) out.push(flushBridges[i]);
    for (let i = 0; i < pulseBeads.length; i++) out.push(pulseBeads[i]);
    for (let i = 0; i < adapterPills.length; i++) out.push(adapterPills[i]);

    if (spotlight.portKeys && spotlight.portKeys.size > 0) {
      const { dotSize } = cardPortMetrics(cam);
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

  renderNodeCard(node, rect, cam, dragRole = null, spotlight = null) {
    return renderUnifiedNodeCard({
      host: this.host,
      node,
      mode: "canvas",
      rect,
      cam,
      dragRole,
      spotlight,
      portWireStateFn: (n, p, side, spot) => this.portWireState(n, p, side, spot),
    });
  }

  renderMinimap(nodes, cam, canvasW, canvasH) {
    const h = this.host;
    const mm = minimapGeometry({ nodes }, cam, { w: canvasW, h: canvasH }, MM_W, MM_H);
    const items = [];

    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      const wr = nodeWorldRect(n);
      const p0 = mm.toMm(wr.x, wr.y);
      const p1 = mm.toMm(wr.x + wr.w, wr.y + wr.h);
      const sel = h.sel.nodeIds.includes(n.id);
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
