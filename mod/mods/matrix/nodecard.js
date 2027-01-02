// Single-Source WYSIWYG Node Card Renderer:
//   - Used by BOTH `CanvasView` (live interactive grid) AND `PaletteView` (Mods Browser preview)!
//   - Uses exact mathematical port-slot coordinates (`portLocalY` + `cardPortMetrics`) matching
//     `portScreenPos()` 1:1 -> 0.0px drift between jacks, wires, spotlight rings, and hit-testing!
//   - Renders ALL declarative `node.kdl` layout items (`row`, `column`, `section`, `text`,
//     `path`/`file`/`glob`, `code`, `list`, `toggle`, `number`/`stepper`, `dropdown`/`select`,
//     `preview`, `tap`, `label`, `divider`, `visible_when`, and `missing_bins`).
import { div } from "gpui-kit";
import { h_flex, v_flex, Input } from "gpui-base";
import {
  CARD_BG, CARD_SEL, INPUT_BG, BORDER, BORDER_SUBTLE, BORDER_HI, MUTE_ACCENT,
  FG, MUTED, DIM, WHITE, CYAN, AMBER, GREEN, ORANGE, RED, VIOLET,
  EFFECT_META, sigColor, familyColor, alpha, cardPortMetrics, cardBodyHeight, resizeGripSize,
  portLocalY, portRailWidth, evalVisibleWhen, formatBytes, safeText, truncate,
} from "./theme.js";

const MUTE_BG = "#111614";
const MUTE_BORDER = "#3b4742";
const MUTE_GRAY = "#7a8882";

function portJack(size, borderW, col, connected, wireState) {
  if (wireState === "dim") {
    return div()
      .w(size)
      .h(size)
      .flex_none()
      .rounded_full()
      .bg("#060b08")
      .border(borderW)
      .border_color(alpha(col, 0.25));
  }
  if (wireState === "valid") {
    return div()
      .w(size)
      .h(size)
      .flex_none()
      .rounded_full()
      .bg(alpha(col, 0.45))
      .border(borderW)
      .border_color(WHITE);
  }
  return div()
    .w(size)
    .h(size)
    .flex_none()
    .rounded_full()
    .bg(connected ? col : "#060b08")
    .border(borderW)
    .border_color(col);
}

/**
 * Normalize a `PaletteNodeView` into the exact same card descriptor shape as a live `NodeView`
 * so `renderUnifiedNodeCard` renders 100% WYSIWYG cards in the Mods Browser!
 */
export function paletteNodeToCardModel(p) {
  const portsIn = Array.isArray(p.ports_in_view) ? p.ports_in_view : [];
  const portsOut = Array.isArray(p.ports_out_view) ? p.ports_out_view : [];
  return {
    id: `pal-${p.node_type}`,
    node_type: p.node_type,
    name: p.name,
    summary: p.summary,
    family: p.family,
    effect: p.effect,
    bash: p.cmd_hint || "",
    ports_in: portsIn,
    ports_out: portsOut,
    controls: p.controls || [],
    layout: p.layout || [],
    missing_bins: p.missing_bins || [],
    resizable: Boolean(p.resizable),
    is_user_node: Boolean(p.is_user_node),
    can_delete: Boolean(p.can_delete),
    has_factory_default: Boolean(p.has_factory_default),
    is_factory_override: Boolean(p.is_factory_override),
    kdl_source: p.kdl_source || "",
    run_sh: p.run_sh || "",
    readme_md: p.readme_md || "",
    bundle_dir: p.bundle_dir || null,
  };
}

/**
 * Shared WYSIWYG Node Card Renderer:
 *   mode = "canvas"  -> full live interactive grid card at absolute `(rect.x, rect.y, rect.w, rect.h)`
 *   mode = "palette" -> exact scaled miniature WYSIWYG preview card inside the Mods Browser shelf!
 *   mode = "ghost"   -> passive non-interactive drag ghost with unique `mx-ghost-...` IDs (zero ID collisions!)
 */
export function renderUnifiedNodeCard({
  host,
  node,
  mode = "canvas",
  rect,
  cam,
  dragRole = null,
  spotlight = null,
  selNodeSet = null,
  portMetrics = null,
  portWireStateFn = null,
  rawPaletteNode = null,
  ghostKey = null,
}) {
  const h = host;
  const isCanvas = mode === "canvas";
  const isGhost = mode === "ghost";
  const isPalette = mode === "palette";
  const z = cam.zoom;
  const rw = Math.max(18, Math.round(rect.w));
  const rh = Math.max(12, Math.round(rect.h));

  const selected = isCanvas && (selNodeSet ? selNodeSet.has(node.id) : h.sel.nodeIds.includes(node.id));
  const isLifted = isGhost || (isCanvas && dragRole === "drag");
  const isDragOrigin = isCanvas && dragRole === "origin";
  const isResizing = isCanvas && dragRole === "resize";
  const isPushed = isCanvas && dragRole === "push";
  const isNodeHovered = isCanvas && h.hoverTarget?.kind === "node" && h.hoverTarget.node?.id === node.id;

  const rawFamCol = familyColor(node.family);
  const eff = EFFECT_META[node.effect] || EFFECT_META.pure;
  const portsIn = node.ports_in || [];
  const portsOut = node.ports_out || [];
  const scope = isCanvas ? (h.graph?.scopes?.[node.id] || h.graph?.scopes?.[String(node.id)]) : null;
  const isTapNode = node.node_type === "tap" || (Array.isArray(node.layout) && node.layout.some(it => it.kind === "tap"));
  const isStartNode = node.node_type === "in";
  const isContainerNode = node.node_type === "container";
  const isOutNode = node.node_type === "out";
  const isDetachedOut = isCanvas && isOutNode && !portsIn.some(p => p.connected);
  const isBypassed = isCanvas && Boolean(node.bypassed);
  const isUnrouted = isCanvas && !isBypassed && Boolean(node.unrouted);
  const isSoloed = isCanvas && Boolean(node.gated);
  const hasBreakpoint = isCanvas && Boolean(node.breakpoint);
  const debugState = isCanvas ? (node.debug_state || null) : null;
  const cacheState = isCanvas ? (node.cache_state || "idle") : "idle";
  const canBreakpoint = isCanvas && !isStartNode && !isOutNode && !isContainerNode && !isTapNode;
  const needsTrigger = isCanvas && Boolean(node.needs_trigger);
  const missingBins = Array.isArray(node.missing_bins) ? node.missing_bins : [];
  const hasMissingBin = missingBins.length > 0;
  const lifecycle = scope?.lifecycle || (isBypassed ? "muted" : "idle");
  const isGated = isCanvas && !isBypassed && !isSoloed && lifecycle === "gated";
  const isStale = isCanvas && !isBypassed && !isGated && cacheState === "stale";
  const hasError = isCanvas && !isBypassed && !isGated && (
    Boolean(node.has_error)
    || lifecycle === "done_err"
    || Boolean(scope?.exit_failed)
  );
  const hasWarning = isCanvas && !hasError && !isBypassed && !isGated && (
    Boolean(node.has_warning) || isDetachedOut || hasMissingBin
  );

  const famCol = isSoloed
    ? CYAN
    : isBypassed
      ? MUTE_ACCENT
      : hasError
        ? RED
        : hasWarning
          ? AMBER
          : isContainerNode
            ? CYAN
            : isStartNode
              ? GREEN
              : isOutNode
                ? CYAN
                : isGated
                  ? "#3c4b44"
                  : isUnrouted
                    ? alpha(rawFamCol, 0.52)
                    : rawFamCol;

  const { borderW, padOuter, dotSize, headerH, footerH } = portMetrics || cardPortMetrics(cam);
  const cardRadius = Math.max(4, Math.round(11 * z));
  const dotBorder = Math.max(1, Math.round(2 * z));
  const titleFs = Math.max(7, 15 * z);
  const summaryFs = Math.max(6, 12 * z);
  const tagFs = Math.max(6, 11 * z);
  const portFs = Math.max(6.5, 11.5 * z);
  const footFs = Math.max(6.5, 11.5 * z);

  // ---- Header Bar -----------------------------------------------------------
  const headerRight = h_flex()
    .flex_none()
    .items_center()
    .gap(Math.max(1.5, 4.5 * z));

  if (isCanvas) {
    if (debugState === "paused_bp") {
      headerRight.child(pillBadge("● PAUSED", RED, RED, alpha(RED, 0.24), tagFs, z, true));
    } else if (debugState === "waiting_pty") {
      headerRight.child(pillBadge("⌨ PTY", VIOLET, VIOLET, alpha(VIOLET, 0.26), tagFs, z, true));
    } else if (debugState === "next") {
      headerRight.child(pillBadge("▶ NEXT", CYAN, CYAN, alpha(CYAN, 0.22), tagFs, z, true));
    } else if (debugState === "done") {
      headerRight.child(pillBadge("✓", GREEN, alpha(GREEN, 0.7), alpha(GREEN, 0.2), tagFs, z, true));
    }
    if (hasError || hasWarning) {
      const hintCol = hasError ? RED : AMBER;
      headerRight.child(
        div()
          .id(`mx-card-diag-${node.id}`)
          .px(Math.max(2.5, 5.5 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(hintCol, 0.24))
          .border(Math.max(0.5, 1 * z))
          .border_color(hintCol)
          .text_size(tagFs)
          .font_weight(700)
          .text_color(hintCol)
          .child("!")
      );
    }
    if (isSoloed) {
      headerRight.child(pillBadge("⇥ GATE", CYAN, CYAN, alpha(CYAN, 0.28), tagFs, z, true));
    } else if (isGated) {
      headerRight.child(pillBadge("⊘ gated", alpha(AMBER, 0.85), alpha(AMBER, 0.35), alpha(AMBER, 0.12), tagFs, z, false));
    } else if (isBypassed) {
      headerRight.child(pillBadge("muted", MUTE_GRAY, MUTE_BORDER, alpha(MUTE_GRAY, 0.16), tagFs, z, false));
    } else if (isStale) {
      headerRight.child(pillBadge("STALE", AMBER, AMBER, alpha(AMBER, 0.24), tagFs, z, true));
    } else if (needsTrigger) {
      headerRight.child(pillBadge("⚡ Play", AMBER, AMBER, alpha(AMBER, 0.22), tagFs, z, true));
    } else if (node.node_type === "block") {
      const isPinned = node.source_mode === "pinned" && node.has_spool;
      const col = isPinned ? AMBER : CYAN;
      headerRight.child(pillBadge(isPinned ? "PINNED" : "LIVE", col, alpha(col, 0.6), alpha(col, 0.18), tagFs, z, true));
    } else if (isContainerNode) {
      const rc = scope?.exit_code ?? 0;
      const rcCol = rc === 0 ? GREEN : RED;
      headerRight.child(pillBadge(`exit ${rc}`, rcCol, alpha(rcCol, 0.65), alpha(rcCol, 0.16), tagFs, z, true));
      headerRight.child(pillBadge("locked", CYAN, alpha(CYAN, 0.55), alpha(CYAN, 0.16), tagFs, z, false));
    } else if (node.pin_label) {
      headerRight.child(pillBadge("pinned", CYAN, alpha(CYAN, 0.55), alpha(CYAN, 0.18), tagFs, z, false));
    } else if (isUnrouted) {
      headerRight.child(pillBadge("unrouted", MUTED, BORDER, alpha(DIM, 0.22), tagFs, z, false));
    } else if (isStartNode) {
      headerRight.child(pillBadge("▶ IN", GREEN, alpha(GREEN, 0.7), alpha(GREEN, 0.22), tagFs, z, true));
    } else if (isOutNode) {
      const outCol = isDetachedOut ? AMBER : CYAN;
      headerRight.child(pillBadge("⇥ OUT", outCol, alpha(outCol, 0.75), alpha(outCol, 0.22), tagFs, z, true));
    } else if (!node.can_dive && !node.can_split) {
      headerRight.child(
        div()
          .px(Math.max(2, 6 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(isTapNode ? CYAN : eff.color, 0.16))
          .text_size(tagFs)
          .font_weight(600)
          .text_color(isTapNode ? CYAN : eff.color)
          .child(isTapNode ? (isNodeHovered ? "dbl-click size" : "tap") : eff.label)
      );
    }

    if (!isBypassed && !isGated && node.can_dive) {
      headerRight.child(
        div()
          .id(`mx-dive-${node.id}`)
          .px(Math.max(2, 6.5 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(VIOLET, 0.24))
          .border(Math.max(0.5, 1.1 * z))
          .border_color(alpha(VIOLET, 0.85))
          .text_size(tagFs)
          .font_weight(700)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_ev, cx) => {
            cx.stop_propagation();
            h.diveSubGrid(node.id, null, cx);
          })
          .child("↘ Dive")
      );
    }
    if (!isBypassed && !isGated && node.can_split) {
      headerRight.child(
        div()
          .id(`mx-split-${node.id}`)
          .px(Math.max(2, 7 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(AMBER, 0.22))
          .border(Math.max(0.5, 1 * z))
          .border_color(alpha(AMBER, 0.75))
          .text_size(tagFs)
          .font_weight(600)
          .text_color(AMBER)
          .cursor_pointer()
          .on_mouse_down("left", (_ev, cx) => {
            cx.stop_propagation();
            h.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
          })
          .child("Split")
      );
    }
    const showHoverTools = isNodeHovered || selected;
    if (!isStartNode && !isOutNode && !isContainerNode && !isBypassed && z >= 0.42 && (showHoverTools || isStale)) {
      const runCol = isStale ? AMBER : GREEN;
      headerRight.child(
        div()
          .id(`mx-card-run-${node.id}`)
          .px(Math.max(2, 5.5 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(runCol, isStale ? 0.26 : 0.16))
          .border(Math.max(0.5, 1 * z))
          .border_color(alpha(runCol, isStale ? 0.9 : 0.65))
          .text_size(tagFs)
          .font_weight(700)
          .text_color(isStale ? WHITE : runCol)
          .cursor_pointer()
          .on_mouse_down("left", (_ev, cx) => {
            cx.stop_propagation();
            h.runNode(node.id, cx);
          })
          .child("▶")
      );
    }
    if (!isStartNode && !isOutNode && !isContainerNode && z >= 0.42) {
      const edOpen = Boolean(h.isNvimEditorOpenForNode?.(node.id));
      if (showHoverTools || edOpen) {
        headerRight.child(
          div()
            .id(`mx-card-edit-${node.id}`)
            .px(Math.max(2, 5.5 * z))
            .py(Math.max(0.5, 1.5 * z))
            .rounded(Math.max(1.5, 4 * z))
            .bg(edOpen ? alpha(CYAN, 0.28) : alpha(INPUT_BG, 0.78))
            .border(Math.max(0.5, 1 * z))
            .border_color(edOpen ? CYAN : alpha(BORDER, 0.8))
            .text_size(tagFs)
            .font_weight(700)
            .text_color(edOpen ? WHITE : MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_ev, cx) => {
              cx.stop_propagation();
              h.openFloatingEditor(node, { tab: "bash" }, cx);
            })
            .child("✎")
        );
      }
    }
    if (z >= 0.42) {
      const helpOpen = Boolean(h.isNvimEditorOpenForNode?.(node.id, "help"));
      if (showHoverTools || helpOpen) {
        headerRight.child(
          div()
            .id(`mx-card-help-${node.id}`)
            .px(Math.max(2, 5 * z))
            .py(Math.max(0.5, 1.5 * z))
            .rounded(Math.max(1.5, 4 * z))
            .bg(helpOpen ? alpha(AMBER, 0.24) : alpha(INPUT_BG, 0.78))
            .border(Math.max(0.5, 1 * z))
            .border_color(helpOpen ? AMBER : alpha(BORDER, 0.8))
            .text_size(tagFs)
            .font_weight(700)
            .text_color(helpOpen ? AMBER : MUTED)
            .cursor_pointer()
            .on_mouse_down("left", (_ev, cx) => {
              cx.stop_propagation();
              h.openFloatingEditor(node, { tab: "help" }, cx);
            })
            .child("?")
        );
      }
    }
  } else {
    // Palette preview header actions: missing-bin `!`, edited/effect badge + quick-edit `✎` + delete `×`
    if (hasMissingBin) {
      headerRight.child(pillBadge("!", AMBER, AMBER, alpha(AMBER, 0.22), tagFs, z, true));
    }
    if (node.is_factory_override) {
      headerRight.child(pillBadge("edited", AMBER, alpha(AMBER, 0.5), alpha(AMBER, 0.18), tagFs, z, false));
    } else if (isStartNode) {
      headerRight.child(pillBadge("▶ IN", GREEN, alpha(GREEN, 0.65), alpha(GREEN, 0.18), tagFs, z, true));
    } else if (isOutNode) {
      headerRight.child(pillBadge("⇥ OUT", CYAN, alpha(CYAN, 0.65), alpha(CYAN, 0.18), tagFs, z, true));
    } else {
      headerRight.child(
        div()
          .px(Math.max(2.5, 5.5 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(2, 4 * z))
          .bg(alpha(isTapNode ? CYAN : eff.color, 0.16))
          .text_size(tagFs)
          .font_weight(600)
          .text_color(isTapNode ? CYAN : eff.color)
          .child(isTapNode ? "tap" : eff.label)
      );
    }
    if (isPalette && !isStartNode && !isOutNode) {
      headerRight.child(
        div()
          .id(`mx-pal-edit-${node.node_type}`)
          .px(Math.max(3, 5 * z))
          .py(Math.max(0.5, 1.5 * z))
          .rounded(Math.max(2, 4 * z))
          .bg(alpha(INPUT_BG, 0.92))
          .border(1)
          .border_color(BORDER_SUBTLE)
          .text_size(tagFs)
          .font_weight(700)
          .text_color(MUTED)
          .cursor_pointer()
          .on_mouse_down("left", (_ev, cx) => {
            cx.stop_propagation();
            h.openFloatingEditorForPaletteNode(rawPaletteNode || node, cx);
          })
          .child("✎")
      );
    }
  }

  const bpSz = Math.max(5, Math.round(9 * z));
  const showBpDot = canBreakpoint && z >= 0.42 && (hasBreakpoint || isNodeHovered || selected);
  const headerTintBg = isLifted
    ? alpha(famCol, 0.14)
    : isBypassed || isGated || isDragOrigin
      ? alpha("#121a16", 0.65)
      : alpha(famCol, selected ? 0.18 : 0.11);
  const header = h_flex()
    .w_full()
    .h(headerH)
    .flex_none()
    .px(Math.max(3, 10 * z))
    .gap(Math.max(2, 6 * z))
    .items_center()
    .justify_between()
    .bg(headerTintBg)
    .border_b(Math.max(0.5, 1 * z))
    .border_color(isBypassed || isGated ? BORDER_SUBTLE : selected ? alpha(famCol, 0.5) : alpha(famCol, 0.22))
    .child(
      h_flex()
        .items_center()
        .gap(Math.max(2, 5.5 * z))
        .flex_1()
        .min_w(0)
        .overflow_hidden()
        .when(showBpDot, el =>
          el.child(
            div()
              .id(`mx-bp-${node.id}`)
              .w(bpSz + Math.max(2, Math.round(4 * z)))
              .h(bpSz + Math.max(2, Math.round(4 * z)))
              .flex_none()
              .rounded_full()
              .flex()
              .items_center()
              .justify_center()
              .bg(hasBreakpoint ? alpha(RED, 0.24) : "#00000000")
              .hover(s => s.bg(alpha(RED, 0.22)))
              .cursor_pointer()
              .on_mouse_down("left", (_ev, cx) => {
                cx.stop_propagation();
                h.toggleBreakpoint(node.id, cx);
              })
              .child(
                div()
                  .w(bpSz)
                  .h(bpSz)
                  .rounded_full()
                  .bg(hasBreakpoint ? RED : "#00000000")
                  .border(Math.max(1, Math.round(1.3 * z)))
                  .border_color(hasBreakpoint ? WHITE : alpha(MUTED, 0.42))
              )
          )
        )
        .when(!showBpDot && !isLifted && z >= 0.42, el =>
          el.child(
            div()
              .w(Math.max(4, Math.round(6 * z)))
              .h(Math.max(4, Math.round(6 * z)))
              .flex_none()
              .rounded_full()
              .bg(isBypassed || isGated ? DIM : alpha(famCol, 0.9))
          )
        )
        .child(
          div()
            .flex_none()
            .text_size(titleFs)
            .font_weight(700)
            .text_color(isBypassed ? MUTE_GRAY : WHITE)
            .child(safeText(node.name))
        )
        .when(Boolean(node.summary) && !isContainerNode && z >= 0.52, el =>
          el.child(
            div()
              .flex_1()
              .min_w(0)
              .truncate()
              .text_size(summaryFs)
              .text_color(isBypassed ? "#54605a" : MUTED)
              .child(safeText(node.summary))
          )
        )
    )
    .child(headerRight);

  // ---- Body Row with Mathematically Exact Absolute Port Rails (0.0px drift!) ----
  const bodyH = cardBodyHeight(rh, cam);
  const hidePortLabels = isTapNode;
  const leftRailW = portRailWidth(portsIn, z, padOuter, dotSize, hidePortLabels);
  const rightRailW = portRailWidth(portsOut, z, padOuter, dotSize, hidePortLabels);
  const portRowH = Math.max(dotSize + 2, Math.round(18 * z));

  const buildPortRail = (side, ports, railW) => {
    if (!ports.length) return null;
    const isIn = side === "in";
    const rail = div().relative().flex_none().w(railW).h(bodyH);
    for (let i = 0; i < ports.length; i++) {
      const p = ports[i];
      const pCol = isBypassed ? MUTE_GRAY : sigColor(p.kind);
      const wState = isCanvas && portWireStateFn ? portWireStateFn(node, p, side, spotlight) : "normal";
      const cy = Math.round(portLocalY(i, ports.length, bodyH));
      const labelEl = !hidePortLabels
        ? div()
            .text_size(portFs)
            .font_weight(wState === "valid" ? 700 : 500)
            .text_color(
              wState === "dim"
                ? alpha(DIM, 0.35)
                : wState === "valid"
                  ? WHITE
                  : isBypassed
                    ? "#5c6862"
                    : p.connected ? WHITE : MUTED
            )
            .whitespace_nowrap()
            .child(truncate(p.label, 10))
        : null;
      const jackEl = portJack(dotSize, dotBorder, pCol, Boolean(p.connected), wState);
      let row = h_flex()
        .absolute()
        .top(Math.round(cy - portRowH / 2))
        .h(portRowH)
        .items_center()
        .gap(Math.max(1.5, 5.5 * z));
      row = isIn ? row.left(padOuter).child(jackEl) : row.right(padOuter);
      if (labelEl) row = row.child(labelEl);
      if (!isIn) row = row.child(jackEl);
      if (isCanvas) {
        row = row
          .id(`mx-port-${node.id}-${side}-${p.id}`)
          .cursor_crosshair()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.onPortMouseDown(node, p, side, ev, cx);
          });
      }
      rail.child(row);
    }
    return rail;
  };
  const leftRail = buildPortRail("in", portsIn, leftRailW);
  const rightRail = buildPortRail("out", portsOut, rightRailW);

  const centerBody = isTapNode
    ? renderTapFaceplate(h, node, bodyH, cam, scope, isCanvas)
    : isContainerNode
      ? renderContainerFaceplate(node, cam, scope)
      : isStartNode
        ? renderInFaceplate(h, node, cam, scope, isCanvas)
        : renderKdlFaceplate(h, node, cam, famCol, scope, isBypassed, isCanvas);

  const bodyRow = h_flex()
    .w_full()
    .h(bodyH)
    .flex_none()
    .overflow_hidden()
    .items_center()
    .when(Boolean(leftRail), el => el.child(leftRail))
    .child(centerBody)
    .when(Boolean(rightRail), el => el.child(rightRail));

  // ---- Footer Strip ---------------------------------------------------------
  const hasErr = hasError;
  const ledCol = !isCanvas
    ? (hasMissingBin ? AMBER : alpha(famCol, 0.75))
    : isBypassed
      ? MUTE_ACCENT
      : isGated
        ? alpha(AMBER, 0.55)
        : isStale
          ? AMBER
          : scope?.pinned
            ? CYAN
            : needsTrigger
              ? AMBER
              : node.effect === "changes"
                ? ORANGE
                : hasErr
                  ? RED
                  : hasWarning
                    ? AMBER
                    : lifecycle === "done_ok" || scope?.exit_code === 0
                      ? GREEN
                      : DIM;
  const msText = isCanvas && !isBypassed && !isGated && scope?.duration_ms != null ? `${scope.duration_ms}ms` : "";
  const statusText = !isCanvas
    ? (node.bash || node.summary || node.node_type)
    : isBypassed
      ? "muted · pass-through"
      : isGated
        ? `⊘ ${scope?.status_text || "gated"}`
        : isStale
          ? `stale · ${scope?.out_lines != null ? `${scope.out_lines} ln` : (scope?.status_text || "cached")}`
          : needsTrigger
            ? "Press Play"
            : (scope?.status_text || node.badge || truncate(node.bash, 30));
  const statusCol = !isCanvas
    ? DIM
    : isBypassed
      ? "#5c6862"
      : isGated
        ? alpha(AMBER, 0.72)
        : isStale
          ? AMBER
          : hasErr
            ? RED
            : hasWarning
              ? AMBER
              : needsTrigger
                ? AMBER
                : node.effect === "changes"
                  ? ORANGE
                  : lifecycle === "done_ok" || scope?.out_lines > 0
                    ? GREEN
                    : DIM;
  const ledSz = Math.max(3, Math.round(7 * z));

  const footer = h_flex()
    .w_full()
    .h(footerH)
    .flex_none()
    .px(Math.max(3, 10 * z))
    .gap(Math.max(2, 6 * z))
    .items_center()
    .justify_between()
    .border_t(Math.max(0.5, 1 * z))
    .border_color(BORDER_SUBTLE)
    .child(
      h_flex()
        .flex_1()
        .min_w(0)
        .items_center()
        .gap(Math.max(2, 6 * z))
        .child(div().w(ledSz).h(ledSz).flex_none().rounded_full().bg(ledCol))
        .child(
          div()
            .flex_1()
            .min_w(0)
            .truncate()
            .text_size(footFs)
            .text_color(statusCol)
            .child(safeText(statusText || node.bash || ""))
        )
    )
    .when(Boolean(msText), el =>
      el.child(
        div()
          .flex_none()
          .pr(node.resizable ? Math.max(6, 14 * z) : 0)
          .text_size(Math.max(6, 10.5 * z))
          .text_color(DIM)
          .child(msText)
      )
    );

  const cardBg = isLifted
    ? alpha(CARD_BG, 0.72)
    : isResizing
      ? "#15261e"
      : isDragOrigin
        ? alpha("#080e0b", 0.78)
        : selected
          ? (isBypassed ? "#141b17" : CARD_SEL)
          : isBypassed
            ? MUTE_BG
            : isGated
              ? "#0a0f0d"
              : isUnrouted
                ? "#0c130f"
                : isContainerNode
                  ? "#091310"
                  : isStartNode
                    ? "#0a1611"
                    : isDetachedOut
                      ? "#141109"
                      : isOutNode
                        ? "#091518"
                        : isTapNode
                          ? "#09120e"
                          : node.is_frame
                            ? alpha("#151123", 0.96)
                            : CARD_BG;

  // Bitwig hardware restraint: calm dark matte border at rest, lighting up crisply on
  // hover / selection / error / breakpoint / active step / drag ghost!
  const cardBorderCol = isLifted
    ? alpha(CYAN, 0.78)
    : isResizing
      ? alpha(CYAN, 0.9)
      : isDragOrigin
        ? alpha(BORDER_HI, 0.32)
        : debugState === "paused_bp"
          ? RED
          : debugState === "waiting_pty"
            ? VIOLET
            : debugState === "next"
              ? CYAN
              : isSoloed
                ? CYAN
                : isPushed
                  ? AMBER
                  : selected
                    ? alpha(WHITE, 0.9)
                    : hasError
                      ? alpha(RED, 0.85)
                      : isStale
                        ? alpha(AMBER, 0.74)
                        : hasWarning || hasMissingBin
                          ? alpha(AMBER, 0.72)
                        : isNodeHovered
                          ? alpha(famCol, 0.75)
                          : isBypassed
                            ? MUTE_BORDER
                            : isGated
                              ? "#222e28"
                              : isUnrouted
                                ? "#1d2b24"
                                : isContainerNode || isStartNode || isOutNode
                                  ? alpha(famCol, 0.48)
                                  : node.effect === "changes"
                                    ? alpha(ORANGE, 0.52)
                                    : isTapNode
                                      ? alpha(CYAN, 0.42)
                                      : alpha(famCol, 0.3);

  const innerCol = v_flex()
    .size_full()
    .child(header)
    .child(bodyRow)
    .child(footer);

  if (isGhost) {
    return div()
      .id(`mx-ghost-${ghostKey ?? node.id ?? node.node_type ?? "card"}`)
      .absolute()
      .left(Math.round(rect.x))
      .top(Math.round(rect.y))
      .w(rw)
      .h(rh)
      .rounded(cardRadius)
      .bg(cardBg)
      .border(borderW)
      .border_color(cardBorderCol)
      .overflow_hidden()
      .child(innerCol);
  }

  if (!isCanvas) {
    return div()
      .id(`mx-pal-${node.node_type}`)
      .w(rw)
      .h(rh)
      .flex_none()
      .rounded(cardRadius)
      .bg(cardBg)
      .border(borderW)
      .border_color(cardBorderCol)
      .overflow_hidden()
      .cursor_grab()
      .on_mouse_down("left", (ev, cx) => {
        h.startPaletteDrag(rawPaletteNode || node, ev, cx);
      })
      .on_mouse_down("right", (ev, cx) => {
        cx.stop_propagation();
        h.openPaletteNodeMenu(rawPaletteNode || node, ev, cx);
      })
      .child(innerCol);
  }

  const isResizeCornerHot = isResizing || (h.hoverTarget?.kind === "resize" && h.hoverTarget.node?.id === node.id);
  const gripSz = resizeGripSize(z);

  const card = div()
    .id(`mx-node-${node.id}`)
    .absolute()
    .left(Math.round(rect.x))
    .top(Math.round(rect.y))
    .w(rw)
    .h(rh)
    .rounded(cardRadius)
    .bg(cardBg)
    .border(borderW)
    .border_color(cardBorderCol)
    .overflow_hidden()
    .on_mouse_down("left", (ev, cx) => {
      if (ev?.modifiers?.alt) return;
      cx.stop_propagation();
      h.startNodeDrag(node, ev, cx);
    })
    .child(innerCol)
    .when(Boolean(node.resizable), el =>
      el.child(
        div()
          .id(`mx-resize-${node.id}`)
          .absolute()
          .right(0)
          .bottom(0)
          .w(gripSz)
          .h(gripSz)
          .flex()
          .items_end()
          .justify_end()
          .pr(Math.max(2, 3.5 * z))
          .pb(Math.max(1.5, 2.5 * z))
          .bg(isResizeCornerHot ? alpha(CYAN, 0.22) : "#00000000")
          .cursor_nwse_resize()
          .on_mouse_down("left", (ev, cx) => {
            cx.stop_propagation();
            h.startNodeResizeDrag(node, ev, cx);
          })
          .child(
            div()
              .text_size(Math.max(7, 10.5 * z))
              .font_weight(700)
              .text_color(isResizeCornerHot ? CYAN : alpha(MUTED, 0.65))
              .child("◢")
          )
      )
    );

  return (isLifted || isResizing) ? card.cursor_grabbing() : card.cursor_grab();
}

function pillBadge(label, textCol, borderCol, bgCol, fs, z, bold) {
  return div()
    .px(Math.max(2, 6 * z))
    .py(Math.max(0.5, 1.5 * z))
    .rounded(Math.max(1.5, 4 * z))
    .bg(bgCol)
    .border(Math.max(0.5, 1 * z))
    .border_color(borderCol)
    .text_size(fs)
    .font_weight(bold ? 700 : 600)
    .text_color(textCol)
    .child(label);
}

function renderInFaceplate(h, node, cam, scope, isCanvas) {
  const z = cam.zoom;
  const cwdDisplay = scope?.out_head?.[0] || h?.graph?.cwd || "~/project";
  const cwdChanged = Boolean(h?.graph?.orig_cwd && h?.graph?.cwd && h.graph.cwd !== h.graph.orig_cwd);
  const isEd = Boolean(
    isCanvas &&
    h.textEdit &&
    h.textEdit.kind === "session_cwd" &&
    h.textEdit.inline &&
    h.textEdit.state
  );

  const cwdSlot = isEd
    ? h_flex()
        .id(`mx-in-cwd-ed-${node.id}`)
        .w_full()
        .h(Math.max(18, Math.round(24 * z)))
        .px(Math.max(2, 6 * z))
        .gap(Math.max(2, 4 * z))
        .items_center()
        .rounded(Math.max(2, 5 * z))
        .bg("#050d09")
        .border(Math.max(1, 1.5 * z))
        .border_color(CYAN)
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down("left", (_ev, cx) => cx.stop_propagation())
        .child(
          div()
            .flex_1()
            .min_w(0)
            .h_full()
            .flex()
            .items_center()
            .child(Input.new(h.textEdit.state).w_full().h_full().text_size(Math.max(8, 11.5 * z)).text_color(WHITE))
        )
    : (() => {
        let box = div()
          .w_full()
          .px(Math.max(2, 7 * z))
          .py(Math.max(1.5, 3.5 * z))
          .rounded(Math.max(2, 5 * z))
          .bg("#06100b")
          .border(Math.max(0.5, 1 * z))
          .border_color(cwdChanged ? CYAN : alpha(GREEN, 0.42))
          .text_size(Math.max(6.5, 11.5 * z))
          .font_weight(600)
          .text_color(cwdChanged ? CYAN : GREEN)
          .truncate()
          .child(safeText(cwdDisplay));
        if (isCanvas && z >= 0.45) {
          box = box
            .id(`mx-in-cwd-${node.id}`)
            .cursor_text()
            .on_mouse_down("left", (ev, cx) => {
              if (ev?.modifiers?.alt) return;
              cx.stop_propagation();
              h.beginInCwdEdit(node, true, cx);
            });
        }
        return box;
      })();

  return v_flex()
    .flex_1()
    .min_w(0)
    .h_full()
    .px(Math.max(2, 7 * z))
    .py(Math.max(2, 5 * z))
    .gap(Math.max(1.5, 4 * z))
    .justify_center()
    .overflow_hidden()
    .child(
      div()
        .text_size(Math.max(6, 10.5 * z))
        .font_weight(600)
        .text_color(cwdChanged ? CYAN : MUTED)
        .truncate()
        .child(isCanvas ? (cwdChanged ? "Scoped cwd (click to edit)" : "Inherited cwd (click to edit)") : "Env · cwd · args")
    )
    .child(cwdSlot);
}

function renderTapFaceplate(h, node, bodyH, cam, scope, isCanvas) {
  const z = cam.zoom;
  const padX = Math.max(2.5, 8.5 * z);
  const padY = Math.max(2, 6 * z);
  const lineFs = Math.max(6, 12 * z);
  const metaFs = Math.max(5.5, 10.5 * z);

  if (!isCanvas) {
    // Clean miniature Tap screen preview in Mods Browser
    return v_flex()
      .flex_1()
      .min_w(0)
      .h_full()
      .py(Math.max(2, 5 * z))
      .px(Math.max(1.5, 4 * z))
      .child(
        v_flex()
          .size_full()
          .px(padX)
          .py(padY)
          .gap(Math.max(1, 2.5 * z))
          .rounded(Math.max(2, 6 * z))
          .bg("#050a07")
          .border(Math.max(0.5, 1 * z))
          .border_color(alpha(CYAN, 0.45))
          .overflow_hidden()
          .child(
            h_flex()
              .w_full()
              .justify_between()
              .items_center()
              .pb(Math.max(1, 2 * z))
              .border_b(Math.max(0.5, 0.8 * z))
              .border_color(BORDER_SUBTLE)
              .child(div().text_size(metaFs).font_weight(700).text_color(CYAN).child("LIVE TAP"))
              .child(div().text_size(metaFs).text_color(DIM).child("Wrap · #"))
          )
          .child(div().text_size(lineFs).text_color(GREEN).truncate().child("▸ stdout stream…"))
          .child(div().text_size(lineFs).text_color(MUTED).truncate().child("  live scrollable lines"))
      );
  }

  const outLines = scope?.out_head || [];
  const errLines = scope?.stderr_head || [];
  const code = scope?.exit_code;
  const bytesTxt = scope ? formatBytes(scope.out_bytes || 0) : "";
  const smode = scope?.scope_mode || "stream";
  const modeCol = smode === "stderr"
    ? RED
    : smode === "value"
      ? AMBER
      : smode === "status"
        ? (code === 0 ? GREEN : RED)
        : CYAN;
  const modeTag = smode === "stderr"
    ? "STDERR"
    : smode === "value"
      ? "LATCH"
      : smode === "status"
        ? "LOGIC"
        : code != null
          ? `EXIT ${code}`
          : "IDLE";

  const combined = [];
  if (smode === "stderr") {
    for (let i = 0; i < errLines.length; i++) combined.push({ err: true, text: errLines[i] });
  } else {
    for (let i = 0; i < errLines.length; i++) combined.push({ err: true, text: errLines[i] });
    for (let i = 0; i < outLines.length; i++) combined.push({ err: false, text: outLines[i] });
  }

  const opts = h.getTapOpts(node.id);
  const wrapOn = Boolean(opts.wrap);
  const numsOn = Boolean(opts.lineNums);
  const copiedFresh = Boolean(opts.copiedAt && Date.now() - opts.copiedAt < 1200);

  const innerH = Math.max(36, bodyH - 12 * z);
  const headerRowH = Math.max(14, 24 * z);
  const rowStep = Math.max(9.5, (wrapOn ? 22 : 16.5) * z);
  const VISIBLE = Math.max(3, Math.min(40, Math.floor((innerH - headerRowH - padY * 2) / rowStep)));
  const maxS = Math.max(0, combined.length - VISIBLE);
  const curS = Math.max(0, Math.min(maxS, h.scopeScroll?.[node.id] || 0));

  const screen = v_flex()
    .id(`mx-scope-scr-${node.id}`)
    .relative()
    .flex_1()
    .w_full()
    .min_h(0)
    .px(padX)
    .py(padY)
    .gap(Math.max(0.5, 2.2 * z))
    .rounded(Math.max(2, 6 * z))
    .bg("#050a07")
    .border(Math.max(0.5, 1 * z))
    .border_color(alpha(modeCol, 0.42))
    .overflow_hidden()
    .on_scroll_wheel((ev, cx) => {
      if (maxS <= 0) return;
      cx.stop_propagation();
      const dy = Number(ev?.delta?.y ?? 0);
      if (dy !== 0) h.scrollScopeCard(node.id, dy, maxS, cx);
    });

  const rangeTxt = smode === "status"
    ? (scope?.duration_ms != null ? `${scope.duration_ms}ms` : "pulse")
    : smode === "value"
      ? `${outLines.length} val`
      : maxS > 0
        ? `${curS + 1}–${Math.min(combined.length, curS + VISIBLE)}/${combined.length}`
        : combined.length > 0
          ? `${combined.length} ln${bytesTxt ? " · " + bytesTxt : ""}`
          : "wire any port";

  const ctrlPill = (id, label, active, onClick) =>
    div()
      .id(id)
      .px(Math.max(2, 4.5 * z))
      .py(Math.max(0.5, 1 * z))
      .rounded(Math.max(1.5, 3 * z))
      .bg(active ? alpha(CYAN, 0.24) : "#0c1712")
      .border(Math.max(0.5, 0.8 * z))
      .border_color(active ? CYAN : BORDER_SUBTLE)
      .text_size(Math.max(5.5, 9.5 * z))
      .font_weight(active ? 700 : 500)
      .text_color(active ? WHITE : MUTED)
      .cursor_pointer()
      .on_mouse_down("left", (_ev, cx) => {
        cx.stop_propagation();
        onClick(cx);
      })
      .child(label);

  screen.child(
    h_flex()
      .w_full()
      .flex_none()
      .justify_between()
      .items_center()
      .gap(Math.max(2, 4 * z))
      .pb(Math.max(1, 2.5 * z))
      .border_b(Math.max(0.5, 0.8 * z))
      .border_color(BORDER_SUBTLE)
      .child(
        h_flex()
          .flex_none()
          .items_center()
          .gap(Math.max(2, 4 * z))
          .child(
            div()
              .text_size(metaFs)
              .font_weight(700)
              .text_color(smode === "stream" ? (code === 0 ? GREEN : code != null ? RED : DIM) : modeCol)
              .child(modeTag)
          )
          .when(z >= 0.45, el =>
            el
              .child(ctrlPill(`mx-tap-wrap-${node.id}`, "Wrap", wrapOn, cx => h.toggleTapWrap(node.id, cx)))
              .child(ctrlPill(`mx-tap-ln-${node.id}`, "#", numsOn, cx => h.toggleTapLineNums(node.id, cx)))
              .child(ctrlPill(`mx-tap-cp-${node.id}`, copiedFresh ? "✓" : "Copy", copiedFresh, cx => {
                h.copyLinesToClipboard(combined.map(r => r.text), stamp => {
                  if (h.graph?.nodes?.some(x => x.id === node.id)) {
                    h.tapOpts[node.id] = { ...h.getTapOpts(node.id), copiedAt: stamp };
                  }
                }, cx, `tap:${node.id}`);
              }))
          )
      )
      .child(
        div()
          .flex_none()
          .pr(maxS > 0 ? Math.max(8, 12 * z) : 0)
          .text_size(metaFs)
          .text_color(modeCol)
          .child(rangeTxt)
      )
  );

  if (smode === "status" && combined.length > 0) {
    const ok = code === 0;
    screen.child(
      v_flex()
        .flex_1()
        .justify_center()
        .gap(Math.max(1.5, 4 * z))
        .child(
          div()
            .px(Math.max(3, 8 * z))
            .py(Math.max(2, 5 * z))
            .rounded(Math.max(2, 5 * z))
            .bg(alpha(ok ? GREEN : RED, 0.16))
            .border(Math.max(0.5, 1 * z))
            .border_color(ok ? GREEN : RED)
            .text_size(Math.max(6, 13 * z))
            .font_weight(700)
            .text_color(ok ? GREEN : RED)
            .child(safeText(combined[0].text))
        )
    );
  } else if (smode === "value" && combined.length > 0) {
    for (let i = curS; i < Math.min(combined.length, curS + VISIBLE); i++) {
      screen.child(
        div()
          .w_full()
          .px(Math.max(2, 6 * z))
          .py(Math.max(1, 2.5 * z))
          .rounded(Math.max(1.5, 4 * z))
          .bg(alpha(AMBER, 0.14))
          .border(Math.max(0.5, 0.9 * z))
          .border_color(alpha(AMBER, 0.45))
          .text_size(lineFs)
          .font_weight(600)
          .text_color(AMBER)
          .truncate()
          .child(safeText(combined[i].text))
      );
    }
  } else if (combined.length > 0) {
    const end = Math.min(combined.length, curS + VISIBLE);
    const numW = numsOn ? Math.max(14, 24 * z) : 0;
    for (let i = curS; i < end; i++) {
      const row = combined[i];
      let txtEl = div()
        .flex_1()
        .min_w(0)
        .text_size(lineFs)
        .text_color(row.err ? RED : FG)
        .child(safeText(row.text || " "));
      if (!wrapOn) txtEl = txtEl.truncate();
      const rowEl = h_flex()
        .w_full()
        .min_w(0)
        .pr(maxS > 0 ? Math.max(8, 12 * z) : 0)
        .gap(numsOn ? Math.max(2, 5 * z) : 0)
        .items_start()
        .when(numsOn, el =>
          el.child(div().w(numW).flex_none().text_size(metaFs).text_color(DIM).child(String(i + 1)))
        )
        .child(txtEl);
      screen.child(rowEl);
    }
  } else {
    screen.child(
      div()
        .flex_1()
        .flex()
        .items_center()
        .text_size(lineFs)
        .text_color(DIM)
        .child("Tap any stream, stderr, value, or status port")
    );
  }

  if (maxS > 0) {
    const sbKey = `tap:${node.id}`;
    const isSbDragging = h.drag?.kind === "scroll_tap" && h.drag.nodeId === node.id;
    const isSbHot = isSbDragging || h.hoveredScrollbar === sbKey;
    const trackTop = Math.max(14, Math.round(24 * z));
    const trackH = Math.max(24, Math.round(innerH - trackTop - 6 * z));
    const thumbH = Math.max(14, Math.round((VISIBLE / combined.length) * trackH));
    const thumbY = Math.round((curS / maxS) * (trackH - thumbH));
    const trackW = Math.max(5, Math.round((isSbHot ? 9.5 : 7) * z));
    const thumbW = Math.max(3, Math.round((isSbHot ? 6.5 : 4.5) * z));
    const sb = div()
      .id(`mx-tap-sb-${node.id}`)
      .absolute()
      .right(Math.max(2, Math.round(3 * z)))
      .top(trackTop)
      .w(trackW)
      .h(trackH)
      .rounded_full()
      .bg(isSbHot ? alpha(CYAN, 0.22) : alpha(WHITE, 0.08))
      .on_hover((entering, cx) => {
        h.setHoveredScrollbar(sbKey, entering, cx);
      })
      .on_mouse_down("left", (ev, cx) => {
        cx.stop_propagation();
        h.startTapScrollDrag(node.id, curS, maxS, trackH, thumbH, ev, cx);
      })
      .child(
        div()
          .absolute()
          .left(Math.max(1, Math.round((trackW - thumbW) / 2)))
          .top(thumbY)
          .w(thumbW)
          .h(thumbH)
          .rounded_full()
          .bg(isSbDragging ? WHITE : isSbHot ? CYAN : alpha(CYAN, 0.62))
      );
    screen.child(isSbDragging ? sb.cursor_grabbing() : sb.cursor_grab());
  }

  return v_flex()
    .flex_1()
    .min_w(0)
    .h_full()
    .py(Math.max(2, 6 * z))
    .px(Math.max(1.5, 4 * z))
    .child(screen);
}

function renderContainerFaceplate(node, cam, scope) {
  const z = cam.zoom;
  const cmdLine = node.summary || "terminal output";
  const lines = Array.isArray(scope?.out_head) ? scope.out_head.slice(0, 3) : [];
  const box = v_flex()
    .flex_1()
    .min_w(0)
    .h_full()
    .px(Math.max(2, 6 * z))
    .py(Math.max(2, 5 * z))
    .gap(Math.max(2, 4 * z))
    .justify_center()
    .overflow_hidden()
    .child(
      h_flex()
        .w_full()
        .px(Math.max(3, 7 * z))
        .py(Math.max(1.5, 3 * z))
        .gap(Math.max(2, 4 * z))
        .rounded(Math.max(2, 5 * z))
        .bg("#07110d")
        .border(Math.max(0.5, 1 * z))
        .border_color(alpha(CYAN, 0.42))
        .items_center()
        .overflow_hidden()
        .child(div().flex_none().text_size(Math.max(6, 11.5 * z)).font_weight(700).text_color(GREEN).child("$"))
        .child(
          div()
            .flex_1()
            .min_w(0)
            .truncate()
            .text_size(Math.max(6, 11.5 * z))
            .font_weight(600)
            .text_color(WHITE)
            .child(safeText(cmdLine))
        )
    );

  const preview = v_flex()
    .w_full()
    .flex_1()
    .min_h(0)
    .px(Math.max(3, 7 * z))
    .py(Math.max(1.5, 3 * z))
    .rounded(Math.max(2, 5 * z))
    .bg("#050a08")
    .border(Math.max(0.5, 1 * z))
    .border_color(BORDER_SUBTLE)
    .gap(Math.max(0.5, 1.5 * z))
    .overflow_hidden();

  if (lines.length > 0) {
    for (let i = 0; i < lines.length; i++) {
      preview.child(
        div()
          .w_full()
          .truncate()
          .text_size(Math.max(5.5, 10 * z))
          .text_color(i === 0 ? FG : MUTED)
          .child(safeText(lines[i]))
      );
    }
  } else {
    preview.child(
      div()
        .text_size(Math.max(5.5, 10 * z))
        .text_color(DIM)
        .child("(empty container output)")
    );
  }
  box.child(preview);
  return box;
}

/**
 * Shared Recursive KDL Declarative Layout Renderer:
 * Identical visual tree on BOTH the live Grid AND the Mods Browser preview!
 */
function renderKdlFaceplate(h, node, cam, famCol, scope, isBypassed, isCanvas) {
  const z = cam.zoom;
  const ctrls = node.controls || [];
  const ctrlByField = new Map();
  const fieldValues = new Map();
  for (let i = 0; i < ctrls.length; i++) {
    ctrlByField.set(ctrls[i].field, ctrls[i]);
    fieldValues.set(ctrls[i].field, ctrls[i].value);
  }

  const inner = v_flex()
    .flex_1()
    .min_w(0)
    .h_full()
    .px(Math.max(2, 6 * z))
    .py(Math.max(1.5, 4.5 * z))
    .gap(Math.max(1.5, 4 * z))
    .justify_center()
    .overflow_hidden();

  const ctx = {
    node,
    cam,
    z,
    famCol,
    scope,
    isBypassed,
    isCanvas,
    ctrlByField,
    fieldValues,
    ctrlFs: Math.max(6, 12.5 * z),
    pillFs: Math.max(5.5, 11 * z),
    microFs: Math.max(5.5, 10.5 * z),
    padX: Math.max(2.5, 7.5 * z),
    padY: Math.max(1.2, 3.2 * z),
    rSm: Math.max(2, 5 * z),
    bSm: Math.max(0.5, 1 * z),
    canInlineEdit: isCanvas && !isBypassed && z >= 0.45,
    inRow: false,
    h,
  };

  const layoutItems = Array.isArray(node.layout) && node.layout.length > 0 ? node.layout : [];
  for (let i = 0; i < layoutItems.length; i++) {
    const el = renderLayoutItem(layoutItems[i], ctx, `r${i}`);
    if (el) inner.child(el);
  }

  if (isCanvas && !isBypassed && node.extra_flags) {
    inner.child(
      div()
        .w_full()
        .px(Math.max(2, 6 * z))
        .py(Math.max(0.5, 2 * z))
        .rounded(Math.max(1.5, 4 * z))
        .bg(alpha(CYAN, 0.14))
        .border(ctx.bSm)
        .border_color(alpha(CYAN, 0.45))
        .whitespace_nowrap()
        .overflow_hidden()
        .text_size(ctx.microFs)
        .font_weight(600)
        .text_color(CYAN)
        .child(truncate(`⚙ ${node.extra_flags}`, 24))
    );
  }

  return inner;
}

function renderLayoutItem(item, ctx, key) {
  if (!item || !item.kind) return null;
  const { node, z, famCol, scope, isBypassed, isCanvas, ctrlByField, fieldValues, ctrlFs, pillFs, microFs, padX, padY, rSm, bSm, canInlineEdit, h } = ctx;

  if (item.visible_when && !evalVisibleWhen(item.visible_when, fieldValues)) {
    return null;
  }

  if (item.kind === "row") {
    const row = h_flex()
      .w_full()
      .min_w(0)
      .items_center()
      .gap(Math.max(1.5, 4.5 * z))
      .overflow_hidden();
    const childCtx = { ...ctx, inRow: true };
    const kids = item.children || [];
    let count = 0;
    for (let i = 0; i < kids.length; i++) {
      const k = renderLayoutItem(kids[i], childCtx, `${key}_${i}`);
      if (k) {
        row.child(k);
        count++;
      }
    }
    return count > 0 ? row : null;
  }

  if (item.kind === "column") {
    const col = v_flex()
      .flex_1()
      .min_w(0)
      .gap(Math.max(1.5, 4 * z))
      .overflow_hidden();
    const childCtx = { ...ctx, inRow: false };
    const kids = item.children || [];
    for (let i = 0; i < kids.length; i++) {
      const k = renderLayoutItem(kids[i], childCtx, `${key}_${i}`);
      if (k) col.child(k);
    }
    return col;
  }

  if (item.kind === "section") {
    const secKey = `${node.id}:${key}:${item.title || ""}`;
    const expanded = isCanvas
      ? (h.expandedSections?.has(secKey) ? Boolean(item.collapsed) : !item.collapsed)
      : !item.collapsed;
    const sec = v_flex().w_full().min_w(0).gap(Math.max(1.5, 3.5 * z));
    let hdr = h_flex()
      .w_full()
      .px(Math.max(2, 6 * z))
      .py(Math.max(1, 2.2 * z))
      .rounded(rSm)
      .bg(alpha(WHITE, 0.04))
      .border(bSm)
      .border_color(BORDER_SUBTLE)
      .items_center()
      .justify_between()
      .child(
        div()
          .text_size(microFs)
          .font_weight(600)
          .text_color(MUTED)
          .child(safeText(`${expanded ? "▾" : "▸"} ${item.title || "More"}`))
      );
    if (isCanvas) {
      hdr = hdr
        .id(`mx-sec-${node.id}-${key}`)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          h.toggleCardSection(secKey, cx);
        });
    }
    sec.child(hdr);
    if (expanded) {
      const childCtx = { ...ctx, inRow: false };
      for (let i = 0; i < (item.children || []).length; i++) {
        const k = renderLayoutItem(item.children[i], childCtx, `${key}_s${i}`);
        if (k) sec.child(k);
      }
    }
    return sec;
  }

  if (item.kind === "label") {
    return div()
      .flex_none()
      .text_size(microFs)
      .font_weight(600)
      .text_color(isBypassed ? MUTE_GRAY : MUTED)
      .whitespace_nowrap()
      .child(safeText(item.text || ""));
  }

  if (item.kind === "divider") {
    return div().w_full().h(Math.max(0.5, 1 * z)).bg(BORDER_SUBTLE);
  }

  if (item.kind === "preview") {
    if (isBypassed) return null;
    const maxLines = Math.max(1, Math.min(4, item.lines || 1));
    if (!isCanvas) {
      return div()
        .w_full()
        .px(Math.max(2, 6 * z))
        .py(Math.max(0.8, 2.2 * z))
        .rounded(Math.max(1.5, 4 * z))
        .bg("#050b08")
        .border(bSm)
        .border_color(alpha(GREEN, 0.25))
        .text_size(microFs)
        .text_color(DIM)
        .truncate()
        .child(`▸ cached output (${maxLines} ln)`);
    }
    const errLines = scope?.stderr_head || [];
    const outLines = scope?.out_head || [];
    if (errLines.length === 0 && outLines.length === 0) return null;
    const isErr = errLines.length > 0;
    const isStaleCard = node.cache_state === "stale";
    const srcLines = isErr ? errLines : outLines;
    const box = v_flex()
      .w_full()
      .px(Math.max(2, 6 * z))
      .py(Math.max(0.8, 2.4 * z))
      .gap(Math.max(0.5, 1.5 * z))
      .rounded(Math.max(1.5, 4.5 * z))
      .bg(isErr ? alpha(RED, 0.12) : isStaleCard ? alpha(AMBER, 0.08) : "#050b08")
      .border(bSm)
      .border_color(isErr ? alpha(RED, 0.45) : isStaleCard ? alpha(AMBER, 0.5) : alpha(GREEN, 0.25))
      .overflow_hidden();
    for (let i = 0; i < Math.min(maxLines, srcLines.length); i++) {
      box.child(
        div()
          .w_full()
          .truncate()
          .text_size(microFs)
          .text_color(isErr ? RED : isStaleCard ? AMBER : GREEN)
          .child(truncate((i === 0 ? (isErr ? "✕ " : isStaleCard ? "◷ " : "▸ ") : "  ") + srcLines[i], 28))
      );
    }
    return box;
  }

  if (item.kind === "control") {
    const c = ctrlByField.get(item.field) || {
      field: item.field,
      widget: item.widget || "text",
      label: item.label || item.field,
      value: "",
      wired: false,
    };
    if (c.visible_when && !evalVisibleWhen(c.visible_when, fieldValues)) {
      return null;
    }
    const w = item.widget || c.widget || "text";
    const expand = ctx.inRow && (item.flex != null || item.width === "half" || item.width === "full");

    if (w === "switch") {
      const on = Boolean(c.value);
      let el = div()
        .px(Math.max(2, 7.5 * z))
        .py(Math.max(0.8, 2.8 * z))
        .rounded(Math.max(1.5, 4.5 * z))
        .bg(on ? alpha(famCol, 0.25) : INPUT_BG)
        .border(bSm)
        .border_color(on ? famCol : BORDER)
        .flex()
        .items_center()
        .justify_center()
        .text_size(pillFs)
        .font_weight(on ? 600 : 400)
        .text_color(isBypassed ? MUTE_GRAY : on ? WHITE : MUTED)
        .whitespace_nowrap()
        .child(safeText(item.label || c.label));
      if (isCanvas) {
        el = el
          .id(`mx-sw-${node.id}-${c.field}-${key}`)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            if (isBypassed || ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.setNodeField(node.id, c.field, !on, cx);
          });
      }
      return expand ? el.flex_1().min_w(0) : el.flex_none();
    }

    if (w === "stepper") {
      const parsedCur = Number(c.value);
      const min = Number.isFinite(Number(c.min)) ? Number(c.min) : 1;
      const max = Number.isFinite(Number(c.max)) ? Number(c.max) : 9999;
      const cur = Number.isFinite(parsedCur) ? parsedCur : Math.max(min, Math.min(max, 5));
      const rawStep = Number(c.step);
      const step = Number.isFinite(rawStep) && rawStep > 0 ? rawStep : 1;
      const roundStep = v => Math.round(v * 10000) / 10000;
      let decEl = div().px(Math.max(1.5, 4.5 * z)).text_size(ctrlFs).text_color(MUTED).child("−");
      let valEl = div().px(Math.max(2, 5 * z)).text_size(ctrlFs).font_weight(700).text_color(isBypassed ? MUTE_GRAY : WHITE).child(String(cur));
      let incEl = div().px(Math.max(1.5, 4.5 * z)).text_size(ctrlFs).text_color(MUTED).child("+");
      if (isCanvas) {
        decEl = decEl
          .id(`mx-step-dec-${node.id}-${c.field}-${key}`)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            if (isBypassed || ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.setNodeField(node.id, c.field, Math.max(min, roundStep(cur - step)), cx);
          });
        valEl = valEl
          .id(`mx-step-val-${node.id}-${c.field}-${key}`)
          .cursor_ns_resize()
          .on_mouse_down("left", (ev, cx) => {
            if (isBypassed || ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.startStepperScrubDrag(node, c.field, cur, min, max, step, ev, cx);
          });
        incEl = incEl
          .id(`mx-step-inc-${node.id}-${c.field}-${key}`)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            if (isBypassed || ev?.modifiers?.alt) return;
            cx.stop_propagation();
            h.setNodeField(node.id, c.field, Math.min(max, roundStep(cur + step)), cx);
          });
      }
      let el = h_flex()
        .items_center()
        .justify_between()
        .gap(Math.max(1.5, 5 * z))
        .px(Math.max(2, 7 * z))
        .py(Math.max(0.8, 2.8 * z))
        .rounded(rSm)
        .bg(INPUT_BG)
        .border(bSm)
        .border_color(isBypassed ? MUTE_BORDER : BORDER_HI)
        .child(decEl)
        .child(valEl)
        .child(incEl);
      if (isCanvas) {
        el = el
          .id(`mx-step-${node.id}-${c.field}-${key}`)
          .on_scroll_wheel((ev, cx) => {
            if (isBypassed) return;
            cx.stop_propagation();
            const dy = Number(ev?.delta?.y ?? 0);
            if (dy === 0) return;
            const next = Math.max(min, Math.min(max, roundStep(cur + (dy > 0 ? step : -step))));
            if (next !== cur) h.setNodeField(node.id, c.field, next, cx);
          });
      }
      return expand ? el.flex_1().min_w(0) : el.flex_none();
    }

    if (w === "select") {
      const opts = Array.isArray(c.options) && c.options.length > 0 ? c.options : ["+"];
      const labels = Array.isArray(c.option_labels) && c.option_labels.length === opts.length ? c.option_labels : null;
      const cur = String(c.value ?? opts[0]);
      const curIdx = Math.max(0, opts.indexOf(cur));
      const curLabel = labels ? labels[curIdx] : cur;
      let el = div()
        .px(Math.max(3, 8 * z))
        .py(padY)
        .rounded(rSm)
        .bg(alpha(famCol, 0.22))
        .border(bSm)
        .border_color(famCol)
        .flex()
        .items_center()
        .justify_center()
        .text_size(ctrlFs)
        .font_weight(700)
        .text_color(isBypassed ? MUTE_GRAY : WHITE)
        .child(safeText(`${curLabel} ▾`));
      if (isCanvas) {
        el = el
          .id(`mx-sel-${node.id}-${c.field}-${key}`)
          .cursor_pointer()
          .on_mouse_down("left", (ev, cx) => {
            if (ev?.modifiers?.alt || isBypassed) return;
            cx.stop_propagation();
            const idx = opts.indexOf(cur);
            h.setNodeField(node.id, c.field, opts[(idx + 1) % opts.length], cx);
          });
      }
      return expand ? el.flex_1().min_w(0) : el.flex_none();
    }

    // Text / Glob / File / Code / List inline input
    const wired = isCanvas && Boolean(c.wired);
    const isEd = Boolean(
      isCanvas &&
      h.textEdit &&
      h.textEdit.kind === "field" &&
      h.textEdit.inline &&
      h.textEdit.nodeId === node.id &&
      h.textEdit.field === c.field &&
      h.textEdit.state
    );
    const rawVal = String(c.value ?? "").replace(/\s+/g, " ").trim();
    const isSecret = Boolean(c.secret || item.secret);
    const shownVal = isSecret && rawVal ? "•".repeat(Math.min(12, Math.max(6, rawVal.length))) : rawVal;
    const valText = wired ? "← wired" : shownVal || item.placeholder || item.label || "(click to type)";

    if (isEd) {
      let edBox = h_flex()
        .id(`mx-card-fld-${node.id}-${c.field}-${key}`)
        .h(Math.max(18, Math.round(25 * z)))
        .px(padX)
        .gap(Math.max(2, 4 * z))
        .items_center()
        .rounded(rSm)
        .bg("#050d09")
        .border(Math.max(1, 1.5 * z))
        .border_color(CYAN)
        .overflow_hidden()
        .cursor_text()
        .on_mouse_down("left", (_ev, cx) => cx.stop_propagation())
        .child(
          div()
            .flex_1()
            .min_w(0)
            .h_full()
            .flex()
            .items_center()
            .child(Input.new(h.textEdit.state).w_full().h_full().text_size(Math.max(9, ctrlFs)).text_color(WHITE))
        )
        .child(
          div()
            .flex_none()
            .px(Math.max(2, 4 * z))
            .rounded(3)
            .bg(alpha(CYAN, 0.2))
            .text_size(Math.max(7, 9.5 * z))
            .font_weight(700)
            .text_color(CYAN)
            .child("↵")
        );
      return expand ? edBox.flex_1().min_w(0) : edBox.w_full();
    }

    const isCodeLike = w === "code" || w === "list";
    let el = div()
      .px(padX)
      .py(padY)
      .rounded(rSm)
      .bg(isCodeLike ? "#050c08" : INPUT_BG)
      .border(bSm)
      .border_color(isBypassed ? MUTE_BORDER : wired ? alpha(AMBER, 0.72) : isCodeLike ? alpha(famCol, 0.5) : BORDER_SUBTLE)
      .overflow_hidden()
      .whitespace_nowrap()
      .text_size(isCodeLike ? microFs : ctrlFs)
      .text_color(isBypassed ? MUTE_GRAY : wired ? AMBER : rawVal ? (isCodeLike ? CYAN : FG) : DIM)
      .child(truncate(valText, 26));
    el = expand ? el.flex_1().min_w(0) : el.w_full();
    if (isCanvas) {
      el = el.id(`mx-card-fld-${node.id}-${c.field}-${key}`);
      if (canInlineEdit && !wired) {
        el = el.cursor_text().on_mouse_down("left", (ev, cx) => {
          if (ev?.modifiers?.alt) return;
          cx.stop_propagation();
          h.beginInlineFieldEdit(node, c.field, cx);
        });
      }
    }
    return el;
  }

  return null;
}
