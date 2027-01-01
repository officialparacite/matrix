// Bitwig-Grid-inspired Module Browser:
//   - Live command + keyword search bar (`/`)
//   - Clean 3x3 category grid (including dedicated Logic category: &&, ||)
//   - Smooth mouse-wheel horizontal scrolling directly over the module shelf!
//   - Hardware-styled miniature cards with labeled ports + modal delete trigger (`×`)
import { View, div } from "gpui-kit";
import { h_flex, v_flex, Input } from "gpui-base";
import { shared, home } from "herdr";
import {
  PANEL_BG, CARD_BG, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, VIOLET, RED, PINK,
  GRID_UNIT, MATRIX_TERM_BLOCKS_KEY,
  sigColor, familyColor, alpha, clamp, uiZoom, EFFECT_META, safeText, truncate,
} from "./theme.js";
import { renderUnifiedNodeCard, paletteNodeToCardModel } from "./nodecard.js";

const CARD_W = 216;
const CARD_MAX_H = 132;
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

    const termBlocksPkg = shared(MATRIX_TERM_BLOCKS_KEY);
    const termBlocks = Array.isArray(termBlocksPkg?.blocks) ? termBlocksPkg.blocks : [];

    let cards = [];
    let blockCards = [];
    if (activeCat === "blocks" && query.length === 0) {
      blockCards = [...termBlocks].reverse();
    } else {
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
        blockCards = [...termBlocks]
          .reverse()
          .filter(tb => (`block #${tb.id} ${tb.cmd} ${tb.cwd || ""}`).toLowerCase().includes(query));
      }
    }

    const showNewKdlCard = !query && (activeCat === "yours" || activeCat === "all");
    const cardScaleFor = n => {
      const gw = Math.max(14, n.default_gw || 16);
      const gh = Math.max(8, n.default_gh || 9);
      const z = Math.min(0.68, CARD_MAX_H / (gh * GRID_UNIT));
      const w = Math.max(168, Math.min(260, Math.round(gw * GRID_UNIT * z)));
      const h = Math.max(96, Math.round(gh * GRID_UNIT * z));
      return { z, w, h };
    };
    const totalItems = blockCards.length + cards.length + (showNewKdlCard ? 1 : 0);
    let totalContentW = totalItems > 0 ? 20 + Math.max(0, totalItems - 1) * CARD_GAP : 0;
    totalContentW += blockCards.length * CARD_W;
    if (showNewKdlCard) totalContentW += CARD_W;
    for (let i = 0; i < cards.length; i++) {
      totalContentW += cardScaleFor(cards[i]).w;
    }
    const maxScrollX = Math.max(0, totalContentW - Math.max(200, this.shelfW));
    const scrollX = clamp(h.paletteScrollX || 0, 0, maxScrollX);
    if (scrollX !== (h.paletteScrollX || 0)) h.paletteScrollX = scrollX;

    // Top search + signal legend strip
    const searchDisplay = h.paletteQuery || "Search primitives or custom .kdl nodes (cat, grep, Tap…)  [/]";

    const topStrip = h_flex()
      .w_full()
      .h(38)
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
          .max_w(520)
          .child(
            div()
              .id("mx-pal-search")
              .flex_1()
              .h(26)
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
                if (editingSearch && h.textEdit?.state) {
                  cx.stop_propagation();
                  return;
                }
                h.beginTextEdit({
                  kind: "palette_search",
                  value: h.paletteQuery || "",
                  placeholder: "Search command or primitive…",
                  multiLine: false,
                }, cx);
              })
              .child(
                editingSearch && h.textEdit?.state
                  ? Input.new(h.textEdit.state).w_full().h_full().text_size(12.5).text_color(WHITE)
                  : div()
                      .text_size(12.5)
                      .whitespace_nowrap()
                      .overflow_hidden()
                      .text_color(h.paletteQuery ? FG : DIM)
                      .child(safeText(searchDisplay))
              )
          )
          .when(Boolean(h.paletteQuery), el =>
            el.child(
              div()
                .id("mx-pal-search-clr")
                .px(8)
                .py(3)
                .rounded(4)
                .bg(RAISED)
                .text_size(12.5)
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
          .gap(9)
          .child(legendDot(CYAN, "stream"))
          .child(legendDot(AMBER, "arg"))
          .child(legendDot(VIOLET, "list"))
          .child(legendDot(GREEN, "exit"))
          .when(maxScrollX > 0, el =>
            el.child(
              div()
                .pl(2)
                .text_size(11)
                .text_color(DIM)
                .child("wheel ↔")
            )
          )
      );

    // Slim full-width single-row horizontal category pill strip (gives full width below to module cards!)
    const gridItems = [
      { id: "all", label: "All", count: countAllNodes(cats), color: CYAN },
      { id: "blocks", label: "Blocks", count: termBlocks.length, color: AMBER },
    ];
    for (let i = 0; i < cats.length; i++) {
      const c = cats[i];
      const shortLbl = c.id === "variables" ? "Vars" : c.id === "conditions" ? "Logic" : c.label;
      gridItems.push({
        id: c.id,
        label: shortLbl,
        count: (c.nodes || []).length,
        color: familyColor(c.id),
      });
    }

    const catBar = h_flex()
      .id("mx-pal-cats")
      .w_full()
      .h(36)
      .flex_none()
      .px(10)
      .gap(6)
      .items_center()
      .bg("#0a120e")
      .border_b(1)
      .border_color(BORDER_SUBTLE)
      .overflow_hidden();

    for (let i = 0; i < gridItems.length; i++) {
      const item = gridItems[i];
      const selected = !query && activeCat === item.id;
      catBar.child(
        h_flex()
          .id(`mx-cat-${item.id}`)
          .flex_1()
          .min_w(0)
          .h(26)
          .px(7)
          .gap(4)
          .rounded(5)
          .items_center()
          .justify_between()
          .bg(selected ? alpha(item.color, 0.24) : "#111c16")
          .border(1)
          .border_color(selected ? item.color : BORDER)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.setActiveCategory(item.id, cx);
          })
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(11.5)
              .font_weight(selected ? 700 : 600)
              .text_color(selected ? WHITE : FG)
              .child(item.label)
          )
          .child(
            div()
              .flex_none()
              .px(5)
              .py(0.5)
              .rounded(4)
              .bg(selected ? alpha(item.color, 0.25) : INPUT_BG)
              .text_size(10.5)
              .font_weight(700)
              .text_color(selected ? WHITE : MUTED)
              .child(String(item.count))
          )
      );
    }

    // Horizontally wheel-scrollable full-width shelf (100% WYSIWYG scaled cards!)
    const track = h_flex()
      .absolute()
      .left(Math.round(10 - scrollX))
      .top(6)
      .h(CARD_MAX_H)
      .items_center()
      .gap(CARD_GAP);

    for (let i = 0; i < blockCards.length; i++) {
      track.child(this.renderTermBlockCard(blockCards[i]));
    }
    if (showNewKdlCard && activeCat === "yours") {
      track.child(this.renderNewKdlMakerCard());
    }
    for (let i = 0; i < cards.length; i++) {
      track.child(this.renderMiniCard(cards[i], cardScaleFor(cards[i])));
    }
    if (showNewKdlCard && activeCat === "all") {
      track.child(this.renderNewKdlMakerCard());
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
        const step = Math.abs(raw) < 6 ? raw * 52 : raw * 1.4;
        h.paletteScrollX = clamp((h.paletteScrollX || 0) + step, 0, maxScrollX);
        cx.notify();
      });

    if (totalItems === 0) {
      shelf.child(
        div()
          .size_full()
          .flex()
          .items_center()
          .px(16)
          .child(
            div()
              .text_size(13.5)
              .text_color(MUTED)
              .child(
                activeCat === "blocks"
                  ? "Run any command in the terminal to pull its Block here as a draggable Sub-Grid node."
                  : query
                    ? `No modules matching "${safeText(h.paletteQuery)}" — try cat, echo, grep, sed, sort, head, var=, if, for, while, find.`
                    : "No modules in this category."
              )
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
            .bottom(4)
            .w(trackW)
            .h(4)
            .rounded_full()
            .bg(alpha(WHITE, 0.06))
            .child(
              div()
                .absolute()
                .left(thumbX)
                .top(0)
                .w(thumbW)
                .h(4)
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
      .child(catBar)
      .child(shelf);
  }

  renderNewKdlMakerCard() {
    const h = this.host;
    return v_flex()
      .id("mx-pal-new-kdl")
      .w(CARD_W)
      .h(122)
      .flex_none()
      .rounded(9)
      .bg(alpha(PINK, 0.08))
      .border(2)
      .border_color(alpha(PINK, 0.72))
      .p(9)
      .gap(4)
      .justify_between()
      .overflow_hidden()
      .cursor_pointer()
      .on_mouse_down("left", (_ev, cx) => {
        cx.stop_propagation();
        h.openNewKdlMaker(cx);
      })
      .child(
        h_flex()
          .items_center()
          .justify_between()
          .child(div().text_size(14).font_weight(700).text_color(WHITE).child("+ New Node"))
          .child(
            div()
              .px(6)
              .py(1)
              .rounded(4)
              .bg(alpha(PINK, 0.22))
              .text_size(10.5)
              .font_weight(700)
              .text_color(PINK)
              .child("sh+kdl")
          )
      )
      .child(
        div()
          .text_size(11.5)
          .text_color(MUTED)
          .child("Folder bundle: run.sh + node.kdl")
      )
      .child(
        div()
          .w_full()
          .truncate()
          .text_size(10.5)
          .font_weight(600)
          .text_color(PINK)
          .child("✎ workbench · $EDITOR · .matrix_env.sh →")
      );
  }

  renderTermBlockCard(tb) {
    const h = this.host;
    const rc = Number(tb.exit_code ?? 0);
    const rcCol = rc === 0 ? GREEN : RED;
    const cwdShort = shortDir(tb.cwd || "");
    return v_flex()
      .id(`mx-pal-blk-${tb.id}`)
      .w(CARD_W)
      .h(122)
      .flex_none()
      .rounded(9)
      .bg(CARD_BG)
      .border(2.2)
      .border_color(alpha(AMBER, 0.86))
      .overflow_hidden()
      .cursor_grab()
      .on_mouse_down("left", (ev, cx) => {
        h.startTerminalBlockDrag(tb, ev, cx);
      })
      .child(
        h_flex()
          .w_full()
          .h(28)
          .px(10)
          .gap(6)
          .items_center()
          .justify_between()
          .border_b(1)
          .border_color(alpha(AMBER, 0.24))
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(14)
              .font_weight(700)
              .text_color(WHITE)
              .child(`Block #${tb.id}`)
          )
          .child(
            div()
              .flex_none()
              .px(6)
              .py(1.5)
              .rounded(4)
              .bg(alpha(rcCol, 0.16))
              .text_size(10.5)
              .font_weight(600)
              .text_color(rcCol)
              .child(`rc ${rc}`)
          )
      )
      .child(
        div()
          .w_full()
          .px(10)
          .pt(3)
          .text_size(11.5)
          .text_color(CYAN)
          .whitespace_nowrap()
          .overflow_hidden()
          .child(truncate(tb.cmd || "", 24))
      )
      .child(
        h_flex()
          .flex_1()
          .w_full()
          .mx(7)
          .mb(6)
          .mt(3)
          .px(7)
          .rounded(6)
          .bg(INPUT_BG)
          .border(1)
          .border_color(BORDER_SUBTLE)
          .items_center()
          .justify_between()
          .gap(6)
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(11)
              .text_color(MUTED)
              .child(truncate(cwdShort, 16))
          )
          .child(
            div()
              .flex_none()
              .text_size(11)
              .text_color(AMBER)
              .child(`${tb.total_lines || 0} ln`)
          )
      );
  }

  renderMiniCard(node, dims) {
    const h = this.host;
    const cardModel = paletteNodeToCardModel(node);
    const z = dims?.z ?? 0.68;
    const w = dims?.w ?? CARD_W;
    const height = dims?.h ?? 122;
    return renderUnifiedNodeCard({
      host: h,
      node: cardModel,
      mode: "palette",
      rect: { x: 0, y: 0, w, h: height },
      cam: { zoom: z, panX: 0, panY: 0 },
      rawPaletteNode: node,
    });
  }
}

function legendDot(col, label) {
  return h_flex()
    .items_center()
    .gap(5)
    .child(div().w(8).h(8).rounded_full().bg(col))
    .child(div().text_size(12).text_color(MUTED).child(label));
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

function shortDir(p) {
  const s = String(p || "");
  const h = home?.() || "";
  if (h && s === h) return "~";
  if (h && s.startsWith(h + "/")) return "~" + s.slice(h.length);
  return s;
}
