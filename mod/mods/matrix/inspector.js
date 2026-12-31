// Resizable right-side Inspector & live Node Config (.toml) drawer:
//   - Clear plain-English explanations for every node tag (pinned, pure, reads, writes, script)
//   - Self-documenting port descriptions + Live Scopes
//   - Modal confirmation trigger for deleting custom `.toml` nodes
import { View, div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  PANEL_BG, CARD_BG, INPUT_BG, RAISED, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, RED, ORANGE, PINK,
  EFFECT_META, sigColor, familyColor, alpha, formatBytes,
} from "./theme.js";

export class InspectorView extends View {
  init(p) {
    this.host = p.host;
  }

  render() {
    const h = this.host;
    const g = h.graph;
    const tab = h.inspectorTab || "inspector";
    const selNodes = (g?.nodes || []).filter(n => h.sel.nodeIds.includes(n.id));
    const selWires = (g?.wires || []).filter(w => h.sel.wireIds.includes(w.id));

    const tabBar = h_flex()
      .w_full()
      .h(40)
      .flex_none()
      .px(10)
      .gap(6)
      .items_center()
      .bg("#0b130f")
      .border_b(1)
      .border_color(BORDER)
      .child(this.tabPill("inspector", "Inspector", tab === "inspector"))
      .child(this.tabPill("config", "Node Config (.toml)", tab === "config"));

    const body = v_flex()
      .id("mx-insp-body")
      .flex_1()
      .w_full()
      .p(12)
      .gap(11)
      .overflow_hidden();

    if (tab === "config") {
      body.child(this.renderConfigTab(selNodes[0] || null));
    } else if (selWires.length > 0 && selNodes.length === 0) {
      body.child(this.renderWireInspector(selWires));
    } else if (selNodes.length > 1) {
      body.child(this.renderMultiSelection(selNodes, selWires));
    } else if (selNodes.length === 1) {
      body.child(this.renderNodeInspector(selNodes[0]));
    } else {
      body.child(this.renderGraphOverview());
    }

    return v_flex()
      .id("mx-inspector")
      .size_full()
      .bg(PANEL_BG)
      .child(tabBar)
      .child(body);
  }

  tabPill(id, label, active) {
    const h = this.host;
    return div()
      .id(`mx-itab-${id}`)
      .px(10)
      .py(5)
      .rounded(5)
      .bg(active ? alpha(CYAN, 0.18) : "#00000000")
      .border(1)
      .border_color(active ? CYAN : BORDER_SUBTLE)
      .text_size(11.5)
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
      .p(12)
      .rounded(8)
      .bg(CARD_BG)
      .border(1)
      .border_color(alpha(col, 0.6))
      .gap(6)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .child(
            div()
              .text_size(13)
              .font_weight(700)
              .text_color(WHITE)
              .child(wires.length === 1 ? "Patch Cord" : `${wires.length} Patch Cords Selected`)
          )
          .child(
            div()
              .px(7)
              .py(2)
              .rounded(4)
              .bg(alpha(col, 0.18))
              .text_size(10.5)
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
          .text_size(11.5)
          .text_color(FG)
          .child(`${fn?.name || "#" + w.from_node} [${w.from_port}] → ${tn?.name || "#" + w.to_node} [${w.to_port}]`)
      );
    }

    return v_flex()
      .w_full()
      .gap(12)
      .child(card)
      .child(
        div()
          .id("mx-wire-del-btn")
          .px(12)
          .py(8)
          .rounded(6)
          .bg(alpha(RED, 0.2))
          .border(1)
          .border_color(RED)
          .text_size(12)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.deleteSelection(cx);
          })
          .child(wires.length === 1 ? "Disconnect wire [Del]" : `Disconnect ${wires.length} wires [Del]`)
      )
      .child(
        div()
          .text_size(11)
          .text_color(DIM)
          .child("Nodes stay untouched. Hold Ctrl + drag an input jack to unplug & re-route any single wire.")
      );
  }

  renderMultiSelection(selNodes, selWires) {
    const h = this.host;
    return v_flex()
      .w_full()
      .gap(12)
      .child(
        v_flex()
          .p(12)
          .rounded(8)
          .bg(CARD_BG)
          .border(1)
          .border_color(BORDER)
          .gap(6)
          .child(
            div()
              .text_size(13)
              .font_weight(700)
              .text_color(WHITE)
              .child(`${selNodes.length} nodes · ${selWires.length} wires selected`)
          )
          .child(
            div()
              .text_size(11.5)
              .text_color(MUTED)
              .child(selNodes.map(n => n.name).join(" → "))
          )
      )
      .child(
        h_flex()
          .gap(8)
          .child(
            div()
              .id("mx-collapse-btn")
              .flex_1()
              .px(10)
              .py(7)
              .rounded(5)
              .bg(alpha(AMBER, 0.2))
              .border(1)
              .border_color(AMBER)
              .text_size(11.5)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.dispatchCmd({ op: "collapse_to_script", node_ids: selNodes.map(n => n.id) }, cx);
              })
              .child("Collapse → Script")
          )
          .child(
            div()
              .id("mx-multi-del-btn")
              .px(10)
              .py(7)
              .rounded(5)
              .bg(alpha(RED, 0.2))
              .border(1)
              .border_color(RED)
              .text_size(11.5)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.deleteSelection(cx);
              })
              .child("Delete [Del]")
          )
      )
      .child(this.renderSaveAsNodeBox(selNodes.map(n => n.id), null));
  }

  renderNodeInspector(node) {
    const h = this.host;
    const famCol = familyColor(node.family);
    const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
    const scope = h.graph?.scopes?.[node.id] || h.graph?.scopes?.[String(node.id)];
    const ctrls = node.controls || [];

    const col = v_flex().w_full().gap(10);

    // Header card with plain-English tag explanation
    col.child(
      v_flex()
        .p(11)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(alpha(famCol, 0.55))
        .gap(6)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(
              h_flex()
                .items_center()
                .gap(7)
                .child(div().w(9).h(9).rounded_full().bg(famCol))
                .child(div().text_size(14).font_weight(700).text_color(WHITE).child(node.name))
                .when(Boolean(node.summary), el =>
                  el.child(div().text_size(11).text_color(MUTED).child(node.summary))
                )
            )
            .child(
              div()
                .px(6)
                .py(2)
                .rounded(4)
                .bg(alpha(eff.color, 0.16))
                .text_size(10)
                .font_weight(600)
                .text_color(eff.color)
                .child(eff.label)
            )
        )
        .child(
          div()
            .px(8)
            .py(6)
            .rounded(5)
            .bg(INPUT_BG)
            .text_size(11.5)
            .text_color(CYAN)
            .child(truncate(node.bash || "", 120))
        )
        .child(
          div()
            .text_size(10.5)
            .text_color(DIM)
            .child(
              node.pin_label
                ? `pinned: using snapshot from your terminal block (${node.pin_label}) so downstream nodes preview live without re-running.`
                : `${eff.label}: ${eff.desc}`
            )
        )
    );

    if (ctrls.length > 0) {
      const box = v_flex().w_full().gap(8);
      for (let i = 0; i < ctrls.length; i++) {
        box.child(this.renderControlEditor(node, ctrls[i], famCol));
      }
      col.child(box);
    }

    const actions = h_flex().gap(8).w_full();
    if (node.can_split) {
      actions.child(
        div()
          .id("mx-insp-split-btn")
          .flex_1()
          .px(10)
          .py(7)
          .rounded(5)
          .bg(alpha(AMBER, 0.22))
          .border(1)
          .border_color(AMBER)
          .text_size(11.5)
          .font_weight(600)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            h.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
          })
          .child("Split one level ↘")
      );
    }
    actions.child(
      div()
        .id("mx-insp-del-btn")
        .px(10)
        .py(7)
        .rounded(5)
        .bg(alpha(RED, 0.18))
        .border(1)
        .border_color(alpha(RED, 0.7))
        .text_size(11.5)
        .font_weight(500)
        .text_color(WHITE)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          h.deleteSelection(cx);
        })
        .child("Remove from canvas [Del]")
    );
    col.child(actions);

    if (node.node_type === "script") {
      col.child(this.renderSaveAsNodeBox([], node.id));
    }

    // Port guide
    const allPorts = [...(node.ports_in || []), ...(node.ports_out || [])];
    if (allPorts.length > 0) {
      const pbox = v_flex()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(5)
        .child(div().text_size(10.5).font_weight(700).text_color(MUTED).child("PORTS"));
      for (let i = 0; i < allPorts.length; i++) {
        const p = allPorts[i];
        pbox.child(
          h_flex()
            .items_center()
            .gap(6)
            .child(div().w(8).h(8).flex_none().rounded_full().bg(sigColor(p.kind)))
            .child(
              div()
                .flex_none()
                .text_size(11)
                .font_weight(600)
                .text_color(WHITE)
                .child(`${p.side === "in" ? "in" : "out"} · ${p.label}`)
            )
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(10.5)
                .text_color(DIM)
                .child(p.help || p.kind)
            )
        );
      }
      col.child(pbox);
    }

    // Live Scopes (stdout + stderr + exit code + bytes + ms)
    if (scope) {
      const hasErr = Boolean(scope.stderr_head?.length) || (scope.exit_code != null && scope.exit_code !== 0);
      const statusCol = scope.pinned ? CYAN : node.effect === "changes" ? ORANGE : hasErr ? RED : GREEN;
      const metaBits = [];
      if (scope.exit_code != null) metaBits.push(`exit ${scope.exit_code}`);
      if (scope.out_bytes > 0) metaBits.push(formatBytes(scope.out_bytes));
      if (scope.duration_ms != null) metaBits.push(`${scope.duration_ms}ms`);
      col.child(
        v_flex()
          .p(10)
          .rounded(8)
          .bg(CARD_BG)
          .border(1)
          .border_color(hasErr ? alpha(RED, 0.55) : BORDER_SUBTLE)
          .gap(6)
          .child(
            h_flex()
              .justify_between()
              .items_center()
              .child(div().text_size(10.5).font_weight(700).text_color(MUTED).child("LIVE SCOPE"))
              .child(div().text_size(10.5).font_weight(600).text_color(statusCol).child(metaBits.join(" · ") || scope.status_text || ""))
          )
          .when((scope.stderr_head || []).length > 0, el =>
            el.child(this.renderScopeBlock("stderr", scope.stderr_head || [], RED, 6))
          )
          .when(scope.out_lines > 0, el =>
            el.child(this.renderScopeBlock(`stdout (${scope.out_lines} lines)`, scope.out_head || [], GREEN, 10))
          )
          .when(scope.in_lines > 0 && node.node_type !== "probe", el =>
            el.child(this.renderScopeBlock(`stdin (${scope.in_lines} lines)`, scope.in_head || [], CYAN, 4))
          )
      );
    }

    return col;
  }

  renderControlEditor(node, c, famCol) {
    const h = this.host;
    if (c.widget === "switch") {
      const on = Boolean(c.value);
      return h_flex()
        .justify_between()
        .items_center()
        .px(10)
        .py(7)
        .rounded(6)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .child(
          v_flex()
            .child(div().text_size(12).font_weight(500).text_color(FG).child(c.label))
            .child(div().text_size(10.5).text_color(DIM).child(c.help || ""))
        )
        .child(
          div()
            .id(`mx-isw-${node.id}-${c.field}`)
            .px(10)
            .py(4)
            .rounded(4)
            .bg(on ? alpha(famCol, 0.28) : INPUT_BG)
            .border(1)
            .border_color(on ? famCol : BORDER)
            .text_size(11)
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
        .px(10)
        .py(7)
        .rounded(6)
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
        .child(div().text_size(12).font_weight(500).text_color(FG).child(c.label))
        .child(
          h_flex()
            .items_center()
            .gap(8)
            .child(
              div()
                .id(`mx-istep-m-${node.id}-${c.field}`)
                .px(8)
                .py(3)
                .rounded(4)
                .bg(RAISED)
                .text_size(12)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setNodeField(node.id, c.field, Math.max(min, cur - 1), cx);
                })
                .child("−")
            )
            .child(div().text_size(12.5).font_weight(700).text_color(WHITE).child(String(cur)))
            .child(
              div()
                .id(`mx-istep-p-${node.id}-${c.field}`)
                .px(8)
                .py(3)
                .rounded(4)
                .bg(RAISED)
                .text_size(12)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.setNodeField(node.id, c.field, Math.min(max, cur + 1), cx);
                })
                .child("+")
            )
        );
    }

    const editing =
      h.textEdit &&
      h.textEdit.kind === "field" &&
      h.textEdit.nodeId === node.id &&
      h.textEdit.field === c.field;
    const rawVal = editing ? h.textEdit.value : String(c.value ?? "");
    const displayVal = editing
      ? rawVal.slice(0, h.textEdit.cursor) + "▌" + rawVal.slice(h.textEdit.cursor)
      : (rawVal || "(click to type)");

    return v_flex()
      .w_full()
      .gap(4)
      .child(
        h_flex()
          .justify_between()
          .child(div().text_size(11.5).font_weight(600).text_color(MUTED).child(c.label))
          .when(c.wired, el => el.child(div().text_size(10.5).text_color(AMBER).child("wired via port")))
      )
      .child(
        div()
          .id(`mx-ifld-${node.id}-${c.field}`)
          .w_full()
          .px(10)
          .py(7)
          .rounded(5)
          .bg(INPUT_BG)
          .border(1)
          .border_color(editing ? CYAN : c.wired ? alpha(AMBER, 0.7) : BORDER)
          .text_size(12)
          .text_color(editing ? WHITE : rawVal ? FG : DIM)
          .cursor_text()
          .on_mouse_down("left", (_e, cx) => {
            h.beginTextEdit({
              kind: "field",
              nodeId: node.id,
              field: c.field,
              value: String(c.value ?? ""),
              multiLine: node.node_type === "script" && c.field === "code",
            }, cx);
          })
          .child(truncate(displayVal, 180))
      );
  }

  renderSaveAsNodeBox(nodeIds, scriptNodeId) {
    const h = this.host;
    const editing = h.textEdit && h.textEdit.kind === "save_name";
    const nameVal = editing ? h.textEdit.value : (h.saveNodeNameDraft || "my-node");
    const display = editing
      ? nameVal.slice(0, h.textEdit.cursor) + "▌" + nameVal.slice(h.textEdit.cursor)
      : nameVal;

    return v_flex()
      .p(10)
      .rounded(8)
      .bg(CARD_BG)
      .border(1)
      .border_color(alpha(PINK, 0.5))
      .gap(7)
      .child(div().text_size(11).font_weight(700).text_color(PINK).child("Save as reusable node (Yours)"))
      .child(
        h_flex()
          .gap(6)
          .child(
            div()
              .id("mx-savenode-name")
              .flex_1()
              .px(8)
              .py(6)
              .rounded(4)
              .bg(INPUT_BG)
              .border(1)
              .border_color(editing ? PINK : BORDER)
              .text_size(11.5)
              .text_color(WHITE)
              .cursor_text()
              .on_mouse_down("left", (_e, cx) => {
                h.beginTextEdit({
                  kind: "save_name",
                  value: h.saveNodeNameDraft || "my-node",
                  multiLine: false,
                  nodeIds,
                  scriptNodeId,
                }, cx);
              })
              .child(display)
          )
          .child(
            div()
              .id("mx-savenode-btn")
              .px(11)
              .py(6)
              .rounded(4)
              .bg(alpha(PINK, 0.24))
              .border(1)
              .border_color(PINK)
              .text_size(11.5)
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

  renderScopeBlock(title, lines, col, maxRows = 6) {
    const shown = lines.slice(0, maxRows);
    const box = v_flex()
      .w_full()
      .p(8)
      .rounded(5)
      .bg(INPUT_BG)
      .border(1)
      .border_color(BORDER_SUBTLE)
      .gap(2)
      .child(div().text_size(10.5).font_weight(700).text_color(col).child(title));
    for (let i = 0; i < shown.length; i++) {
      box.child(div().text_size(11).text_color(col === RED ? RED : FG).child(truncate(shown[i], 46)));
    }
    return box;
  }

  renderGraphOverview() {
    const h = this.host;
    const g = h.graph;
    const bash = g?.bash || "";
    const guard = g?.guard_rail;
    const probs = g?.problems || [];
    const nodes = g?.nodes || [];
    const scopes = g?.scopes || {};

    const col = v_flex().w_full().gap(10);

    // Pick best live output monitor target (any Scope/probe first, else rightmost evaluated sink!)
    let monitorNode = nodes.find(n => n.node_type === "probe" && (scopes[n.id] || scopes[String(n.id)]));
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
    const monScope = monitorNode ? (scopes[monitorNode.id] || scopes[String(monitorNode.id)]) : null;
    const monErr = Boolean(monScope?.stderr_head?.length) || (monScope?.exit_code != null && monScope.exit_code !== 0);

    col.child(
      v_flex()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(monErr ? alpha(RED, 0.55) : monScope ? alpha(CYAN, 0.45) : BORDER_SUBTLE)
        .gap(6)
        .child(
          h_flex()
            .justify_between()
            .items_center()
            .child(
              h_flex()
                .items_center()
                .gap(6)
                .child(div().w(7).h(7).rounded_full().bg(monErr ? RED : monScope ? GREEN : DIM))
                .child(div().text_size(11).font_weight(700).text_color(CYAN).child("LIVE OUTPUT"))
                .when(Boolean(monitorNode), el =>
                  el.child(div().text_size(10).text_color(MUTED).child(`(${monitorNode.name})`))
                )
            )
            .child(
              div()
                .id("mx-insp-drop-scope")
                .px(7)
                .py(2)
                .rounded(4)
                .bg(alpha(CYAN, 0.16))
                .border(1)
                .border_color(alpha(CYAN, 0.5))
                .text_size(10)
                .font_weight(600)
                .text_color(CYAN)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.dropScopeQuick(cx);
                })
                .child("+ Scope")
            )
        )
        .when(Boolean(monScope && (monScope.stderr_head || []).length > 0), el =>
          el.child(this.renderScopeBlock("stderr", monScope.stderr_head || [], RED, 4))
        )
        .when(Boolean(monScope && monScope.out_lines > 0), el =>
          el.child(
            this.renderScopeBlock(
              `${monScope.out_lines} lines · ${formatBytes(monScope.out_bytes || 0)}${monScope.exit_code != null ? ` · exit ${monScope.exit_code}` : ""}`,
              monScope.out_head || [],
              GREEN,
              8
            )
          )
        )
        .when(!monScope || (monScope.out_lines === 0 && (monScope.stderr_head || []).length === 0), el =>
          el.child(
            div()
              .px(8)
              .py(7)
              .rounded(5)
              .bg(INPUT_BG)
              .text_size(11)
              .text_color(DIM)
              .child(monScope ? (monScope.status_text || "No stdout yet") : "Add echo / cat / find / grep or drop a Scope node to watch live output.")
          )
        )
    );

    col.child(
      v_flex()
        .p(11)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(6)
        .child(div().text_size(11).font_weight(700).text_color(MUTED).child("GENERATED BASH"))
        .child(
          div()
            .p(8)
            .rounded(5)
            .bg(INPUT_BG)
            .border(1)
            .border_color(BORDER_SUBTLE)
            .text_size(11.5)
            .text_color(bash ? CYAN : DIM)
            .child(bash ? truncate(bash, 300) : "(double-click canvas or press 'a' to paste bash)")
        )
    );

    if (guard && (guard.mutating_nodes || []).length > 0) {
      col.child(
        v_flex()
          .p(10)
          .rounded(8)
          .bg(alpha(ORANGE, 0.14))
          .border(1)
          .border_color(ORANGE)
          .gap(4)
          .child(div().text_size(11.5).font_weight(700).text_color(ORANGE).child("Writes disk — preview paused"))
          .child(div().text_size(11).text_color(FG).child(`Mutating: ${guard.mutating_nodes.join(", ")}`))
      );
    }

    if (probs.length > 0) {
      const pbox = v_flex()
        .p(10)
        .rounded(8)
        .bg(alpha(RED, 0.14))
        .border(1)
        .border_color(RED)
        .gap(4)
        .child(div().text_size(11.5).font_weight(700).text_color(RED).child(`Diagnostics (${probs.length})`));
      for (let i = 0; i < Math.min(4, probs.length); i++) {
        pbox.child(div().text_size(11).text_color(FG).child(truncate(probs[i].message, 90)));
      }
      col.child(pbox);
    }

    col.child(
      v_flex()
        .p(10)
        .rounded(8)
        .bg(CARD_BG)
        .border(1)
        .border_color(BORDER_SUBTLE)
        .gap(4)
        .child(div().text_size(11).font_weight(700).text_color(MUTED).child("BITWIG ERGONOMICS"))
        .child(div().text_size(10.5).text_color(FG).child("• Double-click canvas / drop wire = Quick-Add"))
        .child(div().text_size(10.5).text_color(FG).child("• Drop module onto wire = auto-splice in"))
        .child(div().text_size(10.5).text_color(FG).child("• Right-drag wires = knife cutter ✂"))
        .child(div().text_size(10.5).text_color(FG).child("• Arrows = nudge · Ctrl+D = duplicate"))
        .child(div().text_size(10.5).text_color(FG).child("• Wheel / Alt+Wheel / Ctrl+Wheel = pan & zoom"))
    );

    return col;
  }

  renderConfigTab(selectedNode) {
    const h = this.host;
    const g = h.graph;
    let target = selectedNode;
    if (!target) {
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
            toml_source: hit.toml_source,
          };
          break;
        }
      }
    }
    if (!target) {
      return div().text_size(12).text_color(DIM).child("Select any node on the canvas to view or edit its .toml config.");
    }

    const editing = h.textEdit && h.textEdit.kind === "toml" && h.textEdit.nodeType === target.node_type;
    const raw = editing ? h.textEdit.value : (target.toml_source || "");
    const lines = raw.split("\n");
    const VISIBLE_LINES = 18;
    const maxScroll = Math.max(0, lines.length - VISIBLE_LINES);
    const curScroll = Math.max(0, Math.min(maxScroll, h.tomlScrollLine || 0));

    // Find cursor (lineIdx, colIdx) when editing
    let curLineIdx = -1;
    let curColIdx = 0;
    if (editing) {
      const before = raw.slice(0, h.textEdit.cursor);
      const parts = before.split("\n");
      curLineIdx = parts.length - 1;
      curColIdx = parts[parts.length - 1].length;
    }

    const badgeText = target.can_delete
      ? "custom (.toml)"
      : target.is_factory_override
        ? "factory (edited)"
        : target.has_factory_default
          ? "factory"
          : "sample";
    const badgeCol = target.can_delete
      ? PINK
      : target.is_factory_override
        ? AMBER
        : target.has_factory_default
          ? CYAN
          : PINK;

    const codeBox = v_flex()
      .id("mx-toml-editor")
      .w_full()
      .h(324)
      .p(8)
      .gap(1)
      .rounded(6)
      .bg(INPUT_BG)
      .border(1.5)
      .border_color(editing ? CYAN : BORDER)
      .overflow_hidden()
      .cursor_text()
      .on_mouse_down("left", (_e, cx) => {
        if (!editing) {
          h.beginTextEdit({
            kind: "toml",
            nodeType: target.node_type,
            value: target.toml_source || "",
            multiLine: true,
          }, cx);
        } else {
          h.focusSelf(cx);
        }
      })
      .on_scroll_wheel((ev, cx) => {
        cx.stop_propagation();
        const dy = Number(ev?.delta?.y ?? 0);
        if (dy === 0 || maxScroll <= 0) return;
        const step = dy < 0 ? 2 : -2;
        h.tomlScrollLine = Math.max(0, Math.min(maxScroll, curScroll + step));
        cx.notify();
      });

    const endLine = Math.min(lines.length, curScroll + VISIBLE_LINES);
    for (let li = curScroll; li < endLine; li++) {
      let lineText = lines[li];
      const isCurLine = editing && li === curLineIdx;
      if (isCurLine) {
        lineText = lineText.slice(0, curColIdx) + "▌" + lineText.slice(curColIdx);
      }
      codeBox.child(
        h_flex()
          .w_full()
          .h(17)
          .gap(7)
          .items_center()
          .bg(isCurLine ? alpha(CYAN, 0.08) : "#00000000")
          .child(
            div()
              .w(22)
              .flex_none()
              .text_size(10)
              .text_color(isCurLine ? CYAN : DIM)
              .child(String(li + 1).padStart(2, " "))
          )
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(11)
              .text_color(isCurLine ? WHITE : editing ? FG : MUTED)
              .child(lineText || " ")
          )
      );
    }

    const pathHint = target.can_delete || target.is_factory_override
      ? `~/.config/matrix/nodes/${target.node_type}.toml`
      : `built-in factory node · edits save to ~/.config/matrix/nodes/${target.node_type}.toml`;

    return v_flex()
      .w_full()
      .gap(9)
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .gap(6)
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(12.5)
              .font_weight(700)
              .text_color(WHITE)
              .child(`${target.name} (${target.node_type}.toml)`)
          )
          .child(
            div()
              .flex_none()
              .px(6)
              .py(2)
              .rounded(4)
              .bg(alpha(badgeCol, 0.18))
              .text_size(10)
              .font_weight(600)
              .text_color(badgeCol)
              .child(badgeText)
          )
      )
      .child(
        h_flex()
          .justify_between()
          .items_center()
          .gap(6)
          .child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(10)
              .text_color(DIM)
              .child(pathHint)
          )
          .when(editing, el =>
            el.child(
              div()
                .flex_none()
                .px(5)
                .py(1)
                .rounded(3)
                .bg(alpha(CYAN, 0.16))
                .text_size(9.5)
                .font_weight(600)
                .text_color(CYAN)
                .child("EDITING · ^S save · Esc")
            )
          )
      )
      .child(codeBox)
      .when(!editing, el =>
        el.child(
          div()
            .text_size(10.5)
            .text_color(DIM)
            .child("Click inside the .toml box to edit directly (arrows, Enter, Tab, ^V paste, wheel scroll, ^S save).")
        )
      )
      .child(
        h_flex()
          .gap(7)
          .w_full()
          .child(
            div()
              .id("mx-toml-save-btn")
              .flex_1()
              .px(10)
              .py(7)
              .rounded(5)
              .bg(alpha(editing ? GREEN : CYAN, 0.22))
              .border(1)
              .border_color(editing ? GREEN : CYAN)
              .text_size(11.5)
              .font_weight(600)
              .text_color(WHITE)
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                h.commitTomlSave(target.node_type, target.toml_source || "", cx);
              })
              .child("Validate & Save (.toml)")
          )
          .when(Boolean(target.is_factory_override), el =>
            el.child(
              div()
                .id("mx-toml-reset-btn")
                .px(10)
                .py(7)
                .rounded(5)
                .bg(alpha(AMBER, 0.22))
                .border(1)
                .border_color(AMBER)
                .text_size(11.5)
                .font_weight(600)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.resetFactoryNode(target.node_type, cx);
                })
                .child("↺ Factory Reset")
            )
          )
          .when(Boolean(target.can_delete), el =>
            el.child(
              div()
                .id("mx-toml-del-btn")
                .px(10)
                .py(7)
                .rounded(5)
                .bg(alpha(RED, 0.2))
                .border(1)
                .border_color(RED)
                .text_size(11.5)
                .font_weight(600)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.openDeleteModal(target.node_type, target.name, cx);
                })
                .child("Delete node")
            )
          )
      )
      .when(Boolean(target.has_factory_default), el =>
        el.child(
          div()
            .id("mx-toml-dup-btn")
            .w_full()
            .px(10)
            .py(6)
            .rounded(5)
            .bg(CARD_BG)
            .border(1)
            .border_color(BORDER)
            .text_size(11)
            .font_weight(500)
            .text_color(MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_e, cx) => {
              h.dispatchCmd({ op: "duplicate_factory_node", node_type: target.node_type }, cx);
            })
            .child("Fork as separate custom node in Yours…")
        )
      );
  }
}

function truncate(s, max) {
  const str = String(s || "");
  return str.length > max ? str.slice(0, max - 1) + "…" : str;
}
