// Context-aware Inspector panel:
//   - Empty canvas clicked -> Patch Overview (OUT output, generated Bash, global effects, IN.cwd)
//   - 1 node selected      -> Node Controls, Extra Flags, isolated stage output, Gate/Mute/Edit
//   - 2+ nodes selected    -> Multi-select mini-chips, batch Mute/Delete, Collapse & boundary output
//   - Wire selected        -> Patch cord inspector & disconnect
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
    const selNodes = (g?.nodes || []).filter(n => h.sel.nodeIds.includes(n.id));
    const selWires = (g?.wires || []).filter(w => h.sel.wireIds.includes(w.id));

    let modeLabel = "Patch Overview";
    let modeCol = CYAN;
    let items;
    if (selWires.length > 0 && selNodes.length === 0) {
      modeLabel = selWires.length === 1 ? "Patch Cord" : `${selWires.length} Wires`;
      modeCol = AMBER;
      items = this.renderWireInspector(selWires);
    } else if (selNodes.length > 1) {
      modeLabel = `${selNodes.length} Nodes Selected`;
      modeCol = VIOLET;
      items = this.renderMultiSelection(selNodes, selWires);
    } else if (selNodes.length === 1) {
      modeLabel = selNodes[0].name || selNodes[0].node_type;
      modeCol = familyColor(selNodes[0].family);
      items = this.renderNodeInspector(selNodes[0]);
    } else {
      items = this.renderGraphOverview();
    }

    const headerBar = h_flex()
      .w_full()
      .h(40)
      .flex_none()
      .px(12)
      .gap(8)
      .items_center()
      .justify_between()
      .bg("#0b130f")
      .border_b(1)
      .border_color(BORDER)
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(7)
          .child(div().w(7).h(7).flex_none().rounded_full().bg(modeCol))
          .child(div().flex_none().text_size(11.5).font_weight(700).text_color(MUTED).child("INSPECTOR"))
          .child(div().flex_none().text_size(11.5).text_color(DIM).child("·"))
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_weight(600).text_color(WHITE).child(safeText(modeLabel)))
      )
      .when(selNodes.length > 0 || selWires.length > 0, el =>
        el.child(
          div()
            .id("mx-insp-back-patch")
            .flex_none()
            .px(7)
            .py(2.5)
            .rounded(4)
            .bg(INPUT_BG)
            .border(1)
            .border_color(BORDER_SUBTLE)
            .text_size(11)
            .font_weight(600)
            .text_color(MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.sel = { nodeIds: [], wireIds: [] };
              h.notifyAll(cx);
            })
            .child("Patch")
        )
      );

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
      .child(headerBar)
      .child(body);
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
    const mutableNodes = selNodes.filter(n => n.node_type !== "tap");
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
      if (!hasOutInside.has(n.id) && n.node_type !== "in") leafNode = n;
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
    const dbgBanner = this.renderDebugBanner();
    if (dbgBanner) items.push(dbgBanner);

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
            .when(node.node_type !== "in" && node.node_type !== "out" && node.node_type !== "container", el =>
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

    // Per-node Diagnostics card (full error/warning messages & help live cleanly in the Inspector!)
    const nodeDiags = (h.graph?.problems || []).filter(p => p.node_id === node.id);
    if (nodeDiags.length > 0) {
      const anyErr = nodeDiags.some(d => d.severity === "error");
      const diagCol = anyErr ? RED : AMBER;
      const diagBox = v_flex()
        .w_full()
        .flex_none()
        .p(11)
        .rounded(9)
        .bg(alpha(diagCol, 0.12))
        .border(1)
        .border_color(alpha(diagCol, 0.72))
        .gap(6)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(
              div()
                .text_size(11.5)
                .font_weight(700)
                .text_color(diagCol)
                .child(anyErr ? `ERRORS & WARNINGS (${nodeDiags.length})` : `WARNINGS (${nodeDiags.length})`)
            )
            .when(node.node_type !== "in" && node.node_type !== "out" && node.node_type !== "container", el =>
              el.child(
                div()
                  .id(`mx-insp-diag-edit-${node.id}`)
                  .px(7)
                  .py(2)
                  .rounded(4)
                  .bg(INPUT_BG)
                  .border(1)
                  .border_color(alpha(diagCol, 0.55))
                  .text_size(10.5)
                  .font_weight(600)
                  .text_color(WHITE)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.openFloatingEditor(node, { tab: "bash" }, cx);
                  })
                  .child("✎ Edit")
              )
            )
        );
      for (let i = 0; i < nodeDiags.length; i++) {
        const d = nodeDiags[i];
        const col = d.severity === "error" ? RED : AMBER;
        diagBox.child(
          v_flex()
            .w_full()
            .p(7)
            .rounded(5)
            .bg(alpha(INPUT_BG, 0.85))
            .border(1)
            .border_color(alpha(col, 0.35))
            .gap(2.5)
            .child(div().text_size(12).font_weight(500).text_color(WHITE).child(safeText(d.message)))
            .when(Boolean(d.help), el =>
              el.child(div().text_size(11).text_color(MUTED).child(safeText(d.help)))
            )
        );
      }
      items.push(diagBox);
    }

    // 1-click Read-Rule Conflict Switcher (`[cat] [bat] [script]` preserving args & wires!)
    const altMatches = Array.isArray(node.alt_matches) ? node.alt_matches : [];
    if (altMatches.length >= 2) {
      const choices = [...altMatches];
      if (!choices.includes("script")) choices.push("script");
      const pillRow = h_flex().w_full().gap(6).flex_wrap();
      for (let i = 0; i < choices.length; i++) {
        const cid = choices[i];
        const active = cid === node.node_type;
        pillRow.child(
          div()
            .id(`mx-swap-match-${node.id}-${cid}`)
            .px(9)
            .py(4)
            .rounded(5)
            .bg(active ? alpha(CYAN, 0.24) : INPUT_BG)
            .border(1)
            .border_color(active ? CYAN : BORDER)
            .text_size(12)
            .font_weight(active ? 700 : 500)
            .text_color(active ? WHITE : FG)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              if (!active) h.swapMatchedNode(node.id, cid, cx);
            })
            .child(cid === "script" ? "script (raw)" : safeText(cid))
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
          .border_color(alpha(AMBER, 0.55))
          .gap(6)
          .child(
            div()
              .text_size(11.5)
              .font_weight(700)
              .text_color(AMBER)
              .child(`MATCHED ${altMatches.length} NODES · SWAP IN PLACE`)
          )
          .child(pillRow)
      );
    }

    // Editable `IN` Working Directory (`cwd`) inside Inspector (with path suggestions, Files drop & Reset!)
    if (node.node_type === "in") {
      const curCwd = h.graph?.cwd || "";
      const origCwd = h.graph?.orig_cwd || curCwd;
      const cwdChanged = Boolean(origCwd && curCwd && curCwd !== origCwd);
      const editingCwd =
        h.textEdit &&
        h.textEdit.kind === "session_cwd" &&
        !h.textEdit.inline &&
        Boolean(h.textEdit.state);
      const sugs = editingCwd && Array.isArray(h.pathSuggestions) ? h.pathSuggestions : [];
      const cwdBox = v_flex()
        .w_full()
        .flex_none()
        .p(11)
        .rounded(9)
        .bg(CARD_BG)
        .border(1)
        .border_color(cwdChanged ? alpha(CYAN, 0.72) : alpha(GREEN, 0.45))
        .gap(7)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .gap(6)
            .child(div().text_size(11.5).font_weight(700).text_color(cwdChanged ? CYAN : GREEN).child("WORKING DIRECTORY (IN.cwd)"))
            .when(cwdChanged, el =>
              el.child(
                div()
                  .id("mx-in-cwd-reset")
                  .px(7)
                  .py(2)
                  .rounded(4)
                  .bg(alpha(AMBER, 0.16))
                  .border(1)
                  .border_color(alpha(AMBER, 0.6))
                  .text_size(10.5)
                  .font_weight(600)
                  .text_color(AMBER)
                  .cursor_pointer()
                  .on_mouse_down("left", (_e, cx) => {
                    h.setSessionCwd("", cx);
                  })
                  .child("↺ Reset")
              )
            )
        )
        .child(
          editingCwd
            ? div()
                .id("mx-insp-in-cwd-input")
                .w_full()
                .h(34)
                .px(10)
                .flex()
                .items_center()
                .rounded(6)
                .bg(INPUT_BG)
                .border(1.5)
                .border_color(CYAN)
                .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
                .child(Input.new(h.textEdit.state).w_full().h_full().text_size(13).text_color(WHITE))
            : div()
                .id("mx-insp-in-cwd-btn")
                .w_full()
                .px(10)
                .py(7)
                .rounded(6)
                .bg(INPUT_BG)
                .border(1)
                .border_color(BORDER)
                .text_size(12.5)
                .text_color(cwdChanged ? CYAN : FG)
                .truncate()
                .cursor_text()
                .on_mouse_down("left", (_e, cx) => {
                  h.beginInCwdEdit(node, false, cx);
                })
                .child(safeText(curCwd || "~"))
        )
        .child(
          div()
            .text_size(11)
            .text_color(DIM)
            .child(
              cwdChanged
                ? "Changed from terminal cwd — Bash wraps cleanly in `(cd ... && ...)`."
                : "Matches terminal cwd (zero extra Bash). Click to edit or drop a folder from Files."
            )
        );
      if (sugs.length > 0) {
        const sugList = v_flex().w_full().gap(3);
        for (let i = 0; i < Math.min(6, sugs.length); i++) {
          const sg = sugs[i];
          if (!sg?.path) continue;
          sugList.child(
            div()
              .id(`mx-in-cwd-sug-${i}`)
              .w_full()
              .px(8)
              .py(4)
              .rounded(4)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER_SUBTLE)
              .text_size(11.5)
              .text_color(sg.is_dir ? CYAN : FG)
              .truncate()
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                cx.stop_propagation();
                h.pickPathSuggestion(sg, cx);
              })
              .child(safeText(sg.path))
          );
        }
        cwdBox.child(sugList);
      }
      items.push(cwdBox);
    }

    // Sub-Grid Dive Controls (Nested visual graphs for block & script nodes)
    if (node.can_dive) {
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
          .child("↘ Dive Into Sub-Grid")
      );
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

    if (ctrls.length > 0) {
      const fieldValues = new Map(ctrls.map(c => [c.field, c.value]));
      const box = v_flex().w_full().flex_none().gap(9);
      for (let i = 0; i < ctrls.length; i++) {
        if (ctrls[i].visible_when && !evalVisibleWhen(ctrls[i].visible_when, fieldValues)) continue;
        box.child(this.renderControlEditor(node, ctrls[i], famCol));
      }
      items.push(box);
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

    if (node.locked || node.node_type === "container") {
      items.push(
        div()
          .w_full()
          .flex_none()
          .px(10)
          .py(8)
          .rounded(7)
          .bg(alpha(CYAN, 0.08))
          .border(1)
          .border_color(alpha(CYAN, 0.35))
          .text_size(12)
          .text_color(MUTED)
          .child("Locked container source · output wire can be freely spliced, re-routed, or branched.")
      );
    } else {
      const actions = h_flex().gap(7).w_full().flex_none();
      const isGatedHere = Boolean(node.gated);
      if (node.node_type !== "in") {
        actions.child(
          div()
            .id("mx-insp-solo-btn")
            .flex_1()
            .px(9)
            .py(8)
            .rounded(6)
            .bg(isGatedHere ? alpha(CYAN, 0.26) : CARD_BG)
            .border(1)
            .border_color(isGatedHere ? CYAN : BORDER)
            .text_size(12.5)
            .font_weight(600)
            .text_color(isGatedHere ? CYAN : FG)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.toggleNodeGate(node.id, cx);
            })
            .child(isGatedHere ? "⇥ Gated here" : "⇥ Gate")
        );
      }
      if (node.node_type !== "tap" && node.node_type !== "in" && node.node_type !== "out") {
        const hasBp = Boolean(node.breakpoint);
        actions.child(
          div()
            .id("mx-insp-bp-btn")
            .flex_1()
            .px(9)
            .py(8)
            .rounded(6)
            .bg(hasBp ? alpha(RED, 0.24) : CARD_BG)
            .border(1)
            .border_color(hasBp ? RED : BORDER)
            .text_size(12.5)
            .font_weight(600)
            .text_color(hasBp ? RED : FG)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.toggleBreakpoint(node.id, cx);
            })
            .child(hasBp ? "● Breakpoint" : "○ Breakpoint")
        );
      }
      if (node.node_type !== "tap" && node.node_type !== "in") {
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
            .child(byp ? "⏻ Unmute" : "⏻ Mute")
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
      const hasRow1 = node.node_type !== "in" || node.can_split;
      if (hasRow1) items.push(actions);
      items.push(
        div()
          .id("mx-insp-del-btn")
          .w_full()
          .flex_none()
          .px(10)
          .py(8)
          .rounded(6)
          .bg(alpha(RED, 0.16))
          .border(1)
          .border_color(alpha(RED, 0.65))
          .flex()
          .items_center()
          .justify_center()
          .text_size(12.5)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.deleteSelection(cx);
          })
          .child("Delete")
      );
    }

    // Factory Reset (permanent deletion of user nodes lives in Mods Browser right-click menu!)
    if (node.is_factory_override) {
      items.push(
        div()
          .id(`mx-insp-reset-${node.id}`)
          .w_full()
          .flex_none()
          .px(9)
          .py(6)
          .rounded(6)
          .bg(alpha(AMBER, 0.16))
          .border(1)
          .border_color(alpha(AMBER, 0.6))
          .flex()
          .items_center()
          .justify_center()
          .text_size(11.5)
          .font_weight(600)
          .text_color(AMBER)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.resetFactoryNode(node.node_type, cx);
          })
          .child("↺ Reset to Default")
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
      const hasErr = Boolean(scope.stderr_head?.length) || Boolean(scope.exit_failed);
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
            el.child(this.renderScopeBlock("stderr", scope.stderr_head || [], RED, 6, "stderr"))
          )
          .when(scope.out_lines > 0, el =>
            el.child(this.renderScopeBlock(`stdout (${scope.out_lines} lines)`, scope.out_head || [], GREEN, 10, "live"))
          )
          .when(scope.in_lines > 0 && node.node_type !== "tap", el =>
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

  renderDebugBanner() {
    const h = this.host;
    const g = h.graph;
    const dbg = g?.debug;
    if (!dbg?.active) return null;
    const nodes = g?.nodes || [];
    const nextNd = dbg.next_node_id != null ? nodes.find(n => n.id === dbg.next_node_id) : null;
    const col = dbg.pending_interactive ? VIOLET : dbg.paused_at_breakpoint ? RED : dbg.next_node_id != null ? CYAN : GREEN;
    const statusLine = dbg.pending_interactive
      ? `Waiting for interactive PTY on '${dbg.pending_interactive.node_name}'`
      : dbg.paused_at_breakpoint
        ? `Paused at breakpoint before '${nextNd?.name || `#${dbg.next_node_id}`}'`
        : nextNd
          ? `Next step: '${nextNd.name}' (${dbg.done_count}/${dbg.total_count} done)`
          : `All ${dbg.total_count} step(s) completed`;
    return v_flex()
      .w_full()
      .flex_none()
      .p(10)
      .rounded(8)
      .bg(alpha(col, 0.12))
      .border(1)
      .border_color(alpha(col, 0.72))
      .gap(7)
      .child(
        h_flex()
          .w_full()
          .justify_between()
          .items_center()
          .child(
            div()
              .text_size(11.5)
              .font_weight(700)
              .text_color(col)
              .child(`STEP DEBUGGER · ${dbg.done_count}/${dbg.total_count}`)
          )
          .when(Boolean(nextNd), el =>
            el.child(
              div()
                .id("mx-insp-dbg-focus")
                .px(6)
                .py(1.5)
                .rounded(4)
                .bg(INPUT_BG)
                .border(1)
                .border_color(alpha(col, 0.5))
                .text_size(10.5)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => h.focusNodeById(nextNd.id, cx))
                .child("Focus →")
            )
          )
      )
      .child(div().text_size(12).text_color(FG).child(safeText(statusLine)))
      .child(
        h_flex()
          .w_full()
          .gap(6)
          .child(
            div()
              .id("mx-insp-dbg-reset")
              .px(9)
              .py(5)
              .rounded(5)
              .bg(INPUT_BG)
              .border(1)
              .border_color(BORDER)
              .text_size(11.5)
              .font_weight(600)
              .text_color(MUTED)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => h.debugReset(cx))
              .child("↺ Reset")
          )
          .child(
            div()
              .id("mx-insp-dbg-run")
              .flex_1()
              .px(9)
              .py(5)
              .rounded(5)
              .bg(alpha(GREEN, 0.18))
              .border(1)
              .border_color(alpha(GREEN, 0.65))
              .text_size(11.5)
              .font_weight(700)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => h.runInMatrix(cx))
              .child(dbg.paused_at_breakpoint ? "▶ Continue" : "▶ Run")
          )
          .child(
            div()
              .id("mx-insp-dbg-step")
              .flex_1()
              .px(9)
              .py(5)
              .rounded(5)
              .bg(alpha(CYAN, 0.18))
              .border(1)
              .border_color(alpha(CYAN, 0.65))
              .text_size(11.5)
              .font_weight(700)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => h.debugStep(cx))
              .child("⏭ Step")
          )
      );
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
    const dbgBanner = this.renderDebugBanner();
    if (dbgBanner) items.push(dbgBanner);

    // Strict Bitwig Audio-Out rule for Inspector LIVE OUTPUT:
    //   1. If Gate (`s`) is active -> inspect Gated node.
    //   2. If >= 1 `OUT` node exists on canvas -> ONLY show output routed into `OUT`
    //      (combining multiple `OUT` nodes top-to-bottom; NEVER leak unrouted nodes!).
    //   3. Otherwise (no `OUT` node) -> fall back to Tap or rightmost active node.
    const gateNode = g?.gate_node_id != null ? nodes.find(n => n.id === g.gate_node_id) : null;
    const outNodes = nodes
      .filter(n => n.node_type === "out")
      .sort((a, b) => (a.gy - b.gy) || (a.gx - b.gx) || (a.id - b.id));
    const hasOut = outNodes.length > 0;
    const anyOutWired = hasOut && outNodes.some(o => wires.some(w => w.to_node === o.id));

    let monitorNode = gateNode;
    let monScope = gateNode ? (scopes[gateNode.id] || scopes[String(gateNode.id)]) : null;

    if (!gateNode && hasOut) {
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
    } else if (!gateNode) {
      monitorNode = nodes.find(n => n.node_type === "tap" && (scopes[n.id] || scopes[String(n.id)]));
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
    const useRun = Boolean(lastRun && !gateNode && runDataRev >= curDataRev);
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
      );

    if (gateNode) {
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
              .child(safeText(`⇥ GATE: ${gateNode.name} (downstream paused)`))
          )
          .child(
            div()
              .id("mx-insp-clear-gate")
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
                h.toggleNodeGate(null, cx);
              })
              .child("Clear")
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
        liveCard.child(this.renderScopeBlock("stderr", errLines, RED, 5, "stderr"));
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
                  ? safeText(monScope.status_text || "No stdout yet — click Run in the top bar.")
                  : "Click Run in the top bar to execute."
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

    const brokenBundles = Array.isArray(g?.broken_bundles) ? g.broken_bundles : [];
    if (probs.length > 0 || brokenBundles.length > 0) {
      const anyErr = probs.some(p => p.severity === "error") || brokenBundles.length > 0;
      const boxCol = anyErr ? RED : AMBER;
      const brokenByPath = new Map();
      for (let i = 0; i < brokenBundles.length; i++) {
        const bb = brokenBundles[i];
        brokenByPath.set(bb.kdl_path, bb);
        brokenByPath.set(bb.run_sh_path, bb);
      }
      const pbox = v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(alpha(boxCol, 0.12))
        .border(1)
        .border_color(alpha(boxCol, 0.72))
        .gap(6)
        .child(div().text_size(12.5).font_weight(700).text_color(boxCol).child(`Diagnostics (${probs.length})`));
      for (let i = 0; i < Math.min(8, probs.length); i++) {
        const pr = probs[i];
        const col = pr.severity === "error" ? RED : AMBER;
        const canJump = pr.node_id != null;
        const bb = pr.help ? brokenByPath.get(pr.help) : null;
        pbox.child(
          v_flex()
            .id(`mx-diag-${i}`)
            .w_full()
            .p(7)
            .rounded(5)
            .gap(4)
            .bg(alpha(INPUT_BG, 0.85))
            .border(1)
            .border_color(alpha(col, 0.35))
            .when(canJump, el =>
              el.cursor_pointer().on_mouse_down("left", (_e, cx) => {
                h.focusNodeById(pr.node_id, cx);
              })
            )
            .child(
              h_flex()
                .w_full()
                .items_start()
                .justify_between()
                .gap(6)
                .child(div().flex_1().min_w(0).text_size(12).text_color(FG).child(safeText(pr.message)))
                .when(canJump, el =>
                  el.child(div().flex_none().text_size(10.5).font_weight(700).text_color(col).child("Inspect →"))
                )
            )
            .when(Boolean(pr.help), el =>
              el.child(div().w_full().truncate().text_size(11).text_color(MUTED).child(safeText(pr.help)))
            )
            .when(Boolean(bb), el =>
              el.child(
                h_flex()
                  .w_full()
                  .gap(6)
                  .pt(2)
                  .child(
                    div()
                      .id(`mx-diag-fix-${i}`)
                      .px(8)
                      .py(3)
                      .rounded(4)
                      .bg(alpha(CYAN, 0.18))
                      .border(1)
                      .border_color(alpha(CYAN, 0.65))
                      .text_size(11)
                      .font_weight(700)
                      .text_color(WHITE)
                      .cursor_pointer()
                      .on_mouse_down("left", (_e, cx) => {
                        cx.stop_propagation();
                        h.openBrokenBundleEditor(bb, cx);
                      })
                      .child("✎ Fix")
                  )
                  .when(Boolean(bb.deletable), el2 =>
                    el2.child(
                      div()
                        .id(`mx-diag-del-${i}`)
                        .px(8)
                        .py(3)
                        .rounded(4)
                        .bg(alpha(RED, 0.2))
                        .border(1)
                        .border_color(alpha(RED, 0.68))
                        .text_size(11)
                        .font_weight(700)
                        .text_color(WHITE)
                        .cursor_pointer()
                        .on_mouse_down("left", (_e, cx) => {
                          cx.stop_propagation();
                          h.deleteBrokenBundle(bb.folder, cx);
                        })
                        .child("Delete")
                    )
                  )
              )
            )
        );
      }
      items.push(pbox);
    }

    return items;
  }
}
