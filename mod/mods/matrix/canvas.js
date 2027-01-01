// Main modular canvas view — Bitwig Grid Vector Canvas + Generic KDL Layout Renderer:
//   - Wires render ABOVE module bodies (translucent idle, 100% spotlight + glow on hover/select,
//     click-through passive GPU paths!) with Focus Spotlight dimming & Alt full-chain BFS trace
//   - 200ms traveling glowing signal pulse beads (0% idle CPU once settled) & trigger/empty dash hints
//   - Generic recursive KDL `layout { row { ... } column { ... } }` faceplate renderer
//   - Resizable `Tap` card (bottom-right nwse corner grip + double-click Compact <-> Large)
//     with hover-highlighted mouse-draggable vertical scrollbar & dynamic line count
//   - Complete unified Cursor State Matrix across every target & gesture
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Input } from "gpui-base";
import {
  CANVAS_BG, CARD_BG, CARD_SEL, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI,
  GRID_FINE, GRID_MINOR, GRID_MAJOR, FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, VIOLET, RED,
  GRID_UNIT, CARD_HEADER_H, CARD_FOOTER_H, EFFECT_META,
  sigColor, familyColor, alpha, gridSpecForZoom, nodeWorldRect, nodeScreenRect,
  cardPortMetrics, staticPortsForNode, portScreenPos, wireControlPoints, isFlushDocked,
  kindsCompatible, isForbiddenPair, bezierPointAndTangent, arrowTriangle,
  computeSpotlightState, minimapGeometry, formatBytes, safeText, truncate,
} from "./theme.js";

const MM_W = 204;
const MM_H = 118;
const MUTE_GRAY = "#7a8881";
const MUTE_ACCENT = "#49544f";
const MUTE_BORDER = "#37423d";
const MUTE_BG = "#0d110f";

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
    //    Pass A: idle/dimmed translucent cables  ->  Pass B: 100% spotlighted/active cables + pulses + jack halos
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
                  .child("Drag cat, grep, or Tap above · Click + New (.kdl) to design custom nodes · Double-click canvas for Quick-Add")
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

    // Unified Cursor State Matrix on Canvas Stage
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

    // Two-pass buckets so dimmed cables ALWAYS paint beneath spotlighted 100% cables!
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

      // Flush docked bridge pill across zero-gap abutting cards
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

        // Soft outer glow halo
        const halo = PathBuilder.stroke(Math.max(3.0, fgStrokeW * 2.6))
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (halo) fgLayers.push(window.paint_path(halo, alpha(hiCol, isHovered || selected ? 0.36 : 0.22)).absolute().left(0).top(0).w(w).h(hPx));

        // Crisp 100% foreground cable (dashed if needs_run or empty!)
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
        // Translucent idle / dimmed background cable above modules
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

      // 200ms traveling glowing signal pulse bead on active populated wires!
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

      // Compact adapter tags ONLY (`$VAR`, `$((…))`, `2>&1`, `lines`, `printf`) — NO idle line-count pills!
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

    // Paint background translucent cables first
    for (const [color, sb] of bgStrokes.entries()) {
      const path = sb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, fb] of bgFills.entries()) {
      const path = fb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    // Paint 100% foreground spotlighted cables & glow on top
    for (let i = 0; i < fgLayers.length; i++) out.push(fgLayers[i]);
    for (let i = 0; i < flushBridges.length; i++) out.push(flushBridges[i]);
    for (let i = 0; i < pulseBeads.length; i++) out.push(pulseBeads[i]);
    for (let i = 0; i < adapterPills.length; i++) out.push(adapterPills[i]);

    // Paint crisp, strictly centered, even-integer port-jack halos over endpoints of hovered wire / port!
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
    const h = this.host;
    const z = cam.zoom;
    const selected = h.sel.nodeIds.includes(node.id);
    const isLifted = dragRole === "drag";
    const isResizing = dragRole === "resize";
    const isPushed = dragRole === "push";
    const isNodeHovered = h.hoverTarget?.kind === "node" && h.hoverTarget.node?.id === node.id;
    const rawFamCol = familyColor(node.family);
    const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
    const portsIn = staticPortsForNode(node, "in");
    const portsOut = staticPortsForNode(node, "out");
    const scope = h.graph?.scopes?.[node.id] || h.graph?.scopes?.[String(node.id)];
    const isTapNode = node.node_type === "probe" || (Array.isArray(node.layout) && node.layout.some(it => it.kind === "tap"));
    const isStartNode = node.node_type === "start";
    const isOutNode = node.node_type === "out";
    const isBypassed = Boolean(node.bypassed);
    const isUnrouted = !isBypassed && Boolean(node.unrouted);
    const isSoloed = Boolean(node.soloed);
    const needsTrigger = Boolean(node.needs_trigger);
    const lifecycle = scope?.lifecycle || (isBypassed ? "muted" : "idle");
    const isGated = !isBypassed && !isSoloed && lifecycle === "gated";
    const famCol = isSoloed
      ? CYAN
      : isBypassed
        ? MUTE_ACCENT
        : isStartNode
          ? GREEN
          : isOutNode
            ? CYAN
            : isGated
              ? "#3c4b44"
              : isUnrouted
                ? alpha(rawFamCol, 0.52)
                : rawFamCol;

    const { borderW, padOuter, dotSize, headerH, footerH } = cardPortMetrics(cam);
    const cardRadius = Math.max(2.5, 11 * z);
    const cardBorder = borderW;
    const dotBorder = Math.max(1, Math.round(2 * z));
    const titleFs = Math.max(2.8, 15 * z);
    const summaryFs = Math.max(2.4, 12 * z);
    const tagFs = Math.max(2.2, 11 * z);
    const portFs = Math.max(2.4, 12 * z);
    const footFs = Math.max(2.4, 11.5 * z);

    const header = h_flex()
      .w_full()
      .h(headerH)
      .flex_none()
      .px(Math.max(2.5, 10 * z))
      .gap(Math.max(2, 6 * z))
      .items_center()
      .justify_between()
      .border_b(Math.max(0.5, 1 * z))
      .border_color(isBypassed || isGated ? BORDER_SUBTLE : selected ? alpha(famCol, 0.65) : alpha(famCol, 0.25))
      .child(
        h_flex()
          .items_center()
          .gap(Math.max(2, 6 * z))
          .flex_1()
          .min_w(0)
          .overflow_hidden()
          .child(
            div()
              .flex_none()
              .text_size(titleFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : WHITE)
              .child(safeText(node.name))
          )
          .when(Boolean(node.summary), el =>
            el.child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(summaryFs)
                .text_color(isBypassed ? "#54605a" : MUTED)
                .child(safeText(node.summary))
            )
          )
      )
      .child(
        h_flex()
          .flex_none()
          .items_center()
          .gap(Math.max(1.5, 4.5 * z))
          .when(isSoloed, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(CYAN, 0.28))
                .border(Math.max(0.5, 1.1 * z))
                .border_color(CYAN)
                .text_size(tagFs)
                .font_weight(700)
                .text_color(CYAN)
                .child("◉ SOLO")
            )
          )
          .when(!isSoloed && isGated, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(AMBER, 0.12))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(AMBER, 0.35))
                .text_size(tagFs)
                .font_weight(600)
                .text_color(alpha(AMBER, 0.85))
                .child("⊘ gated")
            )
          )
          .when(isBypassed, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(MUTE_GRAY, 0.16))
                .border(Math.max(0.5, 1 * z))
                .border_color(MUTE_BORDER)
                .text_size(tagFs)
                .font_weight(600)
                .text_color(MUTE_GRAY)
                .child("muted")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && needsTrigger, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(AMBER, 0.22))
                .border(Math.max(0.5, 1.0 * z))
                .border_color(AMBER)
                .text_size(tagFs)
                .font_weight(700)
                .text_color(AMBER)
                .child("⚡ ^R")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && !needsTrigger && node.node_type === "block", e2 => {
            const isPinned = node.source_mode === "pinned" && node.has_spool;
            const col = isPinned ? AMBER : CYAN;
            return e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(col, 0.18))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(col, 0.6))
                .text_size(tagFs)
                .font_weight(700)
                .text_color(col)
                .child(isPinned ? "🔒 PINNED" : "⚡ LIVE")
            );
          })
          .when(!isBypassed && !isSoloed && !isGated && !needsTrigger && node.node_type !== "block" && Boolean(node.pin_label), e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(CYAN, 0.18))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(CYAN, 0.55))
                .text_size(tagFs)
                .font_weight(600)
                .text_color(CYAN)
                .child("pinned")
            )
          )
          .when(!isBypassed && !isGated && node.can_dive, e2 =>
            e2.child(
              div()
                .id(`mx-dive-${node.id}`)
                .px(Math.max(2, 6.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(VIOLET, 0.24))
                .border(Math.max(0.5, 1.1 * z))
                .border_color(alpha(VIOLET, 0.85))
                .text_size(tagFs)
                .font_weight(700)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_ev, cx) => {
                  cx.stop_propagation();
                  h.diveSubGrid(node.id, null, cx);
                })
                .child("↘ Dive")
            )
          )
          .when(!isBypassed && !isGated && node.can_split, e2 =>
            e2.child(
              div()
                .id(`mx-split-${node.id}`)
                .px(Math.max(2, 7 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(AMBER, 0.22))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(AMBER, 0.75))
                .text_size(tagFs)
                .font_weight(600)
                .text_color(AMBER)
                .cursor_pointer()
                .on_mouse_down("left", (_ev, cx) => {
                  cx.stop_propagation();
                  h.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
                })
                .child("Split")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && isUnrouted, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(DIM, 0.22))
                .border(Math.max(0.5, 1 * z))
                .border_color(BORDER)
                .text_size(tagFs)
                .font_weight(600)
                .text_color(MUTED)
                .child("unrouted")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && !isUnrouted && isStartNode, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(GREEN, 0.22))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(GREEN, 0.7))
                .text_size(tagFs)
                .font_weight(700)
                .text_color(GREEN)
                .child("▶ IN")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && !isUnrouted && isOutNode, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(CYAN, 0.24))
                .border(Math.max(0.5, 1 * z))
                .border_color(alpha(CYAN, 0.75))
                .text_size(tagFs)
                .font_weight(700)
                .text_color(CYAN)
                .child("⇥ OUT")
            )
          )
          .when(!isBypassed && !isSoloed && !isGated && !isUnrouted && !isStartNode && !isOutNode && !needsTrigger && node.node_type !== "block" && !node.pin_label && !node.can_split && !node.can_dive, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(isTapNode ? CYAN : eff.color, 0.16))
                .text_size(tagFs)
                .font_weight(600)
                .text_color(isTapNode ? CYAN : eff.color)
                .child(isTapNode ? (isNodeHovered ? "dbl-click size" : "tap") : eff.label)
            )
          )
          .when(!isStartNode && !isOutNode && z >= 0.42, e2 => {
            const edOpen = Boolean(h.floatingEditors?.some(fe => fe.nodeId === node.id));
            return e2.child(
              div()
                .id(`mx-card-edit-${node.id}`)
                .px(Math.max(2, 5.5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(edOpen ? alpha(CYAN, 0.28) : alpha(INPUT_BG, 0.9))
                .border(Math.max(0.5, 1 * z))
                .border_color(edOpen ? CYAN : BORDER_SUBTLE)
                .text_size(tagFs)
                .font_weight(700)
                .text_color(edOpen ? WHITE : MUTED)
                .cursor_pointer()
                .on_mouse_down("left", (ev, cx) => {
                  cx.stop_propagation();
                  h.openFloatingEditor(node, { tab: "bash", keepOthers: Boolean(ev?.modifiers?.shift) }, cx);
                })
                .child("✎")
            );
          })
          .when(z >= 0.42, e2 => {
            const helpOpen = Boolean(h.floatingEditors?.some(fe => fe.nodeId === node.id && fe.tab === "help"));
            return e2.child(
              div()
                .id(`mx-card-help-${node.id}`)
                .px(Math.max(2, 5 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(helpOpen ? alpha(AMBER, 0.24) : alpha(INPUT_BG, 0.9))
                .border(Math.max(0.5, 1 * z))
                .border_color(helpOpen ? AMBER : BORDER_SUBTLE)
                .text_size(tagFs)
                .font_weight(700)
                .text_color(helpOpen ? AMBER : MUTED)
                .cursor_pointer()
                .on_mouse_down("left", (ev, cx) => {
                  cx.stop_propagation();
                  h.openFloatingEditor(node, { tab: "help", keepOthers: Boolean(ev?.modifiers?.shift) }, cx);
                })
                .child("?")
            );
          })
      );

    // Left / Right port columns (exact `padOuter` matching `portScreenPos`!)
    const leftPortCol = v_flex()
      .flex_none()
      .h_full()
      .pl(padOuter)
      .pr(Math.max(1.5, 4.5 * z))
      .justify_around();

    for (let i = 0; i < portsIn.length; i++) {
      const p = portsIn[i];
      const pCol = isBypassed ? MUTE_GRAY : sigColor(p.kind);
      const wState = this.portWireState(node, p, "in", spotlight);
      leftPortCol.child(
        h_flex()
          .id(`mx-port-${node.id}-in-${p.id}`)
          .items_center()
          .gap(Math.max(1.5, 5.5 * z))
          .cursor_crosshair()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.onPortMouseDown(node, p, "in", ev, cx);
          })
          .child(portJack(dotSize, dotBorder, pCol, p.connected, wState))
          .when(!isTapNode, el =>
            el.child(
              div()
                .text_size(portFs)
                .font_weight(wState === "valid" ? 700 : 500)
                .text_color(
                  wState === "dim"
                    ? alpha(DIM, 0.35)
                    : wState === "valid"
                      ? WHITE
                      : isBypassed
                        ? "#5c6862"
                        : p.connected ? WHITE : MUTED
                )
                .whitespace_nowrap()
                .child(safeText(p.label))
            )
          )
      );
    }

    const rightPortCol = v_flex()
      .flex_none()
      .h_full()
      .pr(padOuter)
      .pl(Math.max(1.5, 4.5 * z))
      .items_end()
      .justify_around();

    for (let i = 0; i < portsOut.length; i++) {
      const p = portsOut[i];
      const pCol = isBypassed ? MUTE_GRAY : sigColor(p.kind);
      const wState = this.portWireState(node, p, "out", spotlight);
      rightPortCol.child(
        h_flex()
          .id(`mx-port-${node.id}-out-${p.id}`)
          .items_center()
          .gap(Math.max(1.5, 5.5 * z))
          .cursor_crosshair()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.onPortMouseDown(node, p, "out", ev, cx);
          })
          .when(!isTapNode, el =>
            el.child(
              div()
                .text_size(portFs)
                .font_weight(wState === "valid" ? 700 : 500)
                .text_color(
                  wState === "dim"
                    ? alpha(DIM, 0.35)
                    : wState === "valid"
                      ? WHITE
                      : isBypassed
                        ? "#5c6862"
                        : p.connected ? WHITE : MUTED
                )
                .whitespace_nowrap()
                .child(safeText(p.label))
            )
          )
          .child(portJack(dotSize, dotBorder, pCol, p.connected, wState))
      );
    }

    const bodyH = Math.max(20, rect.h - headerH - footerH);
    const centerBody = isTapNode
      ? this.renderTapFaceplate(node, bodyH, cam, scope)
      : isStartNode
        ? this.renderInFaceplate(cam, scope)
        : this.renderKdlFaceplate(node, cam, famCol, scope, isBypassed);

    const bodyRow = h_flex()
      .flex_1()
      .w_full()
      .min_h(0)
      .overflow_hidden()
      .items_center()
      .when(portsIn.length > 0, el => el.child(leftPortCol))
      .child(centerBody)
      .when(portsOut.length > 0, el => el.child(rightPortCol));

    // Footer status strip with 4-state lifecycle LED + timing
    const hasErr = !isBypassed && !isGated && (lifecycle === "done_err" || Boolean(scope?.stderr_head?.length) || (scope?.exit_code != null && scope.exit_code !== 0));
    const ledCol = isBypassed
      ? MUTE_ACCENT
      : isGated
        ? alpha(AMBER, 0.55)
        : scope?.pinned
          ? CYAN
          : needsTrigger
            ? AMBER
            : node.effect === "changes"
              ? ORANGE
              : hasErr
                ? RED
                : lifecycle === "done_ok" || scope?.exit_code === 0
                  ? GREEN
                  : DIM;
    const msText = !isBypassed && !isGated && scope?.duration_ms != null ? `${scope.duration_ms}ms` : "";
    const statusText = isBypassed
      ? "muted · pass-through"
      : isGated
        ? `⊘ ${scope?.status_text || "gated"}`
        : needsTrigger
          ? "⚡ Press ^R to run"
          : (scope?.status_text || node.badge || truncate(node.bash, 30));
    const statusCol = isBypassed
      ? "#5c6862"
      : isGated
        ? alpha(AMBER, 0.72)
        : hasErr
          ? RED
          : needsTrigger
            ? AMBER
            : node.effect === "changes"
              ? ORANGE
              : lifecycle === "done_ok" || scope?.out_lines > 0
                ? GREEN
                : DIM;
    const ledSz = Math.max(2.5, 7 * z);

    const footer = h_flex()
      .w_full()
      .h(footerH)
      .flex_none()
      .px(Math.max(2.5, 10 * z))
      .gap(Math.max(2, 6 * z))
      .items_center()
      .justify_between()
      .border_t(Math.max(0.5, 1 * z))
      .border_color(BORDER_SUBTLE)
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(Math.max(2, 6 * z))
          .child(div().w(ledSz).h(ledSz).flex_none().rounded_full().bg(ledCol))
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(footFs)
              .text_color(statusCol)
              .child(safeText(statusText || node.bash || ""))
          )
      )
      .when(Boolean(msText), el =>
        el.child(
          div()
            .flex_none()
            .pr(node.resizable ? Math.max(6, 14 * z) : 0)
            .text_size(Math.max(2, 10.5 * z))
            .text_color(DIM)
            .child(msText)
        )
      );

    const cardBg = isLifted || isResizing
      ? (isBypassed ? "#141a17" : "#1f392c")
      : selected
        ? (isBypassed ? "#151b18" : CARD_SEL)
        : isBypassed
          ? MUTE_BG
          : isGated
            ? "#0b100e"
            : isUnrouted
              ? "#0d1410"
              : isStartNode
                ? "#0b1913"
                : isOutNode
                  ? "#09171a"
                  : isTapNode
                    ? "#09130e"
                    : node.is_frame
                      ? alpha("#151123", 0.96)
                      : CARD_BG;

    const cardBorderCol = isLifted || isResizing
      ? WHITE
      : isSoloed
        ? CYAN
        : isPushed
          ? AMBER
          : selected
            ? WHITE
            : isBypassed
              ? MUTE_BORDER
              : isGated
                ? "#2f3d36"
                : isUnrouted
                  ? "#283a31"
                  : isStartNode
                    ? alpha(GREEN, 0.9)
                    : isOutNode
                      ? alpha(CYAN, 0.94)
                      : node.effect === "changes"
                        ? alpha(ORANGE, 0.94)
                        : isTapNode
                          ? alpha(CYAN, 0.9)
                          : node.is_frame
                            ? alpha(VIOLET, 0.88)
                            : alpha(famCol, 0.86);

    const isResizeCornerHot = isResizing || (h.hoverTarget?.kind === "resize" && h.hoverTarget.node?.id === node.id);
    const gripSz = Math.max(12, Math.round(18 * z));

    const card = div()
      .id(`mx-node-${node.id}`)
      .absolute()
      .left(Math.round(rect.x))
      .top(Math.round(rect.y))
      .w(Math.max(18, Math.round(rect.w)))
      .h(Math.max(12, Math.round(rect.h)))
      .rounded(cardRadius)
      .bg(cardBg)
      .border(cardBorder)
      .border_color(cardBorderCol)
      .overflow_hidden()
      .on_mouse_down("left", (ev, cx) => {
        if (ev?.modifiers?.alt) return;
        cx.stop_propagation();
        h.startNodeDrag(node, ev, cx);
      })
      .child(
        v_flex()
          .size_full()
          .child(header)
          .child(bodyRow)
          .child(footer)
      )
      .when(Boolean(node.resizable), el =>
        el.child(
          div()
            .id(`mx-resize-${node.id}`)
            .absolute()
            .right(0)
            .bottom(0)
            .w(gripSz)
            .h(gripSz)
            .flex()
            .items_end()
            .justify_end()
            .pr(Math.max(2, 3.5 * z))
            .pb(Math.max(1.5, 2.5 * z))
            .bg(isResizeCornerHot ? alpha(CYAN, 0.22) : "#00000000")
            .cursor_nwse_resize()
            .on_mouse_down("left", (ev, cx) => {
              cx.stop_propagation();
              h.startNodeResizeDrag(node, ev, cx);
            })
            .child(
              div()
                .text_size(Math.max(7, 10.5 * z))
                .font_weight(700)
                .text_color(isResizeCornerHot ? CYAN : alpha(MUTED, 0.65))
                .child("◢")
            )
        )
      );

    return (isLifted || isResizing) ? card.cursor_grabbing() : card.cursor_grab();
  }

  /**
   * Resizable `Tap` faceplate (`Live stream tap`) with dynamic line count +
   * hover-highlighted, mouse-draggable vertical scrollbar!
   */
  renderTapFaceplate(node, bodyH, cam, scope) {
    const h = this.host;
    const z = cam.zoom;
    const padX = Math.max(2.5, 8.5 * z);
    const padY = Math.max(2, 6 * z);
    const lineFs = Math.max(2.4, 12 * z);
    const metaFs = Math.max(2.2, 10.5 * z);
    const outLines = scope?.out_head || [];
    const errLines = scope?.stderr_head || [];
    const code = scope?.exit_code;
    const bytesTxt = scope ? formatBytes(scope.out_bytes || 0) : "";
    const smode = scope?.scope_mode || "stream";

    const modeCol = smode === "stderr"
      ? RED
      : smode === "value"
        ? AMBER
        : smode === "status"
          ? (code === 0 ? GREEN : RED)
          : CYAN;
    const modeTag = smode === "stderr"
      ? "STDERR"
      : smode === "value"
        ? "LATCH"
        : smode === "status"
          ? "LOGIC"
          : code != null
            ? `EXIT ${code}`
            : "IDLE";

    const combined = [];
    if (smode === "stderr") {
      for (let i = 0; i < errLines.length; i++) combined.push({ err: true, text: errLines[i] });
    } else {
      for (let i = 0; i < errLines.length; i++) combined.push({ err: true, text: errLines[i] });
      for (let i = 0; i < outLines.length; i++) combined.push({ err: false, text: outLines[i] });
    }

    const opts = h.getTapOpts(node.id);
    const wrapOn = Boolean(opts.wrap);
    const numsOn = Boolean(opts.lineNums);
    const copiedFresh = Boolean(opts.copiedAt && Date.now() - opts.copiedAt < 1200);

    // Dynamic line count scales smoothly as you resize Tap taller!
    const innerH = Math.max(36, bodyH - 12 * z);
    const headerRowH = Math.max(14, 24 * z);
    const rowStep = Math.max(9.5, (wrapOn ? 22 : 16.5) * z);
    const VISIBLE = Math.max(3, Math.min(40, Math.floor((innerH - headerRowH - padY * 2) / rowStep)));
    const maxS = Math.max(0, combined.length - VISIBLE);
    const curS = Math.max(0, Math.min(maxS, h.scopeScroll?.[node.id] || 0));

    const screen = v_flex()
      .id(`mx-scope-scr-${node.id}`)
      .relative()
      .flex_1()
      .w_full()
      .min_h(0)
      .px(padX)
      .py(padY)
      .gap(Math.max(0.5, 2.2 * z))
      .rounded(Math.max(2, 6 * z))
      .bg("#050a07")
      .border(Math.max(0.5, 1 * z))
      .border_color(alpha(modeCol, 0.42))
      .overflow_hidden()
      .on_scroll_wheel((ev, cx) => {
        if (maxS <= 0) return;
        cx.stop_propagation();
        const dy = Number(ev?.delta?.y ?? 0);
        if (dy !== 0) h.scrollScopeCard(node.id, dy, maxS, cx);
      });

    const rangeTxt = smode === "status"
      ? (scope?.duration_ms != null ? `${scope.duration_ms}ms` : "pulse")
      : smode === "value"
        ? `${outLines.length} val`
        : maxS > 0
          ? `${curS + 1}–${Math.min(combined.length, curS + VISIBLE)}/${combined.length}`
          : scope && scope.out_lines > 0
            ? `${scope.out_lines} ln · ${bytesTxt}`
            : "0 ln";

    const ctrlPill = (id, label, active, onClick) =>
      div()
        .id(id)
        .flex_none()
        .px(Math.max(2.5, 5 * z))
        .py(Math.max(0.5, 1 * z))
        .rounded(Math.max(2, 3.5 * z))
        .bg(active ? alpha(CYAN, 0.24) : alpha(WHITE, 0.06))
        .border(Math.max(0.5, 0.8 * z))
        .border_color(active ? CYAN : BORDER_SUBTLE)
        .text_size(Math.max(2.2, 9.5 * z))
        .font_weight(active ? 700 : 500)
        .text_color(active ? WHITE : MUTED)
        .cursor_pointer()
        .on_mouse_down("left", (_ev, cx) => {
          cx.stop_propagation();
          onClick(cx);
        })
        .child(label);

    screen.child(
      h_flex()
        .w_full()
        .flex_none()
        .justify_between()
        .items_center()
        .gap(Math.max(2, 4 * z))
        .pb(Math.max(1, 2.5 * z))
        .border_b(Math.max(0.5, 0.8 * z))
        .border_color(BORDER_SUBTLE)
        .child(
          h_flex()
            .flex_none()
            .items_center()
            .gap(Math.max(2, 4 * z))
            .child(
              div()
                .text_size(metaFs)
                .font_weight(700)
                .text_color(smode === "stream" ? (code === 0 ? GREEN : code != null ? RED : DIM) : modeCol)
                .child(modeTag)
            )
            .when(z >= 0.45, el =>
              el
                .child(ctrlPill(`mx-tap-wrap-${node.id}`, "Wrap", wrapOn, cx => h.toggleTapWrap(node.id, cx)))
                .child(ctrlPill(`mx-tap-ln-${node.id}`, "#", numsOn, cx => h.toggleTapLineNums(node.id, cx)))
                .child(ctrlPill(`mx-tap-cp-${node.id}`, copiedFresh ? "✓" : "Copy", copiedFresh, cx => {
                  h.copyLinesToClipboard(combined.map(r => r.text), stamp => {
                    h.tapOpts[node.id] = { ...h.getTapOpts(node.id), copiedAt: stamp };
                  }, cx);
                }))
            )
        )
        .child(
          div()
            .flex_none()
            .pr(maxS > 0 ? Math.max(8, 12 * z) : 0)
            .text_size(metaFs)
            .text_color(modeCol)
            .child(rangeTxt)
        )
    );

    if (smode === "status" && combined.length > 0) {
      const ok = code === 0;
      screen.child(
        v_flex()
          .flex_1()
          .justify_center()
          .gap(Math.max(1.5, 4 * z))
          .child(
            div()
              .px(Math.max(3, 8 * z))
              .py(Math.max(2, 5 * z))
              .rounded(Math.max(2, 5 * z))
              .bg(alpha(ok ? GREEN : RED, 0.16))
              .border(Math.max(0.5, 1 * z))
              .border_color(alpha(ok ? GREEN : RED, 0.55))
              .text_size(Math.max(3, 13 * z))
              .font_weight(700)
              .text_color(ok ? GREEN : RED)
              .truncate()
              .child(safeText(combined[0].text))
          )
          .when(combined.length > 1, el =>
            el.child(
              div()
                .truncate()
                .text_size(lineFs)
                .text_color(MUTED)
                .child(safeText(combined[1].text))
            )
          )
      );
    } else if (combined.length > 0) {
      const rowsBox = v_flex()
        .flex_1()
        .w_full()
        .min_h(0)
        .overflow_hidden()
        .gap(Math.max(0.5, 2 * z));
      const endIdx = Math.min(combined.length, curS + VISIBLE);
      for (let i = curS; i < endIdx; i++) {
        const row = combined[i];
        const txtCol = row.err ? RED : smode === "value" ? AMBER : FG;
        let txtEl = div()
          .flex_1()
          .min_w(0)
          .text_size(lineFs)
          .text_color(txtCol)
          .child(safeText(row.text || " "));
        if (!wrapOn) txtEl = txtEl.truncate();

        if (numsOn) {
          rowsBox.child(
            h_flex()
              .w_full()
              .min_w(0)
              .pr(maxS > 0 ? Math.max(10, 14 * z) : 0)
              .gap(Math.max(3, 6 * z))
              .items_start()
              .child(
                div()
                  .flex_none()
                  .w(Math.max(12, Math.round(22 * z)))
                  .text_size(Math.max(2.2, 10 * z))
                  .text_color(DIM)
                  .child(String(i + 1))
              )
              .child(txtEl)
          );
        } else {
          rowsBox.child(
            div()
              .w_full()
              .min_w(0)
              .pr(maxS > 0 ? Math.max(10, 14 * z) : 0)
              .child(txtEl)
          );
        }
      }
      screen.child(rowsBox);
    } else {
      screen.child(
        div()
          .flex_1()
          .flex()
          .items_center()
          .justify_center()
          .text_size(lineFs)
          .text_color(DIM)
          .child("Wire any stream, value, or exit →")
      );
    }

    // Hover-highlighted, mouse-draggable vertical scrollbar inside Tap!
    if (maxS > 0 && z >= 0.25) {
      const sbKey = `tap:${node.id}`;
      const isSbDragging = h.drag?.kind === "scroll_tap" && h.drag.nodeId === node.id;
      const isSbHot = isSbDragging || h.hoveredScrollbar === sbKey;
      const trackTop = Math.round(headerRowH + padY);
      const trackH = Math.max(24, Math.round(innerH - trackTop - padY - 4));
      const thumbH = Math.max(14, Math.round((VISIBLE / combined.length) * trackH));
      const thumbY = Math.round((curS / maxS) * (trackH - thumbH));
      const trackW = Math.max(5, Math.round((isSbHot ? 10 : 7) * Math.max(0.65, z)));
      const thumbW = Math.max(3, Math.round((isSbHot ? 7 : 4.5) * Math.max(0.65, z)));

      const sb = div()
        .id(`mx-tap-sb-${node.id}`)
        .absolute()
        .right(Math.max(2, 3 * z))
        .top(trackTop)
        .w(trackW)
        .h(trackH)
        .rounded_full()
        .bg(isSbHot ? alpha(CYAN, 0.2) : alpha(WHITE, 0.08))
        .on_hover((entering, cx) => {
          const next = entering ? sbKey : (h.hoveredScrollbar === sbKey ? null : h.hoveredScrollbar);
          if (next !== h.hoveredScrollbar) {
            h.hoveredScrollbar = next;
            cx.notify();
          }
        })
        .on_mouse_down("left", (ev, cx) => {
          cx.stop_propagation();
          h.startTapScrollDrag(node.id, curS, maxS, trackH, thumbH, ev, cx);
        })
        .child(
          div()
            .absolute()
            .left(Math.max(1, Math.round((trackW - thumbW) / 2)))
            .top(thumbY)
            .w(thumbW)
            .h(thumbH)
            .rounded_full()
            .bg(isSbDragging ? WHITE : isSbHot ? CYAN : alpha(CYAN, 0.62))
        );
      screen.child(isSbDragging ? sb.cursor_grabbing() : sb.cursor_grab());
    }

    return v_flex()
      .flex_1()
      .min_w(0)
      .h_full()
      .py(Math.max(2, 6 * z))
      .px(Math.max(1.5, 4 * z))
      .child(screen);
  }

  /**
   * Dedicated `IN` faceplate displaying the live inherited `cwd` & environment context
   * automatically shared by every node on the canvas.
   */
  renderInFaceplate(cam, scope) {
    const z = cam.zoom;
    const cwdDisplay = scope?.out_head?.[0] || this.host.graph?.cwd || ".";
    return v_flex()
      .flex_1()
      .min_w(0)
      .h_full()
      .px(Math.max(2, 7 * z))
      .py(Math.max(2, 5 * z))
      .gap(Math.max(1.5, 4 * z))
      .justify_center()
      .overflow_hidden()
      .child(
        div()
          .text_size(Math.max(2.2, 10.5 * z))
          .font_weight(600)
          .text_color(MUTED)
          .truncate()
          .child("Inherited by all nodes")
      )
      .child(
        div()
          .w_full()
          .px(Math.max(2, 7 * z))
          .py(Math.max(1.5, 3.5 * z))
          .rounded(Math.max(2, 5 * z))
          .bg("#06100b")
          .border(Math.max(0.5, 1 * z))
          .border_color(alpha(GREEN, 0.42))
          .text_size(Math.max(2.4, 11.5 * z))
          .font_weight(600)
          .text_color(GREEN)
          .truncate()
          .child(safeText(cwdDisplay))
      );
  }

  /**
   * Generic Recursive KDL Declarative Layout Renderer:
   * Paints ANY `layout { row { ... } column { ... } text-input ... toggle ... stepper ... select ... preview ... }`
   * tree defined in a `.kdl` node file (factory or custom user UI Maker node)!
   */
  renderKdlFaceplate(node, cam, famCol, scope, isBypassed = false) {
    const h = this.host;
    const z = cam.zoom;
    const ctrls = node.controls || [];
    const ctrlByField = new Map();
    for (let i = 0; i < ctrls.length; i++) ctrlByField.set(ctrls[i].field, ctrls[i]);

    if (node.hero_value != null) {
      return v_flex()
        .flex_1()
        .min_w(0)
        .h_full()
        .items_center()
        .justify_center()
        .child(
          div()
            .text_size(Math.max(6, (isBypassed ? 18 : 34) * z))
            .font_weight(700)
            .text_color(isBypassed ? MUTE_GRAY : famCol)
            .child(isBypassed ? "—" : truncate(node.hero_value, 10))
        );
    }

    const inner = v_flex()
      .flex_1()
      .min_w(0)
      .h_full()
      .px(Math.max(2, 6 * z))
      .py(Math.max(1.5, 5 * z))
      .gap(Math.max(1.5, 4.5 * z))
      .justify_center()
      .overflow_hidden();

    const ctx = {
      node,
      cam,
      z,
      famCol,
      scope,
      isBypassed,
      ctrlByField,
      ctrlFs: Math.max(2.4, 13 * z),
      pillFs: Math.max(2.2, 11.5 * z),
      microFs: Math.max(2.2, 11 * z),
      padX: Math.max(2, 8 * z),
      padY: Math.max(1.5, 3.6 * z),
      rSm: Math.max(1.5, 5.5 * z),
      bSm: Math.max(0.5, 1 * z),
      canInlineEdit: !isBypassed && z >= 0.45,
      inRow: false,
      h,
    };

    const layoutItems = Array.isArray(node.layout) && node.layout.length > 0 ? node.layout : [];
    for (let i = 0; i < layoutItems.length; i++) {
      const el = this.renderLayoutItem(layoutItems[i], ctx, `r${i}`);
      if (el) inner.child(el);
    }

    if (!isBypassed && node.extra_flags) {
      inner.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.5, 2 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(CYAN, 0.14))
          .border(ctx.bSm)
          .border_color(alpha(CYAN, 0.45))
          .whitespace_nowrap()
          .overflow_hidden()
          .text_size(ctx.microFs)
          .font_weight(600)
          .text_color(CYAN)
          .child(truncate(`⚙ ${node.extra_flags}`, 24))
      );
    }

    return inner;
  }

  renderLayoutItem(item, ctx, key) {
    if (!item || !item.kind) return null;
    const { node, z, famCol, scope, isBypassed, ctrlByField, ctrlFs, pillFs, microFs, padX, padY, rSm, bSm, canInlineEdit, h } = ctx;

    if (item.kind === "row") {
      const row = h_flex()
        .w_full()
        .min_w(0)
        .items_center()
        .gap(Math.max(1.5, 5 * z))
        .overflow_hidden();
      const childCtx = { ...ctx, inRow: true };
      const kids = item.children || [];
      for (let i = 0; i < kids.length; i++) {
        const k = this.renderLayoutItem(kids[i], childCtx, `${key}_${i}`);
        if (k) row.child(k);
      }
      return row;
    }

    if (item.kind === "column") {
      const col = v_flex()
        .flex_1()
        .min_w(0)
        .gap(Math.max(1.5, 4 * z))
        .overflow_hidden();
      const childCtx = { ...ctx, inRow: false };
      const kids = item.children || [];
      for (let i = 0; i < kids.length; i++) {
        const k = this.renderLayoutItem(kids[i], childCtx, `${key}_${i}`);
        if (k) col.child(k);
      }
      return col;
    }

    if (item.kind === "label") {
      return div()
        .flex_none()
        .text_size(microFs)
        .font_weight(600)
        .text_color(isBypassed ? MUTE_GRAY : MUTED)
        .whitespace_nowrap()
        .child(safeText(item.text || ""));
    }

    if (item.kind === "divider") {
      return div().w_full().h(Math.max(0.5, 1 * z)).bg(BORDER_SUBTLE);
    }

    if (item.kind === "preview") {
      if (isBypassed) return null;
      const maxLines = Math.max(1, Math.min(4, item.lines || 1));
      const errLines = scope?.stderr_head || [];
      const outLines = scope?.out_head || [];
      if (errLines.length === 0 && outLines.length === 0) return null;
      const isErr = errLines.length > 0;
      const srcLines = isErr ? errLines : outLines;
      const box = v_flex()
        .w_full()
        .px(Math.max(2, 6 * z))
        .py(Math.max(0.8, 2.4 * z))
        .gap(Math.max(0.5, 1.5 * z))
        .rounded(Math.max(1.5, 4.5 * z))
        .bg(isErr ? alpha(RED, 0.12) : "#050b08")
        .border(bSm)
        .border_color(isErr ? alpha(RED, 0.45) : alpha(GREEN, 0.25))
        .overflow_hidden();
      for (let i = 0; i < Math.min(maxLines, srcLines.length); i++) {
        box.child(
          div()
            .w_full()
            .truncate()
            .text_size(microFs)
            .text_color(isErr ? RED : GREEN)
            .child(truncate((i === 0 ? (isErr ? "✕ " : "▸ ") : "  ") + srcLines[i], 24))
        );
      }
      return box;
    }

    if (item.kind === "control") {
      const c = ctrlByField.get(item.field) || {
        field: item.field,
        widget: item.widget || "text",
        label: item.label || item.field,
        value: "",
        wired: false,
      };
      const w = item.widget || c.widget || "text";
      const expand = ctx.inRow && (item.flex != null || item.width === "half" || item.width === "full");

      if (w === "switch") {
        const on = Boolean(c.value);
        let el = div()
          .id(`mx-sw-${node.id}-${c.field}-${key}`)
          .px(Math.max(2, 7.5 * z))
          .py(Math.max(0.8, 2.8 * z))
          .rounded(Math.max(1.5, 4.5 * z))
          .bg(on ? alpha(famCol, 0.25) : INPUT_BG)
          .border(bSm)
          .border_color(on ? famCol : BORDER)
          .flex()
          .items_center()
          .justify_center()
          .text_size(pillFs)
          .font_weight(on ? 600 : 400)
          .text_color(isBypassed ? MUTE_GRAY : on ? WHITE : MUTED)
          .whitespace_nowrap()
          .cursor_pointer()
          .on_mouse_down("left", (_ev, cx) => {
            cx.stop_propagation();
            h.setNodeField(node.id, c.field, !on, cx);
          })
          .child(safeText(item.label || c.label));
        return expand ? el.flex_1().min_w(0) : el.flex_none();
      }

      if (w === "stepper") {
        const cur = Number(c.value ?? 5);
        const min = c.min ?? 1;
        const max = c.max ?? 9999;
        let el = h_flex()
          .id(`mx-step-${node.id}-${c.field}-${key}`)
          .items_center()
          .justify_between()
          .gap(Math.max(1.5, 5.5 * z))
          .px(Math.max(2, 7 * z))
          .py(Math.max(0.8, 2.8 * z))
          .rounded(rSm)
          .bg(INPUT_BG)
          .border(bSm)
          .border_color(isBypassed ? MUTE_BORDER : BORDER_HI)
          .on_scroll_wheel((ev, cx) => {
            cx.stop_propagation();
            const dy = Number(ev?.delta?.y ?? 0);
            if (dy === 0) return;
            const next = Math.max(min, Math.min(max, cur + (dy > 0 ? 1 : -1)));
            if (next !== cur) h.setNodeField(node.id, c.field, next, cx);
          })
          .child(
            div()
              .id(`mx-step-dec-${node.id}-${c.field}`)
              .px(Math.max(1.5, 4.5 * z))
              .text_size(ctrlFs)
              .text_color(MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_ev, cx) => {
                cx.stop_propagation();
                h.setNodeField(node.id, c.field, Math.max(min, cur - 1), cx);
              })
              .child("−")
          )
          .child(
            div()
              .id(`mx-step-val-${node.id}-${c.field}`)
              .px(Math.max(2, 5 * z))
              .text_size(ctrlFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : WHITE)
              .cursor_ns_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startStepperScrubDrag(node, c.field, cur, min, max, ev, cx);
              })
              .child(String(cur))
          )
          .child(
            div()
              .id(`mx-step-inc-${node.id}-${c.field}`)
              .px(Math.max(1.5, 4.5 * z))
              .text_size(ctrlFs)
              .text_color(MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_ev, cx) => {
                cx.stop_propagation();
                h.setNodeField(node.id, c.field, Math.min(max, cur + 1), cx);
              })
              .child("+")
          );
        return expand ? el.flex_1().min_w(0) : el.flex_none();
      }

      if (w === "select") {
        const opts = Array.isArray(c.options) && c.options.length > 0 ? c.options : ["+"];
        const cur = String(c.value ?? opts[0]);
        let el = div()
          .id(`mx-sel-${node.id}-${c.field}-${key}`)
          .px(Math.max(3, 8 * z))
          .py(padY)
          .rounded(rSm)
          .bg(alpha(famCol, 0.22))
          .border(bSm)
          .border_color(famCol)
          .flex()
          .items_center()
          .justify_center()
          .text_size(ctrlFs)
          .font_weight(700)
          .text_color(isBypassed ? MUTE_GRAY : WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            if (ev?.modifiers?.alt || isBypassed) return;
            cx.stop_propagation();
            const idx = opts.indexOf(cur);
            h.setNodeField(node.id, c.field, opts[(idx + 1) % opts.length], cx);
          })
          .child(safeText(cur));
        return expand ? el.flex_1().min_w(0) : el.flex_none();
      }

      // Text / Glob / File / Code inline input (Enter commits — shows crisp `↵` hint while editing!)
      const wired = Boolean(c.wired);
      const isEd = Boolean(
        h.textEdit &&
        h.textEdit.kind === "field" &&
        h.textEdit.inline &&
        h.textEdit.nodeId === node.id &&
        h.textEdit.field === c.field &&
        h.textEdit.state
      );
      const rawVal = String(c.value ?? "").replace(/\s+/g, " ").trim();
      const valText = wired ? "← wired" : rawVal || item.placeholder || `(click to type)`;

      if (isEd) {
        let edBox = h_flex()
          .id(`mx-card-fld-${node.id}-${c.field}`)
          .h(Math.max(18, Math.round(25 * z)))
          .px(padX)
          .gap(Math.max(2, 4 * z))
          .items_center()
          .rounded(rSm)
          .bg("#050d09")
          .border(Math.max(1, 1.5 * z))
          .border_color(CYAN)
          .overflow_hidden()
          .cursor_text()
          .on_mouse_down("left", (_ev, cx) => cx.stop_propagation())
          .child(
            div()
              .flex_1()
              .min_w(0)
              .h_full()
              .flex()
              .items_center()
              .child(Input.new(h.textEdit.state).w_full().h_full().text_size(Math.max(9, ctrlFs)).text_color(WHITE))
          )
          .child(
            div()
              .flex_none()
              .px(Math.max(2, 4 * z))
              .rounded(3)
              .bg(alpha(CYAN, 0.2))
              .text_size(Math.max(7, 9.5 * z))
              .font_weight(700)
              .text_color(CYAN)
              .child("↵")
          );
        return expand || !ctx.inRow ? edBox.flex_1().min_w(0) : edBox.w_full();
      }

      let el = div()
        .id(`mx-card-fld-${node.id}-${c.field}`)
        .px(padX)
        .py(padY)
        .rounded(rSm)
        .bg(w === "code" ? "#050c08" : INPUT_BG)
        .border(bSm)
        .border_color(isBypassed ? MUTE_BORDER : wired ? alpha(AMBER, 0.72) : w === "code" ? alpha(famCol, 0.5) : BORDER_SUBTLE)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(w === "code" ? microFs : ctrlFs)
        .text_color(isBypassed ? MUTE_GRAY : wired ? AMBER : rawVal ? (w === "code" ? CYAN : FG) : DIM)
        .child(truncate(valText, 24));
      el = expand ? el.flex_1().min_w(0) : el.w_full();
      if (canInlineEdit && !wired) {
        el = el.cursor_text().on_mouse_down("left", (ev, cx) => {
          if (ev?.modifiers?.alt) return;
          cx.stop_propagation();
          h.beginInlineFieldEdit(node, c.field, cx);
        });
      }
      return el;
    }

    return null;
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

function portJack(size, borderW, col, connected, wireState) {
  if (wireState === "dim") {
    return div()
      .w(size)
      .h(size)
      .flex_none()
      .rounded_full()
      .bg("#060b08")
      .border(borderW)
      .border_color(alpha(col, 0.25));
  }
  if (wireState === "valid") {
    return div()
      .w(size)
      .h(size)
      .flex_none()
      .rounded_full()
      .bg(alpha(col, 0.45))
      .border(borderW)
      .border_color(WHITE);
  }
  return div()
    .w(size)
    .h(size)
    .flex_none()
    .rounded_full()
    .bg(connected ? col : "#060b08")
    .border(borderW)
    .border_color(col);
}
