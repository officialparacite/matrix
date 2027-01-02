// Transparent 60 FPS overlay:
//   - Owns window mouse move/up listeners ONLY while dragging (0 idle overhead!)
//   - Live grid-snapped ghosts, non-snapping port highlights, Drag-to-Insert wire highlights,
//     wire-only vs node marquee live pills, right-drag red knife wire cutter,
//     contextual Quick-Add fuzzy popup at cursor, and centered custom-node delete modal!
import { View, div, PathBuilder } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  WHITE, CYAN, AMBER, FG, DIM, RED,
  GRID_UNIT,
  sigColor, alpha, clamp, wireControlPoints, nodeScreenRect, portScreenPos, isFlushDocked,
  bezierPointAndTangent, arrowTriangle, worldToScreen, marqueeHitTest, safeText, truncate,
} from "./theme.js";
import { renderUnifiedNodeCard, paletteNodeToCardModel } from "./nodecard.js";
import { renderQuickAddPopup, renderRootModals } from "./modals.js";
export { renderRootModals };

export class OverlayView extends View {
  init(p) {
    this.host = p.host;
  }

  render() {
    const h = this.host;
    const drag = h.drag;
    const modal = h.deleteModal;
    const closeModal = h.closeModal;
    const quickAdd = h.quickAdd;
    const pulseT = h.pulsePhase || 0;
    const hasPulse = pulseT > 0 && pulseT < 1 && !drag && !modal && !closeModal;
    const extDrop = h.externalFileDrag && h.externalFileDrag.target?.kind !== "inspector" ? h.externalFileDrag : null;
    const inlineSugs = h.textEdit?.inline && h.textEdit.suggestPaths && Array.isArray(h.pathSuggestions) && h.pathSuggestions.length > 0
      ? h.pathSuggestions
      : null;
    const hoveredWireId = h.hoverTarget?.kind === "wire" ? h.hoverTarget.wire?.id : null;
    const wirePeek = !drag && !modal && !closeModal && !quickAdd && !h.catMenu && !h.palNodeMenu && hoveredWireId != null && !h.pinnedWires?.has(hoveredWireId)
      ? h.hoverTarget
      : null;

    // Zero-size idle stub when nothing stage-local is active (Pinned Wire Monitors live in PinnedWiresView!)
    if (!drag && !quickAdd && !wirePeek && !extDrop && !inlineSugs && !hasPulse) {
      return div().w(0).h(0);
    }

    const w = Math.max(120, h.canvasSize.w || 960);
    const hPx = Math.max(120, h.canvasSize.h || 560);
    const layers = [];

    // 0. Traveling glowing signal pulse beads (isolated on OverlayView so CanvasView never re-renders 11x!)
    if (hasPulse && h.graph?.wires?.length) {
      const z = h.camera.zoom || 1;
      const wires = h.graph.wires;
      const nodeMap = h.graph._nodeById || new Map((h.graph.nodes || []).map(n => [n.id, n]));
      for (let i = 0; i < wires.length; i++) {
        const wire = wires[i];
        const wState = wire.state || (wire.gated ? "gated" : wire.active ? "active" : "idle");
        if (wState !== "active" || wire.gated) continue;
        const fn = nodeMap.get(wire.from_node);
        const tn = nodeMap.get(wire.to_node);
        if (!fn || !tn || fn.bypassed || tn.bypassed) continue;
        const p0 = portScreenPos(fn, wire.from_port, "out", h.camera);
        const p1 = portScreenPos(tn, wire.to_port, "in", h.camera);
        const flush = isFlushDocked(fn, tn, p0, p1, z);
        const ctrl = flush ? null : wireControlPoints(p0, p1, z);
        const bp = flush
          ? { x: p0.x + (p1.x - p0.x) * pulseT, y: p0.y + (p1.y - p0.y) * pulseT }
          : bezierPointAndTangent(p0.x, p0.y, ctrl.c1x, ctrl.c1y, ctrl.c2x, ctrl.c2y, p1.x, p1.y, pulseT);
        if (bp.x < -32 || bp.x > w + 32 || bp.y < -32 || bp.y > hPx + 32) continue;
        const baseColor = sigColor(wire.kind);
        const beadR = Math.max(4, 7.5 * z);
        layers.push(
          div()
            .absolute()
            .left(Math.round(bp.x - beadR * 1.6))
            .top(Math.round(bp.y - beadR * 1.6))
            .w(Math.round(beadR * 3.2))
            .h(Math.round(beadR * 3.2))
            .rounded_full()
            .bg(alpha(baseColor, 0.35))
            .flex()
            .items_center()
            .justify_center()
            .child(
              div()
                .w(Math.round(beadR * 1.5))
                .h(Math.round(beadR * 1.5))
                .rounded_full()
                .bg(WHITE)
                .border(Math.max(1, 1.5 * z))
                .border_color(baseColor)
            )
        );
      }
    }

    // 1. Marquee selection box + live wire-only / node preview badge
    if (drag?.kind === "marquee" && drag.moved) {
      const x = Math.min(drag.startX, drag.sx);
      const y = Math.min(drag.startY, drag.sy);
      const bw = Math.abs(drag.sx - drag.startX);
      const bh = Math.abs(drag.sy - drag.startY);
      if (bw > 2 && bh > 2) {
        const preview = marqueeHitTest(h.graph, h.camera, x, y, x + bw, y + bh);
        const wireOnly = preview.nodeIds.length === 0 && preview.wireIds.length > 0;
        const boxCol = wireOnly ? AMBER : CYAN;
        layers.push(
          div()
            .absolute()
            .left(Math.round(x))
            .top(Math.round(y))
            .w(Math.round(bw))
            .h(Math.round(bh))
            .rounded(4)
            .bg(alpha(boxCol, 0.14))
            .border(1.5)
            .border_color(boxCol)
        );
        if (preview.nodeIds.length > 0 || preview.wireIds.length > 0) {
          const pillTxt = wireOnly
            ? `${preview.wireIds.length} ${preview.wireIds.length === 1 ? "wire" : "wires"} only`
            : `${preview.nodeIds.length} ${preview.nodeIds.length === 1 ? "node" : "nodes"}${preview.wireIds.length ? ` · ${preview.wireIds.length}w` : ""}`;
          layers.push(
            div()
              .absolute()
              .left(Math.round(x))
              .top(Math.max(4, Math.round(y - 28)))
              .px(9)
              .py(3)
              .rounded(5)
              .bg("#0b1511")
              .border(1)
              .border_color(boxCol)
              .text_size(12)
              .font_weight(600)
              .text_color(boxCol)
              .child(pillTxt)
          );
        }
      }
    }

    // 2. Right-drag curved polyline laser knife cutter (cuts all crossed wires in one stroke!)
    if (drag?.kind === "knife" && drag.moved) {
      const trail = drag.trail && drag.trail.length >= 2
        ? drag.trail
        : [{ x: drag.startX, y: drag.startY }, { x: drag.sx, y: drag.sy }];
      const glowPb = PathBuilder.stroke(6.5).move_to(trail[0].x, trail[0].y);
      const bladePb = PathBuilder.stroke(2.4).move_to(trail[0].x, trail[0].y);
      for (let i = 1; i < trail.length; i++) {
        glowPb.line_to(trail[i].x, trail[i].y);
        bladePb.line_to(trail[i].x, trail[i].y);
      }
      const glow = glowPb.build();
      if (glow) layers.push(window.paint_path(glow, alpha(RED, 0.28)).absolute().left(0).top(0).w(w).h(hPx));

      const blade = bladePb.build();
      if (blade) layers.push(window.paint_path(blade, RED).absolute().left(0).top(0).w(w).h(hPx));

      const nHit = (drag.hitWireIds || []).length;
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(drag.sx + 14), 8, w - 190))
          .top(clamp(Math.round(drag.sy - 30), 8, hPx - 34))
          .px(9)
          .py(4)
          .rounded(5)
          .bg("#1d0c0d")
          .border(1)
          .border_color(RED)
          .text_size(12)
          .font_weight(600)
          .text_color(RED)
          .child(nHit > 0 ? `✂ Cut ${nHit} ${nHit === 1 ? "wire" : "wires"}` : "✂ Drag across wires to cut")
      );
    }

    // 3. Live wire drag or Bitwig Ctrl-unplug amber rubbery wire (MAGNETICALLY SNAPS to compatible ports!)
    if (drag && (drag.kind === "wire" || drag.kind === "unplug")) {
      const isUnplug = drag.kind === "unplug";
      const snapped = Boolean(drag.highlight);
      const endPos = snapped
        ? { x: drag.highlight.x, y: drag.highlight.y }
        : { x: drag.sx, y: drag.sy };
      const p0 = drag.fromSide === "out" ? { x: drag.originX, y: drag.originY } : endPos;
      const p1 = drag.fromSide === "out" ? endPos : { x: drag.originX, y: drag.originY };
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, h.camera.zoom);
      const col = isUnplug ? AMBER : sigColor(drag.wireKind);

      const glow = PathBuilder.stroke(snapped ? 9 : 7)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (glow) layers.push(window.paint_path(glow, alpha(snapped ? WHITE : col, snapped ? 0.36 : 0.28)).absolute().left(0).top(0).w(w).h(hPx));

      const stroke = PathBuilder.stroke(snapped ? 3.8 : 3.2)
        .move_to(p0.x, p0.y)
        .cubic_bezier_to(p1.x, p1.y, c1x, c1y, c2x, c2y)
        .build();
      if (stroke) layers.push(window.paint_path(stroke, col).absolute().left(0).top(0).w(w).h(hPx));

      const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.56);
      const tri = PathBuilder.fill().add_polygon(arrowTriangle(mid.x, mid.y, mid.dx, mid.dy, 8.5), true).build();
      if (tri) layers.push(window.paint_path(tri, col).absolute().left(0).top(0).w(w).h(hPx));

      if (drag.invalidTarget) {
        const inv = drag.invalidTarget;
        layers.push(
          div()
            .absolute()
            .left(Math.round(inv.x - 14))
            .top(Math.round(inv.y - 14))
            .w(28)
            .h(28)
            .rounded_full()
            .bg(alpha(RED, 0.28))
            .border(2)
            .border_color(RED)
            .flex()
            .items_center()
            .justify_center()
            .text_size(14)
            .font_weight(700)
            .text_color(WHITE)
            .child("✕")
        );
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(inv.x + 16), 8, w - 260))
            .top(clamp(Math.round(inv.y - 30), 8, hPx - 34))
            .px(10)
            .py(5)
            .rounded(5)
            .bg("#1d0c0d")
            .border(1)
            .border_color(RED)
            .text_size(12)
            .font_weight(600)
            .text_color(RED)
            .child(safeText(inv.reason || "Invalid connection"))
        );
      } else if (!snapped) {
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(drag.sx + 16), 8, w - 300))
            .top(clamp(Math.round(drag.sy - 32), 8, hPx - 36))
            .px(10)
            .py(5)
            .rounded(5)
            .bg(isUnplug ? "#1a150a" : "#0b1712")
            .border(1)
            .border_color(isUnplug ? AMBER : CYAN)
            .text_size(12)
            .text_color(isUnplug ? AMBER : CYAN)
            .child(isUnplug ? "Drop on port to re-route · Release here to unplug" : "Snap to glowing port · Release in space for Quick-Add")
        );
      }
    }

    // 3b. Live Resizing Pill when dragging Tap's bottom-right corner grip!
    if (drag?.kind === "resize_node" && drag.node) {
      const gw = drag.previewGw ?? drag.origGw;
      const gh = drag.previewGh ?? drag.origGh;
      const pos = worldToScreen((drag.node.gx + gw) * GRID_UNIT, (drag.node.gy + gh) * GRID_UNIT, h.camera);
      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(pos.x - 108), 8, Math.max(8, w - 120)))
          .top(clamp(Math.round(pos.y + 8), 8, Math.max(8, hPx - 32)))
          .px(9)
          .py(4)
          .rounded(5)
          .bg("#0b1712")
          .border(1)
          .border_color(CYAN)
          .text_size(12)
          .font_weight(700)
          .text_color(CYAN)
          .child(`${gw}×${gh} cells`)
      );
    }

    // 3c. Wire-Hover Live Stream Peek Tooltip (replaces static idle line-count pills!)
    if (wirePeek && wirePeek.wire) {
      const wire = wirePeek.wire;
      const col = wire.state === "needs_run" ? AMBER : wire.state === "gated" ? DIM : sigColor(wire.kind);
      const fromName = wirePeek.fromNode?.name || `#${wire.from_node}`;
      const toName = wirePeek.toNode?.name || `#${wire.to_node}`;
      const peekLines = Array.isArray(wire.peek_lines) ? wire.peek_lines : [];
      const tipW = 320;
      const tipH = 82 + Math.min(8, Math.max(1, peekLines.length)) * 17;
      const tx = clamp(Math.round((wirePeek.x || 200) - tipW / 2), 10, Math.max(10, w - tipW - 10));
      const aboveY = Math.round((wirePeek.y || 140) - tipH - 22);
      const belowY = Math.round((wirePeek.y || 140) + 22);
      const ty = aboveY >= 10 ? aboveY : clamp(belowY, 10, Math.max(10, hPx - tipH - 10));

      const card = v_flex()
        .id("mx-wire-peek")
        .absolute()
        .left(tx)
        .top(ty)
        .w(tipW)
        .p(10)
        .gap(5)
        .rounded(9)
        .bg("#08120df2")
        .border(1.5)
        .border_color(col)
        .child(
          h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap(6)
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(12)
                .font_weight(700)
                .text_color(WHITE)
                .child(safeText(`${fromName} [${wire.from_port}] → ${toName} [${wire.to_port}]`))
            )
            .when(Boolean(wire.shape), el =>
              el.child(
                div()
                  .flex_none()
                  .px(6)
                  .py(1.5)
                  .rounded(4)
                  .bg(alpha(col, 0.2))
                  .border(1)
                  .border_color(alpha(col, 0.65))
                  .text_size(10.5)
                  .font_weight(700)
                  .text_color(col)
                  .child(safeText(wire.shape))
              )
            )
        )
        .child(
          div()
            .text_size(11.5)
            .font_weight(600)
            .text_color(col)
            .child(safeText(wire.peek_header || wire.state || "idle"))
        );

      if (peekLines.length > 0) {
        const body = v_flex()
          .w_full()
          .p(7)
          .gap(2)
          .rounded(6)
          .bg("#040906")
          .border(1)
          .border_color(alpha(col, 0.3));
        for (let i = 0; i < Math.min(8, peekLines.length); i++) {
          body.child(
            div()
              .w_full()
              .min_w(0)
              .truncate()
              .text_size(11.5)
              .text_color(wire.kind === "stderr" ? RED : wire.kind === "value" ? AMBER : FG)
              .child(safeText(peekLines[i]))
          );
        }
        card.child(body);
      }
      card.child(
        div()
          .text_size(10.5)
          .text_color(DIM)
          .child("Click wire to pin scrollable monitor")
      );
      layers.push(card);
    }

    // 3e. Inline Path Suggestions Popup below `cat` / `file-input` / `glob-input` node when editing on canvas!
    if (inlineSugs && h.textEdit?.nodeId != null) {
      const edNode = (h.graph?.nodes || []).find(n => n.id === h.textEdit.nodeId);
      if (edNode) {
        const r = nodeScreenRect(edNode, h.camera);
        const popW = Math.max(220, Math.min(340, Math.round(r.w)));
        const popH = Math.min(200, 26 + Math.min(6, inlineSugs.length) * 28);
        const px = clamp(Math.round(r.x), 8, Math.max(8, w - popW - 8));
        const py = clamp(Math.round(r.y + r.h + 6), 8, Math.max(8, hPx - popH - 8));
        const box = v_flex()
          .id("mx-inline-path-sugs")
          .absolute()
          .left(px)
          .top(py)
          .w(popW)
          .p(6)
          .gap(2)
          .rounded(8)
          .bg("#0a1610f7")
          .border(1.5)
          .border_color(CYAN)
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_mouse_down("right", (_e, cx) => cx.stop_propagation())
          .on_scroll_wheel((_e, cx) => cx.stop_propagation())
          .child(div().px(6).text_size(10.5).font_weight(700).text_color(CYAN).child("PATH SUGGESTIONS · click to fill"));
        for (let i = 0; i < Math.min(6, inlineSugs.length); i++) {
          const sg = inlineSugs[i];
          box.child(
            h_flex()
              .id(`mx-csug-${i}`)
              .w_full()
              .px(7)
              .py(4)
              .gap(6)
              .rounded(4)
              .items_center()
              .bg(i === 0 ? alpha(CYAN, 0.16) : "#00000000")
              .cursor_pointer()
              .on_mouse_down("left", (_e, cx) => {
                cx.stop_propagation();
                h.pickPathSuggestion(sg, cx);
              })
              .child(div().flex_none().text_size(11.5).text_color(sg.is_dir ? AMBER : CYAN).child(sg.is_dir ? "📁" : "📄"))
              .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(WHITE).child(safeText(sg.path)))
          );
        }
        layers.push(box);
      }
    }

    // 3f. Herdr Files External Drag-and-Drop highlight ring on `cat` node or empty canvas!
    if (extDrop) {
      const t = extDrop.target;
      const firstPath = String(extDrop.paths?.[0] || "");
      const baseName = firstPath.split("/").filter(Boolean).pop() || firstPath;
      if (t.kind === "node" && t.node) {
        const r = nodeScreenRect(t.node, h.camera);
        layers.push(
          div()
            .absolute()
            .left(Math.round(r.x - 3))
            .top(Math.round(r.y - 3))
            .w(Math.round(r.w + 6))
            .h(Math.round(r.h + 6))
            .rounded(12)
            .bg(alpha(CYAN, 0.14))
            .border(2.5)
            .border_color(CYAN)
        );
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(r.x), 10, Math.max(10, w - 280)))
            .top(Math.max(8, Math.round(r.y - 34)))
            .px(10)
            .py(4.5)
            .rounded(6)
            .bg("#0a1712f2")
            .border(1.5)
            .border_color(CYAN)
            .text_size(12)
            .font_weight(700)
            .text_color(WHITE)
            .child(safeText(`📄 Drop onto ${t.node.name} [${t.field}] ← ${baseName}`))
        );
      } else if (t.kind === "canvas") {
        const pos = worldToScreen(t.gx * GRID_UNIT, t.gy * GRID_UNIT, h.camera);
        layers.push(
          div()
            .absolute()
            .left(clamp(Math.round(pos.x), 10, Math.max(10, w - 280)))
            .top(clamp(Math.round(pos.y), 10, Math.max(10, hPx - 40)))
            .px(12)
            .py(6)
            .rounded(7)
            .bg("#0a1712f2")
            .border(1.5)
            .border_color(CYAN)
            .text_size(12.5)
            .font_weight(700)
            .text_color(CYAN)
            .child(safeText(`📄 Release to create cat "${baseName}"`))
        );
      }
    }

    // 4. Bitwig 4-Mode Drop Indicator (used identically for Palette drags AND single-Node canvas drags!):
    //    - `empty_canvas` -> full module-sized ghost card snapped to grid
    //    - `module_edge`  -> ghost collapses into a tall vertical glowing insertion bar along that side
    //    - `single_port`  -> ghost collapses into a compact port-sized bounding box right on that jack
    //    - `module_body`  -> ghost collapses into a glowing swap/replace frame around the stationary node
    //    - `wire_splice`  -> ghost collapses into a compact glowing splice box on the wire midpoint
    const isSingleNodeDrag = drag?.kind === "node" && drag.moved && (!drag.draggedNodes || drag.draggedNodes.length <= 1) && !h.dragHoverCat;
    const isPalOrBlkDrag = (drag?.kind === "palette" || drag?.kind === "term_block") && drag.moved && drag.sy >= 0 && !h.dragHoverCat;
    const intent = (isSingleNodeDrag || isPalOrBlkDrag) ? drag.dropIntent : null;

    if ((isSingleNodeDrag || isPalOrBlkDrag) && (!intent || intent.kind === "empty_canvas")) {
      const z = h.camera.zoom;
      const isBlk = drag.kind === "term_block";
      const node = isSingleNodeDrag
        ? drag.node
        : isBlk
          ? {
              id: "ghost-blk",
              node_type: "block",
              name: `Block #${drag.termBlock.id}`,
              summary: drag.termBlock.cmd || "",
              family: "blocks",
              effect: "unknown",
              bash: drag.termBlock.cmd || "",
              ports_in: [{ id: "in", side: "in", kind: "stream", label: "stdin", connected: false }],
              ports_out: [
                { id: "out", side: "out", kind: "stream", label: "stdout", connected: false },
                { id: "status", side: "out", kind: "status", label: "exit", connected: false },
              ],
              controls: [],
              layout: [
                { kind: "label", text: truncate(drag.termBlock.cmd || "Terminal Block", 28) },
                { kind: "preview", lines: 2 },
              ],
              missing_bins: [],
              resizable: false,
            }
          : paletteNodeToCardModel(drag.paletteNode);
      const gwU = isSingleNodeDrag
        ? Math.max(14, drag.node.gw || 16)
        : isBlk
          ? 18
          : drag.paletteNode.default_gw || (node.node_type === "tap" ? 22 : node.node_type === "script" ? 18 : 16);
      const ghU = isSingleNodeDrag
        ? Math.max(8, drag.node.gh || 8)
        : isBlk
          ? 10
          : drag.paletteNode.default_gh || (node.node_type === "tap" ? 12 : node.node_type === "script" ? 10 : 8);
      const gwPx = Math.max(24, Math.round(gwU * GRID_UNIT * z));
      const ghPx = Math.max(14, Math.round(ghU * GRID_UNIT * z));
      const gx = intent?.snapGx ?? drag.snapGx;
      const gy = intent?.snapGy ?? drag.snapGy;
      const pos = gx != null && gy != null
        ? worldToScreen(gx * GRID_UNIT, gy * GRID_UNIT, h.camera)
        : { x: drag.sx - gwPx / 2, y: drag.sy - ghPx / 2 };

      // Subtle translucent footprint + passive `mode: "ghost"` card (zero GPUI ID collisions!)
      layers.push(
        div()
          .absolute()
          .left(Math.round(pos.x - 2))
          .top(Math.round(pos.y - 2))
          .w(gwPx + 4)
          .h(ghPx + 4)
          .rounded(Math.max(5, Math.round(12 * z)))
          .bg(alpha(CYAN, 0.06))
          .border(1)
          .border_color(alpha(CYAN, 0.22))
      );
      layers.push(
        renderUnifiedNodeCard({
          host: h,
          node,
          mode: "ghost",
          ghostKey: isSingleNodeDrag ? `n${drag.node.id}` : (isBlk ? `b${drag.termBlock.id}` : `p-${node.node_type}`),
          rect: { x: pos.x, y: pos.y, w: gwPx, h: ghPx },
          cam: h.camera,
          dragRole: "drag",
        })
      );
    }

    // 4b. Mode 2 (`module_edge`): Sleek Bitwig vertical rounded insertion slot (inset corners, quiet geometry!)
    if (intent?.kind === "module_edge" && intent.rect) {
      const dt = intent.dockTarget;
      const r = intent.rect;
      const z = h.camera.zoom;
      const wp = dt?.wirePreview;
      const col = dt?.autoWire && wp ? sigColor(wp.kind) : CYAN;
      const insetY = Math.max(4, Math.round(7 * z));
      const slotW = Math.max(8, Math.round(12 * z));
      const coreW = Math.max(2, Math.round(2.6 * z));
      const ex = Math.round(intent.edgeX);
      const topY = Math.round(r.y + insetY);
      const slotH = Math.max(20, Math.round(r.h - insetY * 2));

      // Soft recessed vertical capsule + crisp thin glowing inner hairline core
      layers.push(
        div()
          .absolute()
          .left(Math.round(ex - slotW / 2))
          .top(topY)
          .w(slotW)
          .h(slotH)
          .rounded(Math.max(4, Math.round(6 * z)))
          .bg(alpha(col, 0.2))
          .border(1)
          .border_color(alpha(col, 0.65))
          .flex()
          .items_center()
          .justify_center()
          .child(
            div()
              .w(coreW)
              .h(Math.max(12, slotH - Math.max(6, Math.round(10 * z))))
              .rounded_full()
              .bg(alpha(WHITE, 0.92))
          )
      );
    }

    // 4c. Mode 3 (`module_body`): Clean Bitwig recessed swap frame flush to the target module's bounds
    if (intent?.kind === "module_body" && intent.rect) {
      const r = intent.rect;
      const z = h.camera.zoom;
      const rad = Math.max(4, Math.round(11 * z));
      layers.push(
        div()
          .absolute()
          .left(Math.round(r.x))
          .top(Math.round(r.y))
          .w(Math.round(r.w))
          .h(Math.round(r.h))
          .rounded(rad)
          .bg(alpha(AMBER, 0.13))
          .border(Math.max(1.5, Math.round(2 * z)))
          .border_color(alpha(AMBER, 0.9))
          .flex()
          .items_start()
          .justify_end()
          .p(Math.max(3, Math.round(6 * z)))
          .child(
            div()
              .px(Math.max(5, Math.round(7 * z)))
              .py(Math.max(1.5, Math.round(2.5 * z)))
              .rounded(Math.max(3, Math.round(4.5 * z)))
              .bg("#1a1408eb")
              .border(1)
              .border_color(alpha(AMBER, 0.78))
              .text_size(Math.max(8, Math.round(10.5 * z)))
              .font_weight(700)
              .text_color(AMBER)
              .child(safeText(`⇄ ${intent.dragName}`))
          )
      );
    }

    // 4d. Mode 1 (`single_port`): Snug illuminated Bitwig port capsule hugging the jack + label!
    if (intent?.kind === "single_port") {
      const z = h.camera.zoom;
      const col = sigColor(intent.port.kind);
      const pillH = clamp(Math.round(22 * z), 16, 26);
      const dotSz = clamp(Math.round(9 * z), 6, 11);
      const lbl = safeText(intent.port.label || intent.port.id);
      const lblW = Math.round(Math.min(110, Math.max(32, lbl.length * 8.4 * z)));
      const pillW = dotSz + lblW + Math.round(22 * z);
      const isIn = intent.side === "in";
      const leftX = isIn
        ? Math.round(intent.x - Math.round(10 * z))
        : Math.round(intent.x - pillW + Math.round(10 * z));

      // Subtle outer glow halo + snug rounded socket capsule
      layers.push(
        div()
          .absolute()
          .left(leftX - 2)
          .top(Math.round(intent.y - pillH / 2) - 2)
          .w(pillW + 4)
          .h(pillH + 4)
          .rounded(Math.max(5, Math.round(7 * z)))
          .bg(alpha(col, 0.14))
      );
      layers.push(
        h_flex()
          .absolute()
          .left(leftX)
          .top(Math.round(intent.y - pillH / 2))
          .w(pillW)
          .h(pillH)
          .px(Math.max(4, Math.round(6 * z)))
          .gap(Math.max(3, Math.round(5 * z)))
          .items_center()
          .justify_center()
          .rounded(Math.max(4, Math.round(6 * z)))
          .bg(alpha("#091410", 0.92))
          .border(1.5)
          .border_color(col)
          .when(isIn, el =>
            el
              .child(div().w(dotSz).h(dotSz).flex_none().rounded_full().bg(col).border(1).border_color(WHITE))
              .child(div().flex_1().min_w(0).truncate().text_size(Math.max(8, Math.round(10.5 * z))).font_weight(700).text_color(WHITE).child(lbl))
          )
          .when(!isIn, el =>
            el
              .child(div().flex_1().min_w(0).truncate().text_size(Math.max(8, Math.round(10.5 * z))).font_weight(700).text_color(WHITE).child(lbl))
              .child(div().w(dotSz).h(dotSz).flex_none().rounded_full().bg(col).border(1).border_color(WHITE))
          )
      );
    }

    // 4e. Mode 4 (`wire_splice`): Compact glowing rounded splice socket on the wire midpoint
    if (intent?.kind === "wire_splice" && intent.wireTarget) {
      const wt = intent.wireTarget;
      const boxSz = 22;
      layers.push(
        div()
          .absolute()
          .left(Math.round(wt.x - boxSz / 2) - 3)
          .top(Math.round(wt.y - boxSz / 2) - 3)
          .w(boxSz + 6)
          .h(boxSz + 6)
          .rounded(8)
          .bg(alpha(CYAN, 0.16))
      );
      layers.push(
        div()
          .absolute()
          .left(Math.round(wt.x - boxSz / 2))
          .top(Math.round(wt.y - boxSz / 2))
          .w(boxSz)
          .h(boxSz)
          .rounded(6)
          .bg("#091612f0")
          .border(1.5)
          .border_color(CYAN)
          .flex()
          .items_center()
          .justify_center()
          .text_size(14)
          .font_weight(700)
          .text_color(WHITE)
          .child("+")
      );
    }

    // 7. Wire-drag / Ctrl-unplug magnetic port snap ring + tooltip
    if (drag?.highlight && (drag.kind === "wire" || drag.kind === "unplug")) {
      const s = drag.highlight;
      const rSize = 30;
      const col = sigColor(s.port.kind);
      layers.push(
        div()
          .absolute()
          .left(Math.round(s.x - rSize / 2))
          .top(Math.round(s.y - rSize / 2))
          .w(rSize)
          .h(rSize)
          .rounded_full()
          .bg(alpha(col, 0.34))
          .border(2.5)
          .border_color(WHITE)
          .flex()
          .items_center()
          .justify_center()
          .child(div().w(12).h(12).rounded_full().bg(col).border(1.5).border_color(WHITE))
      );

      const actionLabel =
        drag.kind === "unplug"
          ? `Re-route → ${safeText(s.node.name)} [${safeText(s.port.label)}]`
          : `Snapped → ${safeText(s.node.name)} [${safeText(s.port.label)}]`;

      layers.push(
        div()
          .absolute()
          .left(clamp(Math.round(s.x - 110), 8, w - 250))
          .top(Math.max(8, Math.round(s.y - 50)))
          .px(10)
          .py(5)
          .rounded(5)
          .bg("#0a140f")
          .border(1)
          .border_color(WHITE)
          .text_size(12.5)
          .font_weight(600)
          .text_color(FG)
          .child(actionLabel)
      );
    }

    const qaLayers = renderQuickAddPopup(h, w, hPx);
    for (let i = 0; i < qaLayers.length; i++) layers.push(qaLayers[i]);

    if (layers.length === 0) return div().w(0).h(0);
    return div()
      .id("mx-overlay-active")
      .relative()
      .size_full()
      .overflow_hidden()
      .children(layers);
  }
}

