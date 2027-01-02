// Context-aware Inspector panel:
//   - Empty canvas clicked -> Patch Overview (OUT output, generated Bash, global effects, IN.cwd)
//   - 1 node selected      -> Node Controls, Extra Flags, isolated stage output, Gate/Mute/Edit
//   - 2+ nodes selected    -> Multi-select mini-chips, batch Mute/Delete, Collapse & boundary output
//   - Wire selected        -> Patch cord inspector & disconnect
import { View, div } from "gpui-kit";
import { h_flex, v_flex, Input, ScrollHandle, Scrollbar } from "gpui-base";
import { inspectorControlMethods } from "./inspector-controls.js";
import { inspectorOverviewMethods } from "./inspector-overview.js";
import {
  PANEL_BG, CARD_BG, INPUT_BG, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, RED, ORANGE, VIOLET,
  EFFECT_META, sigColor, familyColor, alpha, clamp, evalVisibleWhen, formatBytes, safeText, truncate,
} from "./theme.js";

export class InspectorView extends View {
  init(p) {
    this.host = p.host;
    this.scroller = ScrollHandle.new();
    this.seenScrollSeq = -1;
    this.host?.registerChildCleanup?.(() => {
      try { this.scroller?.release(); } catch (_) {}
      this.scroller = null;
    });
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
              h.setSelection([], [], cx);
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
    const mutableNodes = selNodes.filter(
      n => !n.locked && n.node_type !== "tap" && n.node_type !== "in" && n.node_type !== "container"
    );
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
            h.setSelection([n.id], [], cx);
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
            .when(!byp && node.node_type !== "in" && node.node_type !== "container", el => {
              const isStale = node.cache_state === "stale";
              const rCol = isStale ? AMBER : GREEN;
              return el.child(
                div()
                  .id(`mx-insp-run-node-${node.id}`)
                  .flex_none()
                  .px(9)
                  .py(5.5)
                  .rounded(5)
                  .bg(alpha(rCol, isStale ? 0.24 : 0.16))
                  .border(1)
                  .border_color(alpha(rCol, isStale ? 0.85 : 0.6))
                  .text_size(12)
                  .font_weight(700)
                  .text_color(isStale ? WHITE : rCol)
                  .cursor_pointer()
                  .on_mouse_down("left", (_ev, cx) => {
                    h.runNode(node.id, cx);
                  })
                  .child(isStale ? "▶ Re-run" : "▶ Play")
              );
            })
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
                  .on_mouse_down("left", (_ev, cx) => {
                    h.openFloatingEditor(node, { tab: "bash" }, cx);
                  })
                  .child("✎ Edit")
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
                ? "Changed from terminal cwd — Bash wraps cleanly in `(cd ... || exit 1; ...)`."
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
        const isLoading = !h.flagHints || h.flagHints.nodeType !== node.node_type || Boolean(h.flagHints.loading);
        if (isLoading) {
          flagsBox.child(
            div().text_size(11.5).text_color(DIM).child("Loading --help flags…")
          );
        } else if (hints.length === 0) {
          flagsBox.child(
            div().text_size(11.5).text_color(DIM).child("No --help flags found for this command.")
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

    // Cached Stage Output (stdout + stderr + exit code + bytes + ms + STALE indicator)
    if (scope) {
      const isStale = node.cache_state === "stale";
      const hasErr = Boolean(scope.stderr_head?.length) || Boolean(scope.exit_failed);
      const statusCol = isStale ? AMBER : scope.pinned ? CYAN : node.effect === "changes" ? ORANGE : hasErr ? RED : GREEN;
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
          .border_color(hasErr ? alpha(RED, 0.55) : isStale ? alpha(AMBER, 0.65) : BORDER_SUBTLE)
          .gap(7)
          .child(
            h_flex()
              .justify_between()
              .items_center()
              .gap(6)
              .child(
                h_flex()
                  .items_center()
                  .gap(6)
                  .child(div().text_size(12).font_weight(700).text_color(isStale ? AMBER : MUTED).child("STAGE OUTPUT"))
                  .when(isStale, el =>
                    el.child(
                      div()
                        .px(5)
                        .py(1)
                        .rounded(4)
                        .bg(alpha(AMBER, 0.22))
                        .border(1)
                        .border_color(AMBER)
                        .text_size(9.5)
                        .font_weight(700)
                        .text_color(AMBER)
                        .child("STALE")
                    )
                  )
              )
              .child(div().text_size(12).font_weight(600).text_color(statusCol).child(safeText(metaBits.join(" · ") || scope.status_text || "")))
          )
          .when((scope.stderr_head || []).length > 0, el =>
            el.child(this.renderScopeBlock("stderr", scope.stderr_head || [], RED, 6, "stderr"))
          )
          .when(scope.out_lines > 0, el =>
            el.child(this.renderScopeBlock(`stdout (${scope.out_lines} lines)`, scope.out_head || [], isStale ? AMBER : GREEN, 10, "live"))
          )
          .when(scope.in_lines > 0 && node.node_type !== "tap", el =>
            el.child(this.renderScopeBlock(`stdin (${scope.in_lines} lines)`, scope.in_head || [], CYAN, 4, "stdin"))
          )
      );
    }

    return items;
  }

}

Object.assign(InspectorView.prototype, inspectorControlMethods, inspectorOverviewMethods);
