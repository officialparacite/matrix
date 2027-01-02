// World-space draggable, resizable, searchable Pinned Wire Monitors.
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex, Input, Scrollbar } from "gpui-base";
import {
  INPUT_BG, BORDER_SUBTLE, WHITE, CYAN, AMBER, GREEN, FG, MUTED, DIM, RED,
  sigColor, alpha, clamp, portScreenPos, safeText, truncate,
} from "./theme.js";

export class PinnedWiresView extends View {
  init(p) {
    this.host = p.host;
  }

  render() {
    const h = this.host;
    if (!h || (h.pinnedWires?.size || 0) === 0 || h.deleteModal || h.closeModal || !h.graph?.wires) {
      return div().w(0).h(0);
    }
    const w = Math.max(120, h.canvasSize.w || 960);
    const hPx = Math.max(120, h.canvasSize.h || 560);
    const layers = renderPinnedWireMonitors(h, w, hPx);
    if (layers.length === 0) return div().w(0).h(0);
    return div()
      .id("mx-pinned-wires-layer")
      .relative()
      .size_full()
      .overflow_hidden()
      .children(layers);
  }
}

export function renderPinnedWireMonitors(h, w, hPx) {
  const modal = h.deleteModal;
  const closeModal = h.closeModal;
  const pinnedCount = h.pinnedWires?.size || 0;
  const pinnedLayers = [];
    // 3d. Pinned Wire Monitors — rendered behind active drags so wire/knife/ghost drags never hide underneath!
    if (pinnedCount > 0 && !modal && !closeModal && h.graph?.wires) {
      const nodes = h.graph.nodes || [];
      const wires = h.graph.wires || [];
      const z = h.camera.zoom || 1;
      const offscreenPills = [];

      const renderHighlightedRow = (text, qLower, baseCol, isActive, wrapOn, isMatch) => {
        const clean = safeText(text || " ");
        if (!qLower || wrapOn) {
          let el = div()
            .flex_1()
            .min_w(0)
            .text_size(12)
            .font_weight(wrapOn && qLower && isMatch ? 700 : 400)
            .text_color(isActive ? WHITE : wrapOn && qLower && isMatch ? AMBER : baseCol)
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
        const wrapOn = Boolean(st.wrap);
        const filterOn = Boolean(st.filterMode);
        const copiedFresh = Boolean(st.copiedAt && Date.now() - st.copiedAt < 1200);
        const isMax = Boolean(st.maximized);

        const monW = isMax ? Math.max(260, w - 36) : clamp(Math.round(st.w || 430), 340, Math.round(Math.max(1200, w - 16)));
        const monH = isMax ? Math.max(220, hPx - 36) : clamp(Math.round(st.h || 290), 210, Math.round(Math.max(820, hPx - 16)));
        const mx = isMax ? 18 : Math.round((st.wx ?? 0) * z + h.camera.panX);
        const my = isMax ? 18 : Math.round((st.wy ?? 0) * z + h.camera.panY);

        const isOffscreen = !isMax && (mx + monW < 6 || mx > w - 6 || my + monH < 6 || my > hPx - 6);
        const titleTxt = `${fn?.name || "#" + wire.from_node} → ${tn?.name || "#" + wire.to_node}`;

        if (isOffscreen) {
          offscreenPills.push({
            id: `mx-pwire-off-${wid}`,
            label: `Wire: ${truncate(titleTxt, 22)} · Focus`,
            col,
            onClick: cx => h.focusPinnedWire(wid, cx),
          });
          // Skip building 250+ row elements for completely offscreen pinned wire monitors!
          continue;
        }

        const fullLines = h.getPinnedWireLines(wid);

        // Subtle tether back to the wire midpoint on the grid (when not maximized and near viewport)
        if (!isMax) {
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
              pinnedLayers.push(window.paint_path(tether, alpha(col, 0.45)).absolute().left(0).top(0).w(w).h(hPx));
            }
            pinnedLayers.push(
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

        const searchMeta = h.computePinnedWireSearch(fullLines, st.query, filterOn, st);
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
                .child(renderHighlightedRow(r.text, qLower, baseLineCol, isAct, wrapOn, r.isMatch))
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
              .on_mouse_down("left", (_e, cx) => {
                if (st.searchFocused) cx.stop_propagation();
              })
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
          .on_mouse_down("right", (_e, cx) => {
            cx.stop_propagation();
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
                          (_e, cx) => h.copyLinesToClipboard(displayRows.map(r => r.text), stamp => { st.copiedAt = stamp; }, cx, `pwire:${wid}`)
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

        pinnedLayers.push(monEl);
      }

      for (let oi = 0; oi < offscreenPills.length; oi++) {
        const op = offscreenPills[oi];
        pinnedLayers.push(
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
            .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
            .child(safeText(op.label))
        );
      }
    }

  return pinnedLayers;
}
