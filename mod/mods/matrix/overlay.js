// Transparent 60 FPS overlay:
//   - Owns window mouse move/up listeners ONLY while dragging (0 idle overhead!)
//   - Repaints ONLY itself (<1 ms) during drags
//   - Live grid-snapped ghosts (all 4 quadrants), non-snapping port highlights,
//     wire-only vs node marquee live pill, minimap drag, inspector resize,
//     and centered modal confirmation dialog for deleting custom nodes!
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  CARD_BG, CARD_HEAD, INPUT_BG, BORDER, WHITE, CYAN, AMBER, FG, MUTED, DIM, RED, GRID_UNIT,
  sigColor, familyColor, alpha, wireControlPoints,
  bezierPointAndTangent, arrowTriangle, worldToScreen, marqueeHitTest,
} from "./theme.js";

export class OverlayView extends View {
  init(p) {
    this.host = p.host;
  }

  render() {
    const h = this.host;
    const drag = h.drag;
    const modal = h.deleteModal;

    // Zero-size idle stub when neither dragging nor showing a modal
    if (!drag && !modal) {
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
              .top(Math.max(4, Math.round(y - 24)))
              .px(8)
              .py(2)
              .rounded(4)
              .bg("#0b1511")
              .border(1)
              .border_color(boxCol)
              .text_size(10.5)
              .font_weight(600)
              .text_color(boxCol)
              .child(pillTxt)
          );
        }
      }
    }

    // 2. Live wire drag or Bitwig Ctrl-unplug amber rubbery wire
    if (drag && (drag.kind === "wire" || drag.kind === "unplug")) {
      const isUnplug = drag.kind === "unplug";
      const endPos = { x: drag.sx, y: drag.sy };
      const p0 = drag.fromSide === "out" ? { x: drag.originX, y: drag.originY } : endPos;
      const p1 = drag.fromSide === "out" ? endPos : { x: drag.originX, y: drag.originY };
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1);
      const col = isUnplug ? AMBER : sigColor(drag.wireKind);

      const glow = PathBuilder.stroke(6.5)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (glow) layers.push(window.paint_path(glow, alpha(col, 0.28)).absolute().left(0).top(0).w(w).h(hPx));

      const stroke = PathBuilder.stroke(3)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (stroke) layers.push(window.paint_path(stroke, col).absolute().left(0).top(0).w(w).h(hPx));

      const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.56);
      const tri = PathBuilder.fill().add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, 7.5), true).build();
      if (tri) layers.push(window.paint_path(tri, col).absolute().left(0).top(0).w(w).h(hPx));

      if (isUnplug && !drag.highlight) {
        layers.push(
          div()
            .absolute()
            .left(Math.round(drag.sx + 16))
            .top(Math.round(drag.sy - 28))
            .px(9)
            .py(4)
            .rounded(4)
            .bg("#1a150a")
            .border(1)
            .border_color(AMBER)
            .text_size(11)
            .text_color(AMBER)
            .child("Drop on port to re-route · Release here to unplug")
        );
      }
    }

    // 3. Dragged palette ghost card (LIVE grid-snapped; inset accent pill matching canvas cards!)
    if (drag?.kind === "palette" && drag.moved && drag.sy >= 0) {
      const z = h.camera.zoom;
      const node = drag.paletteNode;
      const famCol = familyColor(node.family);
      const gwPx = Math.round(16 * GRID_UNIT * z);
      const ghPx = Math.round(9 * GRID_UNIT * z);
      const pos = drag.snapGx != null
        ? worldToScreen(drag.snapGx * GRID_UNIT, drag.snapGy * GRID_UNIT, h.camera)
        : { x: drag.sx - gwPx / 2, y: drag.sy - ghPx / 2 };

      layers.push(
        v_flex()
          .absolute()
          .left(Math.round(pos.x))
          .top(Math.round(pos.y))
          .w(Math.max(20, gwPx))
          .h(Math.max(12, ghPx))
          .rounded(Math.max(2, 9 * z))
          .bg(alpha(CARD_BG, 0.9))
          .border(Math.max(1, 2 * z))
          .border_color(drag.highlight ? WHITE : famCol)
          .overflow_hidden()
          .child(
            div()
              .w_full()
              .px(Math.max(2, 10 * z))
              .pt(Math.max(1, 4.5 * z))
              .flex_none()
              .child(div().w_full().h(Math.max(1, 2.8 * z)).rounded_full().bg(famCol))
          )
          .child(
            h_flex()
              .w_full()
              .h(Math.max(8, 27 * z))
              .px(Math.max(2, 8 * z))
              .items_center()
              .border_b(Math.max(0.5, 1 * z))
              .border_color(BORDER)
              .child(div().text_size(Math.max(2.5, 12.5 * z)).font_weight(700).text_color(WHITE).child(node.name))
          )
          .child(
            div()
              .flex_1()
              .w_full()
              .flex()
              .items_center()
              .justify_center()
              .text_size(Math.max(2, 10.5 * z))
              .text_color(MUTED)
              .child(node.summary || node.cmd_hint || "")
          )
      );

      if (drag.highlight) {
        const hl = drag.highlight;
        const cardAnchor = hl.side === "out"
          ? { x: pos.x + 11 * h.camera.zoom, y: pos.y + ghPx / 2 }
          : { x: pos.x + gwPx - 11 * h.camera.zoom, y: pos.y + ghPx / 2 };
        const p0 = hl.side === "out" ? { x: hl.x, y: hl.y } : cardAnchor;
        const p1 = hl.side === "out" ? cardAnchor : { x: hl.x, y: hl.y };
        const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1);
        const col = sigColor(hl.port.kind);
        const preview = PathBuilder.stroke(2.4)
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (preview) layers.push(window.paint_path(preview, alpha(col, 0.85)).absolute().left(0).top(0).w(w).h(hPx));
      }
    }

    // 4. Existing node drag ghost (LIVE grid-snapped across all 4 quadrants!)
    if (drag?.kind === "node" && drag.moved && drag.node) {
      const n = drag.node;
      const gwPx = Math.round(Math.max(14, n.gw || 16) * GRID_UNIT * h.camera.zoom);
      const ghPx = Math.round(Math.max(8, n.gh || 9) * GRID_UNIT * h.camera.zoom);
      const gx = drag.snapGx ?? n.gx;
      const gy = drag.snapGy ?? n.gy;
      const pos = worldToScreen(gx * GRID_UNIT, gy * GRID_UNIT, h.camera);
      const famCol = familyColor(n.family);

      layers.push(
        div()
          .absolute()
          .left(Math.round(pos.x))
          .top(Math.round(pos.y))
          .w(gwPx)
          .h(ghPx)
          .rounded(8)
          .bg(alpha(famCol, 0.16))
          .border(2)
          .border_color(drag.highlight ? WHITE : famCol)
      );

      if (drag.highlight) {
        const hl = drag.highlight;
        const cardAnchor = hl.side === "out"
          ? { x: pos.x + 11 * h.camera.zoom, y: pos.y + ghPx / 2 }
          : { x: pos.x + gwPx - 11 * h.camera.zoom, y: pos.y + ghPx / 2 };
        const p0 = hl.side === "out" ? { x: hl.x, y: hl.y } : cardAnchor;
        const p1 = hl.side === "out" ? cardAnchor : { x: hl.x, y: hl.y };
        const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1);
        const col = sigColor(hl.port.kind);
        const preview = PathBuilder.stroke(2.4)
          .move_to(p0.x, p0.y)
          .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
          .build();
        if (preview) layers.push(window.paint_path(preview, alpha(col, 0.85)).absolute().left(0).top(0).w(w).h(hPx));
      }
    }

    // 5. Non-snapping port HIGHLIGHT ring + tooltip
    if (drag?.highlight) {
      const s = drag.highlight;
      const rSize = 24;
      const col = sigColor(s.port.kind);
      layers.push(
        div()
          .absolute()
          .left(Math.round(s.x - rSize / 2))
          .top(Math.round(s.y - rSize / 2))
          .w(rSize)
          .h(rSize)
          .rounded_full()
          .bg(alpha(col, 0.25))
          .border(2)
          .border_color(WHITE)
          .flex()
          .items_center()
          .justify_center()
          .child(div().w(10).h(10).rounded_full().bg(col).border(1).border_color(WHITE))
      );

      const actionLabel =
        drag.kind === "unplug"
          ? `Re-route → ${s.node.name} [${s.port.label}]`
          : drag.kind === "wire"
            ? `Connect → ${s.node.name} [${s.port.label}]`
            : `Release to connect → ${s.node.name} [${s.port.label}]`;

      layers.push(
        div()
          .absolute()
          .left(Math.max(8, Math.round(s.x - 95)))
          .top(Math.max(8, Math.round(s.y - 46)))
          .px(9)
          .py(4)
          .rounded(5)
          .bg("#0a140f")
          .border(1)
          .border_color(WHITE)
          .text_size(11)
          .font_weight(600)
          .text_color(FG)
          .child(actionLabel)
      );
    }

    // 6. Centered Modal Confirmation Dialog for deleting custom nodes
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
              .w(390)
              .p(18)
              .rounded(10)
              .bg(CARD_BG)
              .border(1.5)
              .border_color(RED)
              .gap(12)
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .child(
                div()
                  .text_size(14.5)
                  .font_weight(700)
                  .text_color(WHITE)
                  .child(`Delete custom node "${modal.name}"?`)
              )
              .child(
                div()
                  .text_size(12)
                  .text_color(MUTED)
                  .child("This permanently removes the custom .toml definition from disk. Built-in factory nodes are unaffected.")
              )
              .child(
                div()
                  .px(10)
                  .py(6)
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(BORDER)
                  .text_size(11)
                  .text_color(DIM)
                  .child(`~/.config/matrix/nodes/${modal.nodeType}.toml`)
              )
              .child(
                h_flex()
                  .w_full()
                  .justify_end()
                  .gap(8)
                  .pt(4)
                  .child(
                    div()
                      .id("mx-modal-cancel")
                      .px(14)
                      .py(7)
                      .rounded(5)
                      .bg(INPUT_BG)
                      .border(1)
                      .border_color(BORDER)
                      .text_size(12)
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
                      .px(16)
                      .py(7)
                      .rounded(5)
                      .bg(RED)
                      .border(1)
                      .border_color("#ff9b9b")
                      .text_size(12)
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

    let root = div()
      .id("mx-overlay-active")
      .relative()
      .size_full()
      .overflow_hidden()
      .children(layers);

    if (drag) {
      root = root
        .on_window_mouse_move((ev, cx) => h.onStageWindowMove(ev, cx))
        .on_window_mouse_up("left", (ev, cx) => h.onStageWindowUp(ev, cx))
        .on_window_mouse_up("middle", (ev, cx) => h.onStageWindowUp(ev, cx));
      if (drag.kind === "pan") root = root.cursor_grabbing();
      else if (drag.kind === "resize_inspector") root = root.cursor_col_resize();
    }

    return root;
  }
}
