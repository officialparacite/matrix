// Contextual Quick-Add popup and Root-mounted Delete / Close confirmation modals.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input } from "gpui-base";
import {
  CARD_BG, INPUT_BG, BORDER, WHITE, CYAN, GREEN, FG, MUTED, DIM, RED,
  familyColor, alpha, clamp, safeText, truncate,
} from "./theme.js";

export function renderQuickAddPopup(h, w, hPx) {
  const quickAdd = h.quickAdd;
  const layers = [];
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
          .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
          .on_scroll_wheel((_e, cx) => cx.stop_propagation())
          .child(
            v_flex()
              .id("mx-qa-box")
              .absolute()
              .left(px)
              .top(py)
              .w(Math.min(popW, Math.max(240, w - 24)))
              .p(12)
              .gap(8)
              .rounded(10)
              .bg("#0c1611f5")
              .border(1.5)
              .border_color(CYAN)
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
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

  return layers;
}

/**
 * Root-mounted Modal Host (covers the entire Matrix window — never clipped by wide Inspector
 * and blocks right-click laser-knife / wheel events cleanly!).
 */
export function renderRootModals(h, winW = 1280) {
  const modal = h.deleteModal;
  const closeModal = h.closeModal;
  if (!modal && !closeModal) return null;
  const modals = [];

  if (modal) {
    const boxW = Math.min(430, Math.max(280, Math.round(winW - 32)));
    modals.push(
      div()
        .id("mx-delete-modal-backdrop")
        .absolute()
        .inset_0()
        .bg("#040806cc")
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          h.closeDeleteModal(cx);
        })
        .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
        .on_scroll_wheel((_e, cx) => cx.stop_propagation())
        .child(
          v_flex()
            .id("mx-delete-modal-box")
            .w(boxW)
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

  if (closeModal) {
    const isCont = closeModal.mode === "container";
    const isBlk = closeModal.mode === "block";
    const hasBash = Boolean(closeModal.bash);
    const boxW = Math.min(490, Math.max(300, Math.round(winW - 32)));
    modals.push(
      div()
        .id("mx-close-modal-backdrop")
        .absolute()
        .inset_0()
        .bg("#040806cc")
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          h.closeCloseModal(cx);
        })
        .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
        .on_scroll_wheel((_e, cx) => cx.stop_propagation())
        .child(
          v_flex()
            .id("mx-close-modal-box")
            .w(boxW)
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

  return div().absolute().inset_0().children(modals);
}
