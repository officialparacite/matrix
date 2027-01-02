// Theme tokens, signal colors, 4-tier adaptive zoom grid, wire-marquee hit test,
// minimap projection, and port-highlight helpers for Matrix (zero-leak GPUI painter).
import { home, settings as hostSettings } from "herdr";

export const BG = "#080d0a";
export const CANVAS_BG = "#060a08";
export const HEADER_BG = "#0c1410";
export const PANEL_BG = "#0e1712";
export const CARD_BG = "#0f1713";
export const CARD_SEL = "#15271e";
export const RAISED = "#1b2c22";
export const INPUT_BG = "#08100c";
export const BORDER = "#22362b";
export const BORDER_SUBTLE = "#16231c";
export const BORDER_HI = "#448565";
export const GRID_FINE = "#0a110d";
export const GRID_MINOR = "#0d1611";
export const GRID_MAJOR = "#14221b";
export const MUTE_ACCENT = "#4f5e57";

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
    desc: "Safe text transform (stdin -> stdout) — caches output on Play; downstream reuses cached spool.",
  },
  reads: {
    label: "reads",
    color: CYAN,
    desc: "Reads files from disk without modifying them — caches output on Play.",
  },
  changes: {
    label: "writes",
    color: ORANGE,
    desc: "Modifies files on disk — prompts for confirmation before executing on Play.",
  },
  interactive: {
    label: "tui",
    color: VIOLET,
    desc: "Interactive terminal program — pauses in a floating terminal on Play, then resumes downstream.",
  },
  unknown: {
    label: "script",
    color: AMBER,
    desc: "Arbitrary bash — prompts for confirmation on Play unless you toggle 'mark pure'.",
  },
};

// Shared state keys (bounded scalars/objects only)
export const MATRIX_OPEN_KEY = "matrix.open";
export const MATRIX_DONE_KEY = "matrix.done";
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

// Shared chrome layout heights/widths (single source of truth for render + coordinate transforms!)
export const HEADER_H = 44;
export const BASH_BAR_H = 46;
export const PALETTE_H = 184;
export const SUBGRID_BAR_H = 38;
export const SPLITTER_W = 6;

// World micro-grid unit: 1 unit = 20px (16x8 card = 320x160 px at 100% zoom)
export const GRID_UNIT = 20;
export const CARD_HEADER_H = 34;
export const CARD_FOOTER_H = 24;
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
  let s = String(hex || CYAN).trim();
  if (/^#[0-9a-fA-F]{3}$/.test(s)) {
    s = "#" + s[1] + s[1] + s[2] + s[2] + s[3] + s[3];
  } else {
    s = s.slice(0, 7);
  }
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


export function formatBytes(b) {
  const n = Number(b || 0);
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}


const B64_ALPH = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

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
    if (b0 < 0x80) {
      out += String.fromCharCode(b0);
    } else if ((b0 & 0xe0) === 0xc0) {
      if (i >= bytes.length || (bytes[i] & 0xc0) !== 0x80) { out += "\uFFFD"; continue; }
      const cp = ((b0 & 0x1f) << 6) | (bytes[i++] & 0x3f);
      out += cp >= 0x80 ? String.fromCharCode(cp) : "\uFFFD";
    } else if ((b0 & 0xf0) === 0xe0) {
      if (i + 1 >= bytes.length || (bytes[i] & 0xc0) !== 0x80 || (bytes[i + 1] & 0xc0) !== 0x80) { out += "\uFFFD"; continue; }
      const cp = ((b0 & 0x0f) << 12) | ((bytes[i++] & 0x3f) << 6) | (bytes[i++] & 0x3f);
      out += (cp >= 0x800 && (cp < 0xd800 || cp > 0xdfff)) ? String.fromCharCode(cp) : "\uFFFD";
    } else if ((b0 & 0xf8) === 0xf0) {
      if (i + 2 >= bytes.length || (bytes[i] & 0xc0) !== 0x80 || (bytes[i + 1] & 0xc0) !== 0x80 || (bytes[i + 2] & 0xc0) !== 0x80) { out += "\uFFFD"; continue; }
      const cp = ((b0 & 0x07) << 18) | ((bytes[i++] & 0x3f) << 12) | ((bytes[i++] & 0x3f) << 6) | (bytes[i++] & 0x3f);
      if (cp >= 0x10000 && cp <= 0x10ffff) {
        const u = cp - 0x10000;
        out += String.fromCharCode(0xd800 + (u >> 10), 0xdc00 + (u & 0x3ff));
      } else {
        out += "\uFFFD";
      }
    } else {
      out += "\uFFFD";
    }
  }
  return out;
}

export function safeJson(raw) {
  if (!raw || typeof raw !== "string") return null;
  try {
    return JSON.parse(raw);
  } catch (_) {
    return null;
  }
}
