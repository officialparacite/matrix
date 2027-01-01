// Resizable right-side Inspector & live Node Config (.toml) drawer:
//   - Clear plain-English explanations for every node tag (pinned, pure, reads, writes, script)
//   - Self-documenting port descriptions + Live Scopes
//   - Modal confirmation trigger for deleting custom `.toml` nodes
import { View, div } from "gpui-kit";
import { h_flex, v_flex, Input, Editor, ScrollHandle, Scrollbar } from "gpui-base";
import {
  PANEL_BG, CARD_BG, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, RED, ORANGE, VIOLET, PINK,
  EFFECT_META, sigColor, familyColor, alpha, clamp, evalVisibleWhen, formatBytes, safeText, truncate,
} from "./theme.js";

export class InspectorView extends View {
  init(p) {
    this.host = p.host;
    this.scroller = ScrollHandle.new();
    this.seenScrollSeq = -1;
  }

  close() {
    try { this.scroller?.release(); } catch (_) {}
    this.scroller = null;
  }

  render() {
    const h = this.host;
    const g = h.graph;
    const tab = h.inspectorTab || "inspector";
    const selNodes = (g?.nodes || []).filter(n => h.sel.nodeIds.includes(n.id));
    const selWires = (g?.wires || []).filter(w => h.sel.wireIds.includes(w.id));

    const tabBar = h_flex()
      .w_full()
      .h(46)
      .flex_none()
      .px(12)
      .gap(8)
      .items_center()
      .bg("#0b130f")
      .border_b(1)
      .border_color(BORDER)
      .child(this.tabPill("inspector", "Inspector", tab === "inspector"))
      .child(this.tabPill("config", "Node Config (.kdl)", tab === "config"));

    let items;
    if (tab === "config") {
      items = this.renderConfigTab(selNodes[0] || null);
    } else if (selWires.length > 0 && selNodes.length === 0) {
      items = this.renderWireInspector(selWires);
    } else if (selNodes.length > 1) {
      items = this.renderMultiSelection(selNodes, selWires);
    } else if (selNodes.length === 1) {
      items = this.renderNodeInspector(selNodes[0]);
    } else {
      items = this.renderGraphOverview();
    }

    if (h.externalFileDrag?.target?.kind === "inspector") {
      const t = h.externalFileDrag.target;
      const firstPath = String(h.externalFileDrag.paths?.[0] || "");
      const baseName = firstPath.split("/").filter(Boolean).pop() || firstPath;
      items = [
        v_flex()
          .w_full()
          .flex_none()
          .p(10)
          .rounded(8)
          .bg(alpha(CYAN, 0.22))
          .border(1.5)
          .border_color(CYAN)
          .gap(3)
          .child(div().text_size(12.5).font_weight(700).text_color(WHITE).child(`📄 Drop path into ${safeText(t.node?.name || "node")}`))
          .child(div().w_full().truncate().text_size(12).text_color(CYAN).child(safeText(`Sets [${t.field || "paths"}] ← ${baseName}`))),
        ...items,
      ];
    }

    if (this.seenScrollSeq !== h.inspScrollSeq) {
      this.seenScrollSeq = h.inspScrollSeq;
      if (h.inspScrollTarget != null && items.length > 0) {
        const idx = h.inspScrollTarget === "bottom"
          ? items.length - 1
          : clamp(Number(h.inspScrollTarget) || 0, 0, items.length - 1);
        try { this.scroller?.scroll_to_item(idx); } catch (_) {}
      }
    }

    const body = v_flex()
      .relative()
      .flex_1()
      .w_full()
      .min_h(0)
      .child(
        v_flex()
          .id("mx-insp-body")
          .size_full()
          .min_h(0)
          .p(12)
          .pr(16)
          .gap(10)
          .overflow_y_scroll()
          .track_scroll(this.scroller)
          .children(items)
      )
      .child(
        Scrollbar.vertical("mx-insp-body")
          .mode("always")
          .absolute()
          .inset_0()
      );

    return v_flex()
      .id("mx-inspector")
      .size_full()
      .min_h(0)
      .bg(PANEL_BG)
      .child(tabBar)
      .child(body);
  }

  tabPill(id, label, active) {
    const h = this.host;
    return div()
      .id(`mx-itab-${id}`)
      .px(12)
      .py(6)
      .rounded(6)
      .bg(active ? alpha(CYAN, 0.18) : "#00000000")
      .border(1)
      .border_color(active ? CYAN : BORDER_SUBTLE)
      .text_size(13)
      .font_weight(active ? 600 : 500)
      .text_color(active ? WHITE : MUTED)
      .cursor_pointer()
      .on_mouse_down("left", (_e, cx) => {
        h.setInspectorTab(id, cx);
      })
      .child(label);
  }

  renderWireInspector(wires) {
    const h = this.host;
    const nodes = h.graph?.nodes || [];
    const wire = wires[0];
    const col = sigColor(wire.kind);

    const card = v_flex()
      .w_full()
      .flex_none()
      .p(13)
      .rounded(9)
      .bg(CARD_BG)
      .border(1)
      .border_color(alpha(col, 0.6))
      .gap(7)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(
            div()
              .text_size(15)
              .font_weight(700)
              .text_color(WHITE)
              .child(wires.length === 1 ? "Patch Cord" : `${wires.length} Patch Cords Selected`)
          )
          .child(
            div()
              .px(8)
              .py(2.5)
              .rounded(4)
              .bg(alpha(col, 0.18))
              .text_size(12)
              .font_weight(600)
              .text_color(col)
              .child(wires.length === 1 ? wire.kind : "wires only")
          )
      );

    for (let i = 0; i < Math.min(6, wires.length); i++) {
      const w = wires[i];
      const fn = nodes.find(n => n.id === w.from_node);
      const tn = nodes.find(n => n.id === w.to_node);
      card.child(
        div()
          .text_size(13)
          .text_color(FG)
          .child(safeText(`${fn?.name || "#" + w.from_node} [${w.from_port}] → ${tn?.name || "#" + w.to_node} [${w.to_port}]`))
      );
    }

    return [
      card,
      div()
        .id("mx-wire-del-btn")
        .w_full()
        .flex_none()
        .px(13)
        .py(9)
        .rounded(6)
        .bg(alpha(RED, 0.2))
        .border(1)
        .border_color(RED)
        .text_size(13.5)
        .font_weight(600)
        .text_color(WHITE)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.deleteSelection(cx);
        })
        .child(wires.length === 1 ? "Disconnect wire [Del]" : `Disconnect ${wires.length} wires [Del]`),
      div()
        .w_full()
        .flex_none()
        .text_size(12.5)
        .text_color(DIM)
        .child("Nodes stay untouched. Hold Ctrl + drag an input jack to unplug & re-route any single wire."),
    ];
  }

  renderMultiSelection(selNodes, selWires) {
    const h = this.host;
    const mutableNodes = selNodes.filter(n => n.node_type !== "probe");
    const mutableIds = mutableNodes.map(n => n.id);
    const allMuted = mutableNodes.length > 0 && mutableNodes.every(n => Boolean(n.bypassed));
    const mutedCount = mutableNodes.filter(n => Boolean(n.bypassed)).length;

    const actionRow = h_flex().w_full().flex_none().gap(8);
    if (mutableIds.length > 0) {
      actionRow.child(
        div()
          .id("mx-multi-mute-btn")
          .flex_1()
          .px(11)
          .py(8)
          .rounded(6)
          .bg(allMuted ? alpha(AMBER, 0.24) : CARD_BG)
          .border(1)
          .border_color(allMuted ? AMBER : BORDER)
          .text_size(13)
          .font_weight(600)
          .text_color(allMuted ? AMBER : FG)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.setNodesBypass(mutableIds, !allMuted, cx);
          })
          .child(allMuted ? `⏻ Unmute ${mutableIds.length} [m]` : `⏻ Mute ${mutableIds.length} [m]`)
      );
    }
    actionRow.child(
      div()
        .id("mx-multi-del-btn")
        .px(12)
        .py(8)
        .rounded(6)
        .bg(alpha(RED, 0.2))
        .border(1)
        .border_color(RED)
        .text_size(13)
        .font_weight(600)
        .text_color(WHITE)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.deleteSelection(cx);
        })
        .child("Delete [Del]")
    );

    // Multi-Select Quick Chip Strip (click any chip to narrow selection to that single node)
    const scopes = h.graph?.scopes || {};
    let totalMs = 0;
    let errCount = 0;
    let leafNode = selNodes[selNodes.length - 1];
    const selIdSet = new Set(selNodes.map(n => n.id));
    const hasOutInside = new Set();
    for (const w of (h.graph?.wires || [])) {
      if (selIdSet.has(w.from_node) && selIdSet.has(w.to_node)) hasOutInside.add(w.from_node);
    }
    const chipRow = h_flex().w_full().gap(5).flex_wrap();
    for (let i = 0; i < selNodes.length; i++) {
      const n = selNodes[i];
      const sc = scopes[n.id] || scopes[String(n.id)];
      if (sc?.duration_ms != null) totalMs += Number(sc.duration_ms) || 0;
      const hasErr = Boolean(sc?.stderr_head?.length || (sc?.exit_code != null && sc.exit_code !== 0));
      if (hasErr) errCount++;
      if (!hasOutInside.has(n.id) && n.node_type !== "start") leafNode = n;
      const fc = familyColor(n.family);
      chipRow.child(
        div()
          .id(`mx-multi-chip-${n.id}`)
          .px(7)
          .py(3)
          .rounded(4)
          .bg(alpha(hasErr ? RED : fc, 0.16))
          .border(1)
          .border_color(hasErr ? RED : alpha(fc, 0.6))
          .text_size(11.5)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.sel = { nodeIds: [n.id], wireIds: [] };
            h.notifyAll(cx);
          })
          .child(safeText(n.name))
      );
    }
    const leafScope = leafNode ? (scopes[leafNode.id] || scopes[String(leafNode.id)]) : null;
    const leafLines = leafScope?.stderr_head?.length ? leafScope.stderr_head : (leafScope?.out_head || []);

    const outItems = [
      v_flex()
        .w_full()
        .flex_none()
        .p(13)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(errCount > 0 ? alpha(RED, 0.7) : BORDER)
        .gap(7)
        .child(
          h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .child(
              div()
                .text_size(15)
                .font_weight(700)
                .text_color(WHITE)
                .child(`${selNodes.length} nodes · ${selWires.length} wires`)
            )
            .when(totalMs > 0 || errCount > 0, el =>
              el.child(
                div()
                  .px(6)
                  .py(2)
                  .rounded(4)
                  .bg(alpha(errCount > 0 ? RED : GREEN, 0.18))
                  .text_size(11)
                  .font_weight(700)
                  .text_color(errCount > 0 ? RED : GREEN)
                  .child(errCount > 0 ? `${errCount} err · ${totalMs}ms` : `${totalMs}ms total`)
              )
            )
        )
        .child(chipRow)
        .when(mutedCount > 0, el =>
          el.child(
            div()
              .text_size(12)
              .text_color(AMBER)
              .child(`${mutedCount} of ${mutableIds.length} muted (pass-through)`)
          )
        ),
      actionRow,
      div()
        .id("mx-collapse-btn")
        .w_full()
        .flex_none()
        .px(12)
        .py(8)
        .rounded(6)
        .bg(alpha(AMBER, 0.18))
        .border(1)
        .border_color(AMBER)
        .text_size(13)
        .font_weight(600)
        .text_color(WHITE)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.dispatchCmd({ op: "collapse_to_script", node_ids: selNodes.map(n => n.id) }, cx);
        })
        .child("Collapse selection → Script node"),
    ];

    if (leafNode && leafLines.length > 0) {
      outItems.push(
        this.renderScopeBlock(
          `BOUNDARY OUTPUT · ${leafNode.name}`,
          leafLines,
          leafScope?.stderr_head?.length ? RED : CYAN,
          8,
          "live"
        )
      );
    }

    outItems.push(
      div()
        .w_full()
        .flex_none()
        .text_size(12)
        .text_color(DIM)
        .child("Click a chip above to inspect one node · Drag group to move · m mute · Ctrl+D duplicate · Arrows nudge."),
      this.renderSaveAsNodeBox(selNodes.map(n => n.id), null)
    );
    return outItems;
  }

  renderNodeInspector(node) {
    const h = this.host;
    const famCol = familyColor(node.family);
    const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
    const scope = h.graph?.scopes?.[node.id] || h.graph?.scopes?.[String(node.id)];
    const ctrls = node.controls || [];
    const byp = Boolean(node.bypassed);

    const items = [];

    // Header card with plain-English tag explanation
    items.push(
      v_flex()
        .w_full()
        .flex_none()
        .p(13)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(byp ? BORDER : alpha(famCol, 0.55))
        .gap(7)
        .child(
          h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap(8)
            .child(
              h_flex()
                .flex_1()
                .min_w(0)
                .overflow_hidden()
                .items_center()
                .gap(8)
                .child(div().w(10).h(10).flex_none().rounded_full().bg(byp ? DIM : famCol))
                .child(div().flex_none().text_size(16).font_weight(700).text_color(byp ? MUTED : WHITE).child(safeText(node.name)))
                .when(Boolean(node.summary), el =>
                  el.child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(MUTED).child(safeText(node.summary)))
                )
            )
            .child(
              div()
                .flex_none()
                .px(7)
                .py(2.5)
                .rounded(4)
                .bg(byp ? alpha(DIM, 0.2) : alpha(eff.color, 0.16))
                .text_size(11.5)
                .font_weight(600)
                .text_color(byp ? MUTED : eff.color)
                .child(byp ? "muted" : eff.label)
            )
        )
        .child(
          div()
            .px(9)
            .py(7)
            .rounded(5)
            .bg(INPUT_BG)
            .text_size(13)
            .text_color(byp ? DIM : CYAN)
            .child(truncate(node.bash || "", 120))
        )
        .child(
          h_flex()
            .w_full()
            .gap(6)
            .when(node.node_type !== "start" && node.node_type !== "out", el =>
              el.child(
                div()
                  .id(`mx-insp-workbench-${node.id}`)
                  .flex_1()
                  .px(9)
                  .py(5.5)
                  .rounded(5)
                  .bg(alpha(CYAN, 0.14))
                  .border(1)
                  .border_color(alpha(CYAN, 0.55))
                  .text_size(12)
                  .font_weight(600)
                  .text_color(CYAN)
                  .cursor_pointer()
                  .on_mouse_down("left", (ev, cx) => {
                    h.openFloatingEditor(node, { tab: "bash", keepOthers: Boolean(ev?.modifiers?.shift) }, cx);
                  })
                  .child("✎ Edit run.sh · node.kdl")
              )
            )
            .child(
              div()
                .id(`mx-insp-help-${node.id}`)
                .px(9)
                .py(5.5)
                .rounded(5)
                .bg(INPUT_BG)
                .border(1)
                .border_color(BORDER)
                .text_size(12)
                .font_weight(600)
                .text_color(FG)
                .cursor_pointer()
                .on_mouse_down("left", (_ev, cx) => {
                  h.openFloatingEditor(node, { tab: "help" }, cx);
                })
                .child("? Help")
            )
        )
        .child(
          div()
            .text_size(12)
            .text_color(byp ? AMBER : node.unrouted ? MUTED : DIM)
            .child(
              byp
                ? "muted: this module is bypassed (stdin passes straight to stdout in live preview and generated bash)."
                : node.unrouted
                  ? "unrouted: live scratchpad — wire to Out to include in container stdout."
                  : node.pin_label
                    ? `pinned: using snapshot from your terminal block (${safeText(node.pin_label)}) so downstream nodes preview live without re-running.`
                    : `${eff.label}: ${eff.desc}`
            )
        )
    );

    // Sub-Grid Dive Controls (Nested visual graphs for if/else, for, while, fn(), block, script!)
    if (node.can_dive) {
      if (node.node_type === "if-cond") {
        const taken = node.taken_lane || null;
        items.push(
          v_flex()
            .w_full()
            .flex_none()
            .p(11)
            .rounded(9)
            .bg(CARD_BG)
            .border(1)
            .border_color(alpha(VIOLET, 0.55))
            .gap(7)
            .child(
              h_flex()
                .justify_between()
                .items_center()
                .child(div().text_size(12).font_weight(700).text_color(VIOLET).child("SUB-GRID BRANCHES"))
                .when(Boolean(taken), el =>
                  el.child(
                    div()
                      .text_size(11.5)
                      .font_weight(700)
                      .text_color(taken === "then" ? GREEN : AMBER)
                      .child(`● ${taken.toUpperCase()} active`)
                  )
                )
            )
            .child(
              h_flex()
                .w_full()
                .gap(7)
                .child(
                  div()
                    .id(`mx-insp-dive-then-${node.id}`)
                    .flex_1()
                    .px(10)
                    .py(7)
                    .rounded(6)
                    .bg(alpha(GREEN, taken === "then" ? 0.24 : 0.14))
                    .border(1)
                    .border_color(taken === "then" ? GREEN : alpha(GREEN, 0.55))
                    .text_size(12.5)
                    .font_weight(700)
                    .text_color(WHITE)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.diveSubGrid(node.id, "then", cx);
                    })
                    .child(taken === "then" ? "↘ ● THEN" : "↘ Dive THEN")
                )
                .child(
                  div()
                    .id(`mx-insp-dive-else-${node.id}`)
                    .flex_1()
                    .px(10)
                    .py(7)
                    .rounded(6)
                    .bg(alpha(AMBER, taken === "else" ? 0.24 : 0.14))
                    .border(1)
                    .border_color(taken === "else" ? AMBER : alpha(AMBER, 0.55))
                    .text_size(12.5)
                    .font_weight(700)
                    .text_color(WHITE)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.diveSubGrid(node.id, "else", cx);
                    })
                    .child(taken === "else" ? "↘ ● ELSE" : "↘ Dive ELSE")
                )
            )
        );
      } else {
        items.push(
          div()
            .id(`mx-insp-dive-${node.id}`)
            .w_full()
            .flex_none()
            .px(12)
            .py(8)
            .rounded(7)
            .bg(alpha(VIOLET, 0.2))
            .border(1)
            .border_color(VIOLET)
            .text_size(13)
            .font_weight(700)
            .text_color(WHITE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.diveSubGrid(node.id, null, cx);
            })
            .child(
              node.node_type === "for-each" || node.node_type === "while-lines"
                ? `↘ Dive Into Loop Sub-Grid${node.iter_count > 0 ? ` (${node.iter_count} items)` : ""}`
                : node.node_type === "func-def"
                  ? "↘ Dive Into Function Sub-Grid"
                  : "↘ Dive Into Sub-Grid"
            )
        );
      }
    }

    // Terminal Block Sub-Grid controls: PINNED/LIVE toggle, Scope Mode (subshell vs group), and cwd drift banner!
    if (node.node_type === "block") {
      const isPinned = node.source_mode === "pinned";
      const isGroup = node.scope_mode === "group";
      const cwdDiffers = Boolean(node.block_cwd && h.graph?.cwd && node.block_cwd !== h.graph.cwd);
      const subBox = v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(alpha(AMBER, 0.5))
        .gap(8)
        .child(div().text_size(12).font_weight(700).text_color(AMBER).child("SUB-GRID BLOCK OPTIONS"))
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .gap(6)
            .child(div().text_size(12.5).text_color(FG).child("Preview source"))
            .child(
              h_flex()
                .gap(5)
                .child(
                  div()
                    .id(`mx-blk-pin-${node.id}`)
                    .px(9)
                    .py(4)
                    .rounded(5)
                    .bg(isPinned ? alpha(AMBER, 0.25) : INPUT_BG)
                    .border(1)
                    .border_color(isPinned ? AMBER : BORDER)
                    .text_size(11.5)
                    .font_weight(600)
                    .text_color(isPinned ? AMBER : MUTED)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      if (node.has_spool) h.setNodeField(node.id, "source_mode", "pinned", cx);
                    })
                    .child("🔒 PINNED")
                )
                .child(
                  div()
                    .id(`mx-blk-live-${node.id}`)
                    .px(9)
                    .py(4)
                    .rounded(5)
                    .bg(!isPinned ? alpha(CYAN, 0.22) : INPUT_BG)
                    .border(1)
                    .border_color(!isPinned ? CYAN : BORDER)
                    .text_size(11.5)
                    .font_weight(600)
                    .text_color(!isPinned ? CYAN : MUTED)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.setNodeField(node.id, "source_mode", "live", cx);
                    })
                    .child("⚡ LIVE")
                )
            )
        )
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .gap(6)
            .child(div().text_size(12.5).text_color(FG).child("Bash scope"))
            .child(
              h_flex()
                .gap(5)
                .child(
                  div()
                    .id(`mx-blk-sub-${node.id}`)
                    .px(8)
                    .py(4)
                    .rounded(5)
                    .bg(!isGroup ? alpha(CYAN, 0.2) : INPUT_BG)
                    .border(1)
                    .border_color(!isGroup ? CYAN : BORDER)
                    .text_size(11.5)
                    .font_weight(600)
                    .text_color(!isGroup ? WHITE : MUTED)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.setNodeField(node.id, "scope_mode", "subshell", cx);
                    })
                    .child("Isolated ( )")
                )
                .child(
                  div()
                    .id(`mx-blk-grp-${node.id}`)
                    .px(8)
                    .py(4)
                    .rounded(5)
                    .bg(isGroup ? alpha(CYAN, 0.2) : INPUT_BG)
                    .border(1)
                    .border_color(isGroup ? CYAN : BORDER)
                    .text_size(11.5)
                    .font_weight(600)
                    .text_color(isGroup ? WHITE : MUTED)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.setNodeField(node.id, "scope_mode", "group", cx);
                    })
                    .child("Shared { }")
                )
            )
        );
      if (cwdDiffers) {
        subBox.child(
          h_flex()
            .justify_between()
            .items_center()
            .gap(6)
            .p(8)
            .rounded(6)
            .bg(alpha(AMBER, 0.12))
            .border(1)
            .border_color(alpha(AMBER, 0.5))
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(11.5)
                .text_color(AMBER)
                .child(`Ran in ${truncate(node.block_cwd, 26)}`)
            )
            .child(
              div()
                .id(`mx-blk-cd-${node.id}`)
                .flex_none()
                .px(8)
                .py(3.5)
                .rounded(4)
                .bg(node.wrap_cwd ? alpha(GREEN, 0.24) : INPUT_BG)
                .border(1)
                .border_color(node.wrap_cwd ? GREEN : AMBER)
                .text_size(11.5)
                .font_weight(600)
                .text_color(node.wrap_cwd ? GREEN : WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setNodeField(node.id, "wrap_cwd", !node.wrap_cwd, cx);
                })
                .child(node.wrap_cwd ? "cd Wrapped ✓" : "Promote cd")
            )
        );
      }
      items.push(subBox);
    }

    if (Array.isArray(node.missing_bins) && node.missing_bins.length > 0) {
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(10)
          .rounded(8)
          .bg(alpha(RED, 0.14))
          .border(1)
          .border_color(RED)
          .gap(4)
          .child(div().text_size(12).font_weight(700).text_color(RED).child(`MISSING DEPENDENC${node.missing_bins.length === 1 ? "Y" : "IES"}`))
          .child(
            div()
              .text_size(12)
              .text_color(WHITE)
              .child(`Required binary not found on PATH: ${node.missing_bins.join(", ")}`)
          )
      );
    }

    if (ctrls.length > 0) {
      const fieldValues = new Map(ctrls.map(c => [c.field, c.value]));
      const box = v_flex().w_full().flex_none().gap(9);
      for (let i = 0; i < ctrls.length; i++) {
        if (ctrls[i].visible_when && !evalVisibleWhen(ctrls[i].visible_when, fieldValues)) continue;
        box.child(this.renderControlEditor(node, ctrls[i], famCol));
      }
      items.push(box);
    }

    // Interactive `fzf` Mock-Selection Picker (keeps entire downstream pipeline live in preview!)
    if (node.node_type === "fzf" && scope?.in_head?.length > 0) {
      const choices = scope.in_head;
      const curPick = Math.min(node.mock_pick || 0, Math.max(0, choices.length - 1));
      const pickBox = v_flex()
        .w_full()
        .flex_none()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(alpha(VIOLET, 0.55))
        .gap(5)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(div().text_size(12).font_weight(700).text_color(VIOLET).child("MOCK PREVIEW PICK"))
            .child(div().text_size(11).text_color(DIM).child(`#${curPick + 1} of ${choices.length} · real fzf on ^R`))
        );
      for (let i = 0; i < Math.min(8, choices.length); i++) {
        const active = i === curPick;
        pickBox.child(
          h_flex()
            .id(`mx-fzf-pick-${node.id}-${i}`)
            .w_full()
            .px(8)
            .py(4)
            .rounded(5)
            .gap(6)
            .items_center()
            .bg(active ? alpha(VIOLET, 0.24) : INPUT_BG)
            .border(1)
            .border_color(active ? VIOLET : BORDER_SUBTLE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.setNodeField(node.id, "mock_pick", i, cx);
            })
            .child(div().flex_none().text_size(11).font_weight(700).text_color(active ? VIOLET : DIM).child(active ? "●" : `${i + 1}.`))
            .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(active ? WHITE : FG).child(safeText(choices[i])))
        );
      }
      items.push(pickBox);
    }

    // Declarative Beginner Quick-Recipes from `[[ui.recipe]]` (e.g. awk & jq presets!)
    if (Array.isArray(node.recipes) && node.recipes.length > 0) {
      const recRow = h_flex().w_full().gap(6).flex_wrap();
      for (let i = 0; i < node.recipes.length; i++) {
        const rc = node.recipes[i];
        recRow.child(
          div()
            .id(`mx-rcp-${node.id}-${i}`)
            .px(8)
            .py(4)
            .rounded(5)
            .bg(alpha(famCol, 0.14))
            .border(1)
            .border_color(alpha(famCol, 0.5))
            .text_size(11.5)
            .font_weight(600)
            .text_color(FG)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.setNodeFields(node.id, rc.fields, cx);
            })
            .child(safeText(rc.label))
        );
      }
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(10)
          .rounded(8)
          .bg(CARD_BG)
          .border(1)
          .border_color(BORDER_SUBTLE)
          .gap(6)
          .child(div().text_size(11.5).font_weight(700).text_color(MUTED).child("QUICK RECIPES"))
          .child(recRow)
      );
    }

    // Universal Extra Flags escape hatch + on-demand `<cmd> --help` clickable flag chips
    if (node.supports_extra_flags) {
      const edFlags = Boolean(
        h.textEdit &&
        h.textEdit.kind === "field" &&
        !h.textEdit.inline &&
        h.textEdit.nodeId === node.id &&
        h.textEdit.field === "extra_flags" &&
        h.textEdit.state
      );
      const flagsVal = String(node.extra_flags || "");
      const showHints = Boolean(h.showFlagHints && (!h.flagHints || h.flagHints.nodeType === node.node_type));
      const hints = h.flagHints?.nodeType === node.node_type ? (h.flagHints.items || []) : [];
      const flagsBox = v_flex()
        .w_full()
        .flex_none()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(flagsVal ? alpha(CYAN, 0.5) : BORDER_SUBTLE)
        .gap(6)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(div().text_size(12.5).font_weight(600).text_color(CYAN).child("Extra flags"))
            .child(
              div()
                .id(`mx-flag-help-${node.id}`)
                .px(7)
                .py(2)
                .rounded(4)
                .bg(showHints ? alpha(CYAN, 0.22) : INPUT_BG)
                .border(1)
                .border_color(showHints ? CYAN : BORDER)
                .text_size(11)
                .font_weight(600)
                .text_color(showHints ? WHITE : MUTED)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.toggleFlagHints(node, cx);
                })
                .child(showHints ? "--help ▲" : "--help ▾")
            )
        )
        .child(
          edFlags
            ? div()
                .id(`mx-ifld-${node.id}-extra_flags`)
                .w_full()
                .h(32)
                .px(9)
                .flex()
                .items_center()
                .rounded(5)
                .bg(INPUT_BG)
                .border(1.5)
                .border_color(CYAN)
                .cursor_text()
                .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                .child(Input.new(h.textEdit.state).w_full().h_full().text_size(13).text_color(WHITE))
            : div()
                .id(`mx-ifld-${node.id}-extra_flags`)
                .w_full()
                .px(9)
                .py(6)
                .rounded(5)
                .bg(INPUT_BG)
                .border(1)
                .border_color(BORDER)
                .text_size(12.5)
                .text_color(flagsVal ? WHITE : DIM)
                .cursor_text()
                .on_mouse_down("left", (_e, cx) => {
                  h.beginTextEdit({
                    kind: "field",
                    nodeId: node.id,
                    field: "extra_flags",
                    value: flagsVal,
                    placeholder: "e.g. -n -C 3 --color=never",
                    multiLine: false,
                    inline: false,
                  }, cx);
                })
                .child(flagsVal ? safeText(flagsVal) : "e.g. -n -C 3 --color=never")
        );

      if (showHints) {
        if (hints.length === 0) {
          flagsBox.child(
            div().text_size(11.5).text_color(DIM).child("Loading --help flags…")
          );
        } else {
          const chipWrap = v_flex().w_full().gap(4);
          const chipRow = h_flex().w_full().gap(5).flex_wrap();
          for (let i = 0; i < Math.min(10, hints.length); i++) {
            const fh = hints[i];
            chipRow.child(
              div()
                .id(`mx-fhint-${node.id}-${i}`)
                .px(7)
                .py(3)
                .rounded(4)
                .bg(INPUT_BG)
                .border(1)
                .border_color(alpha(CYAN, 0.45))
                .text_size(11.5)
                .font_weight(600)
                .text_color(CYAN)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.appendExtraFlag(node, fh.flag, cx);
                })
                .child(safeText(fh.flag))
            );
          }
          chipWrap.child(chipRow);
          for (let i = 0; i < Math.min(5, hints.length); i++) {
            const fh = hints[i];
            chipWrap.child(
              div()
                .w_full()
                .truncate()
                .text_size(11)
                .text_color(DIM)
                .child(safeText(`${fh.flag}: ${fh.desc}`))
            );
          }
          flagsBox.child(chipWrap);
        }
      }
      items.push(flagsBox);
    }

    const actions = h_flex().gap(7).w_full().flex_none();
    const isSoloed = Boolean(node.soloed);
    actions.child(
      div()
        .id("mx-insp-solo-btn")
        .flex_1()
        .px(9)
        .py(8)
        .rounded(6)
        .bg(isSoloed ? alpha(CYAN, 0.26) : CARD_BG)
        .border(1)
        .border_color(isSoloed ? CYAN : BORDER)
        .text_size(12.5)
        .font_weight(600)
        .text_color(isSoloed ? CYAN : FG)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.toggleNodeSolo(node.id, cx);
        })
        .child(isSoloed ? "◉ Soloed [s]" : "◉ Solo [s]")
    );
    if (node.node_type !== "probe") {
      actions.child(
        div()
          .id("mx-insp-byp-btn")
          .flex_1()
          .px(9)
          .py(8)
          .rounded(6)
          .bg(byp ? alpha(AMBER, 0.26) : CARD_BG)
          .border(1)
          .border_color(byp ? AMBER : BORDER)
          .text_size(12.5)
          .font_weight(600)
          .text_color(byp ? AMBER : FG)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.setNodesBypass([node.id], !byp, cx);
          })
          .child(byp ? "⏻ Unmute [m]" : "⏻ Mute [m]")
      );
    }
    if (node.can_split) {
      actions.child(
        div()
          .id("mx-insp-split-btn")
          .px(9)
          .py(8)
          .rounded(6)
          .bg(alpha(AMBER, 0.22))
          .border(1)
          .border_color(AMBER)
          .text_size(12.5)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
          })
          .child("Split ↘")
      );
    }
    actions.child(
      div()
        .id("mx-insp-del-btn")
        .px(9)
        .py(8)
        .rounded(6)
        .bg(alpha(RED, 0.18))
        .border(1)
        .border_color(alpha(RED, 0.7))
        .text_size(12.5)
        .font_weight(500)
        .text_color(WHITE)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.deleteSelection(cx);
        })
        .child("Del")
    );
    items.push(actions);

    if (Array.isArray(node.pre_cords) && node.pre_cords.length > 0) {
      const pcRow = h_flex().gap(6).flex_wrap();
      for (let i = 0; i < node.pre_cords.length; i++) {
        const v = node.pre_cords[i];
        pcRow.child(
          div()
            .id(`mx-insp-pc-${node.id}-${i}`)
            .px(9)
            .py(4)
            .rounded(5)
            .bg(alpha(AMBER, 0.16))
            .border(1)
            .border_color(alpha(AMBER, 0.6))
            .text_size(12)
            .font_weight(600)
            .text_color(AMBER)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.promotePreCord(node.id, v, cx);
            })
            .child(safeText(`+ ${v}`))
        );
      }
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(11)
          .rounded(9)
          .bg(CARD_BG)
          .border(1)
          .border_color(alpha(AMBER, 0.42))
          .gap(6)
          .child(div().text_size(11.5).font_weight(700).text_color(AMBER).child("PRE-CORDS (PROMOTE TO VAR NODE)"))
          .child(pcRow)
      );
    }

    if (node.node_type === "script" || node.node_type === "command" || node.node_type === "block") {
      items.push(this.renderSaveAsNodeBox([], node.id));
    }

    // Per-node Dry-Run / Executed Effect Receipt + Pre-Run Unified Diff!
    const nodeEffect = (h.graph?.effects || []).find(ef => ef.node_id === node.id);
    if (nodeEffect) {
      items.push(this.renderEffectReceiptCard(nodeEffect, false));
    }

    // Port guide
    const allPorts = [...(node.ports_in || []), ...(node.ports_out || [])];
    if (allPorts.length > 0) {
      const pbox = v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(6)
        .child(div().text_size(12).font_weight(700).text_color(MUTED).child("PORTS"));
      for (let i = 0; i < allPorts.length; i++) {
        const p = allPorts[i];
        pbox.child(
          h_flex()
            .items_center()
            .gap(7)
            .child(div().w(9).h(9).flex_none().rounded_full().bg(sigColor(p.kind)))
            .child(
              div()
                .flex_none()
                .text_size(12.5)
                .font_weight(600)
                .text_color(WHITE)
                .child(`${p.side === "in" ? "in" : "out"} · ${safeText(p.label)}`)
            )
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(12)
                .text_color(DIM)
                .child(safeText(p.help || p.kind))
            )
        );
      }
      items.push(pbox);
    }

    // Live Scopes (stdout + stderr + exit code + bytes + ms)
    if (scope) {
      const hasErr = Boolean(scope.stderr_head?.length) || (scope.exit_code != null && scope.exit_code !== 0);
      const statusCol = scope.pinned ? CYAN : node.effect === "changes" ? ORANGE : hasErr ? RED : GREEN;
      const metaBits = [];
      if (scope.exit_code != null) metaBits.push(`exit ${scope.exit_code}`);
      if (scope.out_bytes > 0) metaBits.push(formatBytes(scope.out_bytes));
      if (scope.duration_ms != null) metaBits.push(`${scope.duration_ms}ms`);
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(12)
          .rounded(9)
          .bg(CARD_BG)
          .border(1)
          .border_color(hasErr ? alpha(RED, 0.55) : BORDER_SUBTLE)
          .gap(7)
          .child(
            h_flex()
              .justify_between()
              .items_center()
              .child(div().text_size(12).font_weight(700).text_color(MUTED).child("LIVE SCOPE"))
              .child(div().text_size(12).font_weight(600).text_color(statusCol).child(safeText(metaBits.join(" · ") || scope.status_text || "")))
          )
          .when((scope.stderr_head || []).length > 0, el =>
            el.child(this.renderScopeBlock("stderr", scope.stderr_head || [], RED, 6, "stdin"))
          )
          .when(scope.out_lines > 0, el =>
            el.child(this.renderScopeBlock(`stdout (${scope.out_lines} lines)`, scope.out_head || [], GREEN, 10, "live"))
          )
          .when(scope.in_lines > 0 && node.node_type !== "probe", el =>
            el.child(this.renderScopeBlock(`stdin (${scope.in_lines} lines)`, scope.in_head || [], CYAN, 4, "stdin"))
          )
      );
    }

    return items;
  }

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
      const cur = Number(c.value ?? 5);
      const min = c.min ?? 1;
      const max = c.max ?? 999;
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
          const next = Math.max(min, Math.min(max, cur + (dy > 0 ? 1 : -1)));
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
                  h.setNodeField(node.id, c.field, Math.max(min, cur - 1), cx);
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
                  h.setNodeField(node.id, c.field, Math.min(max, cur + 1), cx);
                })
                .child("+")
            )
        );
    }

    if (c.widget === "select" && Array.isArray(c.options) && c.options.length > 0) {
      const cur = String(c.value ?? c.options[0]);
      const optRow = h_flex().w_full().gap(6).flex_wrap();
      for (let i = 0; i < c.options.length; i++) {
        const opt = String(c.options[i]);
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
            .child(safeText(opt))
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
    const displayVal = rawVal || "(click to type)";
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
  }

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
  }

  renderScopeBlock(title, lines, col, visibleRows = 10, scrollKey = "live") {
    const h = this.host;
    const isDiff = col === "diff";
    const titleCol = isDiff ? AMBER : col;
    const total = lines.length;
    const maxS = Math.max(0, total - visibleRows);
    const curS = clamp((scrollKey === "stdin" ? h.stdinScroll : h.liveOutScroll) || 0, 0, maxS);
    if (scrollKey === "stdin" && curS !== (h.stdinScroll || 0)) h.stdinScroll = curS;
    if (scrollKey !== "stdin" && curS !== (h.liveOutScroll || 0)) h.liveOutScroll = curS;

    const bumpScroll = (delta, cx) => {
      const next = clamp(curS + delta, 0, maxS);
      if (next !== curS) {
        if (scrollKey === "stdin") h.stdinScroll = next;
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
  }

  renderEffectReceiptCard(ef, clickable = true, index = null) {
    const h = this.host;
    const actCol = ef.executed
      ? GREEN
      : ef.action === "DELETE"
        ? RED
        : ef.action === "NET"
          ? VIOLET
          : ORANGE;
    const head = h_flex()
      .w_full()
      .justify_between()
      .items_center()
      .gap(6)
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(6)
          .child(
            div()
              .flex_none()
              .px(5)
              .py(1)
              .rounded(4)
              .bg(alpha(actCol, 0.22))
              .border(1)
              .border_color(alpha(actCol, 0.7))
              .text_size(10)
              .font_weight(700)
              .text_color(actCol)
              .child(safeText(ef.action || "EXEC"))
          )
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(12.5)
              .font_weight(700)
              .text_color(WHITE)
              .child(safeText(`${index != null ? `${index}. ` : ""}${ef.node_name}`))
          )
      )
      .child(
        div()
          .flex_none()
          .text_size(10.5)
          .font_weight(600)
          .text_color(ef.executed ? GREEN : AMBER)
          .child(ef.executed ? "executed ✓" : "dry-run")
      );

    const card = v_flex()
      .id(`mx-eff-${ef.node_id}-${index ?? "node"}`)
      .w_full()
      .flex_none()
      .p(9)
      .rounded(7)
      .bg(INPUT_BG)
      .border(1)
      .border_color(alpha(actCol, 0.5))
      .gap(5)
      .when(clickable, el =>
        el.cursor_pointer().on_mouse_down("left", (_e, cx) => {
          h.focusNodeById(ef.node_id, cx);
        })
      )
      .child(head)
      .child(
        div()
          .w_full()
          .text_size(12)
          .text_color(FG)
          .child(safeText(ef.summary || ef.target || ""))
      );

    const lines = ef.detail_lines || [];
    if (lines.length > 0) {
      const dbox = v_flex()
        .w_full()
        .p(7)
        .rounded(5)
        .bg("#060c09")
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(2);
      const showN = Math.min(10, lines.length);
      for (let i = 0; i < showN; i++) {
        const ln = lines[i];
        const lCol = ln.startsWith("+ ") ? GREEN : ln.startsWith("- ") ? RED : ln.startsWith("$ ") ? CYAN : MUTED;
        dbox.child(
          div()
            .w_full()
            .truncate()
            .text_size(11.5)
            .text_color(lCol)
            .child(safeText(ln))
        );
      }
      if (lines.length > showN) {
        dbox.child(
          div()
            .text_size(10.5)
            .text_color(DIM)
            .child(`… +${lines.length - showN} more lines`)
        );
      }
      card.child(dbox);
    }
    return card;
  }

  renderGraphOverview() {
    const h = this.host;
    const g = h.graph;
    const bash = g?.bash || "";
    const guard = g?.guard_rail;
    const probs = g?.problems || [];
    const nodes = g?.nodes || [];
    const wires = g?.wires || [];
    const scopes = g?.scopes || {};
    const lastRun = g?.last_run || null;

    const items = [];

    // Strict Bitwig Audio-Out rule for Inspector LIVE OUTPUT:
    //   1. If Solo (`s`) is active -> inspect Soloed node.
    //   2. If >= 1 `OUT` node exists on canvas -> ONLY show output routed into `OUT`
    //      (combining multiple `OUT` nodes top-to-bottom; NEVER leak unrouted nodes!).
    //   3. Otherwise (no `OUT` node) -> fall back to Tap or rightmost active node.
    const soloNode = g?.solo_node_id != null ? nodes.find(n => n.id === g.solo_node_id) : null;
    const outNodes = nodes
      .filter(n => n.node_type === "out")
      .sort((a, b) => (a.gy - b.gy) || (a.gx - b.gx) || (a.id - b.id));
    const hasOut = outNodes.length > 0;
    const anyOutWired = hasOut && outNodes.some(o => wires.some(w => w.to_node === o.id));

    let monitorNode = soloNode;
    let monScope = soloNode ? (scopes[soloNode.id] || scopes[String(soloNode.id)]) : null;

    if (!soloNode && hasOut) {
      monitorNode = outNodes[0];
      if (anyOutWired) {
        const combOut = [];
        const combErr = [];
        let totLines = 0;
        let totBytes = 0;
        let totMs = 0;
        let code = null;
        for (let i = 0; i < outNodes.length; i++) {
          const sc = scopes[outNodes[i].id] || scopes[String(outNodes[i].id)];
          if (!sc) continue;
          if (sc.out_head?.length) combOut.push(...sc.out_head);
          if (sc.stderr_head?.length) combErr.push(...sc.stderr_head);
          totLines += sc.out_lines || 0;
          totBytes += sc.out_bytes || 0;
          if (sc.duration_ms != null) totMs += sc.duration_ms;
          if (sc.exit_code != null) code = sc.exit_code;
        }
        monScope = {
          out_head: combOut.slice(0, 250),
          stderr_head: combErr.slice(0, 80),
          out_lines: totLines,
          out_bytes: totBytes,
          exit_code: code,
          duration_ms: totMs,
          status_text: totLines > 0 ? `stdout · ${totLines} ln` : "OUT wired (0 lines)",
        };
      } else {
        monScope = {
          out_head: [],
          stderr_head: [],
          out_lines: 0,
          out_bytes: 0,
          exit_code: null,
          duration_ms: null,
          status_text: "Nothing wired to OUT — connect a stream to emit container output.",
        };
      }
    } else if (!soloNode) {
      monitorNode = nodes.find(n => n.node_type === "probe" && (scopes[n.id] || scopes[String(n.id)]));
      if (!monitorNode) {
        let bestX = -Infinity;
        for (let i = 0; i < nodes.length; i++) {
          const n = nodes[i];
          const sc = scopes[n.id] || scopes[String(n.id)];
          if (sc && (sc.out_lines > 0 || (sc.stderr_head || []).length > 0 || sc.exit_code != null)) {
            if (n.gx >= bestX) {
              bestX = n.gx;
              monitorNode = n;
            }
          }
        }
      }
      monScope = monitorNode ? (scopes[monitorNode.id] || scopes[String(monitorNode.id)]) : null;
    }

    // Only show `RUN OUTPUT` while it matches the current graph's `data_rev`
    // (disconnecting `OUT` or editing any node immediately clears stale Run Output!)
    const curDataRev = g?.data_rev ?? g?.rev ?? 0;
    const runDataRev = lastRun ? (lastRun.data_rev || lastRun.rev || 0) : 0;
    const useRun = Boolean(lastRun && !soloNode && runDataRev >= curDataRev);
    const effects = g?.effects || [];
    const outTab = h.liveOutTab || "output";
    const hasDiff = Boolean(lastRun && (lastRun.diff_lines || []).length > 0);
    const showTabs = useRun || effects.length > 0;
    const activeErr = useRun
      ? lastRun.exit_code !== 0 || (lastRun.stderr_lines || []).length > 0
      : Boolean(monScope?.stderr_head?.length) || (monScope?.exit_code != null && monScope.exit_code !== 0);
    const outLines = useRun ? (lastRun.stdout_lines || []) : (monScope?.out_head || []);
    const errLines = useRun ? (lastRun.stderr_lines || []) : (monScope?.stderr_head || []);
    const totalOut = useRun ? (lastRun.total_stdout_lines || outLines.length) : (monScope?.out_lines || 0);
    const totalBytes = useRun ? (lastRun.total_bytes || 0) : (monScope?.out_bytes || 0);
    const exitCode = useRun ? lastRun.exit_code : monScope?.exit_code;
    const durMs = useRun ? lastRun.duration_ms : monScope?.duration_ms;

    const hasLiveOutput = Boolean(useRun || (monScope && (monScope.out_lines > 0 || (monScope.stderr_head || []).length > 0)));
    const liveCard = v_flex()
      .w_full()
      .flex_none()
      .p(12)
      .rounded(9)
      .bg(CARD_BG)
      .border(1)
      .border_color(activeErr ? alpha(RED, 0.55) : hasLiveOutput ? alpha(CYAN, 0.45) : BORDER_SUBTLE)
      .gap(7)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .gap(5)
          .child(
            h_flex()
              .flex_1()
              .min_w(0)
              .overflow_hidden()
              .items_center()
              .gap(6)
              .child(div().w(8).h(8).flex_none().rounded_full().bg(activeErr ? RED : hasLiveOutput ? GREEN : DIM))
              .child(div().flex_none().text_size(12.5).font_weight(700).text_color(CYAN).child(useRun ? "RUN OUTPUT" : "LIVE OUTPUT"))
              .when(!useRun && Boolean(monitorNode), el =>
                el.child(div().flex_1().min_w(0).truncate().text_size(11.5).text_color(MUTED).child(`(${safeText(monitorNode.name)})`))
              )
          )
          .child(
            h_flex()
              .flex_none()
              .items_center()
              .gap(5)
              .child(
                div()
                  .id("mx-insp-run-here")
                  .px(7)
                  .py(3)
                  .rounded(4)
                  .bg(alpha(h.runHereConfirm ? ORANGE : GREEN, 0.2))
                  .border(1)
                  .border_color(h.runHereConfirm ? ORANGE : GREEN)
                  .text_size(11.5)
                  .font_weight(600)
                  .text_color(WHITE)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.runInMatrix(cx);
                  })
                  .child(h.runHereConfirm ? "Confirm" : "▶ Run")
              )
              .child(
                div()
                  .id("mx-insp-drop-scope")
                  .px(7)
                  .py(3)
                  .rounded(4)
                  .bg(alpha(CYAN, 0.16))
                  .border(1)
                  .border_color(alpha(CYAN, 0.5))
                  .text_size(11.5)
                  .font_weight(600)
                  .text_color(CYAN)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.dropScopeQuick(cx);
                  })
                  .child("+ Tap")
              )
          )
      );

    if (soloNode) {
      liveCard.child(
        h_flex()
          .justify_between()
          .items_center()
          .gap(6)
          .px(8)
          .py(5)
          .rounded(5)
          .bg(alpha(CYAN, 0.14))
          .border(1)
          .border_color(alpha(CYAN, 0.55))
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(11.5)
              .font_weight(600)
              .text_color(CYAN)
              .child(safeText(`◉ SOLO: ${soloNode.name} (downstream paused)`))
          )
          .child(
            div()
              .id("mx-insp-clear-solo")
              .flex_none()
              .px(7)
              .py(2)
              .rounded(4)
              .bg(INPUT_BG)
              .border(1)
              .border_color(CYAN)
              .text_size(11)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.toggleNodeSolo(null, cx);
              })
              .child("Clear [s]")
          )
      );
    }

    if (showTabs) {
      liveCard.child(
        h_flex()
          .justify_between()
          .items_center()
          .gap(6)
          .child(
            h_flex()
              .items_center()
              .gap(6)
              .child(
                div()
                  .id("mx-out-tab-out")
                  .px(8)
                  .py(3)
                  .rounded(4)
                  .bg(outTab === "output" ? alpha(CYAN, 0.2) : INPUT_BG)
                  .border(1)
                  .border_color(outTab === "output" ? CYAN : BORDER_SUBTLE)
                  .text_size(11.5)
                  .font_weight(600)
                  .text_color(outTab === "output" ? WHITE : MUTED)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.liveOutTab = "output";
                    h.liveOutScroll = 0;
                    cx.notify();
                  })
                  .child("Output")
              )
              .when(useRun && hasDiff, el =>
                el.child(
                  div()
                    .id("mx-out-tab-diff")
                    .px(8)
                    .py(3)
                    .rounded(4)
                    .bg(outTab === "diff" ? alpha(AMBER, 0.22) : INPUT_BG)
                    .border(1)
                    .border_color(outTab === "diff" ? AMBER : BORDER_SUBTLE)
                    .text_size(11.5)
                    .font_weight(600)
                    .text_color(outTab === "diff" ? WHITE : AMBER)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.liveOutTab = "diff";
                      h.liveOutScroll = 0;
                      cx.notify();
                    })
                    .child(`Diff +${lastRun.diff_added} -${lastRun.diff_removed}`)
                )
              )
              .when(effects.length > 0, el =>
                el.child(
                  div()
                    .id("mx-out-tab-effects")
                    .px(8)
                    .py(3)
                    .rounded(4)
                    .bg(outTab === "effects" ? alpha(ORANGE, 0.26) : INPUT_BG)
                    .border(1)
                    .border_color(outTab === "effects" ? ORANGE : alpha(ORANGE, 0.5))
                    .text_size(11.5)
                    .font_weight(700)
                    .text_color(outTab === "effects" ? WHITE : ORANGE)
                    .cursor_pointer()
                    .on_mouse_down("left", (_e, cx) => {
                      h.liveOutTab = "effects";
                      h.liveOutScroll = 0;
                      cx.notify();
                    })
                    .child(`Effects ${effects.length}`)
                )
              )
          )
          .when(useRun, el =>
            el.child(
              div()
                .text_size(11.5)
                .text_color(activeErr ? RED : GREEN)
                .child(`exit ${exitCode} · ${durMs}ms · ${formatBytes(totalBytes)}`)
            )
          )
      );
    }

    if (outTab === "effects" && effects.length > 0) {
      const ledger = v_flex().w_full().gap(8);
      for (let i = 0; i < effects.length; i++) {
        ledger.child(this.renderEffectReceiptCard(effects[i], true, i + 1));
      }
      liveCard.child(ledger);
    } else if (useRun && outTab === "diff" && hasDiff) {
      liveCard.child(
        this.renderScopeBlock(
          `vs previous run (+${lastRun.diff_added} -${lastRun.diff_removed})`,
          lastRun.diff_lines || [],
          "diff",
          11,
          "live"
        )
      );
    } else {
      if (errLines.length > 0) {
        liveCard.child(this.renderScopeBlock("stderr", errLines, RED, 5, "stdin"));
      }
      if (outLines.length > 0) {
        const hdr = `${totalOut} lines · ${formatBytes(totalBytes)}${exitCode != null ? ` · exit ${exitCode}` : ""}${durMs != null ? ` · ${durMs}ms` : ""}`;
        liveCard.child(this.renderScopeBlock(hdr, outLines, GREEN, 11, "live"));
      } else if (errLines.length === 0) {
        liveCard.child(
          div()
            .px(9)
            .py(8)
            .rounded(5)
            .bg(INPUT_BG)
            .text_size(12.5)
            .text_color(DIM)
            .child(
              useRun
                ? `Completed with empty stdout (exit ${exitCode}, ${durMs}ms).`
                : monScope
                  ? safeText(monScope.status_text || "No stdout yet — click ▶ Run [^R].")
                  : "Click ▶ Run [^R] to run inside Matrix, or drop a Tap node."
            )
        );
      }
    }

    items.push(liveCard);

    items.push(
      v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(7)
        .child(div().text_size(12).font_weight(700).text_color(MUTED).child("GENERATED BASH"))
        .child(
          div()
            .p(9)
            .rounded(6)
            .bg(INPUT_BG)
            .border(1)
            .border_color(BORDER_SUBTLE)
            .text_size(13)
            .text_color(bash ? CYAN : DIM)
            .child(bash ? truncate(bash, 300) : "(double-click canvas or press 'a' to paste bash)")
        )
    );

    if (guard && (guard.mutating_nodes || []).length > 0) {
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(12)
          .rounded(9)
          .bg(alpha(ORANGE, 0.14))
          .border(1)
          .border_color(ORANGE)
          .gap(5)
          .child(div().text_size(13).font_weight(700).text_color(ORANGE).child("Writes disk — preview paused"))
          .child(div().text_size(12.5).text_color(FG).child(`Mutating: ${safeText(guard.mutating_nodes.join(", "))}`))
      );
    }

    if (probs.length > 0) {
      const pbox = v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(alpha(RED, 0.14))
        .border(1)
        .border_color(RED)
        .gap(5)
        .child(div().text_size(13).font_weight(700).text_color(RED).child(`Diagnostics (${probs.length})`));
      for (let i = 0; i < Math.min(4, probs.length); i++) {
        const pr = probs[i];
        const canJump = pr.node_id != null;
        pbox.child(
          h_flex()
            .id(`mx-diag-${i}`)
            .w_full()
            .px(6)
            .py(3)
            .rounded(4)
            .items_center()
            .justify_between()
            .gap(6)
            .bg(canJump ? alpha(RED, 0.14) : "#00000000")
            .when(canJump, el =>
              el.cursor_pointer().on_mouse_down("left", (_e, cx) => {
                h.jumpToNodeError(pr, cx);
              })
            )
            .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(FG).child(truncate(pr.message, 84)))
            .when(canJump, el =>
              el.child(div().flex_none().text_size(10.5).font_weight(700).text_color(AMBER).child("Jump ✎"))
            )
        );
      }
      items.push(pbox);
    }

    items.push(
      v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(5)
        .child(div().text_size(12).font_weight(700).text_color(MUTED).child("BITWIG ERGONOMICS"))
        .child(div().text_size(12).text_color(FG).child("• Double-click canvas / drop wire = Quick-Add"))
        .child(div().text_size(12).text_color(FG).child("• Drop module onto wire = auto-splice in"))
        .child(div().text_size(12).text_color(FG).child("• Right-drag wires = knife cutter ✂"))
        .child(div().text_size(12).text_color(FG).child("• Select group + m = mute · Ctrl+D = dup"))
        .child(div().text_size(12).text_color(FG).child("• Wheel / Alt+Wheel / Ctrl+Wheel = pan & zoom"))
    );

    return items;
  }

  renderConfigTab(selectedNode) {
    const h = this.host;
    const g = h.graph;
    const isNewDraft = Boolean(h.newKdlDraft || h.textEdit?.nodeType === "__new__");
    let target = selectedNode;
    if (isNewDraft) {
      target = {
        node_type: "__new__",
        name: "New Custom Node",
        is_user_node: true,
        can_delete: false,
        has_factory_default: false,
        is_factory_override: false,
        kdl_source: h.textEdit?.value || g?.starter_kdl || "",
      };
    } else if (!target) {
      const cats = g?.palette || [];
      for (let i = 0; i < cats.length; i++) {
        const hit = (cats[i].nodes || [])[0];
        if (hit) {
          target = {
            node_type: hit.node_type,
            name: hit.name,
            is_user_node: hit.is_user_node,
            can_delete: hit.can_delete,
            has_factory_default: hit.has_factory_default,
            is_factory_override: hit.is_factory_override,
            kdl_source: hit.kdl_source || hit.toml_source,
          };
          break;
        }
      }
    }
    if (!target) {
      return [div().w_full().flex_none().text_size(12).text_color(DIM).child("Select any node on the canvas to view or edit its .kdl UI & bash config.")];
    }

    const editing = Boolean(h.textEdit && h.textEdit.kind === "toml" && h.textEdit.nodeType === target.node_type && h.textEdit.state);
    const raw = target.kdl_source || target.toml_source || "";
    const lines = raw.split("\n");
    const VISIBLE_LINES = 18;
    const maxScroll = Math.max(0, lines.length - VISIBLE_LINES);
    const curScroll = Math.max(0, Math.min(maxScroll, h.tomlScrollLine || 0));

    const badgeText = isNewDraft
      ? "new (.kdl)"
      : target.can_delete
        ? "custom (.kdl)"
        : target.is_factory_override
          ? "factory (edited)"
          : target.has_factory_default
            ? "factory (.kdl)"
            : "custom (.kdl)";
    const badgeCol = isNewDraft || target.can_delete
      ? PINK
      : target.is_factory_override
        ? AMBER
        : target.has_factory_default
          ? CYAN
          : PINK;

    let codeBox;
    if (editing) {
      codeBox = div()
        .id("mx-toml-editor")
        .w_full()
        .h(340)
        .p(4)
        .rounded(7)
        .bg(INPUT_BG)
        .border(1.5)
        .border_color(CYAN)
        .overflow_hidden()
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .child(Editor.new(h.textEdit.state).size_full().text_size(12.5));
    } else {
      codeBox = v_flex()
        .id("mx-toml-editor")
        .w_full()
        .h(340)
        .p(9)
        .gap(1)
        .rounded(7)
        .bg(INPUT_BG)
        .border(1.5)
        .border_color(BORDER)
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down("left", (_e, cx) => {
          h.beginTextEdit({
            kind: "toml",
            nodeType: target.node_type,
            value: raw,
            multiLine: true,
          }, cx);
        })
        .on_scroll_wheel((ev, cx) => {
          const dy = Number(ev?.delta?.y ?? 0);
          if (dy === 0 || maxScroll <= 0) return;
          const step = dy < 0 ? 2 : -2;
          const next = Math.max(0, Math.min(maxScroll, curScroll + step));
          if (next !== curScroll) {
            cx.stop_propagation();
            h.tomlScrollLine = next;
            cx.notify();
          }
        });

      const endLine = Math.min(lines.length, curScroll + VISIBLE_LINES);
      for (let li = curScroll; li < endLine; li++) {
        codeBox.child(
          h_flex()
            .w_full()
            .h(18)
            .gap(8)
            .items_center()
            .child(
              div()
                .w(24)
                .flex_none()
                .text_size(11.5)
                .text_color(DIM)
                .child(String(li + 1).padStart(2, " "))
            )
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(12.5)
                .text_color(MUTED)
                .child(safeText(lines[li] || " "))
            )
        );
      }
    }

    const pathHint = isNewDraft
      ? "Saves to ~/.config/matrix/nodes/<id>.kdl and adds to Yours"
      : target.can_delete || target.is_factory_override
        ? `~/.config/matrix/nodes/${target.node_type}.kdl`
        : `built-in .kdl · edits save override to ~/.config/matrix/nodes/${target.node_type}.kdl`;

    const probs = (g?.problems || []).filter(p => p.severity === "error");

    const items = [
      h_flex()
        .w_full()
        .flex_none()
        .justify_between()
        .items_center()
        .gap(6)
        .child(
          div()
            .flex_1()
            .min_w(0)
            .truncate()
            .text_size(14.5)
            .font_weight(700)
            .text_color(WHITE)
            .child(safeText(isNewDraft ? "KDL UI Maker — New Node" : `${target.name} (${target.node_type}.kdl)`))
        )
        .child(
          h_flex()
            .flex_none()
            .items_center()
            .gap(5)
            .when(!isNewDraft, el =>
              el.child(
                div()
                  .id("mx-kdl-new-btn")
                  .px(7)
                  .py(2.5)
                  .rounded(4)
                  .bg(alpha(PINK, 0.16))
                  .border(1)
                  .border_color(alpha(PINK, 0.65))
                  .text_size(11)
                  .font_weight(700)
                  .text_color(PINK)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.openNewKdlMaker(cx);
                  })
                  .child("+ New")
              )
            )
            .child(
              div()
                .flex_none()
                .px(7)
                .py(2.5)
                .rounded(4)
                .bg(alpha(badgeCol, 0.18))
                .text_size(11)
                .font_weight(600)
                .text_color(badgeCol)
                .child(badgeText)
            )
        ),
      h_flex()
        .w_full()
        .flex_none()
        .justify_between()
        .items_center()
        .gap(6)
        .child(
          div()
            .flex_1()
            .min_w(0)
            .truncate()
            .text_size(11.5)
            .text_color(DIM)
            .child(safeText(pathHint))
        )
        .when(editing, el =>
          el.child(
            div()
              .flex_none()
              .px(6)
              .py(1.5)
              .rounded(4)
              .bg(alpha(CYAN, 0.16))
              .text_size(11)
              .font_weight(600)
              .text_color(CYAN)
              .child("EDITING · ^S save · Esc")
          )
        ),
      codeBox.flex_none(),
    ];

    if (probs.length > 0) {
      items.push(
        v_flex()
          .w_full()
          .flex_none()
          .p(9)
          .rounded(7)
          .bg(alpha(RED, 0.16))
          .border(1)
          .border_color(RED)
          .gap(3)
          .child(div().text_size(11.5).font_weight(700).text_color(RED).child("KDL / BASH DIAGNOSTIC"))
          .child(div().text_size(12).text_color(WHITE).child(safeText(probs[0].message)))
      );
    }

    if (!editing) {
      items.push(
        div()
          .w_full()
          .flex_none()
          .text_size(11.5)
          .text_color(DIM)
          .child("Click inside the .kdl box to edit UI layout & bash directly (^S save · Esc cancel).")
      );
    }

    items.push(
      h_flex()
        .gap(8)
        .w_full()
        .flex_none()
        .child(
          div()
            .id("mx-toml-save-btn")
            .flex_1()
            .px(11)
            .py(8)
            .rounded(6)
            .bg(alpha(editing ? GREEN : CYAN, 0.22))
            .border(1)
            .border_color(editing ? GREEN : CYAN)
            .text_size(13)
            .font_weight(600)
            .text_color(WHITE)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.commitTomlSave(target.node_type, raw, cx);
            })
            .child("Validate & Save (.kdl)")
        )
        .when(isNewDraft, el =>
          el.child(
            div()
              .id("mx-kdl-cancel-new")
              .px(11)
              .py(8)
              .rounded(6)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER)
              .text_size(13)
              .text_color(MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.newKdlDraft = false;
                h.cancelActiveTextEdit(cx);
              })
              .child("Cancel")
          )
        )
        .when(!isNewDraft && Boolean(target.is_factory_override), el =>
          el.child(
            div()
              .id("mx-toml-reset-btn")
              .px(11)
              .py(8)
              .rounded(6)
              .bg(alpha(AMBER, 0.22))
              .border(1)
              .border_color(AMBER)
              .text_size(13)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.resetFactoryNode(target.node_type, cx);
              })
              .child("↺ Factory Reset")
          )
        )
        .when(!isNewDraft && Boolean(target.can_delete), el =>
          el.child(
            div()
              .id("mx-toml-del-btn")
              .px(11)
              .py(8)
              .rounded(6)
              .bg(alpha(RED, 0.2))
              .border(1)
              .border_color(RED)
              .text_size(13)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.openDeleteModal(target.node_type, target.name, cx);
              })
              .child("Delete node")
          )
        )
    );

    if (!isNewDraft && target.has_factory_default) {
      items.push(
        div()
          .id("mx-toml-dup-btn")
          .w_full()
          .flex_none()
          .px(11)
          .py(7)
          .rounded(6)
          .bg(CARD_BG)
          .border(1)
          .border_color(BORDER)
          .text_size(12.5)
          .font_weight(500)
          .text_color(MUTED)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.dispatchCmd({ op: "duplicate_factory_node", node_type: target.node_type }, cx);
          })
          .child("Fork as separate custom .kdl node in Yours…")
      );
    }

    items.push(
      v_flex()
        .w_full()
        .flex_none()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(4)
        .child(div().text_size(11).font_weight(700).text_color(CYAN).child("KDL LAYOUT WIDGETS"))
        .child(div().text_size(11).text_color(MUTED).child("Containers: row { ... } · column { ... }"))
        .child(div().text_size(11).text_color(MUTED).child("Inputs: text-input · glob-input · file-input · code-input"))
        .child(div().text_size(11).text_color(MUTED).child("Controls: toggle (width=\"half\") · stepper · select"))
        .child(div().text_size(11).text_color(MUTED).child("Display: preview lines=1 · tap · label \"...\" · divider"))
    );

    return items;
  }
}
