// Bitwig-Grid-inspired Module Browser:
//   - Live command + keyword search bar (`/`)
//   - Clean 3x3 category grid (including dedicated Logic category: &&, ||)
//   - Smooth mouse-wheel horizontal scrolling directly over the module shelf!
//   - Hardware-styled miniature cards with labeled ports + modal delete trigger (`×`)
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  PANEL_BG, CARD_BG, CARD_HEAD, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, VIOLET, RED,
  sigColor, familyColor, alpha, clamp, uiZoom, EFFECT_META,
} from "./theme.js";

const CARD_W = 176;
const CARD_GAP = 10;

export class PaletteView extends View {
  init(p) {
    this.host = p.host;
    this.shelfW = 700;
  }

  render() {
    const h = this.host;
    const cats = h?.graph?.palette || [];
    const activeCat = h?.activeCat || "all";
    const query = (h?.paletteQuery || "").trim().toLowerCase();
    const editingSearch = h?.textEdit?.kind === "palette_search";

    let cards = [];
    if (activeCat === "all" || query.length > 0) {
      for (let i = 0; i < cats.length; i++) {
        const list = cats[i].nodes || [];
        for (let j = 0; j < list.length; j++) cards.push(list[j]);
      }
    } else {
      const found = cats.find(c => c.id === activeCat);
      cards = found ? (found.nodes || []) : [];
    }

    if (query.length > 0) {
      cards = cards.filter(n => matchesQuery(n, query));
    }

    const totalContentW = cards.length > 0 ? cards.length * CARD_W + (cards.length - 1) * CARD_GAP + 20 : 0;
    const maxScrollX = Math.max(0, totalContentW - Math.max(200, this.shelfW));
    const scrollX = clamp(h.paletteScrollX || 0, 0, maxScrollX);
    if (scrollX !== (h.paletteScrollX || 0)) h.paletteScrollX = scrollX;

    // Top search + signal legend strip
    const searchDisplay = editingSearch
      ? h.textEdit.value.slice(0, h.textEdit.cursor) + "▌" + h.textEdit.value.slice(h.textEdit.cursor)
      : (h.paletteQuery || "Search command or primitive (cat, grep, sed, var=, if, for…)  [/]");

    const topStrip = h_flex()
      .w_full()
      .h(34)
      .flex_none()
      .px(10)
      .gap(10)
      .items_center()
      .justify_between()
      .bg("#0b130f")
      .border_b(1)
      .border_color(BORDER_SUBTLE)
      .child(
        h_flex()
          .items_center()
          .gap(6)
          .flex_1()
          .max_w(460)
          .child(
            div()
              .id("mx-pal-search")
              .flex_1()
              .h(24)
              .px(9)
              .rounded(5)
              .bg(INPUT_BG)
              .border(1)
              .border_color(editingSearch ? CYAN : BORDER)
              .flex()
              .items_center()
              .overflow_hidden()
              .cursor_text()
              .on_mouse_down("left", (_e, cx) => {
                h.beginTextEdit({
                  kind: "palette_search",
                  value: h.paletteQuery || "",
                  multiLine: false,
                }, cx);
              })
              .child(
                div()
                  .text_size(11.5)
                  .whitespace_nowrap()
                  .overflow_hidden()
                  .text_color(editingSearch ? WHITE : h.paletteQuery ? FG : DIM)
                  .child(searchDisplay)
              )
          )
          .when(Boolean(h.paletteQuery), el =>
            el.child(
              div()
                .id("mx-pal-search-clr")
                .px(7)
                .py(2)
                .rounded(4)
                .bg(RAISED)
                .text_size(11)
                .text_color(MUTED)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setPaletteQuery("", cx);
                })
                .child("×")
            )
          )
      )
      .child(
        h_flex()
          .flex_none()
          .items_center()
          .gap(12)
          .child(legendDot(CYAN, "stream"))
          .child(legendDot(AMBER, "arg"))
          .child(legendDot(VIOLET, "list"))
          .child(legendDot(GREEN, "exit"))
          .when(maxScrollX > 0, el =>
            el.child(
              div()
                .pl(4)
                .text_size(10)
                .text_color(DIM)
                .child("scroll wheel ↔")
            )
          )
      );

    // Clean 3-column x 3-row category selector (9 real categories, zero overflow!)
    const gridItems = [{ id: "all", label: "All", count: countAllNodes(cats), color: CYAN }];
    for (let i = 0; i < cats.length; i++) {
      const c = cats[i];
      gridItems.push({
        id: c.id,
        label: c.label,
        count: (c.nodes || []).length,
        color: familyColor(c.id),
      });
    }

    const catPanel = v_flex()
      .w(312)
      .h_full()
      .flex_none()
      .p(8)
      .gap(6)
      .justify_center()
      .border_r(1)
      .border_color(BORDER)
      .overflow_hidden();

    for (let r = 0; r < Math.ceil(gridItems.length / 3); r++) {
      const rowEl = h_flex().gap(5).w_full();
      for (let c = 0; c < 3; c++) {
        const item = gridItems[r * 3 + c];
        if (!item) {
          rowEl.child(div().flex_1().h(28));
          continue;
        }
        const selected = !query && activeCat === item.id;
        rowEl.child(
          div()
            .id(`mx-cat-${item.id}`)
            .flex_1()
            .min_w(0)
            .h(28)
            .px(7)
            .rounded(5)
            .flex()
            .items_center()
            .justify_between()
            .gap(3)
            .overflow_hidden()
            .bg(selected ? alpha(item.color, 0.2) : "#111b15")
            .border(1)
            .border_color(selected ? item.color : BORDER_SUBTLE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.setActiveCategory(item.id, cx);
            })
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(11)
                .font_weight(selected ? 600 : 500)
                .text_color(selected ? WHITE : FG)
                .child(item.label)
            )
            .child(
              div()
                .flex_none()
                .text_size(10)
                .text_color(selected ? item.color : DIM)
                .child(String(item.count))
            )
        );
      }
      catPanel.child(rowEl);
    }

    // Horizontally wheel-scrollable shelf!
    const track = h_flex()
      .absolute()
      .left(Math.round(10 - scrollX))
      .top(9)
      .items_center()
      .gap(CARD_GAP);

    for (let i = 0; i < cards.length; i++) {
      track.child(this.renderMiniCard(cards[i]));
    }

    const shelf = div()
      .id("mx-pal-shelf")
      .relative()
      .flex_1()
      .min_w(0)
      .h_full()
      .overflow_hidden()
      .on_size_change((sz) => {
        if (sz?.width) this.shelfW = sz.width / uiZoom();
      })
      .on_scroll_wheel((ev, cx) => {
        cx.stop_propagation();
        const dx = Number(ev?.delta?.x ?? 0);
        const dy = Number(ev?.delta?.y ?? 0);
        // Bitwig rule: vertical mouse wheel over module shelf translates cleanly to horizontal scroll!
        const raw = Math.abs(dx) > Math.abs(dy) ? -dx : -dy;
        if (raw === 0 || maxScrollX <= 0) return;
        const step = Math.abs(raw) < 6 ? raw * 48 : raw * 1.4;
        h.paletteScrollX = clamp((h.paletteScrollX || 0) + step, 0, maxScrollX);
        cx.notify();
      });

    if (cards.length === 0) {
      shelf.child(
        div()
          .size_full()
          .flex()
          .items_center()
          .px(16)
          .child(
            div()
              .text_size(12)
              .text_color(MUTED)
              .child(query ? `No modules matching "${h.paletteQuery}" — try cat, echo, grep, sed, sort, head, var=, if, for, while, find.` : "No modules in this category.")
          )
      );
    } else {
      shelf.child(track);
      // Subtle bottom scroll indicator bar when shelf overflows
      if (maxScrollX > 0) {
        const trackW = Math.max(80, this.shelfW - 20);
        const thumbW = Math.max(36, Math.round((this.shelfW / totalContentW) * trackW));
        const thumbX = Math.round((scrollX / maxScrollX) * (trackW - thumbW));
        shelf.child(
          div()
            .absolute()
            .left(10)
            .bottom(3)
            .w(trackW)
            .h(3)
            .rounded_full()
            .bg(alpha(WHITE, 0.06))
            .child(
              div()
                .absolute()
                .left(thumbX)
                .top(0)
                .w(thumbW)
                .h(3)
                .rounded_full()
                .bg(alpha(CYAN, 0.48))
            )
        );
      }
    }

    return v_flex()
      .id("mx-palette")
      .w_full()
      .h_full()
      .bg(PANEL_BG)
      .border_b(1)
      .border_color(BORDER)
      .overflow_hidden()
      .child(topStrip)
      .child(
        h_flex()
          .flex_1()
          .w_full()
          .min_h(0)
          .overflow_hidden()
          .child(catPanel)
          .child(shelf)
      );
  }

  renderMiniCard(node) {
    const h = this.host;
    const famCol = familyColor(node.family);
    const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
    const ins = node.ports_in_info?.length
      ? node.ports_in_info
      : (node.ports_in || []).map(k => ({ kind: k, label: k }));
    const outs = node.ports_out_info?.length
      ? node.ports_out_info
      : (node.ports_out || []).map(k => ({ kind: k, label: k }));

    const inCol = v_flex().gap(4).justify_center().min_w(0);
    for (let i = 0; i < Math.min(3, ins.length); i++) {
      inCol.child(
        h_flex()
          .items_center()
          .gap(5)
          .child(miniJack(sigColor(ins[i].kind)))
          .child(div().text_size(10).text_color(MUTED).whitespace_nowrap().child(truncate(ins[i].label, 8)))
      );
    }

    const outCol = v_flex().gap(4).justify_center().items_end().min_w(0);
    for (let i = 0; i < Math.min(3, outs.length); i++) {
      outCol.child(
        h_flex()
          .items_center()
          .gap(5)
          .child(div().text_size(10).text_color(MUTED).whitespace_nowrap().child(truncate(outs[i].label, 8)))
          .child(miniJack(sigColor(outs[i].kind)))
      );
    }

    return v_flex()
      .id(`mx-pal-${node.node_type}`)
      .w(CARD_W)
      .h(108)
      .flex_none()
      .rounded(9)
      .bg(CARD_BG)
      .border(1)
      .border_color(alpha(famCol, 0.45))
      .overflow_hidden()
      .cursor_grab()
      .on_mouse_down("left", (ev, cx) => {
        h.startPaletteDrag(node, ev, cx);
      })
      // Inset rounded family bar INSIDE the card so all 4 curved corners stay crisp!
      .child(
        div()
          .w_full()
          .px(10)
          .pt(6)
          .pb(1)
          .flex_none()
          .child(div().w_full().h(2.5).rounded_full().bg(famCol))
      )
      .child(
        h_flex()
          .w_full()
          .h(24)
          .px(9)
          .gap(5)
          .items_center()
          .justify_between()
          .border_b(1)
          .border_color(BORDER_SUBTLE)
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(12.5)
              .font_weight(700)
              .text_color(WHITE)
              .child(node.name)
          )
          .child(
            node.can_delete
              ? div()
                  .id(`mx-pal-del-${node.node_type}`)
                  .flex_none()
                  .px(5)
                  .py(1)
                  .rounded(4)
                  .bg(alpha(RED, 0.16))
                  .border(1)
                  .border_color(alpha(RED, 0.7))
                  .text_size(10)
                  .font_weight(700)
                  .text_color(RED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    cx.stop_propagation();
                    h.openDeleteModal(node.node_type, node.name, cx);
                  })
                  .child("×")
              : node.is_factory_override
                ? div()
                    .flex_none()
                    .px(5)
                    .py(1)
                    .rounded(3)
                    .bg(alpha(AMBER, 0.18))
                    .text_size(9)
                    .font_weight(600)
                    .text_color(AMBER)
                    .child("edited")
                : div()
                    .flex_none()
                    .px(5)
                    .py(1)
                    .rounded(3)
                    .bg(alpha(eff.color, 0.15))
                    .text_size(9.5)
                    .font_weight(500)
                    .text_color(eff.color)
                    .child(eff.label)
          )
      )
      .child(
        div()
          .w_full()
          .px(8)
          .pt(4)
          .text_size(10.5)
          .text_color(MUTED)
          .whitespace_nowrap()
          .overflow_hidden()
          .child(truncate(node.summary || node.cmd_hint || "", 24))
      )
      .child(
        h_flex()
          .flex_1()
          .w_full()
          .mx(6)
          .mb(6)
          .mt(3)
          .px(6)
          .rounded(5)
          .bg(INPUT_BG)
          .border(1)
          .border_color(BORDER_SUBTLE)
          .items_center()
          .justify_between()
          .gap(6)
          .child(inCol)
          .child(outCol)
      );
  }
}

function miniJack(col) {
  return div()
    .w(8)
    .h(8)
    .flex_none()
    .rounded_full()
    .bg("#060b08")
    .border(2)
    .border_color(col);
}

function legendDot(col, label) {
  return h_flex()
    .items_center()
    .gap(4)
    .child(div().w(7).h(7).rounded_full().bg(col))
    .child(div().text_size(10.5).text_color(MUTED).child(label));
}

function matchesQuery(node, q) {
  const hay = [
    node.name,
    node.node_type,
    node.summary,
    node.cmd_hint,
    node.family,
    ...(node.words || []),
  ]
    .join(" ")
    .toLowerCase();
  return hay.includes(q);
}

function countAllNodes(cats) {
  let n = 0;
  for (let i = 0; i < cats.length; i++) n += (cats[i].nodes || []).length;
  return n;
}

function truncate(s, max) {
  const str = String(s || "");
  return str.length > max ? str.slice(0, max - 1) + "…" : str;
}
