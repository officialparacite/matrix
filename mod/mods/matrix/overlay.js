// Transparent 60 FPS overlay:
//   - Owns window mouse move/up listeners ONLY while dragging (0 idle overhead!)
//   - Live grid-snapped ghosts, non-snapping port highlights, Drag-to-Insert wire highlights,
//     wire-only vs node marquee live pills, right-drag red knife wire cutter,
//     contextual Quick-Add fuzzy popup at cursor, and centered custom-node delete modal!
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Input, Editor, TextView, Scrollbar } from "gpui-base";
import {
  CARD_BG, INPUT_BG, BORDER, BORDER_SUBTLE, WHITE, CYAN, AMBER, GREEN, ORANGE, FG, MUTED, DIM, RED, VIOLET, PINK, SKY,
  GRID_UNIT, CARD_HEADER_H, CARD_PORT_INSET,
  sigColor, familyColor, alpha, clamp, wireControlPoints, portScreenPos, nodeScreenRect,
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
    const pinnedCount = h.pinnedWires?.size || 0;
    const floatEds = Array.isArray(h.floatingEditors) ? h.floatingEditors : [];
    const extDrop = h.externalFileDrag && h.externalFileDrag.target?.kind !== "inspector" ? h.externalFileDrag : null;
    const inlineSugs = h.textEdit?.inline && h.textEdit.suggestPaths && Array.isArray(h.pathSuggestions) && h.pathSuggestions.length > 0
      ? h.pathSuggestions
      : null;
    const hoveredWireId = h.hoverTarget?.kind === "wire" ? h.hoverTarget.wire?.id : null;
    const wirePeek = !drag && !modal && !closeModal && !quickAdd && hoveredWireId != null && !h.pinnedWires?.has(hoveredWireId)
      ? h.hoverTarget
      : null;

    // Zero-size idle stub when nothing is active
    if (!drag && !modal && !closeModal && !quickAdd && !wirePeek && pinnedCount === 0 && floatEds.length === 0 && !extDrop && !inlineSugs) {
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
      const tipW = 320;
      const tipH = 82 + Math.min(8, Math.max(1, peekLines.length)) * 17;
      const tx = clamp(Math.round((wirePeek.x || 200) - tipW / 2), 10, Math.max(10, w - tipW - 10));
      const aboveY = Math.round((wirePeek.y || 140) - tipH - 22);
      const belowY = Math.round((wirePeek.y || 140) + 22);
      const ty = aboveY >= 10 ? aboveY : clamp(belowY, 10, Math.max(10, hPx - tipH - 10));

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
              .min_w(0)
              .truncate()
              .text_size(11.5)
              .text_color(wire.kind === "stderr" ? RED : wire.kind === "value" ? AMBER : FG)
              .child(safeText(peekLines[i]))
          );
        }
        card.child(body);
      }
      card.child(
        div()
          .text_size(10.5)
          .text_color(DIM)
          .child("Click wire to pin scrollable monitor")
      );
      layers.push(card);
    }

    // 3d. Pinned Scrollable Wire Monitors (click a wire -> stays open with full wheel + draggable scrollbar!)
    // 3d. Pinned Wire Monitors — world-space draggable, freely resizable, 1-click Max big window,
    //     live search (filter/highlight + ↑/↓ match jump), crisp `Wrap` button, and native GPUI scrollbar!
    if (pinnedCount > 0 && !modal && !closeModal && h.graph?.wires) {
      const nodes = h.graph.nodes || [];
      const wires = h.graph.wires || [];
      const z = h.camera.zoom || 1;
      const offscreenPills = [];
      let pIdx = 0;

      const renderHighlightedRow = (text, qLower, baseCol, isActive, wrapOn) => {
        const clean = safeText(text || " ");
        if (!qLower || wrapOn) {
          let el = div()
            .flex_1()
            .min_w(0)
            .text_size(12)
            .text_color(isActive ? WHITE : baseCol)
            .child(clean);
          if (wrapOn) el = el.whitespace_normal();
          else el = el.truncate();
          return el;
        }
        const lower = clean.toLowerCase();
        const parts = [];
        let pos = 0;
        let segs = 0;
        while (pos < clean.length && segs < 8) {
          const hit = lower.indexOf(qLower, pos);
          if (hit < 0) {
            parts.push(div().flex_none().text_size(12).text_color(isActive ? WHITE : baseCol).child(clean.slice(pos)));
            break;
          }
          if (hit > pos) {
            parts.push(div().flex_none().text_size(12).text_color(isActive ? WHITE : baseCol).child(clean.slice(pos, hit)));
          }
          const matched = clean.slice(hit, hit + qLower.length);
          parts.push(
            div()
              .flex_none()
              .px(2)
              .rounded(3)
              .bg(isActive ? AMBER : alpha(AMBER, 0.28))
              .text_size(12)
              .font_weight(700)
              .text_color(isActive ? "#08120d" : WHITE)
              .child(matched)
          );
          pos = hit + qLower.length;
          segs++;
          if (segs >= 8 && pos < clean.length) {
            parts.push(div().flex_none().text_size(12).text_color(isActive ? WHITE : baseCol).child(clean.slice(pos)));
          }
        }
        return h_flex().flex_1().min_w(0).overflow_hidden().items_center().children(parts);
      };

      for (const [wid, st] of h.pinnedWires.entries()) {
        const wire = wires.find(x => x.id === wid);
        if (!wire) continue;
        const fn = nodes.find(n => n.id === wire.from_node);
        const tn = nodes.find(n => n.id === wire.to_node);
        const p0 = fn ? portScreenPos(fn, wire.from_port, "out", h.camera) : { x: 200, y: 180 };
        const p1 = tn ? portScreenPos(tn, wire.to_port, "in", h.camera) : { x: 380, y: 180 };
        const col = wire.state === "needs_run" ? AMBER : wire.state === "gated" ? DIM : sigColor(wire.kind);
        const fullLines = h.getPinnedWireLines(wid);
        const wrapOn = Boolean(st.wrap);
        const filterOn = Boolean(st.filterMode);
        const copiedFresh = Boolean(st.copiedAt && Date.now() - st.copiedAt < 1200);
        const isMax = Boolean(st.maximized);

        const monW = isMax ? Math.max(420, w - 36) : clamp(Math.round(st.w || 430), 340, Math.max(1200, w - 16));
        const monH = isMax ? Math.max(280, hPx - 36) : clamp(Math.round(st.h || 290), 210, Math.max(820, hPx - 16));
        const mx = isMax ? 18 : Math.round((st.wx ?? 0) * z + h.camera.panX);
        const my = isMax ? 18 : Math.round((st.wy ?? 0) * z + h.camera.panY);

        const isOffscreen = !isMax && (mx + monW < 6 || mx > w - 6 || my + monH < 6 || my > hPx - 6);
        const titleTxt = `${fn?.name || "#" + wire.from_node} → ${tn?.name || "#" + wire.to_node}`;

        if (isOffscreen) {
          offscreenPills.push({
            id: `mx-pwire-off-${wid}`,
            label: `Wire: ${truncate(titleTxt, 22)} · Focus`,
            col,
            x: clamp(mx, 12, Math.max(12, w - 210)),
            y: clamp(my, 12 + pIdx * 32, Math.max(12, hPx - 38)),
            onClick: cx => h.focusPinnedWire(wid, cx),
          });
        }

        // Subtle tether back to the wire midpoint on the grid (when not maximized and near viewport)
        if (!isMax && !isOffscreen) {
          const ax = Math.round((p0.x + p1.x) / 2);
          const ay = Math.round((p0.y + p1.y) / 2);
          const bx = Math.round(mx + Math.min(28, monW * 0.25));
          const by = Math.round(my + 16);
          if (Math.hypot(ax - bx, ay - by) > 22) {
            const tether = PathBuilder.stroke(1.5)
              .move_to(ax, ay)
              .line_to(bx, by)
              .build();
            if (tether) {
              layers.push(window.paint_path(tether, alpha(col, 0.45)).absolute().left(0).top(0).w(w).h(hPx));
            }
            layers.push(
              div()
                .absolute()
                .left(ax - 4)
                .top(ay - 4)
                .w(8)
                .h(8)
                .rounded_full()
                .bg(col)
                .border(1.5)
                .border_color(WHITE)
            );
          }
        }

        const searchMeta = h.computePinnedWireSearch(fullLines, st.query, filterOn);
        const qClean = searchMeta.query;
        const qLower = qClean.toLowerCase();
        const matchCount = searchMeta.matchLineIndices.length;
        const activeIdx = matchCount > 0 ? clamp(st.activeMatch || 0, 0, matchCount - 1) : -1;
        const activeLineIdx = activeIdx >= 0 ? searchMeta.matchLineIndices[activeIdx] : -1;
        const displayRows = searchMeta.displayRows;

        const baseLineCol = wire.kind === "stderr" ? RED : wire.kind === "value" ? AMBER : FG;
        const rowEls = [];
        if (displayRows.length > 0) {
          const gutterW = fullLines.length >= 100 ? 30 : 22;
          for (let ri = 0; ri < displayRows.length; ri++) {
            const r = displayRows[ri];
            const isAct = qLower && r.lineIdx === activeLineIdx;
            const rowBg = isAct
              ? alpha(AMBER, 0.22)
              : r.isMatch
                ? alpha(AMBER, 0.09)
                : "#00000000";
            rowEls.push(
              h_flex()
                .id(`mx-pw-row-${wid}-${r.lineIdx}`)
                .w_full()
                .flex_none()
                .items_start()
                .gap(6)
                .px(4)
                .py(1)
                .rounded(3)
                .bg(rowBg)
                .when(isAct, el => el.border_l(2).border_color(AMBER))
                .child(
                  div()
                    .w(gutterW)
                    .flex_none()
                    .text_size(10.5)
                    .text_color(isAct ? AMBER : DIM)
                    .child(String(r.lineIdx + 1))
                )
                .child(renderHighlightedRow(r.text, qLower, baseLineCol, isAct, wrapOn))
            );
          }
        } else {
          rowEls.push(
            div()
              .px(4)
              .py(6)
              .text_size(12)
              .text_color(qClean ? AMBER : DIM)
              .child(
                qClean
                  ? `No lines matching "${safeText(qClean)}" (${fullLines.length} lines total)`
                  : safeText(wire.peek_header || "empty stream")
              )
          );
        }

        const scrollId = `mx-pwire-scroll-${wid}`;
        const listEl = v_flex()
          .id(scrollId)
          .size_full()
          .min_h(0)
          .p(7)
          .pr(16)
          .gap(1.5)
          .overflow_y_scroll()
          .when(Boolean(st.scrollHandle), el => el.track_scroll(st.scrollHandle))
          .children(rowEls);

        const body = div()
          .id(`mx-pwire-body-${wid}`)
          .relative()
          .flex_1()
          .w_full()
          .min_h(0)
          .rounded(6)
          .bg("#040906")
          .border(1)
          .border_color(alpha(col, 0.35))
          .overflow_hidden()
          .child(listEl)
          .child(
            Scrollbar.vertical(scrollId)
              .mode("always")
              .absolute()
              .inset_0()
          );

        const headerAction = (aid, label, active, aCol, onClick) =>
          div()
            .id(`mx-pwire-${aid}-${wid}`)
            .flex_none()
            .px(6)
            .py(2)
            .rounded(4)
            .bg(active ? alpha(aCol, 0.24) : INPUT_BG)
            .border(1)
            .border_color(active ? aCol : BORDER_SUBTLE)
            .text_size(10.5)
            .font_weight(active ? 700 : 500)
            .text_color(active ? WHITE : aCol)
            .cursor_pointer()
            .on_mouse_down("left", (ev, cx) => {
              cx.stop_propagation();
              onClick(ev, cx);
            })
            .child(label);

        const searchBar = h_flex()
          .id(`mx-pwire-sbar-${wid}`)
          .w_full()
          .h(30)
          .flex_none()
          .px(6)
          .gap(5)
          .items_center()
          .rounded(5)
          .bg(INPUT_BG)
          .border(1)
          .border_color(st.searchFocused ? CYAN : BORDER_SUBTLE)
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.focusPinnedWireSearch(wid, cx);
          })
          .child(div().flex_none().text_size(11).font_weight(700).text_color(st.searchFocused ? CYAN : DIM).child("Find"))
          .child(
            div()
              .flex_1()
              .min_w(0)
              .overflow_hidden()
              .when(Boolean(st.searchState), el => el.child(Input.new(st.searchState).w_full().text_size(11.5)))
          )
          .when(Boolean(qClean), el =>
            el
              .child(
                div()
                  .flex_none()
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(alpha(matchCount > 0 ? AMBER : RED, 0.18))
                  .text_size(10)
                  .font_weight(700)
                  .text_color(matchCount > 0 ? AMBER : RED)
                  .child(matchCount > 0 ? `${activeIdx + 1}/${matchCount}` : "0")
              )
              .child(
                div()
                  .id(`mx-pwire-prev-${wid}`)
                  .flex_none()
                  .px(4)
                  .py(1)
                  .rounded(3)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(BORDER_SUBTLE)
                  .text_size(10.5)
                  .text_color(matchCount > 0 ? CYAN : DIM)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.stepPinnedWireMatch(wid, -1, cx);
                  })
                  .child("↑")
              )
              .child(
                div()
                  .id(`mx-pwire-next-${wid}`)
                  .flex_none()
                  .px(4)
                  .py(1)
                  .rounded(3)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(BORDER_SUBTLE)
                  .text_size(10.5)
                  .text_color(matchCount > 0 ? CYAN : DIM)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.stepPinnedWireMatch(wid, 1, cx);
                  })
                  .child("↓")
              )
              .child(
                div()
                  .id(`mx-pwire-clr-${wid}`)
                  .flex_none()
                  .px(4.5)
                  .py(1)
                  .rounded(3)
                  .bg(alpha(RED, 0.14))
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.clearOrBlurPinnedWireSearch(wid, cx, true);
                  })
                  .child("×")
              )
          )
          .child(
            div()
              .id(`mx-pwire-flt-${wid}`)
              .flex_none()
              .px(5.5)
              .py(1.5)
              .rounded(3)
              .bg(filterOn ? alpha(CYAN, 0.22) : "#00000000")
              .border(1)
              .border_color(filterOn ? CYAN : BORDER_SUBTLE)
              .text_size(10)
              .font_weight(filterOn ? 700 : 500)
              .text_color(filterOn ? WHITE : MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                cx.stop_propagation();
                h.togglePinnedWireFilter(wid, cx);
              })
              .child(filterOn ? "Filter" : "All")
          );

        const monEl = div()
          .id(`mx-pwire-mon-${wid}`)
          .absolute()
          .left(mx)
          .top(my)
          .w(monW)
          .h(monH)
          .rounded(9)
          .bg("#08130ef8")
          .border(1.5)
          .border_color(st.searchFocused ? CYAN : col)
          .overflow_hidden()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.bringPinnedWireToFront(wid, cx);
          })
          .on_scroll_wheel((_e, cx) => {
            cx.stop_propagation();
          })
          .on_key_down((ev, cx) => {
            const k = String(ev?.key || "");
            const m = ev?.modifiers || {};
            // CRITICAL GPUI RULE: NEVER call `cx.stop_propagation()` on printable keys —
            // GPUI Phase-3 `InputHandler` needs propagation to insert characters into `Input`!
            if (k === "escape" && st.searchFocused) {
              cx.stop_propagation();
              h.clearOrBlurPinnedWireSearch(wid, cx);
              return;
            }
            if (m.control && k === "f") {
              cx.stop_propagation();
              h.focusPinnedWireSearch(wid, cx);
            }
          })
          .child(
            v_flex()
              .size_full()
              .min_h(0)
              .p(9)
              .gap(6)
              .child(
                // Draggable Header Bar
                h_flex()
                  .id(`mx-pwire-head-${wid}`)
                  .w_full()
                  .flex_none()
                  .justify_between()
                  .items_center()
                  .gap(5)
                  .cursor_grab()
                  .on_mouse_down("left", (ev, cx) => {
                    cx.stop_propagation();
                    h.startPinnedWireMove(wid, ev, cx);
                  })
                  .child(
                    h_flex()
                      .flex_1()
                      .min_w(0)
                      .items_center()
                      .gap(6)
                      .child(div().w(8).h(8).flex_none().rounded_full().bg(col))
                      .child(
                        div()
                          .flex_1()
                          .min_w(0)
                          .truncate()
                          .text_size(12)
                          .font_weight(700)
                          .text_color(WHITE)
                          .child(safeText(titleTxt))
                      )
                  )
                  .child(
                    h_flex()
                      .flex_none()
                      .items_center()
                      .gap(4)
                      .when(Boolean(wire.shape) && monW >= 400, el =>
                        el.child(
                          div()
                            .px(5)
                            .py(1.5)
                            .rounded(3)
                            .bg(alpha(col, 0.2))
                            .text_size(10)
                            .font_weight(700)
                            .text_color(col)
                            .child(safeText(wire.shape))
                        )
                      )
                      .child(headerAction("wrap", "Wrap", wrapOn, CYAN, (_e, cx) => h.togglePinnedWireWrap(wid, cx)))
                      .child(
                        headerAction(
                          "cp",
                          copiedFresh ? "Copied" : "Copy",
                          copiedFresh,
                          copiedFresh ? GREEN : MUTED,
                          (_e, cx) => h.copyLinesToClipboard(displayRows.map(r => r.text), stamp => { st.copiedAt = stamp; }, cx)
                        )
                      )
                      .child(
                        headerAction(
                          "max",
                          isMax ? "Restore" : "Max",
                          isMax,
                          AMBER,
                          (_e, cx) => h.togglePinnedWireMaximize(wid, cx)
                        )
                      )
                      .child(
                        div()
                          .id(`mx-pwire-close-${wid}`)
                          .flex_none()
                          .px(6)
                          .py(2)
                          .rounded(4)
                          .bg(alpha(RED, 0.16))
                          .border(1)
                          .border_color(alpha(RED, 0.55))
                          .text_size(11)
                          .font_weight(700)
                          .text_color(WHITE)
                          .cursor_pointer()
                          .on_mouse_down("left", (_e, cx) => {
                            cx.stop_propagation();
                            h.unpinWire(wid, cx);
                          })
                          .child("×")
                      )
                  )
              )
              .child(searchBar)
              .child(
                h_flex()
                  .w_full()
                  .flex_none()
                  .justify_between()
                  .items_center()
                  .child(div().text_size(10.5).font_weight(600).text_color(col).child(safeText(wire.peek_header || wire.state || "stream")))
                  .child(
                    div()
                      .text_size(10.5)
                      .text_color(MUTED)
                      .child(
                        qClean
                          ? `${matchCount} match${matchCount === 1 ? "" : "es"} · ${fullLines.length} lines`
                          : `${fullLines.length} line${fullLines.length === 1 ? "" : "s"} · drag corner to resize`
                      )
                  )
              )
              .child(body)
          )
          // Right-edge resize grip
          .child(
            div()
              .id(`mx-pwire-res-r-${wid}`)
              .absolute()
              .right(0)
              .top(32)
              .bottom(16)
              .w(6)
              .cursor_col_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startPinnedWireResize(wid, "r", ev, cx);
              })
          )
          // Bottom-edge resize grip
          .child(
            div()
              .id(`mx-pwire-res-b-${wid}`)
              .absolute()
              .left(8)
              .right(16)
              .bottom(0)
              .h(6)
              .cursor_ns_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startPinnedWireResize(wid, "b", ev, cx);
              })
          )
          // Bottom-right corner resize grip (◢ · double-click resets to 430×290!)
          .child(
            div()
              .id(`mx-pwire-res-br-${wid}`)
              .absolute()
              .right(1)
              .bottom(1)
              .w(16)
              .h(16)
              .flex()
              .items_center()
              .justify_center()
              .text_size(11)
              .text_color(alpha(col, 0.9))
              .cursor_nwse_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startPinnedWireResize(wid, "br", ev, cx);
              })
              .child("◢")
          );

        layers.push(monEl);
        pIdx++;
      }

      for (let oi = 0; oi < offscreenPills.length; oi++) {
        const op = offscreenPills[oi];
        layers.push(
          div()
            .id(op.id)
            .absolute()
            .right(14)
            .top(12 + oi * 34)
            .px(10)
            .py(5)
            .rounded(6)
            .bg("#0b1812f2")
            .border(1.2)
            .border_color(op.col)
            .text_size(11.5)
            .font_weight(600)
            .text_color(WHITE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              cx.stop_propagation();
              op.onClick(cx);
            })
            .child(safeText(op.label))
        );
      }
    }

    // 3e. Inline Path Suggestions Popup below `cat` / `file-input` / `glob-input` node when editing on canvas!
    if (inlineSugs && h.textEdit?.nodeId != null) {
      const edNode = (h.graph?.nodes || []).find(n => n.id === h.textEdit.nodeId);
      if (edNode) {
        const r = nodeScreenRect(edNode, h.camera);
        const popW = Math.max(220, Math.min(340, Math.round(r.w)));
        const popH = Math.min(200, 26 + Math.min(6, inlineSugs.length) * 28);
        const px = clamp(Math.round(r.x), 8, Math.max(8, w - popW - 8));
        const py = clamp(Math.round(r.y + r.h + 6), 8, Math.max(8, hPx - popH - 8));
        const box = v_flex()
          .id("mx-inline-path-sugs")
          .absolute()
          .left(px)
          .top(py)
          .w(popW)
          .p(6)
          .gap(2)
          .rounded(8)
          .bg("#0a1610f7")
          .border(1.5)
          .border_color(CYAN)
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .child(div().px(6).text_size(10.5).font_weight(700).text_color(CYAN).child("PATH SUGGESTIONS · click to fill"));
        for (let i = 0; i < Math.min(6, inlineSugs.length); i++) {
          const sg = inlineSugs[i];
          box.child(
            h_flex()
              .id(`mx-csug-${i}`)
              .w_full()
              .px(7)
              .py(4)
              .gap(6)
              .rounded(4)
              .items_center()
              .bg(i === 0 ? alpha(CYAN, 0.16) : "#00000000")
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                cx.stop_propagation();
                h.pickPathSuggestion(sg, cx);
              })
              .child(div().flex_none().text_size(11.5).text_color(sg.is_dir ? AMBER : CYAN).child(sg.is_dir ? "📁" : "📄"))
              .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(WHITE).child(safeText(sg.path)))
          );
        }
        layers.push(box);
      }
    }

    // 3f. Herdr Files External Drag-and-Drop highlight ring on `cat` node or empty canvas!
    if (extDrop) {
      const t = extDrop.target;
      const firstPath = String(extDrop.paths?.[0] || "");
      const baseName = firstPath.split("/").filter(Boolean).pop() || firstPath;
      if (t.kind === "node" && t.node) {
        const r = nodeScreenRect(t.node, h.camera);
        layers.push(
          div()
            .absolute()
            .left(Math.round(r.x - 3))
            .top(Math.round(r.y - 3))
            .w(Math.round(r.w + 6))
            .h(Math.round(r.h + 6))
            .rounded(12)
            .bg(alpha(CYAN, 0.14))
            .border(2.5)
            .border_color(CYAN)
        );
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(r.x), 10, Math.max(10, w - 280)))
            .top(Math.max(8, Math.round(r.y - 34)))
            .px(10)
            .py(4.5)
            .rounded(6)
            .bg("#0a1712f2")
            .border(1.5)
            .border_color(CYAN)
            .text_size(12)
            .font_weight(700)
            .text_color(WHITE)
            .child(safeText(`📄 Drop onto ${t.node.name} [${t.field}] ← ${baseName}`))
        );
      } else if (t.kind === "canvas") {
        const pos = worldToScreen(t.gx * GRID_UNIT, t.gy * GRID_UNIT, h.camera);
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(pos.x), 10, Math.max(10, w - 280)))
            .top(clamp(Math.round(pos.y), 10, Math.max(10, hPx - 40)))
            .px(12)
            .py(6)
            .rounded(7)
            .bg("#0a1712f2")
            .border(1.5)
            .border_color(CYAN)
            .text_size(12.5)
            .font_weight(700)
            .text_color(CYAN)
            .child(safeText(`📄 Release to create cat "${baseName}"`))
        );
      }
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
                  .id("mx-qa-input")
                  .w_full()
                  .h(30)
                  .px(8)
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(CYAN)
                  .flex()
                  .items_center()
                  .overflow_hidden()
                  .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                  .on_key_down((ev, cx) => {
                    const k = String(ev?.key || "").toLowerCase();
                    if (k === "up" || k === "down" || k === "escape") {
                      cx.stop_propagation();
                      h.onKeyDown(ev, cx);
                    }
                  })
                  .child(
                    quickAdd.inputState
                      ? Input.new(quickAdd.inputState).w_full().h_full().text_size(13).text_color(WHITE)
                      : div()
                          .text_size(13)
                          .text_color(q ? WHITE : DIM)
                          .whitespace_nowrap()
                          .overflow_hidden()
                          .child(q ? safeText(q) : "Search nodes…")
                  )
              )
              .child(listEl)
          )
      );
    }

    // 8b. World-Space Floating Resizable Draggable Workbench (`run.sh` | `node.kdl` | `Help` + Split + $VAR chips + Live Micro-Output)
    //     Anchored in WORLD coordinates `(ed.wx, ed.wy)` on the infinite Matrix grid — ZERO viewport clamping!
    for (let fi = 0; fi < floatEds.length; fi++) {
      const ed = floatEds[fi];
      const accent = ed.isNew ? PINK : familyColor(ed.family || "yours");
      const liveNode = ed.nodeId != null ? (h.graph?.nodes || []).find(n => n.id === ed.nodeId) : null;
      const scope = ed.nodeId != null ? (h.graph?.scopes?.[ed.nodeId] || h.graph?.scopes?.[String(ed.nodeId)]) : null;
      const z = h.camera.zoom || 1;
      const fw = clamp(Math.round(ed.w), 340, Math.max(1200, w - 16));
      const fh = clamp(Math.round(ed.h), 220, Math.max(820, hPx - 16));
      const fx = Math.round((ed.wx ?? 0) * z + h.camera.panX);
      const fy = Math.round((ed.wy ?? 0) * z + h.camera.panY);
      const isOffscreen = fx + fw < 6 || fx > w - 6 || fy + fh < 6 || fy > hPx - 6;

      if (isOffscreen) {
        layers.push(
          div()
            .id(`mx-fe-off-${fi}`)
            .absolute()
            .right(14)
            .top(12 + (pinnedCount + fi) * 34)
            .px(10)
            .py(5)
            .rounded(6)
            .bg("#0b1812f2")
            .border(1.2)
            .border_color(accent)
            .text_size(11.5)
            .font_weight(600)
            .text_color(WHITE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              cx.stop_propagation();
              h.focusFloatingEditor(ed.key, cx);
            })
            .child(safeText(`✎ ${truncate(ed.name || "editor", 18)} · Focus`))
        );
      }

      // Subtle tether line back to the anchor node on the canvas when dragged aside
      if (liveNode && !isOffscreen) {
        const nr = nodeScreenRect(liveNode, h.camera);
        const ax = Math.round(nr.x + nr.w * 0.5);
        const ay = Math.round(nr.y + Math.min(18, nr.h * 0.35));
        const bx = Math.round(fx + 20);
        const by = Math.round(fy + 16);
        if (Math.hypot(ax - bx, ay - by) > 22) {
          const tether = PathBuilder.stroke(1.6)
            .move_to(ax, ay)
            .line_to(bx, by)
            .build();
          if (tether) {
            layers.push(window.paint_path(tether, alpha(accent, 0.45)).absolute().left(0).top(0).w(w).h(hPx));
          }
          layers.push(
            div()
              .absolute()
              .left(ax - 4)
              .top(ay - 4)
              .w(8)
              .h(8)
              .rounded_full()
              .bg(accent)
              .border(1.5)
              .border_color(WHITE)
          );
        }
      }

      const tabBtn = (tid, label, active) =>
        div()
          .id(`mx-fe-tab-${fi}-${tid}`)
          .flex_none()
          .px(6.5)
          .py(2.5)
          .rounded(4)
          .bg(active ? alpha(accent, 0.24) : "#00000000")
          .border(1)
          .border_color(active ? accent : BORDER_SUBTLE)
          .text_size(11)
          .font_weight(active ? 700 : 500)
          .text_color(active ? WHITE : MUTED)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.setFloatingEditorTab(ed.key, tid, cx);
          })
          .child(label);

      const miniAction = (aid, label, active, col, onClick) =>
        div()
          .id(`mx-fe-${aid}-${fi}`)
          .flex_none()
          .px(5)
          .py(2.5)
          .rounded(4)
          .bg(active ? alpha(col, 0.24) : INPUT_BG)
          .border(1)
          .border_color(active ? col : BORDER_SUBTLE)
          .text_size(10.5)
          .font_weight(600)
          .text_color(active ? WHITE : col)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            onClick(ev, cx);
          })
          .child(label);

      // Header bar (draggable titlebar!)
      const header = h_flex()
        .id(`mx-fe-head-${fi}`)
        .w_full()
        .h(36)
        .flex_none()
        .px(10)
        .gap(6)
        .items_center()
        .justify_between()
        .bg("#0a1611")
        .border_b(1)
        .border_color(alpha(accent, 0.4))
        .cursor_grab()
        .on_mouse_down("left", (ev, cx) => {
          cx.stop_propagation();
          h.startFloatingEditorMove(ed.key, ev, cx);
        })
        .child(
          h_flex()
            .flex_1()
            .min_w(0)
            .overflow_hidden()
            .items_center()
            .gap(6)
            .child(div().w(8).h(8).flex_none().rounded_full().bg(accent))
            .child(div().flex_none().text_size(12.5).font_weight(700).text_color(WHITE).child(safeText(ed.name)))
            .when(ed.dirty, el => el.child(div().flex_none().text_size(11).font_weight(700).text_color(AMBER).child("●")))
            .child(tabBtn("bash", "run.sh", !ed.split && ed.tab === "bash"))
            .child(tabBtn("kdl", "node.kdl", !ed.split && ed.tab === "kdl"))
            .child(tabBtn("help", "Help", ed.tab === "help"))
        )
        .child(
          h_flex()
            .flex_none()
            .items_center()
            .gap(4)
            .when(ed.tab !== "help", el =>
              el.child(miniAction("find", "Find", ed.findOpen, AMBER, (_e, cx) => h.toggleFloatingEditorFind(ed.key, cx)))
            )
            .child(miniAction("focus", "Focus", false, SKY, (_e, cx) => h.focusFloatingEditor(ed.key, cx)))
            .child(miniAction("split", "Split", ed.split, CYAN, (_e, cx) => h.toggleFloatingEditorSplit(ed.key, cx)))
            .when(ed.tab !== "help", el =>
              el.child(miniAction("wrap", "Wrap", ed.wrap, AMBER, (_e, cx) => h.toggleFloatingEditorWrap(ed.key, cx)))
            )
            .child(miniAction("ext", "$EDITOR", false, VIOLET, (_e, cx) => h.openFloatingEditorInExternalEditor(ed.key, cx)))
            .when(ed.isFactoryOverride, el =>
              el.child(miniAction("reset", "Reset", false, ORANGE, (_e, cx) => h.resetFactoryNode(ed.nodeType, cx)))
            )
            .child(miniAction("save", ed.saving ? "…" : "Save", ed.dirty, GREEN, (_e, cx) => h.saveFloatingEditor(ed.key, cx, true)))
            .child(miniAction("close", "×", false, MUTED, (_e, cx) => h.closeFloatingEditor(ed.key, cx)))
        );

      // UI-Driven Basic Code Editing Toolbar + Context Insertion Chips (`+$VAR` for run.sh, `+widget` for node.kdl)
      const showBash = ed.split || ed.tab === "bash";
      const showKdl = ed.split || ed.tab === "kdl";
      const showHelp = !ed.split && ed.tab === "help";
      const activeKind = ed.split ? (ed.activePane === "kdl" ? "kdl" : "bash") : (ed.tab === "kdl" ? "kdl" : "bash");
      const chips = !showHelp && activeKind === "bash" ? h.parseVarChipsFromKdl(ed) : [];

      const editBtn = (bid, label, onClick, col = FG) =>
        div()
          .id(`mx-fe-ed-${fi}-${bid}`)
          .flex_none()
          .px(5.5)
          .py(1.5)
          .rounded(3.5)
          .bg(INPUT_BG)
          .border(1)
          .border_color(BORDER_SUBTLE)
          .text_size(10.5)
          .font_weight(600)
          .text_color(col)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            onClick(cx);
          })
          .child(label);

      const histBucket = ed.history ? (activeKind === "kdl" ? ed.history.kdl : ed.history.bash) : null;
      const canUndoEd = Boolean(histBucket?.undo?.length);
      const canRedoEd = Boolean(histBucket?.redo?.length);
      const editorToolbar = !showHelp
        ? h_flex()
            .w_full()
            .flex_none()
            .px(8)
            .py(3.5)
            .gap(4)
            .items_center()
            .justify_between()
            .overflow_hidden()
            .bg("#08130e")
            .border_b(1)
            .border_color(BORDER_SUBTLE)
            .child(
              h_flex()
                .flex_none()
                .items_center()
                .gap(3.5)
                .child(div().flex_none().text_size(10).font_weight(700).text_color(activeKind === "kdl" ? PINK : CYAN).child(activeKind === "kdl" ? "KDL" : "SH"))
                .child(editBtn("undo", "Undo", cx => h.floatingEditorEditLines(ed.key, "undo", cx), canUndoEd ? FG : DIM))
                .child(editBtn("redo", "Redo", cx => h.floatingEditorEditLines(ed.key, "redo", cx), canRedoEd ? FG : DIM))
                .child(editBtn("cmt", activeKind === "kdl" ? "//" : "#", cx => h.floatingEditorEditLines(ed.key, "comment", cx), MUTED))
                .child(editBtn("out", "←", cx => h.floatingEditorEditLines(ed.key, "outdent", cx), MUTED))
                .child(editBtn("ind", "→", cx => h.floatingEditorEditLines(ed.key, "indent", cx), MUTED))
                .child(editBtn("mup", "↑", cx => h.floatingEditorEditLines(ed.key, "move_up", cx), MUTED))
                .child(editBtn("mdn", "↓", cx => h.floatingEditorEditLines(ed.key, "move_down", cx), MUTED))
                .child(editBtn("dup", "Dup", cx => h.floatingEditorEditLines(ed.key, "duplicate", cx), MUTED))
                .child(editBtn("all", "All", cx => h.floatingEditorEditLines(ed.key, "select_all", cx), MUTED))
            )
            .child(
              div()
                .flex_none()
                .text_size(10)
                .text_color(DIM)
                .child(ed.split ? `editing ${activeKind === "kdl" ? "node.kdl" : "run.sh"}` : "wheel scrolls")
            )
        : null;

      // Slide-down UI Find & Replace bar
      const findBar = !showHelp && ed.findOpen
        ? (() => {
            const matches = h.computeFloatingEditorMatches(ed);
            const mCount = matches.length;
            const mCur = mCount > 0 ? clamp(ed.findIdx || 0, 0, mCount - 1) : 0;
            const fToggle = (tid, label, active, onClick) =>
              div()
                .id(`mx-fe-ft-${fi}-${tid}`)
                .flex_none()
                .px(5)
                .py(1.5)
                .rounded(3.5)
                .bg(active ? alpha(AMBER, 0.24) : INPUT_BG)
                .border(1)
                .border_color(active ? AMBER : BORDER_SUBTLE)
                .text_size(10.5)
                .font_weight(700)
                .text_color(active ? WHITE : MUTED)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  cx.stop_propagation();
                  onClick(cx);
                })
                .child(label);

            return v_flex()
              .id(`mx-fe-findbar-${fi}`)
              .w_full()
              .flex_none()
              .px(8)
              .py(5)
              .gap(4)
              .bg("#0b1913")
              .border_b(1)
              .border_color(alpha(AMBER, 0.45))
              .child(
                h_flex()
                  .w_full()
                  .gap(5)
                  .items_center()
                  .child(div().w(34).flex_none().text_size(10.5).font_weight(700).text_color(AMBER).child("Find"))
                  .child(
                    div()
                      .flex_1()
                      .min_w(0)
                      .h(26)
                      .px(6)
                      .rounded(4)
                      .bg(INPUT_BG)
                      .border(1)
                      .border_color(ed.findFocused ? CYAN : BORDER)
                      .flex()
                      .items_center()
                      .overflow_hidden()
                      .when(Boolean(ed.findState), el => el.child(Input.new(ed.findState).w_full().text_size(11.5)))
                  )
                  .child(fToggle("case", "Aa", ed.findCase, cx => { ed.findCase = !ed.findCase; ed.findIdx = 0; h.notifyOverlayOnly(cx); }))
                  .child(fToggle("re", ".*", ed.findRegex, cx => { ed.findRegex = !ed.findRegex; ed.findIdx = 0; h.notifyOverlayOnly(cx); }))
                  .child(
                    div()
                      .flex_none()
                      .px(5)
                      .py(1.5)
                      .rounded(3)
                      .bg(alpha(mCount > 0 ? AMBER : ed.findQuery ? RED : DIM, 0.16))
                      .text_size(10.5)
                      .font_weight(700)
                      .text_color(mCount > 0 ? AMBER : ed.findQuery ? RED : DIM)
                      .child(ed.findQuery ? (mCount > 0 ? `${mCur + 1}/${mCount}` : "0") : "—")
                  )
                  .child(fToggle("prev", "↑", false, cx => h.jumpFloatingEditorMatch(ed.key, -1, cx)))
                  .child(fToggle("next", "↓", false, cx => h.jumpFloatingEditorMatch(ed.key, 1, cx)))
                  .child(fToggle("x", "×", false, cx => h.toggleFloatingEditorFind(ed.key, cx, false)))
              )
              .child(
                h_flex()
                  .w_full()
                  .gap(5)
                  .items_center()
                  .child(div().w(34).flex_none().text_size(10.5).font_weight(700).text_color(MUTED).child("Repl"))
                  .child(
                    div()
                      .flex_1()
                      .min_w(0)
                      .h(26)
                      .px(6)
                      .rounded(4)
                      .bg(INPUT_BG)
                      .border(1)
                      .border_color(ed.replaceFocused ? CYAN : BORDER)
                      .flex()
                      .items_center()
                      .overflow_hidden()
                      .when(Boolean(ed.replaceState), el => el.child(Input.new(ed.replaceState).w_full().text_size(11.5)))
                  )
                  .child(fToggle("r1", "Replace", false, cx => h.replaceFloatingEditorMatch(ed.key, false, cx)))
                  .child(fToggle("rall", "All", false, cx => h.replaceFloatingEditorMatch(ed.key, true, cx)))
              );
          })()
        : null;

      // Context-aware insertion chips (`+$VAR` for `run.sh`, `+widget` chips for `node.kdl`!)
      const chipBar = !showHelp
        ? (() => {
            if (activeKind === "kdl") {
              const kdlChips = [
                ["text", "+text"],
                ["toggle", "+toggle"],
                ["number", "+number"],
                ["dropdown", "+dropdown"],
                ["path", "+path"],
                ["code", "+code"],
                ["section", "+section"],
                ["preview", "+preview"],
                ["port", "+port"],
              ];
              const row = h_flex()
                .w_full()
                .flex_none()
                .px(8)
                .py(3.5)
                .gap(4)
                .items_center()
                .overflow_hidden()
                .bg("#08120e")
                .border_b(1)
                .border_color(BORDER_SUBTLE)
                .child(div().flex_none().text_size(10).font_weight(700).text_color(PINK).child("ADD UI:"));
              for (let ci = 0; ci < kdlChips.length; ci++) {
                const [ck, cl] = kdlChips[ci];
                row.child(
                  div()
                    .id(`mx-fe-kchip-${fi}-${ck}`)
                    .flex_none()
                    .px(5.5)
                    .py(1.5)
                    .rounded(4)
                    .bg(alpha(PINK, 0.12))
                    .border(1)
                    .border_color(alpha(PINK, 0.42))
                    .text_size(10)
                    .font_weight(600)
                    .text_color(PINK)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      cx.stop_propagation();
                      h.insertKdlSnippetIntoFloatingEditor(ed.key, ck, cx);
                    })
                    .child(cl)
                );
              }
              return row;
            }
            const row = h_flex()
              .w_full()
              .flex_none()
              .px(8)
              .py(3.5)
              .gap(5)
              .items_center()
              .overflow_hidden()
              .bg("#08120e")
              .border_b(1)
              .border_color(BORDER_SUBTLE)
              .child(div().flex_none().text_size(10).font_weight(700).text_color(DIM).child("VARS:"));
            for (let ci = 0; ci < Math.min(8, chips.length); ci++) {
              const ch = chips[ci];
              row.child(
                div()
                  .id(`mx-fe-var-${fi}-${ci}`)
                  .flex_none()
                  .px(6)
                  .py(1.5)
                  .rounded(4)
                  .bg(alpha(AMBER, 0.14))
                  .border(1)
                  .border_color(alpha(AMBER, 0.45))
                  .text_size(10.5)
                  .font_weight(600)
                  .text_color(AMBER)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.insertVarIntoFloatingEditor(ed.key, ch.name, ch.isFlagToggle, cx);
                  })
                  .child(`+$${ch.name}`)
              );
            }
            row.child(
              div()
                .flex_none()
                .px(6)
                .py(1.5)
                .rounded(4)
                .bg(alpha(CYAN, 0.12))
                .border(1)
                .border_color(alpha(CYAN, 0.35))
                .text_size(10.5)
                .text_color(CYAN)
                .child("stdin · FD 0")
            );
            return row;
          })()
        : null;

      // Live Cursor & Buffer Status Strip
      const curInfo = !showHelp ? h.getFloatingEditorCursorInfo(ed) : null;
      const statusStrip = curInfo
        ? h_flex()
            .w_full()
            .flex_none()
            .px(10)
            .py(2.5)
            .justify_between()
            .items_center()
            .bg("#07120d")
            .border_t(1)
            .border_color(BORDER_SUBTLE)
            .child(
              div()
                .text_size(10)
                .text_color(MUTED)
                .child(`Ln ${curInfo.line}, Col ${curInfo.col}${curInfo.selLen > 0 ? ` · ${curInfo.selLen} sel` : ""} · ${curInfo.totalLines} lines`)
            )
            .child(
              div()
                .text_size(10)
                .text_color(DIM)
                .child(`${curInfo.lang} · 2-space · ${ed.wrap ? "Wrap ON" : "Wrap OFF"}`)
            )
        : null;

      // Main body: `run.sh`, `node.kdl`, Split (`run.sh | node.kdl`), or Herdr native Markdown `? Help`
      let mainBody;
      if (showHelp) {
        const mdText = String(ed.readmeText || "# Help\n\nNo `README.md` provided for this node.");
        mainBody = v_flex()
          .relative()
          .flex_1()
          .w_full()
          .min_h(0)
          .bg("#07100c")
          .child(
            div()
              .id(`mx-fe-help-scroll-${fi}`)
              .size_full()
              .min_h(0)
              .p(14)
              .pr(18)
              .overflow_y_scroll()
              .child(
                TextView.markdown(`mx-fe-md-${fi}`, mdText)
                  .selectable(true)
                  .raw_html(false)
                  .text_size(12.5)
                  .text_color(FG)
              )
          )
          .child(
            Scrollbar.vertical(`mx-fe-help-scroll-${fi}`)
              .mode("always")
              .absolute()
              .inset_0()
          );
      } else if (ed.split) {
        mainBody = h_flex()
          .flex_1()
          .w_full()
          .min_h(0)
          .bg(INPUT_BG)
          .child(
            v_flex()
              .flex_1()
              .h_full()
              .min_w(0)
              .border_r(1)
              .border_color(BORDER)
              .child(
                div()
                  .w_full()
                  .flex_none()
                  .px(8)
                  .py(2.5)
                  .bg("#091510")
                  .border_b(1)
                  .border_color(BORDER_SUBTLE)
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(CYAN)
                  .child("run.sh (Bash · # shellcheck source=.matrix_env.sh)")
              )
              .child(
                div()
                  .flex_1()
                  .w_full()
                  .min_h(0)
                  .p(4)
                  .overflow_hidden()
                  .when(Boolean(ed.bashState), el => el.child(Editor.new(ed.bashState).size_full().text_size(12.5)))
              )
          )
          .child(
            v_flex()
              .flex_1()
              .h_full()
              .min_w(0)
              .child(
                div()
                  .w_full()
                  .flex_none()
                  .px(8)
                  .py(2.5)
                  .bg("#091510")
                  .border_b(1)
                  .border_color(BORDER_SUBTLE)
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(PINK)
                  .child("node.kdl (Pure UI & Ports · uncomment widgets below)")
              )
              .child(
                div()
                  .flex_1()
                  .w_full()
                  .min_h(0)
                  .p(4)
                  .overflow_hidden()
                  .when(Boolean(ed.kdlState), el => el.child(Editor.new(ed.kdlState).size_full().text_size(12.5)))
              )
          );
      } else {
        const activeState = showKdl ? ed.kdlState : ed.bashState;
        mainBody = div()
          .flex_1()
          .w_full()
          .min_h(0)
          .p(4)
          .bg(INPUT_BG)
          .overflow_hidden()
          .when(Boolean(activeState), el => el.child(Editor.new(activeState).size_full().text_size(12.5)));
      }

      // Live 3-Line Micro-Output Footer (red exact line:col error, amber effect guard, or live stdout/stderr/exit!)
      const isEffectGuarded = ed.effect === "changes" || ed.effect === "interactive";
      let footer;
      if (ed.error) {
        footer = v_flex()
          .w_full()
          .flex_none()
          .px(10)
          .py(6)
          .gap(2)
          .bg(alpha(RED, 0.16))
          .border_t(1)
          .border_color(RED)
          .child(div().text_size(10.5).font_weight(700).text_color(RED).child("SYNTAX / DIAGNOSTIC (previous valid card kept intact)"))
          .child(div().w_full().text_size(11.5).text_color(WHITE).child(truncate(ed.error, 140)));
      } else if (isEffectGuarded) {
        footer = h_flex()
          .w_full()
          .flex_none()
          .px(10)
          .py(6)
          .gap(8)
          .items_center()
          .justify_between()
          .bg(alpha(ORANGE, 0.12))
          .border_t(1)
          .border_color(alpha(ORANGE, 0.6))
          .child(div().text_size(11).font_weight(700).text_color(ORANGE).child(`⚡ Effect node (${ed.effect}) — never auto-runs while typing`))
          .child(div().text_size(10.5).text_color(MUTED).child("^S save · ^R run"));
      } else {
        const scOut = scope?.out_head || [];
        const scErr = scope?.stderr_head || [];
        const hasErr = scErr.length > 0 || (scope?.exit_code != null && scope.exit_code !== 0);
        const fCol = hasErr ? RED : scOut.length > 0 ? GREEN : DIM;
        const microBox = v_flex()
          .w_full()
          .flex_none()
          .px(10)
          .py(5)
          .gap(2)
          .bg("#07100c")
          .border_t(1)
          .border_color(hasErr ? alpha(RED, 0.65) : BORDER)
          .child(
            h_flex()
              .w_full()
              .justify_between()
              .items_center()
              .child(
                h_flex()
                  .items_center()
                  .gap(6)
                  .child(div().w(7).h(7).rounded_full().bg(fCol))
                  .child(div().text_size(10.5).font_weight(700).text_color(CYAN).child(ed.isNew ? "NEW BUNDLE · ^S to save → Yours" : "LIVE MICRO-OUTPUT"))
              )
              .child(
                h_flex()
                  .items_center()
                  .gap(6)
                  .when(scope?.exit_code != null, el =>
                    el.child(
                      div()
                        .px(5)
                        .py(0.5)
                        .rounded(3)
                        .bg(alpha(scope.exit_code === 0 ? GREEN : RED, 0.2))
                        .text_size(10)
                        .font_weight(700)
                        .text_color(scope.exit_code === 0 ? GREEN : RED)
                        .child(`exit ${scope.exit_code}`)
                    )
                  )
                  .when(scope?.duration_ms != null, el =>
                    el.child(div().text_size(10).text_color(DIM).child(`${scope.duration_ms}ms`))
                  )
                  .child(div().text_size(10).text_color(DIM).child(ed.bundleDir ? "disk bundle · :w sync" : "Alt+Z wrap · Esc close"))
              )
          );
        const previewRows = scErr.length > 0 ? scErr.slice(0, 3) : scOut.slice(0, 3);
        if (previewRows.length > 0) {
          for (let ri = 0; ri < previewRows.length; ri++) {
            microBox.child(
              div()
                .w_full()
                .truncate()
                .text_size(11)
                .text_color(scErr.length > 0 ? RED : FG)
                .child(safeText(previewRows[ri]))
            );
          }
        } else {
          microBox.child(
            div()
              .w_full()
              .truncate()
              .text_size(11)
              .text_color(DIM)
              .child(safeText(scope?.status_text || (ed.isNew ? "Edit run.sh & node.kdl, then press ^S to register in Yours" : "Wire an upstream stream to see live output here")))
          );
        }
        footer = microBox;
      }

      // Floating container with 3 crisp resize grab zones (right edge, bottom edge, bottom-right ↘ corner)
      layers.push(
        div()
          .id(`mx-fe-wrap-${fi}`)
          .absolute()
          .left(fx)
          .top(fy)
          .w(fw)
          .h(fh)
          .rounded(10)
          .bg("#09140ff8")
          .border(1.5)
          .border_color(ed.error ? RED : alpha(accent, 0.85))
          .overflow_hidden()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            h.bringFloatingEditorToFront(ed.key, cx);
          })
          .on_scroll_wheel((_e, cx) => {
            cx.stop_propagation();
          })
          .on_key_down((ev, cx) => {
            const k = String(ev?.key || "");
            const m = ev?.modifiers || {};
            // CRITICAL GPUI RULE: NEVER call `cx.stop_propagation()` on normal printable keys!
            // GPUI's Phase-3 `InputHandler::replace_text_in_range` relies on `KeyDownEvent`
            // finishing propagation to insert typed characters into `Editor`.
            if (k === "escape") {
              cx.stop_propagation();
              h.closeFloatingEditor(ed.key, cx);
              return;
            }
            if (m.control && k === "s") {
              cx.stop_propagation();
              h.saveFloatingEditor(ed.key, cx, true);
              return;
            }
            if (m.alt && k === "z") {
              cx.stop_propagation();
              h.toggleFloatingEditorWrap(ed.key, cx);
            }
          })
          .child(
            v_flex()
              .size_full()
              .min_h(0)
              .child(header)
              .when(Boolean(editorToolbar), el => el.child(editorToolbar))
              .when(Boolean(findBar), el => el.child(findBar))
              .when(Boolean(chipBar), el => el.child(chipBar))
              .child(mainBody)
              .when(Boolean(statusStrip), el => el.child(statusStrip))
              .child(footer)
          )
          // Right-edge horizontal resize grab zone
          .child(
            div()
              .id(`mx-fe-res-r-${fi}`)
              .absolute()
              .right(0)
              .top(36)
              .bottom(16)
              .w(6)
              .cursor_col_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startFloatingEditorResize(ed.key, "r", ev, cx);
              })
          )
          // Bottom-edge vertical resize grab zone
          .child(
            div()
              .id(`mx-fe-res-b-${fi}`)
              .absolute()
              .left(8)
              .right(16)
              .bottom(0)
              .h(6)
              .cursor_ns_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startFloatingEditorResize(ed.key, "b", ev, cx);
              })
          )
          // Bottom-right corner resize grip (↘ · double-click resets to default size!)
          .child(
            div()
              .id(`mx-fe-res-br-${fi}`)
              .absolute()
              .right(1)
              .bottom(1)
              .w(16)
              .h(16)
              .flex()
              .items_center()
              .justify_center()
              .text_size(11)
              .text_color(alpha(accent, 0.9))
              .cursor_nwse_resize()
              .on_mouse_down("left", (ev, cx) => {
                cx.stop_propagation();
                h.startFloatingEditorResize(ed.key, "br", ev, cx);
              })
              .child("◢")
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
                  .child(
                    modal.kind === "category"
                      ? `Delete category "${safeText(modal.name)}"?`
                      : `Delete custom node "${safeText(modal.name)}"?`
                  )
              )
              .child(
                div()
                  .text_size(13.5)
                  .text_color(MUTED)
                  .child(
                    modal.kind === "category"
                      ? modal.count > 0
                        ? `This removes the custom category and permanently deletes its ${modal.count} custom node(s) from disk.`
                        : "This removes the empty custom category from your palette."
                      : "This permanently removes the custom node bundle folder from disk. Built-in factory nodes are unaffected."
                  )
              )
              .when(modal.kind !== "category", el =>
                el.child(
                  div()
                    .px(11)
                    .py(7)
                    .rounded(5)
                    .bg(INPUT_BG)
                    .border(1)
                    .border_color(BORDER)
                    .text_size(12.5)
                    .text_color(DIM)
                    .child(`~/.config/matrix/nodes/${safeText(modal.nodeType)}/`)
                )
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

    // 10. Centered Close Confirmation Dialog (Push stage / Apply to prompt vs Discard changes)
    if (closeModal) {
      const isCont = closeModal.mode === "container";
      const isBlk = closeModal.mode === "block";
      const hasBash = Boolean(closeModal.bash);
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
                  .child(
                    isCont
                      ? `Push Matrix stage to Container #${closeModal.blockId ?? ""}?`
                      : isBlk
                        ? "Take changes back to terminal?"
                        : "Take command back to prompt?"
                  )
              )
              .child(
                div()
                  .text_size(13)
                  .text_color(MUTED)
                  .child(
                    isCont
                      ? hasBash
                        ? "Applies this downstream pipeline as a new H/L stage on the container without re-running the original command."
                        : "No downstream nodes are wired to OUT — closing will not push a stage."
                      : isBlk
                        ? "Apply drops this Bash into your terminal prompt. Discard closes Matrix without touching your prompt."
                        : "Apply sends this Bash to your terminal prompt and writes a scratch .sh script."
                  )
              )
              .when(hasBash, el =>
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
                          .child(isCont ? (hasBash ? "Push stage [↵]" : "Close [↵]") : "Apply to prompt [↵]")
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
