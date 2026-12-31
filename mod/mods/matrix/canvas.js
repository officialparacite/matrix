// Main modular canvas view — True Bitwig Grid Uniform 2D Vector Scaling + Live Telemetry:
//   - Every module, port, cable, control, and label scales 1:1 proportionally with zoom (15%–300%)
//   - Dedicated `Scope` (probe) live oscilloscope faceplates + inline micro-output telemetry & exit LEDs
//   - Compatible target port illumination + incompatible port dimming while wiring
//   - Natural Bezier gravity sag, Drag-to-Insert wire highlights, and Right-drag knife wire cutter
//   - Inset rounded family accent bars INSIDE each card so all 4 curved corners stay crisp
//   - Floating bottom-right live interactive Viewport Minimap
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Input } from "gpui-base";
import {
  CANVAS_BG, CARD_BG, CARD_SEL, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI,
  GRID_FINE, GRID_MINOR, GRID_MAJOR, FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, VIOLET, RED,
  GRID_UNIT, CARD_HEADER_H, CARD_FOOTER_H, EFFECT_META,
  sigColor, familyColor, alpha, gridSpecForZoom, nodeWorldRect, nodeScreenRect,
  staticPortsForNode, portScreenPos, wireControlPoints, isFlushDocked,
  kindsCompatible, isForbiddenPair, bezierPointAndTangent, arrowTriangle,
  minimapGeometry, formatBytes, safeText, truncate,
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
    const panCursor = isPanning || h.panReady;
    const livePos = h.drag?.livePositions || null;

    // Build effective node view with LIVE grid-quantized drag & auto-push neighbor positions
    // so both cards AND all attached patch cords flex live in real time!
    const effNodes = [];
    const nodeMap = new Map();
    for (let i = 0; i < rawNodes.length; i++) {
      const n = rawNodes[i];
      const lp = livePos ? livePos.get(n.id) : null;
      const eff = lp ? { ...n, gx: lp.gx, gy: lp.gy } : n;
      effNodes.push(eff);
      nodeMap.set(eff.id, eff);
    }

    const layers = [];

    // 1. 4-tier adaptive blueprint snap grid (toggleable via header Grid button)
    if (h.showGrid !== false) {
      const gridEls = this.buildAdaptiveGrid(w, hPx, cam);
      for (let i = 0; i < gridEls.length; i++) layers.push(gridEls[i]);
    }

    // 2. Patch cords (live flexing Bezier cables + flush docking pills + signal glow)
    const wireEls = this.buildWireLayers(wires, nodeMap, w, hPx, cam, h);
    for (let i = 0; i < wireEls.length; i++) layers.push(wireEls[i]);

    // 3. Viewport-culled uniformly scaled module cards + clickable Pre-Cord stubs (lifted dragged cards paint last!)
    const liftedCards = [];
    const preCordStubs = [];
    for (let i = 0; i < effNodes.length; i++) {
      const n = effNodes[i];
      const r = nodeScreenRect(n, cam);
      if (r.x + r.w < -180 || r.x > w + 180 || r.y + r.h < -180 || r.y > hPx + 180) {
        continue;
      }
      const dragRole = livePos ? (livePos.get(n.id)?.role || null) : null;
      const card = this.renderNodeCard(n, r, cam, dragRole);
      if (dragRole === "drag") liftedCards.push(card);
      else layers.push(card);

      // Bitwig-style Pre-Cord ghost stubs (`-- $VAR` / `$1`) floating cleanly at the top-left of cards!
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
                  .child("Double-click canvas for Quick-Add · Drag a primitive above · Drop Scope anywhere to inspect output")
              )
          )
      );
    }

    // 5. Floating live interactive Viewport Minimap (bottom-right)
    if (w >= 340 && hPx >= 200) {
      layers.push(this.renderMinimap(effNodes, cam, w, hPx));
    }

    // 6. Subtle Hand-Pan indicator pill when Alt/Shift held or panning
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
          .child(isPanning ? "✋ Panning canvas" : "✋ Drag to pan · Wheel = horizontal")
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

    return (isPanning || isDraggingNodes) ? root.cursor_grabbing() : panCursor ? root.cursor_grab() : root.cursor_default();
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

  buildWireLayers(wires, nodeMap, w, hPx, cam, h) {
    const out = [];
    const z = cam.zoom;
    const unpluggedId = h.drag?.kind === "unplug" ? h.drag.wireId : null;
    const insertWireId = h.drag?.wireTarget?.wire?.id ?? null;
    const knifeHitIds = h.drag?.kind === "knife" ? (h.drag.hitWireIds || []) : [];
    const selWires = h.sel.wireIds;

    const strokeByColor = new Map();
    const fillByColor = new Map();
    const badges = [];
    const flushBridges = [];
    const strokeW = Math.max(1.0, 3.0 * z);
    const arrowSz = Math.max(2.6, 8.0 * z);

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
      const selected = selWires.includes(wire.id);
      const mutedWire = Boolean(fn.bypassed || tn.bypassed);
      const gatedWire = Boolean(wire.gated);
      const baseColor = sigColor(wire.kind);
      const color = (gatedWire || mutedWire) && !selected && !isKnifeCut && !isInsertTarget
        ? alpha(baseColor, gatedWire ? 0.22 : 0.36)
        : baseColor;

      // Bitwig Flush Docking: when connected cards abut flush (`fn.right == tn.left`),
      // draw a sleek glowing bridge pill across the shared seam instead of a scrunched Bezier!
      if (isFlushDocked(fn, tn, p0, p1, z)) {
        const hiCol = isKnifeCut ? RED : isInsertTarget ? CYAN : selected ? WHITE : baseColor;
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
            .bg((gatedWire || mutedWire) && !selected ? alpha(hiCol, gatedWire ? 0.24 : 0.4) : hiCol)
            .border(Math.max(0.75, 1.2 * z))
            .border_color(selected || isKnifeCut ? WHITE : alpha(WHITE, gatedWire ? 0.25 : 0.65))
        );
        continue;
      }

      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, z);
      const hasLiveSignal = Boolean(!mutedWire && !gatedWire && wire.active);

      if (isKnifeCut || isInsertTarget || selected) {
        const hiCol = isKnifeCut ? RED : isInsertTarget ? CYAN : WHITE;
        const halo = PathBuilder.stroke(Math.max(2.5, strokeW * 3.0))
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (halo) out.push(window.paint_path(halo, alpha(hiCol, 0.42)).absolute().left(0).top(0).w(w).h(hPx));

        const core = PathBuilder.stroke(Math.max(1.3, strokeW * 1.4))
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (core) out.push(window.paint_path(core, hiCol).absolute().left(0).top(0).w(w).h(hPx));

        const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.54);
        const tri = PathBuilder.fill()
          .add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, Math.max(2.8, arrowSz * 1.15)), true)
          .build();
        if (tri) out.push(window.paint_path(tri, hiCol).absolute().left(0).top(0).w(w).h(hPx));
      } else {
        // Live signal illumination halo on cables actively carrying streams, triggers, or values!
        if (hasLiveSignal) {
          const glow = PathBuilder.stroke(Math.max(2.2, strokeW * 2.5))
            .move_to(p0.x, p0.y)
            .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
            .build();
          if (glow) out.push(window.paint_path(glow, alpha(baseColor, 0.2)).absolute().left(0).top(0).w(w).h(hPx));
        }

        let sb = strokeByColor.get(color);
        if (!sb) {
          sb = PathBuilder.stroke(strokeW);
          strokeByColor.set(color, sb);
        }
        sb.move_to(p0.x, p0.y).cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y);

        let fb = fillByColor.get(color);
        if (!fb) {
          fb = PathBuilder.fill();
          fillByColor.set(color, fb);
        }
        const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.54);
        fb.add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, arrowSz), true);
      }

      const pillParts = [];
      if (wire.adapter_label) pillParts.push(wire.adapter_label);
      if (wire.badge) pillParts.push(wire.badge);
      else if (wire.split_fanout) pillParts.push("split");
      const pillText = pillParts.join(" · ");
      if (pillText && z >= 0.42) {
        const bp = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.36);
        const bFs = Math.max(2.8, 11.2 * z);
        badges.push(
          div()
            .absolute()
            .left(Math.round(bp.x - 18 * z))
            .top(Math.round(bp.y - 11 * z))
            .px(Math.max(2, 6 * z))
            .py(Math.max(0.5, 1.5 * z))
            .rounded(Math.max(2, 5 * z))
            .bg("#0b1712")
            .border(Math.max(0.5, 1.1 * z))
            .border_color(alpha(wire.adapter_label ? AMBER : baseColor, gatedWire ? 0.3 : 0.72))
            .text_size(bFs)
            .font_weight(600)
            .text_color(gatedWire ? DIM : wire.adapter_label ? AMBER : baseColor)
            .child(safeText(pillText))
        );
      }
    }

    for (const [color, sb] of strokeByColor.entries()) {
      const path = sb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (const [color, fb] of fillByColor.entries()) {
      const path = fb.build();
      if (path) out.push(window.paint_path(path, color).absolute().left(0).top(0).w(w).h(hPx));
    }
    for (let i = 0; i < flushBridges.length; i++) out.push(flushBridges[i]);
    for (let i = 0; i < badges.length; i++) out.push(badges[i]);
    return out;
  }

  portWireState(node, port, side) {
    const h = this.host;
    const d = h.drag;
    if (!d || (d.kind !== "wire" && d.kind !== "unplug")) return "normal";
    if (d.fromNodeId === node.id) return "dim";
    const wantSide = d.fromSide === "out" ? "in" : "out";
    if (side !== wantSide) return "dim";
    const ok = side === "in"
      ? kindsCompatible(d.wireKind, port.kind) && !isForbiddenPair(h.graph, d.fromNodeId, node.id)
      : kindsCompatible(port.kind, d.wireKind) && !isForbiddenPair(h.graph, node.id, d.fromNodeId);
    return ok ? "valid" : "dim";
  }

  renderNodeCard(node, rect, cam, dragRole = null) {
    const h = this.host;
    const z = cam.zoom;
    const selected = h.sel.nodeIds.includes(node.id);
    const isLifted = dragRole === "drag";
    const isPushed = dragRole === "push";
    const rawFamCol = familyColor(node.family);
    const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
    const portsIn = staticPortsForNode(node, "in");
    const portsOut = staticPortsForNode(node, "out");
    const scope = h.graph?.scopes?.[node.id] || h.graph?.scopes?.[String(node.id)];
    const isScopeNode = node.node_type === "probe";
    const isBypassed = Boolean(node.bypassed);
    const isSoloed = Boolean(node.soloed);
    const lifecycle = scope?.lifecycle || (isBypassed ? "muted" : "idle");
    const isGated = !isBypassed && !isSoloed && lifecycle === "gated";
    const famCol = isSoloed ? CYAN : isBypassed ? MUTE_ACCENT : isGated ? "#3c4b44" : rawFamCol;

    // Pure Bitwig 1:1 uniform vector proportions scaled to CATALYST U = 1.25!
    // Full outer border carries crisp family/effect color coding (no line bar across the top!)
    const cardRadius = Math.max(2.5, 11 * z);
    const cardBorder = Math.max(
      1.5,
      (isLifted ? 3.5 : isSoloed ? 3.3 : selected ? 3.1 : isPushed ? 2.8 : node.effect === "changes" ? 2.8 : 2.4) * z
    );
    const headerH = CARD_HEADER_H * z;
    const footerH = CARD_FOOTER_H * z;
    const dotSize = Math.max(3, 13 * z);
    const dotBorder = Math.max(0.75, 2.2 * z);
    const titleFs = Math.max(2.8, 15 * z);
    const summaryFs = Math.max(2.4, 12 * z);
    const tagFs = Math.max(2.2, 11 * z);
    const portFs = Math.max(2.4, 12 * z);
    const footFs = Math.max(2.4, 11.5 * z);

    // Clean uncluttered Header (Mute/Bypass lives in Inspector; muted cards gray out visually!)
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
          .when(!isBypassed && !isSoloed && !isGated && node.node_type === "block", e2 => {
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
          .when(!isBypassed && !isSoloed && !isGated && node.node_type !== "block" && Boolean(node.pin_label), e2 =>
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
          .when(!isBypassed && !isSoloed && !isGated && node.node_type !== "block" && !node.pin_label && !node.can_split && !node.can_dive, e2 =>
            e2.child(
              div()
                .px(Math.max(2, 6 * z))
                .py(Math.max(0.5, 1.5 * z))
                .rounded(Math.max(1.5, 4 * z))
                .bg(alpha(isScopeNode ? CYAN : eff.color, 0.16))
                .text_size(tagFs)
                .font_weight(600)
                .text_color(isScopeNode ? CYAN : eff.color)
                .child(isScopeNode ? "scope" : eff.label)
            )
          )
      );

    // 3-column uniform-scaled flex body (ports + live controls/micro-scope always proportional!)
    const leftPortCol = v_flex()
      .flex_none()
      .h_full()
      .pl(Math.max(2, 7.5 * z))
      .pr(Math.max(1.5, 4.5 * z))
      .justify_around();

    for (let i = 0; i < portsIn.length; i++) {
      const p = portsIn[i];
      const pCol = isBypassed ? MUTE_GRAY : sigColor(p.kind);
      const wState = this.portWireState(node, p, "in");
      leftPortCol.child(
        h_flex()
          .id(`mx-port-${node.id}-in-${p.id}`)
          .items_center()
          .gap(Math.max(1.5, 5.5 * z))
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.onPortMouseDown(node, p, "in", ev, cx);
          })
          .child(portJack(dotSize, dotBorder, pCol, p.connected, wState))
          .when(!isScopeNode, el =>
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
      .pr(Math.max(2, 7.5 * z))
      .pl(Math.max(1.5, 4.5 * z))
      .items_end()
      .justify_around();

    for (let i = 0; i < portsOut.length; i++) {
      const p = portsOut[i];
      const pCol = isBypassed ? MUTE_GRAY : sigColor(p.kind);
      const wState = this.portWireState(node, p, "out");
      rightPortCol.child(
        h_flex()
          .id(`mx-port-${node.id}-out-${p.id}`)
          .items_center()
          .gap(Math.max(1.5, 5.5 * z))
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.onPortMouseDown(node, p, "out", ev, cx);
          })
          .when(!isScopeNode, el =>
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

    const centerBody = isScopeNode
      ? this.renderScopeFaceplate(node, cam, scope)
      : this.renderCenterControls(node, cam, famCol, scope, isBypassed);

    const bodyRow = h_flex()
      .flex_1()
      .w_full()
      .min_h(0)
      .overflow_hidden()
      .items_center()
      .when(portsIn.length > 0, el => el.child(leftPortCol))
      .child(centerBody)
      .when(portsOut.length > 0, el => el.child(rightPortCol));

    // Footer status strip with 4-state lifecycle telemetry LED + timing!
    const hasErr = !isBypassed && !isGated && (lifecycle === "done_err" || Boolean(scope?.stderr_head?.length) || (scope?.exit_code != null && scope.exit_code !== 0));
    const ledCol = isBypassed
      ? MUTE_ACCENT
      : isGated
        ? alpha(AMBER, 0.55)
        : scope?.pinned
          ? CYAN
          : node.effect === "changes"
            ? ORANGE
            : hasErr
              ? RED
              : lifecycle === "done_ok" || scope?.exit_code === 0
                ? GREEN
                : DIM;
    const msText = !isBypassed && !isGated && scope?.duration_ms != null ? `${scope.duration_ms}ms` : "";
    let effectSummary = "";
    if (node.effect === "changes") {
      const ctrls = node.controls || [];
      const fileV = ctrls.find(c => c.field === "file")?.value;
      const pathV = ctrls.find(c => c.field === "path" || c.field === "dir")?.value;
      effectSummary = fileV
        ? `⚡ Writes: ${truncate(fileV, 20)}`
        : pathV
          ? `⚡ Creates: ${truncate(pathV, 20)}`
          : "⚡ Side effect (Ctrl+R)";
    }
    const liveDryRun = node.effect === "changes" && scope?.status_text && (
      scope.status_text.startsWith("Would ") ||
      scope.status_text.startsWith("Already ") ||
      scope.status_text.startsWith("Target ") ||
      scope.status_text.startsWith("Existing ")
    );
    const statusText = isBypassed
      ? "muted · pass-through"
      : isGated
        ? `⊘ ${scope?.status_text || "gated"}`
        : liveDryRun
          ? `⚡ ${scope.status_text}`
          : (!hasErr && !scope?.out_lines && effectSummary)
            ? effectSummary
            : (scope?.status_text || node.badge || truncate(node.bash, 30));
    const statusCol = isBypassed
      ? "#5c6862"
      : isGated
        ? alpha(AMBER, 0.72)
        : hasErr
          ? RED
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
            .text_size(Math.max(2, 10.5 * z))
            .text_color(DIM)
            .child(msText)
        )
      );

    const cardBg = isLifted
      ? (isBypassed ? "#141a17" : "#1f392c")
      : selected
        ? (isBypassed ? "#151b18" : CARD_SEL)
        : isBypassed
          ? MUTE_BG
          : isGated
            ? "#0b100e"
            : isScopeNode
              ? "#09130e"
              : node.is_frame
                ? alpha("#151123", 0.96)
                : CARD_BG;

    const cardBorderCol = isLifted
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
                : node.effect === "changes"
                  ? alpha(ORANGE, 0.94)
                  : isScopeNode
                    ? alpha(CYAN, 0.9)
                    : node.is_frame
                      ? alpha(VIOLET, 0.88)
                      : alpha(famCol, 0.86);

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
      );

    // Open hand on hover, closed grabbing hand while dragging!
    return isLifted ? card.cursor_grabbing() : card.cursor_grab();
  }

  /**
   * Universal Auto-Morphing Bitwig Oscilloscope faceplate for `Scope` (`probe`) nodes:
   *   - `stream`: phosphor scrollable stdout tail (`1-7/N ↕`)
   *   - `stderr`: red diagnostic error monitor
   *   - `value`:  amber latched scalar/variable readout
   *   - `status`: logic-analyzer pulse banner (`● PULSE OK` / `✕ FAULT`)
   */
  renderScopeFaceplate(node, cam, scope) {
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
    const VISIBLE = 7;
    const maxS = Math.max(0, combined.length - VISIBLE);
    const curS = Math.max(0, Math.min(maxS, h.scopeScroll?.[node.id] || 0));

    const screen = v_flex()
      .id(`mx-scope-scr-${node.id}`)
      .flex_1()
      .w_full()
      .min_h(0)
      .px(padX)
      .py(padY)
      .gap(Math.max(0.5, 2.5 * z))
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

    // Top mini telemetry header inside the oscilloscope screen
    const rangeTxt = smode === "status"
      ? (scope?.duration_ms != null ? `${scope.duration_ms}ms` : "pulse")
      : smode === "value"
        ? `${outLines.length} val`
        : maxS > 0
          ? `${curS + 1}–${Math.min(combined.length, curS + VISIBLE)}/${combined.length} ↕`
          : scope && scope.out_lines > 0
            ? `${scope.out_lines} ln · ${bytesTxt}`
            : "0 ln";

    screen.child(
      h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .pb(Math.max(0.5, 2.5 * z))
        .border_b(Math.max(0.5, 0.8 * z))
        .border_color(BORDER_SUBTLE)
        .child(
          div()
            .text_size(metaFs)
            .font_weight(700)
            .text_color(smode === "stream" ? (code === 0 ? GREEN : code != null ? RED : DIM) : modeCol)
            .child(modeTag)
        )
        .child(
          div()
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
              .child(truncate(combined[0].text, 34))
          )
          .when(combined.length > 1, el =>
            el.child(
              div()
                .truncate()
                .text_size(lineFs)
                .text_color(MUTED)
                .child(truncate(combined[1].text, 38))
            )
          )
      );
    } else if (combined.length > 0) {
      const endIdx = Math.min(combined.length, curS + VISIBLE);
      for (let i = curS; i < endIdx; i++) {
        const row = combined[i];
        screen.child(
          div()
            .w_full()
            .truncate()
            .text_size(lineFs)
            .text_color(row.err ? RED : smode === "value" ? AMBER : FG)
            .child(truncate(row.text, 40))
        );
      }
    } else {
      screen.child(
        div()
          .flex_1()
          .flex()
          .items_center()
          .justify_center()
          .text_size(lineFs)
          .text_color(DIM)
          .child("Wire stream, status, stderr, or value →")
      );
    }

    return v_flex()
      .flex_1()
      .min_w(0)
      .h_full()
      .py(Math.max(2, 6 * z))
      .px(Math.max(1.5, 4 * z))
      .child(screen);
  }

  renderCenterControls(node, cam, famCol, scope, isBypassed = false) {
    const h = this.host;
    const z = cam.zoom;
    const ctrls = node.controls || [];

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

    if (node.node_type === "and-then" || node.node_type === "or-else") {
      return v_flex()
        .flex_1()
        .min_w(0)
        .h_full()
        .items_center()
        .justify_center()
        .child(
          div()
            .px(Math.max(2.5, 12 * z))
            .py(Math.max(1.5, 5 * z))
            .rounded(Math.max(2, 7 * z))
            .bg(alpha(famCol, 0.14))
            .border(Math.max(0.5, 1 * z))
            .border_color(alpha(famCol, 0.5))
            .text_size(Math.max(5, 22 * z))
            .font_weight(700)
            .text_color(isBypassed ? MUTE_GRAY : famCol)
            .child(safeText(node.name))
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

    const ctrlFs = Math.max(2.4, 13 * z);
    const pillFs = Math.max(2.2, 11.5 * z);
    const microFs = Math.max(2.2, 11 * z);
    const padX = Math.max(2, 8 * z);
    const padY = Math.max(1.5, 3.8 * z);
    const rSm = Math.max(1.5, 5.5 * z);
    const bSm = Math.max(0.5, 1 * z);
    const canInlineEdit = !isBypassed && z >= 0.45;

    const inlineBox = (fieldName, valText, wired, maxChars = 22, flexGrow = false) => {
      const isEd = Boolean(
        h.textEdit &&
        h.textEdit.kind === "field" &&
        h.textEdit.inline &&
        h.textEdit.nodeId === node.id &&
        h.textEdit.field === fieldName &&
        h.textEdit.state
      );
      let el = div()
        .id(`mx-card-fld-${node.id}-${fieldName}`)
        .px(padX)
        .py(isEd ? Math.max(1, 2 * z) : padY)
        .rounded(rSm)
        .bg(isEd ? "#050d09" : INPUT_BG)
        .border(isEd ? Math.max(1, 1.4 * z) : bSm)
        .border_color(isEd ? CYAN : isBypassed ? MUTE_BORDER : wired ? alpha(AMBER, 0.72) : BORDER_SUBTLE)
        .overflow_hidden();
      el = flexGrow ? el.flex_1().min_w(0) : el.w_full();
      if (isEd) {
        return el
          .h(Math.max(18, Math.round(25 * z)))
          .flex()
          .items_center()
          .cursor_text()
          .on_mouse_down("left", (_ev, cx) => cx.stop_propagation())
          .child(Input.new(h.textEdit.state).w_full().h_full().text_size(Math.max(9, ctrlFs)).text_color(WHITE));
      }
      if (canInlineEdit && !wired) {
        el = el
          .cursor_text()
          .on_mouse_down("left", (ev, cx) => {
            if (ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.beginInlineFieldEdit(node, fieldName, cx);
          });
      }
      return el
        .whitespace_nowrap()
        .text_size(ctrlFs)
        .text_color(isBypassed ? MUTE_GRAY : wired ? AMBER : FG)
        .child(truncate(valText, maxChars));
    };

    if (node.node_type === "set-var") {
      const nc = ctrls.find(c => c.field === "name");
      const vc = ctrls.find(c => c.field === "value");
      const nm = String(nc?.value ?? "VAR");
      const vw = Boolean(vc?.wired);
      const vv = vw ? "← wired" : String(vc?.value ?? "").replace(/\s+/g, " ").trim() || "(value)";
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(inlineBox("name", nm, false, 10, true))
          .child(div().flex_none().text_size(ctrlFs).font_weight(700).text_color(DIM).child("="))
          .child(inlineBox("value", vv, vw, 14, true))
      );
    } else if (node.node_type === "replace-text") {
      const fc = ctrls.find(c => c.field === "find");
      const rc = ctrls.find(c => c.field === "replace");
      const fv = fc?.wired ? "← wired" : String(fc?.value ?? "") || "(find)";
      const rv = rc?.wired ? "← wired" : String(rc?.value ?? "") || "(repl)";
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(inlineBox("find", fv, Boolean(fc?.wired), 10, true))
          .child(div().flex_none().text_size(ctrlFs).text_color(DIM).child("→"))
          .child(inlineBox("replace", rv, Boolean(rc?.wired), 10, true))
      );
    } else if (node.node_type === "math" || node.node_type === "compare") {
      const ac = ctrls.find(c => c.field === "a");
      const oc = ctrls.find(c => c.field === "op");
      const bc = ctrls.find(c => c.field === "b");
      const av = ac?.wired ? "← wired" : String(ac?.value ?? "0");
      const bv = bc?.wired ? "← wired" : String(bc?.value ?? "0");
      const opVal = String(oc?.value ?? (node.node_type === "math" ? "+" : ">"));
      const opts = Array.isArray(oc?.options) && oc.options.length > 0
        ? oc.options
        : node.node_type === "math"
          ? ["+", "-", "*", "/", "%"]
          : ["==", "!=", ">", ">=", "<", "<="];
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(inlineBox("a", av, Boolean(ac?.wired), 9, true))
          .child(
            div()
              .id(`mx-op-${node.id}`)
              .flex_none()
              .px(Math.max(3, 8 * z))
              .py(padY)
              .rounded(rSm)
              .bg(alpha(famCol, 0.24))
              .border(bSm)
              .border_color(famCol)
              .text_size(ctrlFs)
              .font_weight(700)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (ev, cx) => {
                if (ev?.modifiers?.alt || isBypassed) return;
                cx.stop_propagation();
                const idx = opts.indexOf(opVal);
                const next = opts[(idx + 1) % opts.length];
                h.setNodeField(node.id, "op", next, cx);
              })
              .child(safeText(opVal))
          )
          .child(inlineBox("b", bv, Boolean(bc?.wired), 9, true))
      );
      if (!isBypassed && node.node_type === "compare" && scope?.exit_code != null) {
        const ok = scope.exit_code === 0;
        inner.child(
          h_flex()
            .w_full()
            .px(padX)
            .py(Math.max(1, 2.5 * z))
            .rounded(rSm)
            .bg(alpha(ok ? GREEN : RED, 0.14))
            .border(bSm)
            .border_color(alpha(ok ? GREEN : RED, 0.45))
            .items_center()
            .justify_center()
            .text_size(microFs)
            .font_weight(700)
            .text_color(ok ? GREEN : RED)
            .child(ok ? "● true (exit 0)" : "✕ false (exit 1)")
        );
      }
    } else if (node.node_type === "awk" || node.node_type === "jq") {
      const codeField = node.node_type === "awk" ? "program" : "filter";
      const codeCtrl = ctrls.find(c => c.field === codeField);
      const rawCode = String(codeCtrl?.value ?? (node.node_type === "awk" ? "{ print $1 }" : "."));
      const codeLines = rawCode.split("\n").slice(0, 2);
      const isCodeEd = Boolean(
        h.textEdit &&
        h.textEdit.kind === "field" &&
        h.textEdit.inline &&
        h.textEdit.nodeId === node.id &&
        h.textEdit.field === codeField &&
        h.textEdit.state
      );
      if (isCodeEd) {
        inner.child(
          div()
            .id(`mx-inline-${node.id}-${codeField}`)
            .w_full()
            .h(Math.max(16, Math.round(28 * z)))
            .px(padX)
            .flex()
            .items_center()
            .rounded(rSm)
            .bg("#050c08")
            .border(Math.max(1, 1.6 * z))
            .border_color(CYAN)
            .cursor_text()
            .on_mouse_down("left", (_ev, cx) => cx.stop_propagation())
            .child(Input.new(h.textEdit.state).w_full().h_full().text_size(ctrlFs).text_color(WHITE))
        );
      } else {
        const codeBox = v_flex()
          .id(`mx-inline-${node.id}-${codeField}`)
          .w_full()
          .px(padX)
          .py(Math.max(1.5, 4 * z))
          .rounded(rSm)
          .bg("#050c08")
          .border(bSm)
          .border_color(isBypassed ? MUTE_BORDER : alpha(famCol, 0.55))
          .gap(Math.max(0.5, 1.5 * z))
          .overflow_hidden();
        if (canInlineEdit) {
          codeBox.cursor_text().on_mouse_down("left", (ev, cx) => {
            if (ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.beginInlineFieldEdit(node, codeField, cx);
          });
        }
        for (let ci = 0; ci < codeLines.length; ci++) {
          codeBox.child(
            div()
              .w_full()
              .truncate()
              .text_size(microFs)
              .font_weight(600)
              .text_color(isBypassed ? MUTE_GRAY : CYAN)
              .child(truncate(codeLines[ci] || " ", 24))
          );
        }
        inner.child(codeBox);
      }
      if (node.node_type === "awk") {
        const sc = ctrls.find(c => c.field === "sep");
        const sv = sc?.wired ? "← wired" : String(sc?.value ?? "");
        inner.child(
          h_flex()
            .w_full()
            .items_center()
            .gap(Math.max(2, 4 * z))
            .child(div().flex_none().text_size(microFs).text_color(DIM).child("-F"))
            .child(inlineBox("sep", sv || "(space)", Boolean(sc?.wired), 12, true))
        );
      }
    } else if (node.node_type === "fzf") {
      const pc = ctrls.find(c => c.field === "prompt");
      const pv = pc?.wired ? "← wired" : String(pc?.value ?? "Pick> ");
      inner.child(inlineBox("prompt", pv || "Pick> ", Boolean(pc?.wired), 18, false));
      const picked = !isBypassed && scope?.out_head?.[0];
      const totalC = scope?.in_head?.length || 0;
      const pickIdx = (node.mock_pick || 0) + 1;
      inner.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.8, 2.5 * z))
          .rounded(rSm)
          .bg(alpha(VIOLET, 0.16))
          .border(bSm)
          .border_color(alpha(VIOLET, 0.55))
          .whitespace_nowrap()
          .overflow_hidden()
          .text_size(microFs)
          .font_weight(600)
          .text_color(VIOLET)
          .child(
            picked
              ? truncate(`◈ #${Math.min(pickIdx, Math.max(1, totalC))}/${totalC}: ${picked}`, 24)
              : "◈ interactive TUI"
          )
      );
    } else if (node.node_type === "curl") {
      const mc = ctrls.find(c => c.field === "method");
      const uc = ctrls.find(c => c.field === "url");
      const mVal = String(mc?.value ?? "GET");
      const mOpts = Array.isArray(mc?.options) && mc.options.length ? mc.options : ["GET", "POST", "PUT", "DELETE"];
      const uVal = uc?.wired ? "← wired" : String(uc?.value ?? "https://...");
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(
            div()
              .id(`mx-curl-m-${node.id}`)
              .flex_none()
              .px(Math.max(2.5, 6 * z))
              .py(padY)
              .rounded(rSm)
              .bg(alpha(ORANGE, 0.22))
              .border(bSm)
              .border_color(ORANGE)
              .text_size(microFs)
              .font_weight(700)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (ev, cx) => {
                if (ev?.modifiers?.alt || isBypassed) return;
                cx.stop_propagation();
                const idx = mOpts.indexOf(mVal);
                h.setNodeField(node.id, "method", mOpts[(idx + 1) % mOpts.length], cx);
              })
              .child(safeText(mVal))
          )
          .child(inlineBox("url", uVal, Boolean(uc?.wired), 15, true))
      );
    } else if (node.node_type === "cut-cols") {
      const dc = ctrls.find(c => c.field === "delim");
      const fc = ctrls.find(c => c.field === "fields");
      const dv = dc?.wired ? "← wired" : String(dc?.value ?? ":");
      const fv = fc?.wired ? "← wired" : String(fc?.value ?? "1");
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(div().flex_none().text_size(microFs).text_color(DIM).child("-d"))
          .child(inlineBox("delim", dv, Boolean(dc?.wired), 6, true))
          .child(div().flex_none().text_size(microFs).text_color(DIM).child("-f"))
          .child(inlineBox("fields", fv, Boolean(fc?.wired), 6, true))
      );
    } else if (node.node_type === "if-cond") {
      const cc = ctrls.find(c => c.field === "cond");
      const cond = String(cc?.value ?? "") || "[ ... ]";
      inner.child(inlineBox("cond", cond, Boolean(cc?.wired), 22, false));
      const taken = node.taken_lane || null;
      const ec = ctrls.find(c => c.field === "else_body");
      const hasElse = Boolean(String(ec?.value ?? "").trim());
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(
            div()
              .id(`mx-if-then-${node.id}`)
              .flex_1()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.8, 2 * z))
              .rounded(rSm)
              .bg(taken === "then" ? alpha(GREEN, 0.22) : INPUT_BG)
              .border(bSm)
              .border_color(taken === "then" ? GREEN : BORDER_SUBTLE)
              .text_size(microFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : taken === "then" ? GREEN : MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (ev, cx) => {
                if (ev?.modifiers?.alt) return;
                cx.stop_propagation();
                h.diveSubGrid(node.id, "then", cx);
              })
              .child(taken === "then" ? "● THEN" : "THEN")
          )
          .child(
            div()
              .id(`mx-if-else-${node.id}`)
              .flex_1()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.8, 2 * z))
              .rounded(rSm)
              .bg(taken === "else" ? alpha(AMBER, 0.22) : INPUT_BG)
              .border(bSm)
              .border_color(taken === "else" ? AMBER : hasElse ? alpha(AMBER, 0.4) : BORDER_SUBTLE)
              .text_size(microFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : taken === "else" ? AMBER : hasElse ? FG : DIM)
              .cursor_pointer()
              .on_mouse_down("left", (ev, cx) => {
                if (ev?.modifiers?.alt) return;
                cx.stop_propagation();
                h.diveSubGrid(node.id, "else", cx);
              })
              .child(taken === "else" ? "● ELSE" : hasElse ? "ELSE" : "+ ELSE")
          )
      );
    } else if (node.node_type === "for-each") {
      const pc = ctrls.find(c => c.field === "pattern");
      const vc = ctrls.find(c => c.field === "var");
      const pv = pc?.wired ? "← wired" : String(pc?.value ?? "*.log");
      const vv = String(vc?.value ?? "f");
      inner.child(inlineBox("pattern", pv || "*.log", Boolean(pc?.wired), 20, false));
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .justify_between()
          .gap(Math.max(2, 4 * z))
          .child(
            div()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.6, 1.8 * z))
              .rounded(rSm)
              .bg(alpha(AMBER, 0.14))
              .border(bSm)
              .border_color(alpha(AMBER, 0.45))
              .text_size(microFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : AMBER)
              .child(safeText(`$${vv}`))
          )
          .child(
            div()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.6, 1.8 * z))
              .rounded(rSm)
              .bg(alpha(VIOLET, 0.16))
              .border(bSm)
              .border_color(alpha(VIOLET, 0.45))
              .text_size(microFs)
              .font_weight(600)
              .text_color(isBypassed ? MUTE_GRAY : VIOLET)
              .child(node.iter_count > 0 ? `${node.iter_count} items` : "sub-grid")
          )
      );
    } else if (node.node_type === "while-lines") {
      const vc = ctrls.find(c => c.field === "var");
      const bc = ctrls.find(c => c.field === "body");
      const vv = String(vc?.value ?? "line");
      const bv = String(bc?.value ?? "").replace(/\s+/g, " ").trim() || "echo \"$line\"";
      inner.child(inlineBox("body", bv, false, 20, false));
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .justify_between()
          .gap(Math.max(2, 4 * z))
          .child(
            div()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.6, 1.8 * z))
              .rounded(rSm)
              .bg(alpha(AMBER, 0.14))
              .border(bSm)
              .border_color(alpha(AMBER, 0.45))
              .text_size(microFs)
              .font_weight(700)
              .text_color(isBypassed ? MUTE_GRAY : AMBER)
              .child(safeText(`$${vv}`))
          )
          .child(
            div()
              .px(Math.max(2, 5 * z))
              .py(Math.max(0.6, 1.8 * z))
              .rounded(rSm)
              .bg(alpha(VIOLET, 0.16))
              .border(bSm)
              .border_color(alpha(VIOLET, 0.45))
              .text_size(microFs)
              .font_weight(600)
              .text_color(isBypassed ? MUTE_GRAY : VIOLET)
              .child(node.iter_count > 0 ? `${node.iter_count} lines` : "per line")
          )
      );
    } else if (node.node_type === "func-def") {
      const nc = ctrls.find(c => c.field === "name");
      const bc = ctrls.find(c => c.field === "body");
      const nm = String(nc?.value ?? "process");
      const bodyPreview = String(bc?.value ?? "").split("\n")[0]?.trim() || ":";
      inner.child(
        h_flex()
          .w_full()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(div().flex_none().text_size(microFs).font_weight(700).text_color(VIOLET).child("fn"))
          .child(inlineBox("name", nm, false, 14, true))
          .child(div().flex_none().text_size(microFs).font_weight(700).text_color(DIM).child("()"))
      );
      inner.child(
        div()
          .w_full()
          .px(padX)
          .py(Math.max(1, 2.5 * z))
          .rounded(rSm)
          .bg("#050c08")
          .border(bSm)
          .border_color(alpha(VIOLET, 0.45))
          .truncate()
          .text_size(microFs)
          .text_color(isBypassed ? MUTE_GRAY : CYAN)
          .child(truncate(bodyPreview, 24))
      );
    } else {
      const mainCtrl = ctrls.find(c => c.widget !== "switch" && c.widget !== "stepper");
      if (mainCtrl) {
        const mainWired = Boolean(mainCtrl.wired);
        const txt = mainWired
          ? "← wired"
          : String(mainCtrl.value ?? "").replace(/\s+/g, " ").trim() || "(click to type)";
        inner.child(inlineBox(mainCtrl.field, txt, mainWired, 22, false));
      }
    }

    // Live interactive switches & steppers stay active at ANY zoom (Bitwig rule!)
    const inlineCtrls = ctrls.filter(c => c.widget === "switch" || c.widget === "stepper");
    if (inlineCtrls.length > 0) {
      const row = h_flex().gap(Math.max(1.5, 5 * z)).items_center().overflow_hidden();
      for (let i = 0; i < Math.min(2, inlineCtrls.length); i++) {
        const c = inlineCtrls[i];
        if (c.widget === "switch") {
          const on = Boolean(c.value);
          row.child(
            div()
              .id(`mx-sw-${node.id}-${c.field}`)
              .px(Math.max(2, 7.5 * z))
              .py(Math.max(0.8, 2.8 * z))
              .rounded(Math.max(1.5, 4.5 * z))
              .bg(on ? alpha(famCol, 0.25) : INPUT_BG)
              .border(bSm)
              .border_color(on ? famCol : BORDER)
              .text_size(pillFs)
              .font_weight(on ? 600 : 400)
              .text_color(isBypassed ? MUTE_GRAY : on ? WHITE : MUTED)
              .whitespace_nowrap()
              .cursor_pointer()
              .on_mouse_down("left", (_ev, cx) => {
                cx.stop_propagation();
                h.setNodeField(node.id, c.field, !on, cx);
              })
              .child(safeText(c.label))
          );
        } else if (c.widget === "stepper") {
          const cur = Number(c.value ?? 5);
          const min = c.min ?? 1;
          const max = c.max ?? 9999;
          row.child(
            h_flex()
              .id(`mx-step-${node.id}-${c.field}`)
              .items_center()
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
              .child(div().text_size(ctrlFs).font_weight(700).text_color(isBypassed ? MUTE_GRAY : WHITE).child(String(cur)))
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
              )
          );
        }
      }
      inner.child(row);
    }

    // Subtle Extra Flags badge when power-user flags are set on a CLI node
    if (!isBypassed && node.extra_flags) {
      inner.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.5, 2 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(CYAN, 0.14))
          .border(bSm)
          .border_color(alpha(CYAN, 0.45))
          .whitespace_nowrap()
          .overflow_hidden()
          .text_size(microFs)
          .font_weight(600)
          .text_color(CYAN)
          .child(truncate(`⚙ ${node.extra_flags}`, 24))
      );
    }

    // Inline Bitwig-style Micro-Visualizer strip (live 1-line stdout or stderr peek right on the faceplate!)
    const cwdDrift = !isBypassed && node.node_type === "block" && node.block_cwd && h.graph?.cwd && node.block_cwd !== h.graph.cwd;
    if (cwdDrift) {
      const parts = String(node.block_cwd).split("/").filter(Boolean);
      const tail = parts.length ? parts[parts.length - 1] : node.block_cwd;
      inner.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.5, 2 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(AMBER, 0.12))
          .border(bSm)
          .border_color(alpha(AMBER, 0.45))
          .whitespace_nowrap()
          .overflow_hidden()
          .text_size(microFs)
          .text_color(AMBER)
          .child(truncate(node.wrap_cwd ? `cd …/${tail} ✓` : `in …/${tail}`, 22))
      );
    }
    const microErr = !isBypassed && scope?.stderr_head?.[0];
    const microOut = !isBypassed && node.node_type !== "fzf" && scope?.out_head?.[0];
    if (microErr || microOut) {
      inner.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.8, 2.5 * z))
          .rounded(Math.max(1.5, 4.5 * z))
          .bg(microErr ? alpha(RED, 0.12) : "#050b08")
          .border(bSm)
          .border_color(microErr ? alpha(RED, 0.45) : alpha(GREEN, 0.25))
          .whitespace_nowrap()
          .overflow_hidden()
          .text_size(microFs)
          .text_color(microErr ? RED : GREEN)
          .child(truncate(microErr ? `✕ ${microErr}` : `▸ ${microOut}`, 20))
      );
    }

    return inner;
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

    return div()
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
      .cursor_grab()
      .on_mouse_down("left", (ev, cx) => {
        cx.stop_propagation();
        h.startMinimapDrag(ev, MM_W, MM_H, cx);
      })
      .children(items);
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
