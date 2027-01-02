// Matrix Module Browser:
//   - Slim top search bar ("Search nodes") + signal legend
//   - Left-side fixed-width vertically scrollable Category Sidebar (built-ins + custom categories + `+` add, right-click custom to rename/delete)
//   - Right-side horizontally wheel-scrollable WYSIWYG node shelf
//   - Minimal `+ New Node` card at the RIGHT end of custom categories only
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex, Input, ScrollHandle, Scrollbar } from "gpui-base";
import { shared, home } from "herdr";
import {
  PANEL_BG, CARD_BG, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, VIOLET, RED, PINK,
  GRID_UNIT, MATRIX_TERM_BLOCKS_KEY, ICON_LOCK,
  familyColor, alpha, clamp, uiZoom, safeText, truncate,
} from "./theme.js";
import { renderUnifiedNodeCard, paletteNodeToCardModel } from "./nodecard.js";

const CARD_W = 212;
const NEW_CARD_W = 148;
const CARD_MAX_H = 128;
const CARD_GAP = 10;
const CAT_SIDEBAR_W = 236;

export class PaletteView extends View {
  init(p) {
    this.host = p.host;
    this.shelfW = 700;
    this.catScroller = ScrollHandle.new();
    this.host?.registerChildCleanup?.(() => {
      try { this.catScroller?.release(); } catch (_) {}
      this.catScroller = null;
    });
  }

  close() {
    try { this.catScroller?.release(); } catch (_) {}
    this.catScroller = null;
  }

  render() {
    const h = this.host;
    const cats = h?.graph?.palette || [];
    const activeCat = h?.activeCat || "all";
    const query = (h?.paletteQuery || "").trim().toLowerCase();
    const editingSearch = h?.textEdit?.kind === "palette_search";

    const termBlocksPkg = shared(MATRIX_TERM_BLOCKS_KEY);
    const termBlocks = Array.isArray(termBlocksPkg?.blocks) ? termBlocksPkg.blocks : [];

    const activeCatObj = cats.find(c => c.id === activeCat) || null;
    const canAddNodes = Boolean(activeCatObj && !activeCatObj.locked);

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
        cards = activeCatObj ? (activeCatObj.nodes || []) : [];
      }
      if (query.length > 0) {
        cards = cards.filter(n => matchesQuery(n, query));
        blockCards = [...termBlocks]
          .reverse()
          .filter(tb => (`block #${tb.id} ${tb.cmd} ${tb.cwd || ""}`).toLowerCase().includes(query));
      }
    }

    // Show minimal `+ New Node` card at the RIGHT end of any unlocked category!
    const showNewKdlCard = !query && canAddNodes;
    // Uniform aspect-preserving miniature scaling so wide cards (24x8) never squish center controls!
    const cardScaleFor = n => {
      const gw = Math.max(14, n.default_gw || 16);
      const gh = Math.max(8, n.default_gh || 8);
      const z = Math.min(0.66, CARD_MAX_H / (gh * GRID_UNIT), 256 / (gw * GRID_UNIT));
      const w = Math.max(152, Math.round(gw * GRID_UNIT * z));
      const ht = Math.max(78, Math.round(gh * GRID_UNIT * z));
      return { z, w, h: ht };
    };
    const shelfEntries = [];
    let cursorX = 10;
    for (let i = 0; i < blockCards.length; i++) {
      shelfEntries.push({ kind: "block", item: blockCards[i], x: cursorX, w: CARD_W });
      cursorX += CARD_W + CARD_GAP;
    }
    for (let i = 0; i < cards.length; i++) {
      const dims = cardScaleFor(cards[i]);
      shelfEntries.push({ kind: "node", item: cards[i], dims, x: cursorX, w: dims.w });
      cursorX += dims.w + CARD_GAP;
    }
    if (showNewKdlCard) {
      shelfEntries.push({ kind: "new", x: cursorX, w: NEW_CARD_W });
      cursorX += NEW_CARD_W + CARD_GAP;
    }
    const totalItems = shelfEntries.length;
    const totalContentW = totalItems > 0 ? cursorX - CARD_GAP + 10 : 0;
    const maxScrollX = Math.max(0, totalContentW - Math.max(200, this.shelfW));
    const scrollX = clamp(h.paletteScrollX || 0, 0, maxScrollX);
    if (h.paletteScrollX !== scrollX) h.setPaletteScrollX(scrollX);

    // Slim top search bar ("Search nodes") + signal legend
    const searchDisplay = h.paletteQuery || "Search nodes";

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
          .max_w(420)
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
                if (editingSearch && h.textEdit?.state) {
                  cx.stop_propagation();
                  return;
                }
                h.beginTextEdit({
                  kind: "palette_search",
                  value: h.paletteQuery || "",
                  placeholder: "Search nodes",
                  multiLine: false,
                }, cx);
              })
              .child(
                editingSearch && h.textEdit?.state
                  ? Input.new(h.textEdit.state).w_full().h_full().text_size(12).text_color(WHITE)
                  : div()
                      .text_size(12)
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
                .px(7)
                .py(2)
                .rounded(4)
                .bg(RAISED)
                .text_size(12)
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
      );

    // Left-side fixed-width vertically scrollable 2-column Category Sidebar
    const builtinRows = [
      { id: "all", label: "All", count: countAllNodes(cats), color: CYAN, isCustom: false, locked: false, virtual: true },
      { id: "blocks", label: "Blocks", count: termBlocks.length, color: AMBER, isCustom: false, locked: false, virtual: true },
    ];
    const customRows = [];
    for (let i = 0; i < cats.length; i++) {
      const c = cats[i];
      const row = {
        id: c.id,
        label: c.label,
        count: (c.nodes || []).length,
        color: familyColor(c.id),
        isCustom: Boolean(c.is_custom),
        locked: Boolean(c.locked),
        virtual: false,
      };
      if (row.isCustom) customRows.push(row);
      else builtinRows.push(row);
    }

    const catEdit = h.catEdit || null;
    const isCatDropDrag = Boolean(
      h.drag &&
      h.drag.moved &&
      (h.drag.kind === "palette" || (h.drag.kind === "node" && (!h.drag.draggedNodes || h.drag.draggedNodes.length <= 1)))
    );
    const dragSrcLocked = h.drag?.kind === "palette"
      ? Boolean(cats.find(c => c.id === h.drag.paletteNode?.family)?.locked)
      : false;

    const catListItems = [];
    const renderCatCell = item => {
      const selected = !query && activeCat === item.id;
      const isDropHover = isCatDropDrag && !item.virtual && h.dragHoverCat?.id === item.id;
      const dropBlocked = isDropHover && (item.locked || (h.drag?.kind === "palette" && (dragSrcLocked || h.drag.paletteNode?.family === item.id)));
      const dropOk = isDropHover && !dropBlocked;
      const bgCol = dropOk
        ? alpha(CYAN, 0.30)
        : dropBlocked
          ? alpha(AMBER, 0.22)
          : selected
            ? alpha(item.color, 0.24)
            : "#111c16";
      const bdCol = dropOk
        ? CYAN
        : dropBlocked
          ? AMBER
          : selected
            ? item.color
            : BORDER_SUBTLE;
      const countText = dropOk
        ? (h.drag?.kind === "node" ? "+Copy" : "Move")
        : dropBlocked
          ? "Locked"
          : String(item.count);

      let cell = h_flex()
        .id(`mx-cat-${item.id}`)
        .flex_1()
        .min_w(0)
        .h(26)
        .px(7)
        .gap(4)
        .rounded(5)
        .items_center()
        .justify_between()
        .bg(bgCol)
        .border(dropOk || dropBlocked ? 1.5 : 1)
        .border_color(bdCol)
        .overflow_hidden()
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
            .font_weight(selected || isDropHover ? 700 : 500)
            .text_color(selected || isDropHover ? WHITE : FG)
            .child(safeText(item.label))
        )
        .when(item.locked && !isDropHover, el =>
          el.child(svg(ICON_LOCK).size(10).flex_none().text_color(selected ? WHITE : DIM))
        )
        .child(
          div()
            .flex_none()
            .min_w(18)
            .px(4)
            .py(0.5)
            .rounded(4)
            .bg(dropOk ? alpha(CYAN, 0.35) : dropBlocked ? alpha(AMBER, 0.28) : selected ? alpha(item.color, 0.25) : INPUT_BG)
            .flex()
            .items_center()
            .justify_center()
            .text_size(10)
            .font_weight(700)
            .text_color(dropOk ? WHITE : dropBlocked ? AMBER : selected ? WHITE : MUTED)
            .child(countText)
        );

      if (!item.virtual) {
        cell = cell
          .on_mouse_down("right", (ev, cx) => {
            cx.stop_propagation();
            h.openCategoryMenu(item, ev, cx);
          })
          .on_mouse_move((_ev, cx) => {
            if (isCatDropDrag && h.dragHoverCat?.id !== item.id) {
              h.setDragHoverCategory(item, cx);
            }
          })
          .on_hover((entering, cx) => {
            if (isCatDropDrag) {
              if (entering) h.setDragHoverCategory(item, cx);
              else if (h.dragHoverCat?.id === item.id) h.setDragHoverCategory(null, cx);
            }
            const actionHint = item.isCustom
              ? (item.locked ? `Right-click "${item.label}" to unlock` : `Right-click "${item.label}" to lock, rename, or delete`)
              : (item.locked ? `Locked · Right-click "${item.label}" to unlock` : `Unlocked · Right-click "${item.label}" to lock`);
            h.setGlobalHint(`mx-cat-hint-${item.id}`, actionHint, "rmb", entering);
          });
      }
      return cell;
    };

    const renderRenameRow = item =>
      h_flex()
        .id(`mx-cat-rename-${item.id}`)
        .w_full()
        .h(26)
        .flex_none()
        .px(5)
        .gap(4)
        .rounded(5)
        .items_center()
        .bg(INPUT_BG)
        .border(1)
        .border_color(CYAN)
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_key_down((ev, cx) => {
          if (String(ev?.key || "").toLowerCase() === "escape") {
            cx.stop_propagation();
            h.cancelCatEdit(cx);
          }
        })
        .child(Input.new(catEdit.state).flex_1().min_w(0).h_full().text_size(11.5).text_color(WHITE))
        .child(
          div()
            .id(`mx-cat-del-${item.id}`)
            .flex_none()
            .px(4)
            .py(1)
            .rounded(3)
            .bg(alpha(RED, 0.22))
            .text_size(11)
            .font_weight(700)
            .text_color(RED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              cx.stop_propagation();
              h.cancelCatEdit(cx, true);
              h.requestDeleteCategory(item.id, item.label, item.count, cx);
            })
            .child("×")
        );

    const renderAddCatCell = () =>
      h_flex()
        .id("mx-cat-add-btn")
        .flex_1()
        .min_w(0)
        .h(26)
        .px(6)
        .gap(4)
        .rounded(5)
        .items_center()
        .justify_center()
        .bg(alpha(PINK, 0.08))
        .border(1)
        .border_color(alpha(PINK, 0.42))
        .cursor_pointer()
        .on_hover(entering => {
          h.setGlobalHint("mx-cat-add", "Add custom node category", "+", entering);
        })
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          h.beginCreateCategory(cx);
        })
        .child(div().text_size(12.5).font_weight(700).text_color(PINK).child("+"))
        .child(div().text_size(11).font_weight(600).text_color(MUTED).child("Category"));

    // Pack items cleanly into equal-width 2-column rows!
    const pushTwoColCells = cells => {
      for (let i = 0; i < cells.length; i += 2) {
        const left = cells[i];
        const right = i + 1 < cells.length ? cells[i + 1] : div().flex_1().min_w(0).h(26);
        catListItems.push(
          h_flex()
            .w_full()
            .flex_none()
            .gap(4)
            .items_center()
            .child(left)
            .child(right)
        );
      }
    };

    pushTwoColCells(builtinRows.map(renderCatCell));
    catListItems.push(
      div().w_full().h(1).flex_none().my(2).bg(BORDER_SUBTLE)
    );

    const customCells = [];
    for (let i = 0; i < customRows.length; i++) {
      const item = customRows[i];
      const isRenaming = Boolean(catEdit && catEdit.mode === "rename" && catEdit.catId === item.id && catEdit.state);
      if (isRenaming) {
        if (customCells.length > 0) {
          pushTwoColCells(customCells.splice(0));
        }
        catListItems.push(renderRenameRow(item));
      } else {
        customCells.push(renderCatCell(item));
      }
    }

    if (catEdit && catEdit.mode === "create" && catEdit.state) {
      if (customCells.length > 0) {
        pushTwoColCells(customCells.splice(0));
      }
      catListItems.push(
        h_flex()
          .id("mx-cat-new-input")
          .w_full()
          .h(26)
          .flex_none()
          .px(6)
          .rounded(5)
          .items_center()
          .bg(INPUT_BG)
          .border(1)
          .border_color(PINK)
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_key_down((ev, cx) => {
            if (String(ev?.key || "").toLowerCase() === "escape") {
              cx.stop_propagation();
              h.cancelCatEdit(cx);
            }
          })
          .child(Input.new(catEdit.state).w_full().h_full().text_size(11.5).text_color(WHITE))
      );
    } else {
      customCells.push(renderAddCatCell());
      pushTwoColCells(customCells);
    }

    const catSidebar = v_flex()
      .relative()
      .w(CAT_SIDEBAR_W)
      .h_full()
      .flex_none()
      .bg("#0a120e")
      .border_r(1)
      .border_color(BORDER)
      .child(
        v_flex()
          .id("mx-pal-cats-scroll")
          .size_full()
          .min_h(0)
          .p(6)
          .pr(10)
          .gap(4)
          .overflow_y_scroll()
          .track_scroll(this.catScroller)
          .children(catListItems)
      )
      .child(
        Scrollbar.vertical("mx-pal-cats-scroll")
          .mode("hover")
          .absolute()
          .inset_0()
      );

    // Virtualized horizontally wheel-scrollable WYSIWYG node shelf (renders only visible cards!)
    const visLeft = scrollX - 280;
    const visRight = scrollX + Math.max(200, this.shelfW) + 280;
    let firstVis = -1;
    let lastVis = -1;
    for (let i = 0; i < shelfEntries.length; i++) {
      const e = shelfEntries[i];
      if (e.x + e.w >= visLeft && e.x <= visRight) {
        if (firstVis < 0) firstVis = i;
        lastVis = i;
      }
    }
    const trackLeft = firstVis >= 0 ? shelfEntries[firstVis].x - scrollX : 10 - scrollX;
    const track = h_flex()
      .absolute()
      .left(Math.round(trackLeft))
      .top(6)
      .h(CARD_MAX_H)
      .items_center()
      .gap(CARD_GAP);

    if (firstVis >= 0) {
      for (let i = firstVis; i <= lastVis; i++) {
        const e = shelfEntries[i];
        if (e.kind === "block") track.child(this.renderTermBlockCard(e.item));
        else if (e.kind === "node") track.child(this.renderMiniCard(e.item, e.dims));
        else track.child(this.renderNewKdlMakerCard(activeCat));
      }
    }

    const shelf = div()
      .id("mx-pal-shelf")
      .relative()
      .flex_1()
      .min_w(0)
      .h_full()
      .overflow_hidden()
      .on_size_change((sz, cx) => {
        if (sz?.width) {
          const nw = sz.width / uiZoom();
          if (Math.abs(nw - this.shelfW) > 1) {
            this.shelfW = nw;
            cx?.notify?.();
          }
        }
      })
      .on_scroll_wheel((ev, cx) => {
        cx.stop_propagation();
        const dx = Number(ev?.delta?.x ?? 0);
        const dy = Number(ev?.delta?.y ?? 0);
        const raw = Math.abs(dx) > Math.abs(dy) ? -dx : -dy;
        if (raw === 0 || maxScrollX <= 0) return;
        const step = Math.abs(raw) < 6 ? raw * 52 : raw * 1.4;
        h.setPaletteScrollX(clamp((h.paletteScrollX || 0) + step, 0, maxScrollX), cx);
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
              .text_size(13)
              .text_color(MUTED)
              .child(
                activeCat === "blocks"
                  ? "Run any command in the terminal to pull its Block here."
                  : query
                    ? `No nodes matching "${safeText(h.paletteQuery)}".`
                    : "No nodes in this category."
              )
          )
      );
    } else {
      shelf.child(track);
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

    const bodyRow = h_flex()
      .flex_1()
      .w_full()
      .min_h(0)
      .overflow_hidden()
      .child(catSidebar)
      .child(shelf);

    return v_flex()
      .id("mx-palette")
      .w_full()
      .h_full()
      .bg(PANEL_BG)
      .border_b(1)
      .border_color(BORDER)
      .overflow_hidden()
      .child(topStrip)
      .child(bodyRow);
  }

  renderNewKdlMakerCard(familyId) {
    const h = this.host;
    return v_flex()
      .id("mx-pal-new-kdl")
      .w(NEW_CARD_W)
      .h(116)
      .flex_none()
      .rounded(9)
      .bg(alpha(PINK, 0.07))
      .border(1.5)
      .border_color(alpha(PINK, 0.65))
      .items_center()
      .justify_center()
      .gap(6)
      .cursor_pointer()
      .on_mouse_down("left", (_ev, cx) => {
        cx.stop_propagation();
        h.openNewKdlMaker(cx, familyId);
      })
      .child(div().text_size(22).font_weight(500).text_color(PINK).child("+"))
      .child(div().text_size(12.5).font_weight(600).text_color(WHITE).child("New Node"));
  }

  renderTermBlockCard(tb) {
    const h = this.host;
    const rc = Number(tb.exit_code ?? 0);
    const rcCol = rc === 0 ? GREEN : RED;
    const cwdShort = shortDir(tb.cwd || "");
    return v_flex()
      .id(`mx-pal-blk-${tb.id}`)
      .w(CARD_W)
      .h(118)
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
        div()
          .flex_1()
          .w_full()
          .px(7)
          .pb(6)
          .pt(3)
          .child(
            h_flex()
              .size_full()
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
                  .font_weight(600)
                  .text_color(AMBER)
                  .child(`${tb.total_lines || 0} ln`)
              )
          )
      );
  }

  renderMiniCard(node, dims) {
    const h = this.host;
    const cardModel = paletteNodeToCardModel(node);
    const z = dims?.z ?? 0.66;
    const w = dims?.w ?? CARD_W;
    const height = dims?.h ?? 118;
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

function legendDot(col, text) {
  return h_flex()
    .items_center()
    .gap(4)
    .child(div().w(7).h(7).rounded_full().bg(col))
    .child(div().text_size(11).text_color(MUTED).child(text));
}

function shortDir(cwd) {
  if (!cwd) return "~";
  const h = home() || "";
  const s = h && cwd.startsWith(h) ? `~${cwd.slice(h.length)}` : cwd;
  const parts = s.split("/").filter(Boolean);
  return parts.length <= 2 ? s : `…/${parts.slice(-2).join("/")}`;
}

function countAllNodes(cats) {
  let n = 0;
  for (let i = 0; i < cats.length; i++) n += (cats[i].nodes || []).length;
  return n;
}

function matchesQuery(n, q) {
  const hay = [
    n.name || "",
    n.node_type || "",
    n.summary || "",
    n.cmd_hint || "",
    n.family || "",
    ...(n.words || []),
  ].join(" ").toLowerCase();
  return hay.includes(q);
}
