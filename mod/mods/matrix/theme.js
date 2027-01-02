// Theme tokens, signal colors, 4-tier adaptive zoom grid, wire-marquee hit test,
// minimap projection, and port-highlight helpers for Matrix (zero-leak GPUI painter).
import { home, settings as hostSettings } from "herdr";

export const BG = "#080d0a";
export const CANVAS_BG = "#060a08";
export const HEADER_BG = "#0c1410";
export const PANEL_BG = "#0e1712";
export const CARD_BG = "#0f1713";
export const CARD_HEAD = "#131e18";
export const CARD_SEL = "#15271e";
export const RAISED = "#1b2c22";
export const INPUT_BG = "#08100c";
export const BORDER = "#22362b";
export const BORDER_SUBTLE = "#16231c";
export const BORDER_HI = "#448565";
export const GRID_FINE = "#0a110d";
export const GRID_MINOR = "#0d1611";
export const GRID_MAJOR = "#14221b";

export const FG = "#ddf7e5";
export const MUTED = "#92b89d";
export const DIM = "#5f7f6b";
export const WHITE = "#f3faf5";

export const CYAN = "#6fe3d3";
export const AMBER = "#ffb547";
export const VIOLET = "#b48cff";
export const GREEN = "#7ee2a0";
export const RED = "#ff6b6b";
export const SKY = "#6ec1ff";
export const ORANGE = "#ff8a5b";
export const PINK = "#ff8fd1";

export const SIG_COLORS = {
  stream: CYAN,
  value: AMBER,
  list: VIOLET,
  status: GREEN,
  stderr: RED,
  trigger: SKY,
  any: WHITE,
};

export const FAMILY_COLORS = {
  io: CYAN,
  text: GREEN,
  variables: AMBER,
  conditions: SKY,
  loops: VIOLET,
  files: ORANGE,
  shell: "#8aa8ff",
  blocks: AMBER,
  yours: PINK,
  // Legacy aliases for any older custom .toml files
  sources: CYAN,
  filters: GREEN,
  math: GREEN,
  logic: SKY,
  flow: VIOLET,
};

export const EFFECT_META = {
  pure: {
    label: "pure",
    color: GREEN,
    desc: "Safe text transform (stdin -> stdout only) — auto-runs for live preview.",
  },
  reads: {
    label: "reads",
    color: CYAN,
    desc: "Reads files from disk — never modifies files; uses pinned output for preview.",
  },
  changes: {
    label: "writes",
    color: ORANGE,
    desc: "Modifies files on disk — live preview pauses before this node for safety.",
  },
  interactive: {
    label: "tui",
    color: VIOLET,
    desc: "Interactive terminal program — runs only when executed in terminal.",
  },
  unknown: {
    label: "script",
    color: AMBER,
    desc: "Arbitrary bash — preview paused unless you toggle 'mark pure'.",
  },
};

// Shared state keys (bounded scalars/objects only)
export const MATRIX_OPEN_KEY = "matrix.open";
export const MATRIX_DONE_KEY = "matrix.done";
export const MATRIX_SCRATCH_KEY = "matrix.scratch";
export const MATRIX_DRAG_KEY = "ram.matrix.drag";
export const FILES_DRAG_KEY = "ram.files.drag";
export const HINT_KEY = "ram.hint";
export const MATRIX_BAR_KEY = "matrix.bar";
export const MATRIX_NVIM_STATE_KEY = "matrix.nvim.state";
export const MATRIX_RUN_PTY_KEY = "matrix.runpty.state";
export const MATRIX_TERM_BLOCKS_KEY = "comet.term.blocks";
export const KB_TOOK_KEY = "ram.kb.took";
export const KEY_CONTEXT = "MatrixCanvas";
export const KEY_CONTEXT_EDIT = "MatrixTextEdit";
export const KEYS_BOUND_KEY = "matrix.keysBound.v5";

export const ICON_MATRIX = "mods/matrix/icons/matrix.svg";
export const ICON_MODS = "mods/matrix/icons/mods.svg";
export const ICON_BASH = "mods/matrix/icons/bash.svg";
export const ICON_INSPECTOR = "mods/matrix/icons/inspector.svg";
export const ICON_CLOSE = "mods/matrix/icons/close.svg";
export const ICON_PLAY = "mods/matrix/icons/play.svg";
export const ICON_STEP = "mods/matrix/icons/step.svg";
export const ICON_RESET = "mods/matrix/icons/reset.svg";
export const ICON_STOP = "mods/matrix/icons/stop.svg";
export const ICON_LOCK = "mods/matrix/icons/lock.svg";
export const ICON_UNLOCK = "mods/matrix/icons/unlock.svg";

// Global CATALYST UI scale factor (matches `herdr-ram/mods/ram/ui.js` U = 1.25)
export const U = 1.25;

// Shared chrome layout heights/widths (single source of truth for render + coordinate transforms!)
export const HEADER_H = 44;
export const BASH_BAR_H = 46;
export const PALETTE_H = 184;
export const SUBGRID_BAR_H = 38;
export const SPLITTER_W = 6;

// World micro-grid unit: 1 unit = 20px (16x8 card = 320x160 px at 100% zoom)
export const GRID_UNIT = 20;
export const CARD_TOP_H = 0;
export const CARD_HEADER_H = 34;
export const CARD_FOOTER_H = 24;
export const CARD_PORT_INSET = 14;
export const HIGHLIGHT_RADIUS = 46;
export const WIRE_SNAP_RADIUS = 38;
export const MIN_ZOOM = 0.15;
export const MAX_ZOOM = 3.0;
export const MIN_INSP_W = 290;
export const MAX_INSP_W = 680;

export const BINDINGS = [
  { keystroke: "escape", action: "matrix.escape", context: KEY_CONTEXT },
  { keystroke: "ctrl-enter", action: "matrix.run", context: KEY_CONTEXT },
  { keystroke: "ctrl-r", action: "matrix.run_here", context: KEY_CONTEXT },
  { keystroke: "ctrl-z", action: "matrix.undo", context: KEY_CONTEXT },
  { keystroke: "ctrl-y", action: "matrix.redo", context: KEY_CONTEXT },
  { keystroke: "ctrl-shift-z", action: "matrix.redo", context: KEY_CONTEXT },
  { keystroke: "backspace", action: "matrix.backspace", context: KEY_CONTEXT },
  { keystroke: "delete", action: "matrix.delete", context: KEY_CONTEXT },
  { keystroke: "ctrl-a", action: "matrix.select_all", context: KEY_CONTEXT },
  { keystroke: "ctrl-d", action: "matrix.duplicate", context: KEY_CONTEXT },
  { keystroke: "tab", action: "matrix.toggle_palette", context: KEY_CONTEXT },
  // Minimal bindings while a native GPUI Input/Editor has focus (so Backspace/Ctrl+A/C/V/X/Z stay 100% native!)
  { keystroke: "escape", action: "matrix.escape", context: KEY_CONTEXT_EDIT },
  { keystroke: "ctrl-enter", action: "matrix.run", context: KEY_CONTEXT_EDIT },
  { keystroke: "ctrl-s", action: "matrix.save_edit", context: KEY_CONTEXT_EDIT },
];

export function uiZoom() {
  try {
    const z = Number(hostSettings?.()?.zoom ?? 1);
    return Number.isFinite(z) && z >= 0.4 && z <= 3 ? z : 1;
  } catch (_) {
    return 1;
  }
}

export function matrixBin() {
  return `${home()}/.local/bin/matrix-core`;
}

export function sigColor(kind) {
  return SIG_COLORS[kind] || CYAN;
}

export function familyColor(fam) {
  if (FAMILY_COLORS[fam]) return FAMILY_COLORS[fam];
  // Custom user categories get a clean distinctive rose/pink accent
  return PINK;
}

export function alpha(hex, a) {
  const s = String(hex || CYAN).slice(0, 7);
  const v = Math.round(Math.max(0, Math.min(1, a)) * 255).toString(16).padStart(2, "0");
  return s + v;
}

export function clamp(v, lo, hi) {
  return Math.max(lo, Math.min(hi, v));
}

const SURROGATE_RE = /[\uD800-\uDFFF]/;

/**
 * Strip any unpaired UTF-16 surrogates so QuickJS -> Rust UTF-8 string conversion NEVER fails.
 */
export function safeText(s) {
  const raw = String(s ?? "");
  if (!SURROGATE_RE.test(raw)) return raw;
  let out = "";
  for (let i = 0; i < raw.length; i++) {
    const c = raw.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      if (i + 1 < raw.length) {
        const lo = raw.charCodeAt(i + 1);
        if (lo >= 0xdc00 && lo <= 0xdfff) {
          out += raw[i] + raw[i + 1];
          i++;
          continue;
        }
      }
      continue;
    }
    if (c >= 0xdc00 && c <= 0xdfff) continue;
    out += raw[i];
  }
  return out;
}

/**
 * Surrogate-safe Unicode code-point truncation (never slices a 4-byte emoji/icon mid-pair!).
 */
export function truncate(s, max) {
  const clean = safeText(s);
  if (max <= 0) return "";
  if (!SURROGATE_RE.test(clean)) {
    return clean.length > max ? clean.slice(0, max - 1) + "…" : clean;
  }
  const cps = Array.from(clean);
  return cps.length > max ? cps.slice(0, max - 1).join("") + "…" : clean;
}

/**
 * 4-tier adaptive Bitwig/DAW grid pitch: zooming in reveals sharper grid lines
 * AND tightens snapping automatically (160px -> 80px -> 40px -> 20px).
 */
export function gridSpecForZoom(zoom) {
  if (zoom >= 1.3) {
    return { snapUnits: 1, fineUnits: 1, minorUnits: 4, majorUnits: 16, label: "20px" };
  }
  if (zoom >= 0.78) {
    return { snapUnits: 2, fineUnits: 0, minorUnits: 2, majorUnits: 8, label: "40px" };
  }
  if (zoom >= 0.38) {
    return { snapUnits: 4, fineUnits: 0, minorUnits: 4, majorUnits: 16, label: "80px" };
  }
  return { snapUnits: 8, fineUnits: 0, minorUnits: 8, majorUnits: 32, label: "160px" };
}

/**
 * True 4-quadrant infinite canvas snapping (supports negative world coordinates!).
 */
export function snapGridUnits(rawUnits, zoom) {
  const step = gridSpecForZoom(zoom).snapUnits;
  return clamp(Math.round(rawUnits / step) * step, -10000, 10000);
}

export function worldToScreen(wx, wy, cam) {
  return {
    x: wx * cam.zoom + cam.panX,
    y: wy * cam.zoom + cam.panY,
  };
}

export function screenToWorld(sx, sy, cam) {
  return {
    x: (sx - cam.panX) / cam.zoom,
    y: (sy - cam.panY) / cam.zoom,
  };
}

export function nodeWorldRect(node) {
  return {
    x: node.gx * GRID_UNIT,
    y: node.gy * GRID_UNIT,
    w: Math.max(14, node.gw || 16) * GRID_UNIT,
    h: Math.max(8, node.gh || 9) * GRID_UNIT,
  };
}

export function nodeScreenRect(node, cam) {
  const r = nodeWorldRect(node);
  return {
    x: r.x * cam.zoom + cam.panX,
    y: r.y * cam.zoom + cam.panY,
    w: r.w * cam.zoom,
    h: r.h * cam.zoom,
  };
}

export function staticPortsForNode(node, side) {
  return side === "in" ? (node.ports_in || []) : (node.ports_out || []);
}

/**
 * Shared exact port-jack layout metrics used by BOTH `CanvasView.renderNodeCard` AND
 * `portScreenPos` so wire endpoints and spotlight port rings align dead-center (0px drift!).
 */
export function cardPortMetrics(cam) {
  const z = cam.zoom;
  const borderW = Math.max(1.5, Math.round(2.5 * z * 2) / 2);
  const padOuter = Math.max(2, Math.round(7.5 * z));
  const dotSize = Math.max(4, Math.round((13 * z) / 2) * 2);
  const headerH = Math.max(8, Math.round(CARD_HEADER_H * z));
  const footerH = Math.max(6, Math.round(CARD_FOOTER_H * z));
  return { borderW, padOuter, dotSize, headerH, footerH };
}

/**
 * Exact Y center of port `idx` (out of `count`) inside a card's inner body height `bodyH`.
 * Shared identically by `portScreenPos()` AND `nodecard.js` absolute port rails -> 0.0px drift!
 */
export function portLocalY(idx, count, bodyH) {
  const n = Math.max(1, count);
  return ((idx + 0.5) / n) * bodyH;
}

/**
 * Exact left/right rail pixel widths needed so port dots + labels never collide with center widgets.
 */
export function portRailWidth(ports, z, padOuter, dotSize, hideLabels = false) {
  if (!ports || ports.length === 0) return 0;
  if (hideLabels) return Math.max(10, Math.round(padOuter + dotSize + 5 * z));
  let maxChars = 0;
  for (let i = 0; i < ports.length; i++) {
    const len = Math.min(10, String(ports[i]?.label || "").length);
    if (len > maxChars) maxChars = len;
  }
  return Math.max(24, Math.round(padOuter + dotSize + 5.5 * z + maxChars * 6.8 * z + 6 * z));
}

/**
 * Safe pure evaluator for KDL `visible_when` expressions (e.g. `mode == 'post' || mode == 'put'`).
 */
export function evalVisibleWhen(expr, valuesByField) {
  const s = String(expr || "").trim();
  if (!s) return true;
  const getVal = key => (valuesByField instanceof Map ? valuesByField.get(key) : valuesByField?.[key]);
  return s.split("||").some(orPart =>
    orPart.split("&&").every(raw => {
      const t = raw.trim();
      if (!t) return true;
      const mNe = t.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*!=\s*['"]?([^'"]*)['"]?$/);
      if (mNe) return String(getVal(mNe[1]) ?? "") !== mNe[2];
      const mEq = t.match(/^([A-Za-z_][A-Za-z0-9_]*)\s*==\s*['"]?([^'"]*)['"]?$/);
      if (mEq) return String(getVal(mEq[1]) ?? "") === mEq[2];
      const mNot = t.match(/^!\s*([A-Za-z_][A-Za-z0-9_]*)$/);
      if (mNot) {
        const v = getVal(mNot[1]);
        return !v || v === "false" || v === "0";
      }
      const mId = t.match(/^([A-Za-z_][A-Za-z0-9_]*)$/);
      if (mId) {
        const v = getVal(mId[1]);
        return Boolean(v && v !== "false" && v !== "0");
      }
      return true;
    })
  );
}

/**
 * Exact screen-space center of a port jack under Bitwig uniform 2D vector scaling.
 * Matches `nodecard.js` absolute port rails 1:1 at every zoom (15%–300%) with 0.0px drift!
 */
export function portScreenPos(node, portId, side, cam) {
  const rect = nodeScreenRect(node, cam);
  const rx = Math.round(rect.x);
  const ry = Math.round(rect.y);
  const rw = Math.max(18, Math.round(rect.w));
  const rh = Math.max(12, Math.round(rect.h));
  const { borderW, padOuter, dotSize, headerH, footerH } = cardPortMetrics(cam);
  const list = staticPortsForNode(node, side);
  let idx = list.findIndex(p => p.id === portId);
  if (idx < 0) idx = 0;
  const bodyTop = ry + borderW + headerH;
  const bodyH = Math.max(4, rh - 2 * borderW - headerH - footerH);
  const y = bodyTop + Math.round(portLocalY(idx, list.length, bodyH));
  const x = side === "in"
    ? rx + borderW + padOuter + dotSize / 2
    : rx + rw - borderW - padOuter - dotSize / 2;
  return { x, y };
}

const CTRL_CHAR_RE = /[\x00-\x1f\x7f-\x9f\u2028\u2029]/;

/**
 * Sanitize paths dropped from Herdr Files: refuse control characters / empty / huge paths.
 */
export function sanitizeDroppedPaths(paths) {
  const accepted = [];
  let refused = 0;
  if (!Array.isArray(paths)) return { accepted, refused };
  for (let i = 0; i < Math.min(16, paths.length); i++) {
    const raw = String(paths[i] ?? "");
    if (!raw || raw.length > 4096 || CTRL_CHAR_RE.test(raw)) {
      refused++;
      continue;
    }
    accepted.push(raw);
  }
  return { accepted, refused };
}

/**
 * Format a dropped absolute path cleanly relative to `cwd` when inside `cwd`,
 * or `~/...` when inside `$HOME`, otherwise keep the clean absolute path.
 */
export function formatPathForCwd(absPath, cwd) {
  const p = String(absPath || "").replace(/\/+$/, "") || "/";
  const base = String(cwd || "").replace(/\/+$/, "");
  if (base && p.startsWith(base + "/")) {
    return p.slice(base.length + 1);
  }
  const h = String(home?.() || "").replace(/\/+$/, "");
  if (h && p === h) return "~";
  if (h && p.startsWith(h + "/")) return "~/" + p.slice(h.length + 1);
  return p;
}

export function kindsCompatible(outKind, inKind) {
  if (outKind === "any" || inKind === "any") return true;
  if (outKind === inKind) return true;
  if (outKind === "stream" && (inKind === "value" || inKind === "list")) return true;
  if (outKind === "value" && inKind === "stream") return true;
  if (outKind === "status" && inKind === "trigger") return true;
  if (outKind === "stderr" && inKind === "stream") return true;
  return false;
}

/**
 * Compatibility rule for AUTO-WIRING on drop (hard guard: NEVER auto-wire `stderr` -> `stream`!).
 */
export function autoWireCompatible(outKind, inKind) {
  if (outKind === "stderr" && inKind !== "stderr" && inKind !== "any") return false;
  return kindsCompatible(outKind, inKind);
}

/**
 * Detect when a wire drag hovers over a port that is INCOMPATIBLE or would create a CYCLE,
 * so the UI can show `cursor_not_allowed()` + a clear red rejection ring.
 */
export function findInvalidPortTarget(graph, cam, sx, sy, opts) {
  if (!graph || !Array.isArray(graph.nodes)) return null;
  const { wantSide, wireKind, excludeNodeId, fromNodeForCycle, toNodeForCycle } = opts || {};
  let best = null;
  let bestDist = opts?.radius ?? 24;
  for (let ni = 0; ni < graph.nodes.length; ni++) {
    const n = graph.nodes[ni];
    const ports = staticPortsForNode(n, wantSide);
    for (let pi = 0; pi < ports.length; pi++) {
      const p = ports[pi];
      const pos = portScreenPos(n, p.id, wantSide, cam);
      const d = Math.hypot(pos.x - sx, pos.y - sy);
      if (d >= bestDist) continue;
      if (excludeNodeId != null && n.id === excludeNodeId) {
        bestDist = d;
        best = { node: n, port: p, side: wantSide, x: pos.x, y: pos.y, reason: "Cannot connect node to itself" };
        continue;
      }
      const compat = wantSide === "in" ? kindsCompatible(wireKind, p.kind) : kindsCompatible(p.kind, wireKind);
      if (!compat) {
        bestDist = d;
        best = { node: n, port: p, side: wantSide, x: pos.x, y: pos.y, reason: `Incompatible (${wireKind} ✕ ${p.kind})` };
        continue;
      }
      const cycle = wantSide === "in"
        ? (fromNodeForCycle != null && isForbiddenPair(graph, fromNodeForCycle, n.id))
        : (toNodeForCycle != null && isForbiddenPair(graph, n.id, toNodeForCycle));
      if (cycle) {
        bestDist = d;
        best = { node: n, port: p, side: wantSide, x: pos.x, y: pos.y, reason: "Would create a cycle" };
      }
    }
  }
  return best;
}

export function isForbiddenPair(graph, fromNodeId, toNodeId) {
  if (!graph || fromNodeId === toNodeId) return true;
  const pairs = graph.snap_rules?.forbidden_pairs;
  if (!Array.isArray(pairs)) return false;
  for (let i = 0; i < pairs.length; i++) {
    const pair = pairs[i];
    if (pair[0] === fromNodeId && pair[1] === toNodeId) return true;
  }
  return false;
}

export function findPortHighlightTarget(graph, cam, sx, sy, opts) {
  if (!graph || !Array.isArray(graph.nodes)) return null;
  const {
    wantSide,
    sourceKindsIn,
    sourceKindsOut,
    wireKind,
    excludeNodeId,
    fromNodeForCycle,
    toNodeForCycle,
  } = opts || {};

  let best = null;
  let bestDist = opts?.radius ?? HIGHLIGHT_RADIUS;

  for (let ni = 0; ni < graph.nodes.length; ni++) {
    const n = graph.nodes[ni];
    if (excludeNodeId != null && n.id === excludeNodeId) continue;

    const checkSide = side => {
      if (wantSide !== "either" && wantSide !== side) return;
      const ports = staticPortsForNode(n, side);
      for (let pi = 0; pi < ports.length; pi++) {
        const p = ports[pi];
        if (wireKind) {
          if (side === "in") {
            if (!kindsCompatible(wireKind, p.kind)) continue;
            if (fromNodeForCycle != null && isForbiddenPair(graph, fromNodeForCycle, n.id)) continue;
          } else {
            if (!kindsCompatible(p.kind, wireKind)) continue;
            if (toNodeForCycle != null && isForbiddenPair(graph, n.id, toNodeForCycle)) continue;
          }
        } else {
          if (side === "out") {
            const ok = (sourceKindsIn || []).some(k => kindsCompatible(p.kind, k));
            if (!ok) continue;
            if (excludeNodeId != null && isForbiddenPair(graph, n.id, excludeNodeId)) continue;
          } else {
            const ok = (sourceKindsOut || []).some(k => kindsCompatible(k, p.kind));
            if (!ok) continue;
            if (excludeNodeId != null && isForbiddenPair(graph, excludeNodeId, n.id)) continue;
          }
        }
        const pos = portScreenPos(n, p.id, side, cam);
        const d = Math.hypot(pos.x - sx, pos.y - sy);
        if (d < bestDist) {
          bestDist = d;
          best = { node: n, port: p, side, x: pos.x, y: pos.y };
        }
      }
    };

    checkSide("out");
    checkSide("in");
  }
  return best;
}

export function bezierPointAndTangent(x0, y0, c1x, c1y, c2x, c2y, x1, y1, t) {
  const u = 1 - t;
  const tt = t * t;
  const uu = u * u;
  const uuu = uu * u;
  const ttt = tt * t;
  const x = uuu * x0 + 3 * uu * t * c1x + 3 * u * tt * c2x + ttt * x1;
  const y = uuu * y0 + 3 * uu * t * c1y + 3 * u * tt * c2y + ttt * y1;
  const dx = 3 * uu * (c1x - x0) + 6 * u * t * (c2x - c1x) + 3 * tt * (x1 - c2x);
  const dy = 3 * uu * (c1y - y0) + 6 * u * t * (c2y - c1y) + 3 * tt * (y1 - c2y);
  return { x, y, dx, dy };
}

/**
 * Bitwig Grid cable math:
 *  - Straight taut horizontal line when ports sit on the same row (sag = 0)
 *  - Smooth S-curve cubic Bezier with gentle gravity sag when offset
 *  - Wide horizontal exit/entry loop tangents when downstream sits left of upstream
 */
export function wireControlPoints(p0, p1, z = 1) {
  const dx = p1.x - p0.x;
  const adx = Math.abs(dx);
  const ady = Math.abs(p1.y - p0.y);
  if (dx >= 0) {
    const bend = Math.max(adx * 0.48, Math.min(54 * z, adx * 0.82 + 12 * z));
    const offsetMix = Math.min(1, ady / Math.max(8, 22 * z));
    const longSpanSag = adx > 90 * z ? Math.min((adx - 90 * z) * 0.045, 11 * z) : 0;
    const sag = Math.max(Math.min(adx * 0.075, 16 * z) * offsetMix, longSpanSag);
    return {
      c1x: p0.x + bend,
      c1y: p0.y + sag,
      c2x: p1.x - bend,
      c2y: p1.y + sag,
    };
  }
  const loopBend = Math.max(58 * z, Math.min(220 * z, adx * 0.35 + 52 * z));
  const vertLoop = ady < 36 * z
    ? (p1.y >= p0.y ? 36 * z : -36 * z)
    : Math.min(28 * z, ady * 0.16) * (p1.y >= p0.y ? 1 : -1);
  return {
    c1x: p0.x + loopBend,
    c1y: p0.y + vertLoop,
    c2x: p1.x - loopBend,
    c2y: p1.y - vertLoop * 0.35,
  };
}

/**
 * True when two connected modules are docked flush side-by-side (`fn.right == tn.left`)
 * with vertically aligned ports — draws a glowing flush bridge pill across the shared seam!
 */
export function isFlushDocked(fn, tn, p0, p1, z = 1) {
  if (!fn || !tn) return false;
  const fw = Math.max(14, fn.gw || 16);
  return fn.gx + fw === tn.gx && Math.abs(p1.y - p0.y) <= Math.max(4, 10 * z);
}

/**
 * Find the nearest patch cord under `(px, py)` for Drag-to-Insert (splicing a module onto a wire).
 */
export function findWireInsertTarget(graph, cam, px, py, excludeNodeId = null) {
  if (!graph || !Array.isArray(graph.wires)) return null;
  const nodeById = new Map();
  for (let i = 0; i < (graph.nodes || []).length; i++) {
    nodeById.set(graph.nodes[i].id, graph.nodes[i]);
  }
  let best = null;
  let bestDist = 28;
  for (let wi = 0; wi < graph.wires.length; wi++) {
    const w = graph.wires[wi];
    if (w.role !== "pipe") continue;
    if (excludeNodeId != null && (w.from_node === excludeNodeId || w.to_node === excludeNodeId)) continue;
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    for (let s = 2; s <= 14; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 16);
      const d = Math.hypot(pt.x - px, pt.y - py);
      if (d < bestDist) {
        bestDist = d;
        const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.5);
        best = { wire: w, fromNode: fn, toNode: tn, x: mid.x, y: mid.y };
      }
    }
  }
  return best;
}

/**
 * Return all wire IDs crossed by a right-drag curved polyline knife trail `[{x,y}, ...]`.
 */
export function knifeTrailHitWires(graph, cam, trail) {
  if (!graph || !Array.isArray(graph.wires) || !Array.isArray(trail) || trail.length < 2) return [];
  const nodeById = new Map();
  for (let i = 0; i < (graph.nodes || []).length; i++) {
    nodeById.set(graph.nodes[i].id, graph.nodes[i]);
  }
  const hits = [];
  for (let wi = 0; wi < graph.wires.length; wi++) {
    const w = graph.wires[wi];
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    let prev = p0;
    let cut = false;
    for (let s = 1; s <= 18 && !cut; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 18);
      for (let ti = 1; ti < trail.length; ti++) {
        const ta = trail[ti - 1];
        const tb = trail[ti];
        if (segmentsIntersect(ta.x, ta.y, tb.x, tb.y, prev.x, prev.y, pt.x, pt.y)) {
          cut = true;
          break;
        }
      }
      prev = pt;
    }
    if (cut) hits.push(w.id);
  }
  return hits;
}

/**
 * Live zero-padding Bitwig auto-push preview BEFORE MouseUp (matches Rust `resolve_collisions` 1:1):
 *  - Shallow vertical skim (`ovY <= 2 && ovX >= 3`) pushes vertically instead of scattering horizontal chains
 *  - Multi-selected group drags compute a rigid union `SelectionHull` domino push
 * Returns a `Map<nodeId, { gx, gy, node }>` of ONLY the displaced neighbor nodes.
 */
export function previewCollisionShifts(graph, anchorRects) {
  const nodes = graph?.nodes || [];
  if (!nodes.length || !Array.isArray(anchorRects) || anchorRects.length === 0) return new Map();
  const anchorIds = new Set(anchorRects.map(a => a.id));
  const all = [];
  if (anchorRects.length > 1) {
    // Rigid multi-select SelectionHull domino push (never splits internal selection!)
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (let i = 0; i < anchorRects.length; i++) {
      const a = anchorRects[i];
      const w = Math.max(14, a.gw || 16);
      const h = Math.max(8, a.gh || 9);
      if (a.gx < minX) minX = a.gx;
      if (a.gy < minY) minY = a.gy;
      if (a.gx + w > maxX) maxX = a.gx + w;
      if (a.gy + h > maxY) maxY = a.gy + h;
    }
    all.push({
      isAnchor: true,
      id: -999,
      gx: minX,
      gy: minY,
      origGx: minX,
      origGy: minY,
      gw: maxX - minX,
      gh: maxY - minY,
      node: null,
    });
  } else {
    const a = anchorRects[0];
    all.push({
      isAnchor: true,
      id: a.id,
      gx: a.gx,
      gy: a.gy,
      origGx: a.gx,
      origGy: a.gy,
      gw: Math.max(14, a.gw || 16),
      gh: Math.max(8, a.gh || 9),
      node: null,
    });
  }
  const firstNonAnchor = all.length;
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    if (anchorIds.has(n.id)) continue;
    const isLockedContainer = n.node_type === "container";
    all.push({
      isAnchor: isLockedContainer,
      id: n.id,
      gx: n.gx,
      gy: n.gy,
      origGx: n.gx,
      origGy: n.gy,
      gw: Math.max(14, n.gw || 16),
      gh: Math.max(8, n.gh || 8),
      node: n,
    });
  }
  const spatialGt = (a, b) => a.gx !== b.gx ? a.gx > b.gx : a.gy !== b.gy ? a.gy > b.gy : a.id > b.id;
  for (let pass = 0; pass < 24; pass++) {
    let moved = false;
    for (let i = 0; i < all.length; i++) {
      const a = all[i];
      for (let j = firstNonAnchor; j < all.length; j++) {
        if (i === j) continue;
        const b = all[j];
        if (b.isAnchor) continue;
        if (!a.isAnchor && spatialGt(a, b)) continue;
        // Strict interior overlap only (pad = 0): flush/tight placement NEVER pushes!
        const ox = a.gx < b.gx + b.gw && a.gx + a.gw > b.gx;
        const oy = a.gy < b.gy + b.gh && a.gy + a.gh > b.gy;
        if (ox && oy) {
          const ovX = Math.min(a.gx + a.gw, b.gx + b.gw) - Math.max(a.gx, b.gx);
          const ovY = Math.min(a.gy + a.gh, b.gy + b.gh) - Math.max(a.gy, b.gy);
          const pushR = a.gx + a.gw - b.gx;
          const pushL = b.gx + b.gw - a.gx;
          const pushD = a.gy + a.gh - b.gy;
          const pushU = b.gy + b.gh - a.gy;
          if (ovY <= 2 && ovX >= 3) {
            b.gy = clamp(pushD <= pushU ? a.gy + a.gh : a.gy - b.gh, -10000, 10000);
          } else {
            const minX = Math.min(pushR, pushL);
            const minY = Math.min(pushD, pushU);
            if (minX <= minY + 4) {
              b.gx = clamp(pushR <= pushL ? a.gx + a.gw : a.gx - b.gw, -10000, 10000);
            } else {
              b.gy = clamp(pushD <= pushU ? a.gy + a.gh : a.gy - b.gh, -10000, 10000);
            }
          }
          moved = true;
        }
      }
    }
    if (!moved) break;
  }
  const shifts = new Map();
  for (let i = firstNonAnchor; i < all.length; i++) {
    const item = all[i];
    if (item.gx !== item.origGx || item.gy !== item.origGy) {
      shifts.set(item.id, { gx: item.gx, gy: item.gy, node: item.node });
    }
  }
  return shifts;
}

/**
 * 1D rightward auto-push preview for flush horizontal docking
 * (matches Rust `resolve_collisions_rightward` 1:1).
 */
export function previewRightwardShifts(graph, anchorRects) {
  const nodes = graph?.nodes || [];
  if (!nodes.length || !Array.isArray(anchorRects) || anchorRects.length === 0) return new Map();
  const anchorIds = new Set(anchorRects.map(a => a.id));
  const all = [];
  for (let i = 0; i < anchorRects.length; i++) {
    const a = anchorRects[i];
    all.push({
      isAnchor: true,
      id: a.id,
      gx: a.gx,
      gy: a.gy,
      origGx: a.origGx ?? a.gx,
      origGy: a.origGy ?? a.gy,
      gw: Math.max(14, a.gw || 16),
      gh: Math.max(8, a.gh || 8),
      node: a.node || null,
    });
  }
  const firstNonAnchor = all.length;
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    if (anchorIds.has(n.id)) continue;
    all.push({
      isAnchor: n.node_type === "container",
      id: n.id,
      gx: n.gx,
      gy: n.gy,
      origGx: n.gx,
      origGy: n.gy,
      gw: Math.max(14, n.gw || 16),
      gh: Math.max(8, n.gh || 8),
      node: n,
    });
  }
  const spatialGt = (a, b) => a.gx !== b.gx ? a.gx > b.gx : a.gy !== b.gy ? a.gy > b.gy : a.id > b.id;
  for (let pass = 0; pass < 32; pass++) {
    let moved = false;
    for (let i = 0; i < all.length; i++) {
      const a = all[i];
      for (let j = firstNonAnchor; j < all.length; j++) {
        if (i === j) continue;
        const b = all[j];
        if (b.isAnchor) continue;
        if (!a.isAnchor && spatialGt(a, b)) continue;
        const ox = a.gx < b.gx + b.gw && a.gx + a.gw > b.gx;
        const oy = a.gy < b.gy + b.gh && a.gy + a.gh > b.gy;
        if (ox && oy) {
          const nextX = clamp(a.gx + a.gw, -10000, 10000);
          if (b.gx !== nextX) {
            b.gx = nextX;
            moved = true;
          }
        }
      }
    }
    if (!moved) break;
  }
  const shifts = new Map();
  for (let i = firstNonAnchor; i < all.length; i++) {
    const item = all[i];
    if (item.gx !== item.origGx || item.gy !== item.origGy) {
      shifts.set(item.id, { gx: item.gx, gy: item.gy, node: item.node });
    }
  }
  return shifts;
}

/**
 * 4-side vertical flush edge snapping:
 * When a dragged card's top or bottom edge comes within `tol` grid units of a horizontally
 * overlapping neighbor's bottom/top edge, snap flush (0 gap, 0 overlap) cleanly!
 */
export function snapVerticalFlush(graph, gx, gy, gw, gh, excludeIds = null, tol = 2) {
  const nodes = graph?.nodes || [];
  let bestGy = gy;
  let bestGx = gx;
  let bestDist = tol + 1;
  let snapped = false;
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    if (excludeIds && excludeIds.has(n.id)) continue;
    const nw = Math.max(14, n.gw || 16);
    const nh = Math.max(8, n.gh || 8);
    // Require horizontal overlap (at least 4 units) so distant columns don't pull vertically
    const ovX = Math.min(gx + gw, n.gx + nw) - Math.max(gx, n.gx);
    if (ovX < 4) continue;
    // Below neighbor (our top touches neighbor's bottom)
    const distBelow = Math.abs(gy - (n.gy + nh));
    if (distBelow <= tol && distBelow < bestDist) {
      bestDist = distBelow;
      bestGy = n.gy + nh;
      bestGx = Math.abs(gx - n.gx) <= 1 ? n.gx : gx;
      snapped = true;
    }
    // Above neighbor (our bottom touches neighbor's top)
    const distAbove = Math.abs((gy + gh) - n.gy);
    if (distAbove <= tol && distAbove < bestDist) {
      bestDist = distAbove;
      bestGy = n.gy - gh;
      bestGx = Math.abs(gx - n.gx) <= 1 ? n.gx : gx;
      snapped = true;
    }
  }
  return { gx: clamp(bestGx, -10000, 10000), gy: clamp(bestGy, -10000, 10000), snapped };
}

export function portPairPriority(outKind, inKind, outId, inId) {
  let base = 20;
  if (
    (outKind === "stream" && (inKind === "stream" || inKind === "any")) ||
    (outKind === "any" && inKind === "stream")
  ) {
    base = 100;
  } else if (
    (outKind === "value" && (inKind === "value" || inKind === "any")) ||
    (outKind === "list" && (inKind === "list" || inKind === "any"))
  ) {
    base = 85;
  } else if (
    (outKind === "stream" && (inKind === "value" || inKind === "list")) ||
    (outKind === "value" && inKind === "stream")
  ) {
    base = 70;
  } else if (
    (outKind === "status" && (inKind === "status" || inKind === "trigger" || inKind === "any")) ||
    (outKind === "trigger" && (inKind === "trigger" || inKind === "any"))
  ) {
    base = 55;
  } else if (outKind === "stderr" && (inKind === "stderr" || inKind === "any")) {
    base = 40;
  } else if (outKind === "stderr" && inKind === "stream") {
    base = 25;
  }
  return base + (outId === "out" ? 4 : 0) + (inId === "in" ? 4 : 0);
}

function normalizePortList(ports, isOut) {
  if (!Array.isArray(ports)) return [];
  return ports.map(p => {
    if (typeof p === "string") {
      return { id: isOut ? "out" : "in", kind: p, label: p };
    }
    const lbl = p.label || p.id || p.kind || (isOut ? "stdout" : "stdin");
    const id = p.id || (lbl === "stdin" ? "in" : lbl === "stdout" ? "out" : lbl);
    return { id, kind: p.kind || "stream", label: lbl, connected: Boolean(p.connected) };
  });
}

/**
 * Compute flush-docking metadata + auto-wire preview for a specific `(target, side)` edge.
 * Mirrors Rust `DockModule` left-anchor vs left-push logic 1:1.
 */
export function computeDockTargetForEdge(graph, target, side, opts) {
  const nodes = graph?.nodes || [];
  const wires = graph?.wires || [];
  const {
    dragName,
    dragGw = 16,
    dragGh = 8,
    dragPortsIn = [],
    dragPortsOut = [],
    excludeNodeId = null,
    autoWire = true,
  } = opts || {};

  if (!target || (side === "left" && target.node_type === "container")) return null;
  const tw = Math.max(14, target.gw || 16);
  const th = Math.max(8, target.gh || 8);

  let targetGx;
  let pushedTarget = false;
  const targetGy = target.gy;
  if (side === "left") {
    const leftX = clamp(target.gx - dragGw, -10000, 10000);
    const leftBlocked = nodes.some(other => {
      if (other.id === target.id || (excludeNodeId != null && other.id === excludeNodeId)) return false;
      const ow = Math.max(14, other.gw || 16);
      const oh = Math.max(8, other.gh || 8);
      return leftX < other.gx + ow && leftX + dragGw > other.gx && targetGy < other.gy + oh && targetGy + dragGh > other.gy;
    });
    if (leftBlocked) {
      targetGx = clamp(target.gx, -10000, 10000);
      pushedTarget = true;
    } else {
      targetGx = leftX;
      pushedTarget = false;
    }
  } else {
    targetGx = clamp(target.gx + tw, -10000, 10000);
  }

  const bIns = normalizePortList(dragPortsIn, false);
  const bOuts = normalizePortList(dragPortsOut, true);
  const tIns = normalizePortList(target.ports_in || [], false);
  const tOuts = normalizePortList(target.ports_out || [], true);
  const nodeById = new Map();
  for (let i = 0; i < nodes.length; i++) nodeById.set(nodes[i].id, nodes[i]);

  const bHasAnyWire = excludeNodeId != null && wires.some(w => w.from_node === excludeNodeId || w.to_node === excludeNodeId);
  const facingAlreadyWired = excludeNodeId != null && (
    side === "left"
      ? wires.some(w => w.from_node === excludeNodeId)
      : wires.some(w => w.to_node === excludeNodeId)
  );

  let wirePreview = null;
  if (autoWire && !facingAlreadyWired) {
    if (!bHasAnyWire && side === "left" && bIns.length > 0 && bOuts.length > 0) {
      let bestScore = -1;
      for (let i = 0; i < wires.length; i++) {
        const w = wires[i];
        if (w.to_node !== target.id || w.from_node === excludeNodeId) continue;
        const tIn = tIns.find(p => p.id === w.to_port);
        const tInKind = tIn?.kind || w.kind;
        const bestIn = bIns
          .filter(p => autoWireCompatible(w.kind, p.kind))
          .sort((a, b) => portPairPriority(w.kind, b.kind, w.from_port, b.id) - portPairPriority(w.kind, a.kind, w.from_port, a.id))[0];
        const bestOut = bOuts
          .filter(p => autoWireCompatible(p.kind, tInKind))
          .sort((a, b) => portPairPriority(b.kind, tInKind, b.id, w.to_port) - portPairPriority(a.kind, tInKind, a.id, w.to_port))[0];
        if (!bestIn || !bestOut) continue;
        if (excludeNodeId != null && (isForbiddenPair(graph, w.from_node, excludeNodeId) || isForbiddenPair(graph, excludeNodeId, target.id))) continue;
        const score = portPairPriority(w.kind, bestIn.kind, w.from_port, bestIn.id) + portPairPriority(bestOut.kind, tInKind, bestOut.id, w.to_port);
        if (score > bestScore) {
          bestScore = score;
          wirePreview = {
            mode: "splice_left",
            kind: bestOut.kind === "any" ? tInKind : bestOut.kind,
            srcNode: nodeById.get(w.from_node) || null,
            dstNode: target,
            outLabel: bestOut.label,
            inLabel: tIn?.label || w.to_port,
          };
        }
      }
    } else if (!bHasAnyWire && side === "right" && bIns.length > 0 && bOuts.length > 0) {
      const outWires = wires.filter(w => w.from_node === target.id && w.to_node !== excludeNodeId);
      if (outWires.length === 1) {
        const w = outWires[0];
        const dst = nodeById.get(w.to_node);
        if (dst) {
          const dstIns = normalizePortList(dst.ports_in || [], false);
          const dIn = dstIns.find(p => p.id === w.to_port);
          const dInKind = dIn?.kind || w.kind;
          const bestIn = bIns
            .filter(p => autoWireCompatible(w.kind, p.kind))
            .sort((a, b) => portPairPriority(w.kind, b.kind, w.from_port, b.id) - portPairPriority(w.kind, a.kind, w.from_port, a.id))[0];
          const bestOut = bOuts
            .filter(p => autoWireCompatible(p.kind, dInKind))
            .sort((a, b) => portPairPriority(b.kind, dInKind, b.id, w.to_port) - portPairPriority(a.kind, dInKind, a.id, w.to_port))[0];
          if (
            bestIn &&
            bestOut &&
            (excludeNodeId == null || (!isForbiddenPair(graph, target.id, excludeNodeId) && !isForbiddenPair(graph, excludeNodeId, dst.id)))
          ) {
            wirePreview = {
              mode: "splice_right",
              kind: w.kind,
              srcNode: target,
              dstNode: dst,
              outLabel: w.from_port,
              inLabel: bestIn.label,
            };
          }
        }
      }
    }

    if (!wirePreview) {
      const leftPorts = side === "left" ? bOuts : tOuts;
      const rightPorts = side === "left" ? tIns : bIns;
      const rightNodeId = side === "left" ? target.id : excludeNodeId;
      const cycleBlocked = excludeNodeId != null && (
        side === "left"
          ? isForbiddenPair(graph, excludeNodeId, target.id)
          : isForbiddenPair(graph, target.id, excludeNodeId)
      );
      if (!cycleBlocked && leftPorts.length > 0 && rightPorts.length > 0) {
        const alignedPairs = [];
        const usedIn = new Set();
        for (let oi = 0; oi < leftPorts.length; oi++) {
          const op = leftPorts[oi];
          const oy = (oi + 0.5) / leftPorts.length;
          let bestRow = null;
          for (let ii = 0; ii < rightPorts.length; ii++) {
            if (usedIn.has(ii)) continue;
            const ip = rightPorts[ii];
            if (!autoWireCompatible(op.kind, ip.kind)) continue;
            if (rightNodeId != null && wires.some(w => w.to_node === rightNodeId && w.to_port === ip.id)) continue;
            const iy = (ii + 0.5) / rightPorts.length;
            if (Math.abs(oy - iy) <= 0.14) {
              const sc = portPairPriority(op.kind, ip.kind, op.id, ip.id) + (op.kind === ip.kind ? 50 : 0);
              if (!bestRow || sc > bestRow.sc) bestRow = { sc, ii, op, ip };
            }
          }
          if (bestRow) {
            usedIn.add(bestRow.ii);
            alignedPairs.push(bestRow);
          }
        }
        if (alignedPairs.length > 0) {
          const primary = alignedPairs[0];
          wirePreview = {
            mode: "connect",
            kind: primary.op.kind === "any" ? primary.ip.kind : primary.op.kind,
            srcNode: side === "left" ? null : target,
            dstNode: side === "left" ? target : null,
            outLabel: alignedPairs.length > 1 ? `${alignedPairs.length} ports` : primary.op.label,
            inLabel: alignedPairs.length > 1 ? "parallel" : primary.ip.label,
            pairCount: alignedPairs.length,
          };
        } else {
          let bestScore = -1;
          for (let oi = 0; oi < leftPorts.length; oi++) {
            const op = leftPorts[oi];
            for (let ii = 0; ii < rightPorts.length; ii++) {
              const ip = rightPorts[ii];
              if (!autoWireCompatible(op.kind, ip.kind)) continue;
              if (rightNodeId != null && wires.some(w => w.to_node === rightNodeId && w.to_port === ip.id)) continue;
              const score = portPairPriority(op.kind, ip.kind, op.id, ip.id) + (op.kind === ip.kind ? 40 : 0);
              if (score > bestScore) {
                bestScore = score;
                wirePreview = {
                  mode: "connect",
                  kind: op.kind === "any" ? ip.kind : op.kind,
                  srcNode: side === "left" ? null : target,
                  dstNode: side === "left" ? target : null,
                  outLabel: op.label,
                  inLabel: ip.label,
                  pairCount: 1,
                };
              }
            }
          }
        }
      }
    }
  }

  if (!wirePreview && autoWire) return null;

  const seamGx = side === "left" ? targetGx + dragGw : target.gx + tw;
  const seamGy = targetGy + Math.min(th, dragGh) * 0.5;
  return {
    targetNode: target,
    side,
    pushedTarget,
    targetGx,
    targetGy,
    dragName: dragName || "module",
    dragGw,
    dragGh,
    seamGx,
    seamGy,
    wirePreview,
    autoWire: Boolean(autoWire),
  };
}

export function findModuleDropTarget(graph, _cam, _sx, _sy, opts) {
  const nodes = graph?.nodes || [];
  if (!nodes.length) return null;
  const { dragGx, dragGy, dragGw = 16, dragGh = 8, excludeNodeId = null } = opts || {};
  if (dragGx == null || dragGy == null) return null;
  const edgeTol = 2;

  let best = null;
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    if (excludeNodeId != null && n.id === excludeNodeId) continue;
    const nw = Math.max(14, n.gw || 16);
    const nh = Math.max(8, n.gh || 8);
    const ovY = Math.min(dragGy + dragGh, n.gy + nh) - Math.max(dragGy, n.gy);
    const minH = Math.min(dragGh, nh);
    const alignedY = Math.abs(dragGy - n.gy) <= 2 || ovY >= minH * 0.45;
    if (!alignedY) continue;

    const distRight = Math.abs(dragGx - (n.gx + nw));
    if (distRight <= edgeTol) {
      const score = distRight * 10 + Math.abs(dragGy - n.gy);
      if (!best || score < best.score) best = { target: n, side: "right", score };
    }
    if (n.node_type !== "container") {
      const distLeft = Math.abs((dragGx + dragGw) - n.gx);
      if (distLeft <= edgeTol) {
        const score = distLeft * 10 + Math.abs(dragGy - n.gy);
        if (!best || score < best.score) best = { target: n, side: "left", score };
      }
    }
  }
  if (!best) return null;
  return computeDockTargetForEdge(graph, best.target, best.side, opts);
}

/**
 * Exact Bitwig Grid 4-Mode DropIntent Classifier (commit-on-drop, ZERO live hover pushing!):
 *   1. `single_port`  — pointer near a specific compatible jack -> compact port bounding box
 *   2. `module_edge`  — pointer over left/right edge band of a node -> tall vertical insertion bar
 *   3. `module_body`  — pointer over center body of a replaceable node -> swap bounding frame
 *   4. `wire_splice`  — pointer over a wire segment -> compact wire splice box
 *   5. `empty_canvas` — free space -> full module-sized ghost card snapped to grid
 */
export function classifyDropIntent(graph, cam, sx, sy, opts) {
  const nodes = graph?.nodes || [];
  const z = cam?.zoom || 1;
  const {
    dragName = "module",
    dragNodeType = "",
    dragGx,
    dragGy,
    dragGw = 16,
    dragGh = 8,
    dragPortsIn = [],
    dragPortsOut = [],
    excludeNodeId = null,
    autoWire = true,
    allowSplice = true,
  } = opts || {};

  const bIns = normalizePortList(dragPortsIn, false);
  const bOuts = normalizePortList(dragPortsOut, true);
  const hasPointer = Number.isFinite(sx) && Number.isFinite(sy);

  // 1. Single Port hit zone (compact port-sized bounding box — solves multi-port ambiguity!)
  if (hasPointer && autoWire) {
    const portRadius = clamp(Math.round(18 * z), 13, 22);
    let bestPort = null;
    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      if (excludeNodeId != null && n.id === excludeNodeId) continue;
      // Check input ports (requires dragged node to have compatible output port)
      if (bOuts.length > 0 && (excludeNodeId == null || !isForbiddenPair(graph, excludeNodeId, n.id))) {
        const pins = n.ports_in || [];
        for (let pi = 0; pi < pins.length; pi++) {
          const p = pins[pi];
          if (!bOuts.some(bo => autoWireCompatible(bo.kind, p.kind))) continue;
          const pos = portScreenPos(n, p.id, "in", cam);
          const dist = Math.hypot(pos.x - sx, pos.y - sy);
          if (dist <= portRadius && (!bestPort || dist < bestPort.dist)) {
            bestPort = { kind: "single_port", targetNode: n, port: p, side: "in", x: pos.x, y: pos.y, dist, dragName };
          }
        }
      }
      // Check output ports (requires dragged node to have compatible input port)
      if (bIns.length > 0 && (excludeNodeId == null || !isForbiddenPair(graph, n.id, excludeNodeId))) {
        const pouts = n.ports_out || [];
        for (let po = 0; po < pouts.length; po++) {
          const p = pouts[po];
          if (!bIns.some(bi => autoWireCompatible(p.kind, bi.kind))) continue;
          const pos = portScreenPos(n, p.id, "out", cam);
          const dist = Math.hypot(pos.x - sx, pos.y - sy);
          if (dist <= portRadius && (!bestPort || dist < bestPort.dist)) {
            bestPort = { kind: "single_port", targetNode: n, port: p, side: "out", x: pos.x, y: pos.y, dist, dragName };
          }
        }
      }
    }
    if (bestPort) return bestPort;
  }

  // 2. Module Left/Right Edge Insertion Zone (tall vertical glowing bar spanning target height!)
  const edgeBand = clamp(Math.round(24 * z), 14, 30);
  if (hasPointer) {
    let bestEdge = null;
    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      if (excludeNodeId != null && n.id === excludeNodeId) continue;
      const r = nodeScreenRect(n, cam);
      if (sy < r.y - 6 || sy > r.y + r.h + 6) continue;
      const dLeft = Math.abs(sx - r.x);
      const dRight = Math.abs(sx - (r.x + r.w));
      if (dLeft <= edgeBand && n.node_type !== "container" && (!bestEdge || dLeft < bestEdge.dist)) {
        const dt = computeDockTargetForEdge(graph, n, "left", opts);
        if (dt) {
          bestEdge = { kind: "module_edge", targetNode: n, side: "left", rect: r, edgeX: r.x, dist: dLeft, dockTarget: dt, dragName };
        }
      }
      if (dRight <= edgeBand && (!bestEdge || dRight < bestEdge.dist)) {
        const dt = computeDockTargetForEdge(graph, n, "right", opts);
        if (dt) {
          bestEdge = { kind: "module_edge", targetNode: n, side: "right", rect: r, edgeX: r.x + r.w, dist: dRight, dockTarget: dt, dragName };
        }
      }
    }
    if (bestEdge) return bestEdge;
  }

  // 3. Module Center Body Swap/Replace Zone (bounding frame around stationary target node!)
  const dragIsBoundary = dragNodeType === "in" || dragNodeType === "out" || dragNodeType === "container";
  if (hasPointer && !dragIsBoundary) {
    for (let i = nodes.length - 1; i >= 0; i--) {
      const n = nodes[i];
      if (excludeNodeId != null && n.id === excludeNodeId) continue;
      if (n.node_type === "in" || n.node_type === "out" || n.node_type === "container") continue;
      const r = nodeScreenRect(n, cam);
      if (sx >= r.x && sx <= r.x + r.w && sy >= r.y && sy <= r.y + r.h) {
        return { kind: "module_body", targetNode: n, rect: r, dragName };
      }
    }
  }

  // 4. Wire Splice Zone (compact port-sized highlight box on a wire midpoint!)
  if (hasPointer && allowSplice && bIns.length > 0 && bOuts.length > 0) {
    const wt = findWireInsertTarget(graph, cam, sx, sy, excludeNodeId);
    if (wt) {
      return { kind: "wire_splice", wireTarget: wt, dragName };
    }
  }

  // 5. Empty Canvas Free Placement (full module-sized ghost card snapped to grid, 4-side vertical flush)
  const excl = excludeNodeId != null ? new Set([excludeNodeId]) : null;
  const vSnap = dragGx != null && dragGy != null
    ? snapVerticalFlush(graph, dragGx, dragGy, dragGw, dragGh, excl, 2)
    : { gx: dragGx, gy: dragGy, snapped: false };
  return {
    kind: "empty_canvas",
    snapGx: vSnap.gx,
    snapGy: vSnap.gy,
    vSnapped: Boolean(vSnap.snapped),
    dragName,
  };
}

function segmentsIntersect(ax, ay, bx, by, cx, cy, dx, dy) {
  const ccw = (p1x, p1y, p2x, p2y, p3x, p3y) =>
    (p3y - p1y) * (p2x - p1x) > (p2y - p1y) * (p3x - p1x);
  return (
    ccw(ax, ay, cx, cy, dx, dy) !== ccw(bx, by, cx, cy, dx, dy) &&
    ccw(ax, ay, bx, by, cx, cy) !== ccw(ax, ay, bx, by, dx, dy)
  );
}

export function formatBytes(b) {
  const n = Number(b || 0);
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

export function hitTestWire(graph, cam, px, py, maxDist = 11) {
  if (!graph || !Array.isArray(graph.wires)) return null;
  const nodeById = new Map();
  for (let i = 0; i < (graph.nodes || []).length; i++) {
    nodeById.set(graph.nodes[i].id, graph.nodes[i]);
  }
  let best = null;
  let bestDist = maxDist;
  for (let wi = 0; wi < graph.wires.length; wi++) {
    const w = graph.wires[wi];
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    if (isFlushDocked(fn, tn, p0, p1, cam.zoom)) {
      const mx = (p0.x + p1.x) / 2;
      const my = (p0.y + p1.y) / 2;
      const d = Math.hypot(mx - px, my - py);
      if (d < Math.max(12, maxDist + 2) && d < bestDist) {
        bestDist = d;
        best = w;
      }
      continue;
    }
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    for (let s = 1; s <= 15; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 16);
      const d = Math.hypot(pt.x - px, pt.y - py);
      if (d < bestDist) {
        bestDist = d;
        best = w;
      }
    }
  }
  return best;
}

/**
 * Single unified spatial hit-test stack driving BOTH hover cursors AND Focus Spotlight / Wire Peek:
 *   1. Minimap  2. Ports (magnetic 13px)  3. Resizable corner handle  4. Node body  5. Wire curves  6. Empty canvas
 */
export function hitTestStage(graph, cam, sx, sy, canvasSize) {
  if (!graph || !Array.isArray(graph.nodes)) return { kind: "empty" };
  const cw = canvasSize?.w || 960;
  const ch = canvasSize?.h || 520;
  if (cw >= 340 && ch >= 200 && sx >= cw - 14 - 204 && sx <= cw - 14 && sy >= ch - 14 - 118 && sy <= ch - 14) {
    return { kind: "minimap" };
  }

  // 2. Ports (top priority over card body!)
  const portR = Math.max(10, Math.min(16, 13 * Math.max(0.75, cam.zoom)));
  let bestPort = null;
  let bestPortD = portR;
  for (let i = graph.nodes.length - 1; i >= 0; i--) {
    const n = graph.nodes[i];
    for (const side of ["in", "out"]) {
      const list = staticPortsForNode(n, side);
      for (let pi = 0; pi < list.length; pi++) {
        const p = list[pi];
        const pos = portScreenPos(n, p.id, side, cam);
        const d = Math.hypot(pos.x - sx, pos.y - sy);
        if (d < bestPortD) {
          bestPortD = d;
          bestPort = { kind: "port", node: n, port: p, side, x: pos.x, y: pos.y };
        }
      }
    }
  }
  if (bestPort) return bestPort;

  // 3. Resizable card corner handle + 4. Card body
  for (let i = graph.nodes.length - 1; i >= 0; i--) {
    const n = graph.nodes[i];
    const r = nodeScreenRect(n, cam);
    if (sx >= r.x && sx <= r.x + r.w && sy >= r.y && sy <= r.y + r.h) {
      if (n.resizable && sx >= r.x + r.w - 20 && sy >= r.y + r.h - 20) {
        return { kind: "resize", node: n };
      }
      return { kind: "node", node: n };
    }
  }

  // 5. Patch cords (clickable + Wire-Hover Live Stream Peek!)
  const w = hitTestWire(graph, cam, sx, sy, 9);
  if (w) {
    const fn = graph.nodes.find(n => n.id === w.from_node) || null;
    const tn = graph.nodes.find(n => n.id === w.to_node) || null;
    return { kind: "wire", wire: w, fromNode: fn, toNode: tn, x: sx, y: sy };
  }

  return { kind: "empty" };
}

/**
 * Compute Bitwig Focus Spotlight dimming sets:
 *  - Port hover  -> wires touching that port = 1.00, unrelated = 0.15
 *  - Wire hover  -> that wire = 1.00 + BOTH endpoint jacks highlight
 *  - Node hover  -> 1-hop incoming/outgoing wires = 1.00 (or FULL transitive BFS chain when `altHeld`!)
 *  - Selection   -> selected wires + 1-hop wires touching selected nodes = 1.00
 *  - Neutral     -> `active: false` (all cables render at balanced 0.60 alpha)
 */
export function computeSpotlightState(graph, hoverTarget, sel, altHeld = false) {
  const wires = graph?.wires || [];
  const wireIds = new Set();
  const portKeys = new Set();
  if (!wires.length) return { active: false, wireIds, portKeys };

  if (hoverTarget?.kind === "wire" && hoverTarget.wire) {
    const w = hoverTarget.wire;
    wireIds.add(w.id);
    portKeys.add(`${w.from_node}:out:${w.from_port}`);
    portKeys.add(`${w.to_node}:in:${w.to_port}`);
    return { active: true, wireIds, portKeys };
  }

  if (hoverTarget?.kind === "port" && hoverTarget.node && hoverTarget.port) {
    const nid = hoverTarget.node.id;
    const pid = hoverTarget.port.id;
    const side = hoverTarget.side;
    portKeys.add(`${nid}:${side}:${pid}`);
    for (let i = 0; i < wires.length; i++) {
      const w = wires[i];
      if ((side === "out" && w.from_node === nid && w.from_port === pid) || (side === "in" && w.to_node === nid && w.to_port === pid)) {
        wireIds.add(w.id);
        portKeys.add(`${w.from_node}:out:${w.from_port}`);
        portKeys.add(`${w.to_node}:in:${w.to_port}`);
      }
    }
    return { active: true, wireIds, portKeys };
  }

  if (hoverTarget?.kind === "node" && hoverTarget.node) {
    const rootId = hoverTarget.node.id;
    if (altHeld) {
      // Transitive BFS upstream & downstream full pipeline trace!
      const seenNodes = new Set([rootId]);
      const upQ = [rootId];
      while (upQ.length > 0) {
        const cur = upQ.shift();
        for (let i = 0; i < wires.length; i++) {
          const w = wires[i];
          if (w.to_node === cur) {
            wireIds.add(w.id);
            if (!seenNodes.has(w.from_node)) {
              seenNodes.add(w.from_node);
              upQ.push(w.from_node);
            }
          }
        }
      }
      const downQ = [rootId];
      while (downQ.length > 0) {
        const cur = downQ.shift();
        for (let i = 0; i < wires.length; i++) {
          const w = wires[i];
          if (w.from_node === cur) {
            wireIds.add(w.id);
            if (!seenNodes.has(w.to_node)) {
              seenNodes.add(w.to_node);
              downQ.push(w.to_node);
            }
          }
        }
      }
    } else {
      for (let i = 0; i < wires.length; i++) {
        const w = wires[i];
        if (w.from_node === rootId || w.to_node === rootId) {
          wireIds.add(w.id);
        }
      }
    }
    return { active: true, wireIds, portKeys };
  }

  const selNodes = sel?.nodeIds || [];
  const selWires = sel?.wireIds || [];
  if (selNodes.length > 0 || selWires.length > 0) {
    const ns = new Set(selNodes);
    for (let i = 0; i < selWires.length; i++) wireIds.add(selWires[i]);
    for (let i = 0; i < wires.length; i++) {
      const w = wires[i];
      if (ns.has(w.from_node) || ns.has(w.to_node)) wireIds.add(w.id);
    }
    return { active: true, wireIds, portKeys };
  }

  return { active: false, wireIds, portKeys };
}

/**
 * Compute marquee hit-test: returns `{ nodeIds, wireIds }`.
 * Supports WIRE-ONLY marquee selection when dragging across wires without touching any node!
 */
export function marqueeHitTest(graph, cam, x0, y0, x1, y1) {
  const nodes = graph?.nodes || [];
  const wires = graph?.wires || [];
  const nodeById = new Map();
  const hitNodes = [];
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    nodeById.set(n.id, n);
    const r = nodeScreenRect(n, cam);
    if (r.x + r.w >= x0 && r.x <= x1 && r.y + r.h >= y0 && r.y <= y1) {
      hitNodes.push(n.id);
    }
  }
  const hitSet = new Set(hitNodes);
  const hitWires = [];
  for (let i = 0; i < wires.length; i++) {
    const w = wires[i];
    if (hitSet.size > 0 && (hitSet.has(w.from_node) || hitSet.has(w.to_node))) {
      hitWires.push(w.id);
      continue;
    }
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    let prev = p0;
    let touched = false;
    for (let s = 1; s <= 20; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 20);
      if (segmentIntersectsRect(prev.x, prev.y, pt.x, pt.y, x0, y0, x1, y1)) {
        touched = true;
        break;
      }
      prev = pt;
    }
    if (touched) hitWires.push(w.id);
  }
  return { nodeIds: hitNodes, wireIds: hitWires };
}

function segmentIntersectsRect(ax, ay, bx, by, x0, y0, x1, y1) {
  if (Math.max(ax, bx) < x0 || Math.min(ax, bx) > x1 || Math.max(ay, by) < y0 || Math.min(ay, by) > y1) {
    return false;
  }
  if ((ax >= x0 && ax <= x1 && ay >= y0 && ay <= y1) || (bx >= x0 && bx <= x1 && by >= y0 && by <= y1)) {
    return true;
  }
  // Sample midpoint and quarters for fast reliable intersection
  for (const t of [0.25, 0.5, 0.75]) {
    const px = ax + (bx - ax) * t;
    const py = ay + (by - ay) * t;
    if (px >= x0 && px <= x1 && py >= y0 && py <= y1) return true;
  }
  return false;
}

/**
 * Shared projection math for the live interactive Viewport Minimap.
 */
export function minimapGeometry(graph, cam, canvasSize, mmW, mmH) {
  const vw = Math.max(200, canvasSize.w || 960);
  const vh = Math.max(150, canvasSize.h || 520);
  const viewW0 = -cam.panX / cam.zoom;
  const viewH0 = -cam.panY / cam.zoom;
  const viewW1 = (vw - cam.panX) / cam.zoom;
  const viewH1 = (vh - cam.panY) / cam.zoom;

  let minX = viewW0, minY = viewH0, maxX = viewW1, maxY = viewH1;
  const nodes = graph?.nodes || [];
  for (let i = 0; i < nodes.length; i++) {
    const r = nodeWorldRect(nodes[i]);
    if (r.x < minX) minX = r.x;
    if (r.y < minY) minY = r.y;
    if (r.x + r.w > maxX) maxX = r.x + r.w;
    if (r.y + r.h > maxY) maxY = r.y + r.h;
  }
  const pad = 160;
  minX -= pad;
  minY -= pad;
  maxX += pad;
  maxY += pad;
  const spanX = Math.max(400, maxX - minX);
  const spanY = Math.max(260, maxY - minY);
  const innerW = mmW - 12;
  const innerH = mmH - 12;
  const scale = Math.min(innerW / spanX, innerH / spanY);
  const offX = 6 + (innerW - spanX * scale) / 2;
  const offY = 6 + (innerH - spanY * scale) / 2;
  const toMm = (wx, wy) => ({
    x: offX + (wx - minX) * scale,
    y: offY + (wy - minY) * scale,
  });
  const fromMm = (mx, my) => ({
    wx: minX + (mx - offX) / scale,
    wy: minY + (my - offY) / scale,
  });
  const vp0 = toMm(viewW0, viewH0);
  const vp1 = toMm(viewW1, viewH1);
  return {
    toMm,
    fromMm,
    scale,
    vp: {
      x: vp0.x,
      y: vp0.y,
      w: Math.max(10, vp1.x - vp0.x),
      h: Math.max(8, vp1.y - vp0.y),
    },
  };
}

export function arrowTriangle(x, y, dx, dy, size) {
  const len = Math.hypot(dx, dy) || 1;
  const ux = dx / len;
  const uy = dy / len;
  const px = -uy;
  const py = ux;
  return [
    [x + ux * size * 0.8, y + uy * size * 0.8],
    [x - ux * size * 0.9 + px * size * 0.58, y - uy * size * 0.9 + py * size * 0.58],
    [x - ux * size * 0.9 - px * size * 0.58, y - uy * size * 0.9 - py * size * 0.58],
  ];
}

const B64_ALPH = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

export function encodeB64UrlUtf8(str) {
  const bytes = [];
  const s = String(str || "");
  for (let i = 0; i < s.length; i++) {
    let cp = s.charCodeAt(i);
    if (cp >= 0xd800 && cp <= 0xdbff && i + 1 < s.length) {
      const lo = s.charCodeAt(++i);
      cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
    }
    if (cp < 0x80) bytes.push(cp);
    else if (cp < 0x800) bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    else if (cp < 0x10000) bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    else bytes.push(0xf0 | (cp >> 18), 0x80 | ((cp >> 12) & 0x3f), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
  }
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i], b = i + 1 < bytes.length ? bytes[i + 1] : 0, c = i + 2 < bytes.length ? bytes[i + 2] : 0;
    const tri = (a << 16) | (b << 8) | c;
    out += B64_ALPH[(tri >> 18) & 63] + B64_ALPH[(tri >> 12) & 63];
    if (i + 1 < bytes.length) out += B64_ALPH[(tri >> 6) & 63];
    if (i + 2 < bytes.length) out += B64_ALPH[tri & 63];
  }
  return out;
}

export function decodeB64UrlUtf8(b64) {
  const s = String(b64 || "").replace(/=+$/, "");
  const bytes = [];
  let buf = 0, bits = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i] === "+" ? "-" : s[i] === "/" ? "_" : s[i];
    const v = B64_ALPH.indexOf(ch);
    if (v < 0) continue;
    buf = (buf << 6) | v;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      bytes.push((buf >> bits) & 0xff);
    }
  }
  let out = "";
  for (let i = 0; i < bytes.length; ) {
    const b0 = bytes[i++];
    if (b0 < 0x80) out += String.fromCharCode(b0);
    else if ((b0 & 0xe0) === 0xc0) out += String.fromCharCode(((b0 & 0x1f) << 6) | (bytes[i++] & 0x3f));
    else if ((b0 & 0xf0) === 0xe0) out += String.fromCharCode(((b0 & 0x0f) << 12) | ((bytes[i++] & 0x3f) << 6) | (bytes[i++] & 0x3f));
    else {
      const cp = (((b0 & 0x07) << 18) | ((bytes[i++] & 0x3f) << 12) | ((bytes[i++] & 0x3f) << 6) | (bytes[i++] & 0x3f)) - 0x10000;
      out += String.fromCharCode(0xd800 + (cp >> 10), 0xdc00 + (cp & 0x3ff));
    }
  }
  return out;
}
