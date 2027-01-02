// Inspector Patch Overview: Effect Receipts, Step-Debugger banner, Live Run output, and Diagnostics.
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  CARD_BG, INPUT_BG, BORDER, BORDER_SUBTLE,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, RED, ORANGE, VIOLET,
  alpha, formatBytes, safeText, truncate,
} from "./theme.js";

export const inspectorOverviewMethods = {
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
  },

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
  },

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

    // Keep previous cached `RUN OUTPUT` visible with an amber `STALE` badge while editing
    // (while still clearing immediately when `OUT` is disconnected!).
    const outDisconnected = hasOut && !anyOutWired;
    const staleCount = Number(g?.stale_count || 0);
    const curDataRev = g?.data_rev ?? g?.rev ?? 0;
    const runDataRev = lastRun ? (lastRun.data_rev || lastRun.rev || 0) : 0;
    const useRun = Boolean(lastRun && !gateNode && !outDisconnected && (runDataRev >= curDataRev || staleCount > 0));
    const runIsStale = Boolean(useRun && (runDataRev < curDataRev || staleCount > 0));
    const effects = g?.effects || [];
    const hasDiff = Boolean(lastRun && (lastRun.diff_lines || []).length > 0);
    const rawOutTab = h.liveOutTab || "output";
    const outTab = rawOutTab === "effects" && effects.length > 0
      ? "effects"
      : rawOutTab === "diff" && useRun && hasDiff
        ? "diff"
        : "output";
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
      .border_color(activeErr ? alpha(RED, 0.55) : runIsStale ? alpha(AMBER, 0.65) : hasLiveOutput ? alpha(CYAN, 0.45) : BORDER_SUBTLE)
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
              .child(div().w(8).h(8).flex_none().rounded_full().bg(activeErr ? RED : runIsStale ? AMBER : hasLiveOutput ? GREEN : DIM))
              .child(div().flex_none().text_size(12.5).font_weight(700).text_color(runIsStale ? AMBER : CYAN).child(useRun ? "RUN OUTPUT" : "OUTPUT"))
              .when(runIsStale, el =>
                el.child(
                  div()
                    .flex_none()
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
              .when(!useRun && Boolean(monitorNode), el =>
                el.child(div().flex_1().min_w(0).truncate().text_size(11.5).text_color(MUTED).child(`(${safeText(monitorNode.name)})`))
              )
          )
          .when(runIsStale, el =>
            el.child(
              div()
                .id("mx-insp-update-stale")
                .flex_none()
                .px(7)
                .py(2)
                .rounded(4)
                .bg(alpha(AMBER, 0.22))
                .border(1)
                .border_color(AMBER)
                .text_size(10.5)
                .font_weight(700)
                .text_color(WHITE)
                .cursor_pointer()
                .on_mouse_down("left", (_e, cx) => {
                  h.runInMatrix(cx);
                })
                .child("▶ Update")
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
                    h.setLiveOutTab("output", cx);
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
                      h.setLiveOutTab("diff", cx);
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
                      h.setLiveOutTab("effects", cx);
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
          .child(div().text_size(13).font_weight(700).text_color(ORANGE).child("Writes disk — requires confirmation"))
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
      const shownBroken = new Set();
      const renderBrokenBtns = (bb, keyPrefix) =>
        h_flex()
          .w_full()
          .gap(6)
          .pt(2)
          .child(
            div()
              .id(`${keyPrefix}-fix`)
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
                .id(`${keyPrefix}-del`)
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
          );

      const pbox = v_flex()
        .w_full()
        .flex_none()
        .p(12)
        .rounded(9)
        .bg(alpha(boxCol, 0.12))
        .border(1)
        .border_color(alpha(boxCol, 0.72))
        .gap(6)
        .child(div().text_size(12.5).font_weight(700).text_color(boxCol).child(`Diagnostics (${Math.max(probs.length, brokenBundles.length)})`));
      for (let i = 0; i < Math.min(8, probs.length); i++) {
        const pr = probs[i];
        const col = pr.severity === "error" ? RED : AMBER;
        const canJump = pr.node_id != null;
        const bb = pr.help ? brokenByPath.get(pr.help) : null;
        if (bb) shownBroken.add(bb.folder);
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
            .when(Boolean(bb), el => el.child(renderBrokenBtns(bb, `mx-diag-${i}`)))
        );
      }
      // Guarantee every broken node bundle exposes Fix/Delete even when >8 diagnostics or probs is empty!
      for (let bi = 0; bi < brokenBundles.length; bi++) {
        const bb = brokenBundles[bi];
        if (shownBroken.has(bb.folder)) continue;
        pbox.child(
          v_flex()
            .id(`mx-diag-bb-${bi}`)
            .w_full()
            .p(7)
            .rounded(5)
            .gap(4)
            .bg(alpha(INPUT_BG, 0.85))
            .border(1)
            .border_color(alpha(RED, 0.45))
            .child(div().text_size(12).font_weight(600).text_color(RED).child(safeText(`Broken bundle: ${bb.folder}`)))
            .when(Boolean(bb.error), el =>
              el.child(div().w_full().truncate().text_size(11).text_color(MUTED).child(safeText(bb.error)))
            )
            .child(renderBrokenBtns(bb, `mx-diag-bb-${bi}`))
        );
      }
      items.push(pbox);
    }

    return items;
  },
};
