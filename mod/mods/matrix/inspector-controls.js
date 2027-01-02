// Inspector control editors (switch/stepper/select/text/code), Save-as-Node box, and scrollable scope block.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, Editor } from "gpui-base";
import {
  CARD_BG, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, RED, PINK,
  alpha, clamp, safeText,
} from "./theme.js";

export const inspectorControlMethods = {
  renderControlEditor(node, c, famCol) {
    const h = this.host;
    if (c.widget === "switch") {
      const on = Boolean(c.value);
      return h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap(8)
        .px(11)
        .py(8)
        .rounded(7)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .child(
          v_flex()
            .flex_1()
            .min_w(0)
            .child(div().w_full().truncate().text_size(13.5).font_weight(500).text_color(FG).child(safeText(c.label)))
            .child(div().w_full().truncate().text_size(12).text_color(DIM).child(safeText(c.help || "")))
        )
        .child(
          div()
            .id(`mx-isw-${node.id}-${c.field}`)
            .flex_none()
            .px(12)
            .py(5)
            .rounded(5)
            .bg(on ? alpha(famCol, 0.28) : INPUT_BG)
            .border(1)
            .border_color(on ? famCol : BORDER)
            .text_size(12.5)
            .font_weight(600)
            .text_color(on ? WHITE : MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.setNodeField(node.id, c.field, !on, cx);
            })
            .child(on ? "ON" : "OFF")
        );
    }
    if (c.widget === "stepper") {
      const parsedCur = Number(c.value);
      const min = Number.isFinite(Number(c.min)) ? Number(c.min) : 1;
      const max = Number.isFinite(Number(c.max)) ? Number(c.max) : 9999;
      const cur = Number.isFinite(parsedCur) ? parsedCur : Math.max(min, Math.min(max, 5));
      const rawStep = Number(c.step);
      const step = Number.isFinite(rawStep) && rawStep > 0 ? rawStep : 1;
      const roundStep = v => Math.round(v * 10000) / 10000;
      return h_flex()
        .justify_between()
        .items_center()
        .px(11)
        .py(8)
        .rounded(7)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .on_scroll_wheel((ev, cx) => {
          cx.stop_propagation();
          const dy = Number(ev?.delta?.y ?? 0);
          if (dy === 0) return;
          const next = Math.max(min, Math.min(max, roundStep(cur + (dy > 0 ? step : -step))));
          if (next !== cur) h.setNodeField(node.id, c.field, next, cx);
        })
        .child(div().text_size(13.5).font_weight(500).text_color(FG).child(safeText(c.label)))
        .child(
          h_flex()
            .items_center()
            .gap(9)
            .child(
              div()
                .id(`mx-istep-m-${node.id}-${c.field}`)
                .px(9)
                .py(4)
                .rounded(4)
                .bg(RAISED)
                .text_size(13.5)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setNodeField(node.id, c.field, Math.max(min, roundStep(cur - step)), cx);
                })
                .child("−")
            )
            .child(div().text_size(14).font_weight(700).text_color(WHITE).child(String(cur)))
            .child(
              div()
                .id(`mx-istep-p-${node.id}-${c.field}`)
                .px(9)
                .py(4)
                .rounded(4)
                .bg(RAISED)
                .text_size(13.5)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setNodeField(node.id, c.field, Math.min(max, roundStep(cur + step)), cx);
                })
                .child("+")
            )
        );
    }

    if (c.widget === "select" && Array.isArray(c.options) && c.options.length > 0) {
      const cur = String(c.value ?? c.options[0]);
      const labels = Array.isArray(c.option_labels) && c.option_labels.length === c.options.length ? c.option_labels : null;
      const optRow = h_flex().w_full().gap(6).flex_wrap();
      for (let i = 0; i < c.options.length; i++) {
        const opt = String(c.options[i]);
        const lbl = labels ? String(labels[i]) : opt;
        const active = opt === cur;
        optRow.child(
          div()
            .id(`mx-isel-${node.id}-${c.field}-${i}`)
            .flex_1()
            .min_w(36)
            .px(8)
            .py(6)
            .rounded(5)
            .bg(active ? alpha(famCol, 0.28) : INPUT_BG)
            .border(1)
            .border_color(active ? famCol : BORDER)
            .flex()
            .items_center()
            .justify_center()
            .text_size(13)
            .font_weight(700)
            .text_color(active ? WHITE : MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.setNodeField(node.id, c.field, opt, cx);
            })
            .child(safeText(lbl))
        );
      }
      return v_flex()
        .w_full()
        .gap(6)
        .p(10)
        .rounded(7)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(div().text_size(13).font_weight(600).text_color(FG).child(safeText(c.label)))
            .child(div().text_size(11.5).text_color(DIM).child(safeText(c.help || "")))
        )
        .child(optRow);
    }

    const editing =
      h.textEdit &&
      h.textEdit.kind === "field" &&
      !h.textEdit.inline &&
      h.textEdit.nodeId === node.id &&
      h.textEdit.field === c.field &&
      Boolean(h.textEdit.state);
    const isMulti = ((node.node_type === "script" || node.node_type === "block") && c.field === "code") || c.widget === "code";
    const rawVal = String(c.value ?? "");
    const isSecret = Boolean(c.secret);
    const displayVal = rawVal
      ? (isSecret ? "•".repeat(Math.min(16, Math.max(6, rawVal.length))) : rawVal)
      : (c.required ? "(required — click to type)" : "(click to type)");
    const isPathWidget = c.widget === "file" || c.widget === "glob";
    const suggestions = editing && isPathWidget && Array.isArray(h.pathSuggestions) ? h.pathSuggestions : [];

    const fldWrap = v_flex()
      .w_full()
      .gap(5)
      .child(
        h_flex()
          .justify_between()
          .child(div().text_size(13).font_weight(600).text_color(MUTED).child(safeText(c.label)))
          .when(c.wired, el => el.child(div().text_size(12).text_color(AMBER).child("wired via port")))
          .when(!c.wired && isPathWidget, el =>
            el.child(div().text_size(11).text_color(DIM).child("type or drop from Files"))
          )
      )
      .child(
        editing
          ? isMulti
            ? div()
                .id(`mx-ifld-${node.id}-${c.field}`)
                .w_full()
                .h(180)
                .p(4)
                .rounded(6)
                .bg(INPUT_BG)
                .border(1.5)
                .border_color(CYAN)
                .overflow_hidden()
                .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                .child(Editor.new(h.textEdit.state).size_full().text_size(12.5))
            : div()
                .id(`mx-ifld-${node.id}-${c.field}`)
                .w_full()
                .h(34)
                .px(10)
                .flex()
                .items_center()
                .rounded(6)
                .bg(INPUT_BG)
                .border(1.5)
                .border_color(CYAN)
                .cursor_text()
                .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                .child(Input.new(h.textEdit.state).w_full().h_full().text_size(13.5).text_color(WHITE))
          : div()
              .id(`mx-ifld-${node.id}-${c.field}`)
              .w_full()
              .when(isMulti, el => el.max_h(160).overflow_hidden())
              .px(11)
              .py(8)
              .rounded(6)
              .bg(INPUT_BG)
              .border(1)
              .border_color(c.wired ? alpha(AMBER, 0.7) : BORDER)
              .text_size(13.5)
              .text_color(rawVal ? FG : DIM)
              .cursor_text()
              .on_mouse_down("left", (_e, cx) => {
                h.beginTextEdit({
                  kind: "field",
                  nodeId: node.id,
                  field: c.field,
                  value: String(c.value ?? ""),
                  placeholder: c.help || c.label,
                  multiLine: isMulti,
                  inline: false,
                  suggestPaths: isPathWidget,
                }, cx);
              })
              .child(safeText(displayVal))
      );

    if (suggestions.length > 0) {
      const sugBox = v_flex()
        .w_full()
        .p(4)
        .gap(2)
        .rounded(6)
        .bg("#07100c")
        .border(1)
        .border_color(alpha(CYAN, 0.55));
      for (let si = 0; si < Math.min(6, suggestions.length); si++) {
        const sg = suggestions[si];
        sugBox.child(
          h_flex()
            .id(`mx-isug-${node.id}-${si}`)
            .w_full()
            .px(8)
            .py(4.5)
            .gap(6)
            .rounded(4)
            .items_center()
            .bg(si === 0 ? alpha(CYAN, 0.14) : "#00000000")
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              cx.stop_propagation();
              h.pickPathSuggestion(sg, cx);
            })
            .child(div().flex_none().text_size(11.5).text_color(sg.is_dir ? AMBER : CYAN).child(sg.is_dir ? "📁" : "📄"))
            .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(WHITE).child(safeText(sg.path)))
        );
      }
      fldWrap.child(sugBox);
    }
    return fldWrap;
  },

  renderSaveAsNodeBox(nodeIds, scriptNodeId) {
    const h = this.host;
    const editing = Boolean(h.textEdit && h.textEdit.kind === "save_name" && h.textEdit.state);
    const nameVal = h.saveNodeNameDraft || "my-node";

    return v_flex()
      .w_full()
      .flex_none()
      .p(12)
      .rounded(9)
      .bg(CARD_BG)
      .border(1)
      .border_color(alpha(PINK, 0.5))
      .gap(8)
      .child(div().text_size(12.5).font_weight(700).text_color(PINK).child("Save as reusable node (Yours)"))
      .child(
        h_flex()
          .gap(7)
          .child(
            editing
              ? div()
                  .id("mx-savenode-name")
                  .flex_1()
                  .h(32)
                  .px(9)
                  .flex()
                  .items_center()
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1.5)
                  .border_color(PINK)
                  .cursor_text()
                  .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                  .child(Input.new(h.textEdit.state).w_full().h_full().text_size(13).text_color(WHITE))
              : div()
                  .id("mx-savenode-name")
                  .flex_1()
                  .px(9)
                  .py(7)
                  .rounded(5)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(BORDER)
                  .text_size(13)
                  .text_color(WHITE)
                  .cursor_text()
                  .on_mouse_down("left", (_e, cx) => {
                    h.beginTextEdit({
                      kind: "save_name",
                      value: h.saveNodeNameDraft || "my-node",
                      placeholder: "my-node",
                      multiLine: false,
                      nodeIds,
                      scriptNodeId,
                    }, cx);
                  })
                  .child(safeText(nameVal))
          )
          .child(
            div()
              .id("mx-savenode-btn")
              .px(13)
              .py(7)
              .rounded(5)
              .bg(alpha(PINK, 0.24))
              .border(1)
              .border_color(PINK)
              .text_size(13)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.commitSaveAsNode(nodeIds, scriptNodeId, cx);
              })
              .child("Save")
          )
      );
  },

  renderScopeBlock(title, lines, col, visibleRows = 10, scrollKey = "live") {
    const h = this.host;
    const isDiff = col === "diff";
    const titleCol = isDiff ? AMBER : col;
    const total = lines.length;
    const maxS = Math.max(0, total - visibleRows);
    const rawS = scrollKey === "stdin"
      ? (h.stdinScroll || 0)
      : scrollKey === "stderr"
        ? (h.stderrScroll || 0)
        : (h.liveOutScroll || 0);
    const curS = clamp(rawS, 0, maxS);

    const bumpScroll = (delta, cx) => {
      const next = clamp(curS + delta, 0, maxS);
      if (next !== curS) {
        if (scrollKey === "stdin") h.stdinScroll = next;
        else if (scrollKey === "stderr") h.stderrScroll = next;
        else h.liveOutScroll = next;
        cx.notify();
        return true;
      }
      return false;
    };

    const end = Math.min(total, curS + visibleRows);
    const wrapOn = Boolean(h.inspOutWrap);
    const copiedFresh = Boolean(h.inspOutCopiedAt && Date.now() - h.inspOutCopiedAt < 1200);
    const box = v_flex()
      .id(`mx-scope-box-${scrollKey}`)
      .relative()
      .w_full()
      .flex_none()
      .p(9)
      .rounded(6)
      .bg(INPUT_BG)
      .border(1)
      .border_color(isDiff ? alpha(AMBER, 0.45) : BORDER_SUBTLE)
      .gap(2.5)
      .on_scroll_wheel((ev, cx) => {
        if (maxS <= 0) return;
        const dy = Number(ev?.delta?.y ?? 0);
        if (dy === 0) return;
        if (bumpScroll(dy < 0 ? 2 : -2, cx)) {
          cx.stop_propagation();
        }
      })
      .child(
        h_flex()
          .w_full()
          .pr(maxS > 0 ? 14 : 0)
          .justify_between()
          .items_center()
          .gap(4)
          .child(div().flex_1().min_w(0).truncate().text_size(11.5).font_weight(700).text_color(titleCol).child(safeText(title)))
          .child(
            h_flex()
              .flex_none()
              .items_center()
              .gap(3)
              .child(
                div()
                  .id(`mx-sc-wrap-${scrollKey}`)
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(wrapOn ? alpha(CYAN, 0.22) : RAISED)
                  .border(1)
                  .border_color(wrapOn ? CYAN : BORDER_SUBTLE)
                  .text_size(10)
                  .font_weight(wrapOn ? 700 : 500)
                  .text_color(wrapOn ? WHITE : MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.inspOutWrap = !h.inspOutWrap;
                    cx.notify();
                  })
                  .child("Wrap")
              )
              .child(
                div()
                  .id(`mx-sc-cp-${scrollKey}`)
                  .px(5)
                  .py(1)
                  .rounded(3)
                  .bg(copiedFresh ? alpha(GREEN, 0.24) : RAISED)
                  .border(1)
                  .border_color(copiedFresh ? GREEN : BORDER_SUBTLE)
                  .text_size(10)
                  .font_weight(copiedFresh ? 700 : 500)
                  .text_color(copiedFresh ? GREEN : MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.copyLinesToClipboard(lines, stamp => { h.inspOutCopiedAt = stamp; }, cx);
                  })
                  .child(copiedFresh ? "✓" : "Copy")
              )
              .when(maxS > 0, el =>
                el
                  .child(
                    div()
                      .id(`mx-sc-up-${scrollKey}`)
                      .px(4)
                      .rounded(3)
                      .bg(RAISED)
                      .text_size(10.5)
                      .text_color(curS > 0 ? CYAN : DIM)
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        bumpScroll(-5, cx);
                      })
                      .child("▲")
                  )
                  .child(
                    div()
                      .text_size(10.5)
                      .text_color(MUTED)
                      .child(`${curS + 1}–${end}/${total}`)
                  )
                  .child(
                    div()
                      .id(`mx-sc-dn-${scrollKey}`)
                      .px(4)
                      .rounded(3)
                      .bg(RAISED)
                      .text_size(10.5)
                      .text_color(curS < maxS ? CYAN : DIM)
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        bumpScroll(5, cx);
                      })
                      .child("▼")
                  )
              )
          )
      );

    for (let i = curS; i < end; i++) {
      const ln = lines[i];
      let lnCol = col === RED ? RED : FG;
      if (isDiff) {
        lnCol = ln.startsWith("+ ") ? GREEN : ln.startsWith("- ") ? RED : MUTED;
      }
      // NO artificial 48-char cutoff! Uses full live Inspector width (and soft-wraps when Wrap is ON!)
      let rowEl = div()
        .w_full()
        .min_w(0)
        .pr(maxS > 0 ? 12 : 0)
        .text_size(12.5)
        .text_color(lnCol)
        .child(safeText(ln || " "));
      if (!wrapOn) rowEl = rowEl.truncate();
      box.child(rowEl);
    }

    if (maxS > 0) {
      const sbKey = `insp:${scrollKey}`;
      const isSbHot = h.hoveredScrollbar === sbKey || (h.drag?.kind === "scroll_insp_out" && h.drag.scrollKey === scrollKey);
      const isSbDragging = h.drag?.kind === "scroll_insp_out" && h.drag.scrollKey === scrollKey;
      const trackH = Math.max(44, visibleRows * 16.5);
      const thumbH = Math.max(22, Math.round((visibleRows / total) * trackH));
      const thumbY = Math.round((curS / maxS) * (trackH - thumbH));
      const trackEl = div()
        .id(`mx-insp-sb-${scrollKey}`)
        .absolute()
        .right(2)
        .top(27)
        .w(isSbHot ? 10 : 8)
        .h(trackH)
        .px(1.5)
        .rounded_full()
        .bg(isSbHot ? alpha(CYAN, 0.16) : alpha(WHITE, 0.06))
        .on_hover((entering, cx) => {
          const next = entering ? sbKey : (h.hoveredScrollbar === sbKey ? null : h.hoveredScrollbar);
          if (next !== h.hoveredScrollbar) {
            h.hoveredScrollbar = next;
            cx.notify();
          }
        })
        .on_mouse_down("left", (ev, cx) => {
          cx.stop_propagation();
          h.startInspectorOutputScrollDrag(scrollKey, curS, maxS, trackH, thumbH, ev, cx);
        })
        .child(
          div()
            .absolute()
            .left(isSbHot ? 1.5 : 2)
            .top(thumbY)
            .w(isSbHot ? 7 : 4.5)
            .h(thumbH)
            .rounded_full()
            .bg(isSbDragging ? WHITE : isSbHot ? CYAN : alpha(CYAN, 0.58))
        );
      box.child(isSbDragging ? trackEl.cursor_grabbing() : trackEl.cursor_grab());
    }
    return box;
  },

};
