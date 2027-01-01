// Transparent 60 FPS overlay:
//   - Owns window mouse move/up listeners ONLY while dragging (0 idle overhead!)
//   - Live grid-snapped ghosts, non-snapping port highlights, Drag-to-Insert wire highlights,
//     wire-only vs node marquee live pills, right-drag red knife wire cutter,
//     contextual Quick-Add fuzzy popup at cursor, and centered custom-node delete modal!
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  CARD_BG, INPUT_BG, BORDER, WHITE, CYAN, AMBER, GREEN, ORANGE, FG, MUTED, DIM, RED,
  GRID_UNIT, CARD_HEADER_H, CARD_PORT_INSET,
  sigColor, familyColor, alpha, clamp, wireControlPoints,
  bezierPointAndTangent, arrowTriangle, worldToScreen, marqueeHitTest, safeText, truncate,
} from "./theme.js";

export class OverlayView extends View {
  init(p) {
    this.host = p.host;
  }

  render() {
    const h = this.host;
    const drag = h.drag;
    const modal = h.deleteModal;
    const closeModal = h.closeModal;
    const quickAdd = h.quickAdd;
    const wirePeek = !drag && !modal && !closeModal && !quickAdd && h.hoverTarget?.kind === "wire" ? h.hoverTarget : null;

    // Zero-size idle stub when nothing is active
    if (!drag && !modal && !closeModal && !quickAdd && !wirePeek) {
      return div().w(0).h(0);
    }

    const w = Math.max(120, h.canvasSize.w || 960);
    const hPx = Math.max(120, h.canvasSize.h || 560);
    const layers = [];

    // 1. Marquee selection box + live wire-only / node preview badge
    if (drag?.kind === "marquee" && drag.moved) {
      const x = Math.min(drag.startX, drag.sx);
      const y = Math.min(drag.startY, drag.sy);
      const bw = Math.abs(drag.sx - drag.startX);
      const bh = Math.abs(drag.sy - drag.startY);
      if (bw > 2 && bh > 2) {
        const preview = marqueeHitTest(h.graph, h.camera, x, y, x + bw, y + bh);
        const wireOnly = preview.nodeIds.length === 0 && preview.wireIds.length > 0;
        const boxCol = wireOnly ? AMBER : CYAN;
        layers.push(
          div()
            .absolute()
            .left(Math.round(x))
            .top(Math.round(y))
            .w(Math.round(bw))
            .h(Math.round(bh))
            .rounded(4)
            .bg(alpha(boxCol, 0.14))
            .border(1.5)
            .border_color(boxCol)
        );
        if (preview.nodeIds.length > 0 || preview.wireIds.length > 0) {
          const pillTxt = wireOnly
            ? `${preview.wireIds.length} ${preview.wireIds.length === 1 ? "wire" : "wires"} only`
            : `${preview.nodeIds.length} ${preview.nodeIds.length === 1 ? "node" : "nodes"}${preview.wireIds.length ? ` · ${preview.wireIds.length}w` : ""}`;
          layers.push(
            div()
              .absolute()
              .left(Math.round(x))
              .top(Math.max(4, Math.round(y - 28)))
              .px(9)
              .py(3)
              .rounded(5)
              .bg("#0b1511")
              .border(1)
              .border_color(boxCol)
              .text_size(12)
              .font_weight(600)
              .text_color(boxCol)
              .child(pillTxt)
          );
        }
      }
    }

    // 2. Right-drag curved polyline laser knife cutter (cuts all crossed wires in one stroke!)
    if (drag?.kind === "knife" && drag.moved) {
      const trail = drag.trail && drag.trail.length >= 2
        ? drag.trail
        : [{ x: drag.startX, y: drag.startY }, { x: drag.sx, y: drag.sy }];
      const glowPb = PathBuilder.stroke(6.5).move_to(trail[0].x, trail[0].y);
      const bladePb = PathBuilder.stroke(2.4).move_to(trail[0].x, trail[0].y);
      for (let i = 1; i < trail.length; i++) {
        glowPb.line_to(trail[i].x, trail[i].y);
        bladePb.line_to(trail[i].x, trail[i].y);
      }
      const glow = glowPb.build();
      if (glow) layers.push(window.paint_path(glow, alpha(RED, 0.28)).absolute().left(0).top(0).w(w).h(hPx));

      const blade = bladePb.build();
      if (blade) layers.push(window.paint_path(blade, RED).absolute().left(0).top(0).w(w).h(hPx));

      const nHit = (drag.hitWireIds || []).length;
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(drag.sx + 14), 8, w - 190))
          .top(clamp(Math.round(drag.sy - 30), 8, hPx - 34))
          .px(9)
          .py(4)
          .rounded(5)
          .bg("#1d0c0d")
          .border(1)
          .border_color(RED)
          .text_size(12)
          .font_weight(600)
          .text_color(RED)
          .child(nHit > 0 ? `✂ Cut ${nHit} ${nHit === 1 ? "wire" : "wires"}` : "✂ Drag across wires to cut")
      );
    }

    // 3. Live wire drag or Bitwig Ctrl-unplug amber rubbery wire (MAGNETICALLY SNAPS to compatible ports!)
    if (drag && (drag.kind === "wire" || drag.kind === "unplug")) {
      const isUnplug = drag.kind === "unplug";
      const snapped = Boolean(drag.highlight);
      const endPos = snapped
        ? { x: drag.highlight.x, y: drag.highlight.y }
        : { x: drag.sx, y: drag.sy };
      const p0 = drag.fromSide === "out" ? { x: drag.originX, y: drag.originY } : endPos;
      const p1 = drag.fromSide === "out" ? endPos : { x: drag.originX, y: drag.originY };
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, h.camera.zoom);
      const col = isUnplug ? AMBER : sigColor(drag.wireKind);

      const glow = PathBuilder.stroke(snapped ? 9 : 7)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (glow) layers.push(window.paint_path(glow, alpha(snapped ? WHITE : col, snapped ? 0.36 : 0.28)).absolute().left(0).top(0).w(w).h(hPx));

      const stroke = PathBuilder.stroke(snapped ? 3.8 : 3.2)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (stroke) layers.push(window.paint_path(stroke, col).absolute().left(0).top(0).w(w).h(hPx));

      const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.56);
      const tri = PathBuilder.fill().add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, 8.5), true).build();
      if (tri) layers.push(window.paint_path(tri, col).absolute().left(0).top(0).w(w).h(hPx));

      if (drag.invalidTarget) {
        const inv = drag.invalidTarget;
        layers.push(
          div()
            .absolute()
            .left(Math.round(inv.x - 14))
            .top(Math.round(inv.y - 14))
            .w(28)
            .h(28)
            .rounded_full()
            .bg(alpha(RED, 0.28))
            .border(2)
            .border_color(RED)
            .flex()
            .items_center()
            .justify_center()
            .text_size(14)
            .font_weight(700)
            .text_color(WHITE)
            .child("✕")
        );
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(inv.x + 16), 8, w - 260))
            .top(clamp(Math.round(inv.y - 30), 8, hPx - 34))
            .px(10)
            .py(5)
            .rounded(5)
            .bg("#1d0c0d")
            .border(1)
            .border_color(RED)
            .text_size(12)
            .font_weight(600)
            .text_color(RED)
            .child(safeText(inv.reason || "Invalid connection"))
        );
      } else if (!snapped) {
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(drag.sx + 16), 8, w - 300))
            .top(clamp(Math.round(drag.sy - 32), 8, hPx - 36))
            .px(10)
            .py(5)
            .rounded(5)
            .bg(isUnplug ? "#1a150a" : "#0b1712")
            .border(1)
            .border_color(isUnplug ? AMBER : CYAN)
            .text_size(12)
            .text_color(isUnplug ? AMBER : CYAN)
            .child(isUnplug ? "Drop on port to re-route · Release here to unplug" : "Snap to glowing port · Release in space for Quick-Add")
        );
      }
    }

    // 3b. Live Resizing Pill when dragging Tap's bottom-right corner grip!
    if (drag?.kind === "resize_node" && drag.node) {
      const z = h.camera.zoom;
      const gw = drag.previewGw ?? drag.origGw;
      const gh = drag.previewGh ?? drag.origGh;
      const pos = worldToScreen((drag.node.gx + gw) * GRID_UNIT, (drag.node.gy + gh) * GRID_UNIT, h.camera);
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(pos.x - 108), 8, Math.max(8, w - 120)))
          .top(clamp(Math.round(pos.y + 8), 8, Math.max(8, hPx - 32)))
          .px(9)
          .py(4)
          .rounded(5)
          .bg("#0b1712")
          .border(1)
          .border_color(CYAN)
          .text_size(12)
          .font_weight(700)
          .text_color(CYAN)
          .child(`${gw}×${gh} cells`)
      );
    }

    // 3c. Wire-Hover Live Stream Peek Tooltip (replaces static idle line-count pills!)
    if (wirePeek && wirePeek.wire) {
      const wire = wirePeek.wire;
      const col = wire.state === "needs_run" ? AMBER : wire.state === "gated" ? DIM : sigColor(wire.kind);
      const fromName = wirePeek.fromNode?.name || `#${wire.from_node}`;
      const toName = wirePeek.toNode?.name || `#${wire.to_node}`;
      const peekLines = Array.isArray(wire.peek_lines) ? wire.peek_lines : [];
      const tipW = 310;
      const tipH = 66 + Math.min(8, Math.max(1, peekLines.length)) * 17;
      const tx = clamp(Math.round((wirePeek.x || 200) + 16), 10, Math.max(10, w - tipW - 10));
      const ty = clamp(Math.round((wirePeek.y || 140) - tipH - 12), 10, Math.max(10, hPx - tipH - 10));

      const card = v_flex()
        .id("mx-wire-peek")
        .absolute()
        .left(tx)
        .top(ty)
        .w(tipW)
        .p(10)
        .gap(5)
        .rounded(9)
        .bg("#08120df2")
        .border(1.5)
        .border_color(col)
        .child(
          h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap(6)
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(12)
                .font_weight(700)
                .text_color(WHITE)
                .child(safeText(`${fromName} [${wire.from_port}] → ${toName} [${wire.to_port}]`))
            )
            .when(Boolean(wire.shape), el =>
              el.child(
                div()
                  .flex_none()
                  .px(6)
                  .py(1.5)
                  .rounded(4)
                  .bg(alpha(col, 0.2))
                  .border(1)
                  .border_color(alpha(col, 0.65))
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(col)
                  .child(safeText(wire.shape))
              )
            )
        )
        .child(
          div()
            .text_size(11.5)
            .font_weight(600)
            .text_color(col)
            .child(safeText(wire.peek_header || wire.state || "idle"))
        );

      if (peekLines.length > 0) {
        const body = v_flex()
          .w_full()
          .p(7)
          .gap(2)
          .rounded(6)
          .bg("#040906")
          .border(1)
          .border_color(alpha(col, 0.3));
        for (let i = 0; i < Math.min(8, peekLines.length); i++) {
          body.child(
            div()
              .w_full()
              .truncate()
              .text_size(11.5)
              .text_color(wire.kind === "stderr" ? RED : wire.kind === "value" ? AMBER : FG)
              .child(truncate(peekLines[i], 42))
          );
        }
        card.child(body);
      }
      layers.push(card);
    }

    // 4. Dragged palette or Terminal Block ghost card (LIVE grid-snapped!)
    if ((drag?.kind === "palette" || drag?.kind === "term_block") && drag.moved && drag.sy >= 0) {
      const z = h.camera.zoom;
      const isBlk = drag.kind === "term_block";
      const node = isBlk
        ? { name: `Block #${drag.termBlock.id}`, family: "blocks", summary: drag.termBlock.cmd, node_type: "block" }
        : drag.paletteNode;
      const famCol = familyColor(node.family);
      const gwU = isBlk ? 18 : node.node_type === "probe" ? 22 : node.mini_widget === "frame" || node.node_type === "script" || node.node_type === "awk" || node.node_type === "jq" ? 18 : 16;
      const ghU = isBlk ? 10 : node.node_type === "probe" ? 13 : node.mini_widget === "frame" || node.node_type === "script" || node.node_type === "awk" || node.node_type === "jq" ? 10 : 9;
      const gwPx = Math.round(gwU * GRID_UNIT * z);
      const ghPx = Math.round(ghU * GRID_UNIT * z);
      const pos = drag.snapGx != null
        ? worldToScreen(drag.snapGx * GRID_UNIT, drag.snapGy * GRID_UNIT, h.camera)
        : { x: drag.sx - gwPx / 2, y: drag.sy - ghPx / 2 };

      layers.push(
        v_flex()
          .absolute()
          .left(Math.round(pos.x))
          .top(Math.round(pos.y))
          .w(Math.max(24, gwPx))
          .h(Math.max(14, ghPx))
          .rounded(Math.max(2.5, 11 * z))
          .bg(alpha(CARD_BG, 0.92))
          .border(Math.max(1.5, 2.8 * z))
          .border_color(drag.dockTarget || drag.highlight || drag.wireTarget ? WHITE : node.effect === "changes" ? ORANGE : famCol)
          .overflow_hidden()
          .child(
            h_flex()
              .w_full()
              .h(Math.max(10, CARD_HEADER_H * z))
              .px(Math.max(2.5, 10 * z))
              .items_center()
              .border_b(Math.max(0.5, 1 * z))
              .border_color(alpha(famCol, 0.35))
              .child(div().text_size(Math.max(2.8, 15 * z)).font_weight(700).text_color(WHITE).child(safeText(node.name)))
          )
          .child(
            div()
              .flex_1()
              .w_full()
              .flex()
              .items_center()
              .justify_center()
              .px(Math.max(3, 10 * z))
              .text_size(Math.max(2.4, 12 * z))
              .text_color(MUTED)
              .child(safeText(node.summary || node.cmd_hint || ""))
          )
      );

      if (drag.highlight) {
        const hl = drag.highlight;
        const cardAnchor = hl.side === "out"
          ? { x: pos.x + CARD_PORT_INSET * z, y: pos.y + ghPx / 2 }
          : { x: pos.x + gwPx - CARD_PORT_INSET * z, y: pos.y + ghPx / 2 };
        const p0 = hl.side === "out" ? { x: hl.x, y: hl.y } : cardAnchor;
        const p1 = hl.side === "out" ? cardAnchor : { x: hl.x, y: hl.y };
        const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, z);
        const col = sigColor(hl.port.kind);
        const preview = PathBuilder.stroke(2.8)
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (preview) layers.push(window.paint_path(preview, alpha(col, 0.88)).absolute().left(0).top(0).w(w).h(hPx));
      }
    }

    // 5. Existing node drag: real node(s), flexing wires & displaced neighbors ALREADY render live on CanvasView!
    // Draw ONLY the optional port-connect preview tether when dragging a single node over another port.
    if (drag?.kind === "node" && drag.moved && drag.node && drag.highlight) {
      const z = h.camera.zoom;
      const n = drag.node;
      const gwPx = Math.round(Math.max(14, n.gw || 16) * GRID_UNIT * z);
      const ghPx = Math.round(Math.max(8, n.gh || 9) * GRID_UNIT * z);
      const gx = drag.snapGx ?? n.gx;
      const gy = drag.snapGy ?? n.gy;
      const pos = worldToScreen(gx * GRID_UNIT, gy * GRID_UNIT, h.camera);
      const hl = drag.highlight;
      const cardAnchor = hl.side === "out"
        ? { x: pos.x + CARD_PORT_INSET * z, y: pos.y + ghPx / 2 }
        : { x: pos.x + gwPx - CARD_PORT_INSET * z, y: pos.y + ghPx / 2 };
      const p0 = hl.side === "out" ? { x: hl.x, y: hl.y } : cardAnchor;
      const p1 = hl.side === "out" ? cardAnchor : { x: hl.x, y: hl.y };
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, z);
      const col = sigColor(hl.port.kind);
      const preview = PathBuilder.stroke(2.8)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (preview) layers.push(window.paint_path(preview, alpha(col, 0.88)).absolute().left(0).top(0).w(w).h(hPx));
    }

    // 5b. Bitwig Module-on-Module Flush Docking Preview Bridge Pill & Tooltip!
    if (drag?.dockTarget && drag.moved) {
      const dt = drag.dockTarget;
      const z = h.camera.zoom;
      const seam = worldToScreen(dt.seamGx * GRID_UNIT, dt.seamGy * GRID_UNIT, h.camera);
      const wp = dt.wirePreview;
      const pillCol = dt.autoWire && wp ? sigColor(wp.kind) : DIM;
      const bridgeW = Math.max(12, Math.round(28 * z));
      const bridgeH = Math.max(6, Math.round(12 * z));

      if (dt.autoWire && wp) {
        layers.push(
          div()
            .absolute()
            .left(Math.round(seam.x - bridgeW * 0.72))
            .top(Math.round(seam.y - bridgeH * 0.78))
            .w(Math.round(bridgeW * 1.44))
            .h(Math.round(bridgeH * 1.56))
            .rounded_full()
            .bg(alpha(pillCol, 0.34))
        );
      }
      layers.push(
        div()
          .absolute()
          .left(Math.round(seam.x - bridgeW / 2))
          .top(Math.round(seam.y - bridgeH / 2))
          .w(bridgeW)
          .h(bridgeH)
          .rounded_full()
          .bg(dt.autoWire && wp ? pillCol : "#132019")
          .border(Math.max(1.2, 2 * z))
          .border_color(dt.autoWire && wp ? WHITE : alpha(MUTED, 0.75))
      );

      let dockMsg = `Dock ${dt.side} of ${safeText(dt.targetNode.name)} · flush`;
      if (!dt.autoWire) {
        dockMsg = `Dock ${dt.side} of ${safeText(dt.targetNode.name)} · flush (Shift: no wire)`;
      } else if (wp?.mode === "splice_left") {
        const srcName = wp.srcNode ? `${safeText(wp.srcNode.name)} → ` : "";
        dockMsg = `⚡ Splice left of ${safeText(dt.targetNode.name)} · ${srcName}${safeText(dt.dragName)} → ${safeText(dt.targetNode.name)} (Shift = no wire)`;
      } else if (wp?.mode === "splice_right") {
        const dstName = wp.dstNode ? ` → ${safeText(wp.dstNode.name)}` : "";
        dockMsg = `⚡ Splice right of ${safeText(dt.targetNode.name)} · ${safeText(dt.targetNode.name)} → ${safeText(dt.dragName)}${dstName} (Shift = no wire)`;
      } else if (wp) {
        dockMsg = `⚡ Dock ${dt.side} of ${safeText(dt.targetNode.name)} · ${safeText(wp.outLabel)} → ${safeText(wp.inLabel)} (Shift = no wire)`;
      }
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(seam.x - 160), 8, Math.max(8, w - 340)))
          .top(Math.max(8, Math.round(seam.y - 54)))
          .px(10)
          .py(5)
          .rounded(6)
          .bg("#0a1610")
          .border(1.5)
          .border_color(dt.autoWire && wp ? pillCol : BORDER)
          .text_size(12)
          .font_weight(600)
          .text_color(dt.autoWire && wp ? WHITE : MUTED)
          .child(dockMsg)
      );
    }

    // 6. Drag-to-Insert wire target ring + tooltip
    if (drag?.wireTarget && !drag.highlight && !drag.dockTarget) {
      const wt = drag.wireTarget;
      layers.push(
        div()
          .absolute()
          .left(Math.round(wt.x - 15))
          .top(Math.round(wt.y - 15))
          .w(30)
          .h(30)
          .rounded_full()
          .bg(alpha(CYAN, 0.28))
          .border(2)
          .border_color(WHITE)
          .flex()
          .items_center()
          .justify_center()
          .text_size(16)
          .font_weight(700)
          .text_color(WHITE)
          .child("+")
      );
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(wt.x - 120), 8, w - 270))
          .top(Math.max(8, Math.round(wt.y - 48)))
          .px(10)
          .py(5)
          .rounded(5)
          .bg("#0a1510")
          .border(1)
          .border_color(CYAN)
          .text_size(12.5)
          .font_weight(600)
          .text_color(WHITE)
          .child(`Release to insert into ${safeText(wt.fromNode.name)} → ${safeText(wt.toNode.name)}`)
      );
    }

    // 7. Port highlight / magnetic wire-snap ring + tooltip
    if (drag?.highlight) {
      const s = drag.highlight;
      const isWireSnap = drag.kind === "wire" || drag.kind === "unplug";
      const rSize = isWireSnap ? 30 : 26;
      const col = sigColor(s.port.kind);
      layers.push(
        div()
          .absolute()
          .left(Math.round(s.x - rSize / 2))
          .top(Math.round(s.y - rSize / 2))
          .w(rSize)
          .h(rSize)
          .rounded_full()
          .bg(alpha(col, isWireSnap ? 0.34 : 0.25))
          .border(isWireSnap ? 2.5 : 2)
          .border_color(WHITE)
          .flex()
          .items_center()
          .justify_center()
          .child(div().w(12).h(12).rounded_full().bg(col).border(1.5).border_color(WHITE))
      );

      const actionLabel =
        drag.kind === "unplug"
          ? `Re-route → ${safeText(s.node.name)} [${safeText(s.port.label)}]`
          : drag.kind === "wire"
            ? `Snapped → ${safeText(s.node.name)} [${safeText(s.port.label)}]`
            : `Release to connect → ${safeText(s.node.name)} [${safeText(s.port.label)}]`;

      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(s.x - 110), 8, w - 250))
          .top(Math.max(8, Math.round(s.y - 50)))
          .px(10)
          .py(5)
          .rounded(5)
          .bg("#0a140f")
          .border(1)
          .border_color(WHITE)
          .text_size(12.5)
          .font_weight(600)
          .text_color(FG)
          .child(actionLabel)
      );
    }

    // 8. Contextual Quick-Add Fuzzy Popup at cursor (Double-click canvas or Drop wire in space!)
    if (quickAdd) {
      const items = h.getQuickAddItems();
      const popW = 340;
      const popH = Math.min(368, 92 + Math.max(1, items.length) * 34);
      const px = clamp(Math.round(quickAdd.x), 12, Math.max(12, w - popW - 12));
      const py = clamp(Math.round(quickAdd.y), 12, Math.max(12, hPx - popH - 12));
      const q = quickAdd.query || "";
      const selIdx = clamp(quickAdd.selectedIdx || 0, 0, Math.max(0, items.length - 1));

      const listEl = v_flex().w_full().gap(2);
      if (items.length === 0) {
        listEl.child(
          div()
            .px(10)
            .py(12)
            .text_size(12.5)
            .text_color(DIM)
            .child(`No matching module for "${safeText(q)}"`)
        );
      } else {
        for (let i = 0; i < items.length; i++) {
          const item = items[i];
          const isSel = i === selIdx;
          const famCol = familyColor(item.family);
          listEl.child(
            h_flex()
              .id(`mx-qa-item-${item.node_type}`)
              .w_full()
              .h(32)
              .px(10)
              .gap(8)
              .rounded(5)
              .items_center()
              .justify_between()
              .bg(isSel ? alpha(CYAN, 0.2) : "#00000000")
              .border(1)
              .border_color(isSel ? alpha(CYAN, 0.65) : "#00000000")
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                cx.stop_propagation();
                h.commitQuickAdd(item, cx);
              })
              .child(
                h_flex()
                  .flex_1()
                  .min_w(0)
                  .items_center()
                  .gap(8)
                  .child(div().w(8).h(8).flex_none().rounded_full().bg(famCol))
                  .child(div().flex_none().text_size(13.5).font_weight(700).text_color(WHITE).child(safeText(item.name)))
                  .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(MUTED).child(safeText(item.summary || "")))
              )
              .child(
                div()
                  .flex_none()
                  .text_size(11)
                  .text_color(famCol)
                  .child(safeText(item.family))
              )
          );
        }
      }

      layers.push(
        div()
          .id("mx-qa-backdrop")
          .absolute()
          .left(0)
          .top(0)
          .size_full()
          .bg("#00000033")
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.closeQuickAdd(cx);
          })
          .child(
            v_flex()
              .id("mx-qa-box")
              .absolute()
              .left(px)
              .top(py)
              .w(popW)
              .p(12)
              .gap(8)
              .rounded(10)
              .bg("#0c1611f5")
              .border(1.5)
              .border_color(CYAN)
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                h_flex()
                  .justify_between()
                  .items_center()
                  .child(
                    div()
                      .text_size(13)
                      .font_weight(700)
                      .text_color(CYAN)
                      .child(quickAdd.pendingWire ? "⚡ Quick-Add & Auto-Wire" : "⚡ Quick-Add Module")
                  )
                  .child(div().text_size(11.5).text_color(DIM).child("↑↓ · ↵ · Esc"))
              )
              .child(
                div()
                  .w_full()
                  .px(10)
                  .py(6)
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(CYAN)
                  .text_size(13.5)
                  .text_color(WHITE)
                  .whitespace_nowrap()
                  .overflow_hidden()
                  .child(q ? `${safeText(q)}▌` : "Type scope, grep, sed, if, for…▌")
              )
              .child(listEl)
          )
      );
    }

    // 9. Centered Modal Confirmation Dialog for deleting custom nodes
    if (modal) {
      layers.push(
        div()
          .id("mx-delete-modal-backdrop")
          .absolute()
          .left(0)
          .top(0)
          .size_full()
          .bg("#040806cc")
          .flex()
          .items_center()
          .justify_center()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.closeDeleteModal(cx);
          })
          .child(
            v_flex()
              .id("mx-delete-modal-box")
              .w(430)
              .p(20)
              .rounded(11)
              .bg(CARD_BG)
              .border(1.5)
              .border_color(RED)
              .gap(13)
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                div()
                  .text_size(16.5)
                  .font_weight(700)
                  .text_color(WHITE)
                  .child(`Delete custom node "${safeText(modal.name)}"?`)
              )
              .child(
                div()
                  .text_size(13.5)
                  .text_color(MUTED)
                  .child("This permanently removes the custom .kdl definition from disk. Built-in factory nodes are unaffected.")
              )
              .child(
                div()
                  .px(11)
                  .py(7)
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(BORDER)
                  .text_size(12.5)
                  .text_color(DIM)
                  .child(`~/.config/matrix/nodes/${safeText(modal.nodeType)}.kdl`)
              )
              .child(
                h_flex()
                  .w_full()
                  .justify_end()
                  .gap(9)
                  .pt(4)
                  .child(
                    div()
                      .id("mx-modal-cancel")
                      .px(16)
                      .py(8)
                      .rounded(5)
                      .bg(INPUT_BG)
                      .border(1)
                      .border_color(BORDER)
                      .text_size(13.5)
                      .font_weight(500)
                      .text_color(FG)
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        h.closeDeleteModal(cx);
                      })
                      .child("Cancel [Esc]")
                  )
                  .child(
                    div()
                      .id("mx-modal-confirm")
                      .px(18)
                      .py(8)
                      .rounded(5)
                      .bg(RED)
                      .border(1)
                      .border_color("#ff9b9b")
                      .text_size(13.5)
                      .font_weight(700)
                      .text_color("#0a0f0c")
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        h.confirmDeleteModal(cx);
                      })
                      .child("Delete")
                  )
              )
          )
      );
    }

    // 10. Centered Close Confirmation Dialog (Apply to terminal vs Discard changes)
    if (closeModal) {
      const isBlk = closeModal.mode === "block";
      layers.push(
        div()
          .id("mx-close-modal-backdrop")
          .absolute()
          .left(0)
          .top(0)
          .size_full()
          .bg("#040806cc")
          .flex()
          .items_center()
          .justify_center()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.closeCloseModal(cx);
          })
          .child(
            v_flex()
              .id("mx-close-modal-box")
              .w(490)
              .p(20)
              .rounded(11)
              .bg(CARD_BG)
              .border(1.5)
              .border_color(CYAN)
              .gap(13)
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                div()
                  .text_size(16.5)
                  .font_weight(700)
                  .text_color(WHITE)
                  .child(isBlk ? "Take changes back to terminal?" : "Save scratch script before closing?")
              )
              .child(
                div()
                  .text_size(13)
                  .text_color(MUTED)
                  .child(
                    isBlk
                      ? "Apply drops this Bash into your terminal prompt. Discard closes Matrix without touching your prompt."
                      : "Save writes an executable .sh scratch script. Discard closes without saving."
                  )
              )
              .when(Boolean(closeModal.bash), el =>
                el.child(
                  div()
                    .px(11)
                    .py(8)
                    .rounded(6)
                    .bg(INPUT_BG)
                    .border(1)
                    .border_color(BORDER)
                    .text_size(12.5)
                    .text_color(CYAN)
                    .child(truncate(closeModal.bash, 140))
                )
              )
              .child(
                h_flex()
                  .w_full()
                  .justify_between()
                  .items_center()
                  .gap(8)
                  .pt(4)
                  .child(
                    div()
                      .id("mx-close-discard")
                      .px(13)
                      .py(8)
                      .rounded(5)
                      .bg(alpha(RED, 0.16))
                      .border(1)
                      .border_color(alpha(RED, 0.72))
                      .text_size(13)
                      .font_weight(600)
                      .text_color(RED)
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        h.discardAndClose(cx);
                      })
                      .child("Discard [d]")
                  )
                  .child(
                    h_flex()
                      .gap(8)
                      .child(
                        div()
                          .id("mx-close-cancel")
                          .px(13)
                          .py(8)
                          .rounded(5)
                          .bg(INPUT_BG)
                          .border(1)
                          .border_color(BORDER)
                          .text_size(13)
                          .font_weight(500)
                          .text_color(FG)
                          .cursor_pointer()
                          .on_mouse_down("left", (_e, cx) => {
                            cx.stop_propagation();
                            h.closeCloseModal(cx);
                          })
                          .child("Cancel [Esc]")
                      )
                      .child(
                        div()
                          .id("mx-close-apply")
                          .px(15)
                          .py(8)
                          .rounded(5)
                          .bg(alpha(GREEN, 0.26))
                          .border(1)
                          .border_color(GREEN)
                          .text_size(13)
                          .font_weight(700)
                          .text_color(WHITE)
                          .cursor_pointer()
                          .on_mouse_down("left", (_e, cx) => {
                            cx.stop_propagation();
                            h.finishAndClose(false, cx);
                          })
                          .child(isBlk ? "Apply to prompt [↵]" : "Save .sh [↵]")
                      )
                  )
              )
          )
      );
    }

    // Window drag capture is owned by `matrix-root` so resizing Inspector or dragging outside
    // stage never drops tracking; OverlayView renders purely visual overlays & modals!
    return div()
      .id("mx-overlay-active")
      .relative()
      .size_full()
      .overflow_hidden()
      .children(layers);
  }
}
