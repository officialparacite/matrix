// Minimal opinionated chrome (draggable titlebar + unsaved indicator + live micro-output bar
// + bottom-right resize grip + unsaved-changes confirmation bar) for Matrix's embedded Neovim.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { props, shared, run, closeOverlay, spaces, settings as hostSettings } from "herdr";

const NVIM_STATE_KEY = "matrix.nvim.state";
const ICON_SPLIT = "mods/matrix-editor-chrome/icons/split.svg";
const ICON_FULL = "mods/matrix-editor-chrome/icons/fullscreen.svg";
const ICON_RESTORE = "mods/matrix-editor-chrome/icons/restore.svg";
const ICON_CLOSE = "mods/matrix-editor-chrome/icons/close.svg";

const BG_BAR = "#0a1611";
const BG_FOOT = "#07100c";
const INPUT_BG = "#0d1a14";
const BORDER = "#1d352a";
const BORDER_SUB = "#152820";
const WHITE = "#eaf6ef";
const FG = "#cfe6da";
const MUTED = "#7ca392";
const DIM = "#4d7060";
const CYAN = "#00e5ff";
const GREEN = "#00e676";
const AMBER = "#ffca28";
const RED = "#ff5252";

function alpha(hex, a) {
  const s = String(hex || CYAN).slice(0, 7);
  const v = Math.round(Math.max(0, Math.min(1, a)) * 255).toString(16).padStart(2, "0");
  return s + v;
}

function uiZoom() {
  try {
    const z = Number(hostSettings()?.zoom);
    return Number.isFinite(z) && z > 0.25 && z < 4 ? z : 1;
  } catch (_) {
    return 1;
  }
}

function clamp(v, lo, hi) {
  return v < lo ? lo : v > hi ? hi : v;
}

function encodeIpc(obj) {
  const raw = JSON.stringify(obj);
  const bytes = [];
  for (let i = 0; i < raw.length; i++) {
    let cp = raw.charCodeAt(i);
    if (cp < 0x80) bytes.push(cp);
    else if (cp < 0x800) bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    else bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
  }
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  let out = "";
  for (let i = 0; i < bytes.length; i += 3) {
    const a = bytes[i];
    const b = i + 1 < bytes.length ? bytes[i + 1] : 0;
    const c = i + 2 < bytes.length ? bytes[i + 2] : 0;
    out += alphabet[a >> 2];
    out += alphabet[((a & 3) << 4) | (b >> 4)];
    if (i + 1 < bytes.length) out += alphabet[((b & 15) << 2) | (c >> 6)];
    if (i + 2 < bytes.length) out += alphabet[c & 63];
  }
  return out;
}

function isOwnerTabActive(st) {
  if (!st?.ownerTab) return true;
  try {
    const sp = (spaces() || []).find(s => s.active);
    const tb = (sp?.tabs || []).find(t => t.active);
    if (!tb?.id) return true;
    return String(tb.id) === String(st.ownerTab);
  } catch (_) {
    return true;
  }
}

function sendMatrixAction(payload, st = null) {
  if (st && !isOwnerTabActive(st)) return false;
  try {
    run(`matrix.ipc:${encodeIpc(payload)}`, {});
    return true;
  } catch (_) {
    return false;
  }
}

export default class MatrixEditorChrome extends View {
  init() {
    this.resizing = null;
  }

  close() {
    this.resizing = null;
  }

  startResize(st, ev, cx) {
    const z = uiZoom();
    const x = Number(ev?.position?.x ?? 0) / z;
    const y = Number(ev?.position?.y ?? 0) / z;
    this.resizing = {
      startX: x,
      startY: y,
      origW: Number(st.width) || (st.split ? 1040 : 740),
      origH: Number(st.height) || (st.split ? 620 : 490),
      lastW: Number(st.width) || (st.split ? 1040 : 740),
      lastH: Number(st.height) || (st.split ? 620 : 490),
      lastSentAt: 0,
    };
    cx.notify();
  }

  onResizeMove(ev, cx) {
    const r = this.resizing;
    if (!r) return;
    if (ev?.pressed_button !== "left") {
      this.finishResize(cx);
      return;
    }
    const z = uiZoom();
    const x = Number(ev?.position?.x ?? 0) / z;
    const y = Number(ev?.position?.y ?? 0) / z;
    const nextW = clamp(Math.round(r.origW + (x - r.startX)), 460, 1680);
    const nextH = clamp(Math.round(r.origH + (y - r.startY)), 300, 980);
    const now = Date.now();
    if (
      (Math.abs(nextW - r.lastW) >= 14 || Math.abs(nextH - r.lastH) >= 14) &&
      now - r.lastSentAt >= 45
    ) {
      r.lastW = nextW;
      r.lastH = nextH;
      r.lastSentAt = now;
      sendMatrixAction({ action: "nvim_editor", op: "resize", width: nextW, height: nextH, done: false });
    }
  }

  finishResize(cx) {
    const r = this.resizing;
    if (!r) return;
    this.resizing = null;
    sendMatrixAction({ action: "nvim_editor", op: "resize", width: r.lastW, height: r.lastH, done: true });
    cx.notify();
  }

  render() {
    const p = props() || {};
    const role = p.role === "footer" ? "footer" : "titlebar";
    const st = shared(NVIM_STATE_KEY) || {};
    const accent = st.accent || CYAN;

    if (role === "footer") {
      return this.renderFooter(st, accent);
    }
    return this.renderTitlebar(st, accent);
  }

  renderTitlebar(st, accent) {
    const activeTab = st.tab || "bash";
    const isSplit = Boolean(st.split);
    const isFull = Boolean(st.fullscreen);
    const isDirty = Boolean(st.dirty);
    const hasErr = Boolean(st.error);
    const name = String(st.name || st.nodeType || "Node");

    const tabBtn = (tid, label) => {
      const active = isSplit ? (tid === "bash" || tid === "kdl") : (activeTab === tid);
      return div()
        .id(`mx-nv-tab-${tid}`)
        .flex_none()
        .h(22)
        .px(8)
        .rounded(4)
        .flex()
        .items_center()
        .bg(active ? alpha(accent, isSplit ? 0.16 : 0.22) : "#00000000")
        .border(1)
        .border_color(active ? (isSplit ? alpha(accent, 0.72) : accent) : BORDER_SUB)
        .text_size(11)
        .font_weight(active ? 700 : 500)
        .text_color(active ? WHITE : MUTED)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          sendMatrixAction({ action: "nvim_editor", op: "tab", tab: tid });
        })
        .child(label);
    };

    const iconBtn = (id, iconPath, col, active, onClick) =>
      div()
        .id(id)
        .w(24)
        .h(22)
        .flex_none()
        .rounded(4)
        .flex()
        .items_center()
        .justify_center()
        .bg(active ? alpha(CYAN, 0.2) : INPUT_BG)
        .border(1)
        .border_color(active ? CYAN : BORDER_SUB)
        .cursor_pointer()
        .on_mouse_down("left", (_e, cx) => {
          cx.stop_propagation();
          onClick();
        })
        .child(svg(iconPath).size(12).text_color(col));

    // Pressing anywhere on the bar (outside buttons) natively drags the Herdr floating window!
    return h_flex()
      .id("mx-nv-titlebar")
      .size_full()
      .px(10)
      .gap(8)
      .items_center()
      .justify_between()
      .bg(BG_BAR)
      .border_b(1)
      .border_color(isDirty ? alpha(AMBER, 0.65) : BORDER)
      .cursor_grab()
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(7)
          .child(div().w(8).h(8).flex_none().rounded_full().bg(hasErr ? RED : isDirty ? AMBER : accent))
          .child(
            div()
              .flex_none()
              .max_w(160)
              .truncate()
              .text_size(12.5)
              .font_weight(700)
              .text_color(WHITE)
              .child(name)
          )
          .child(tabBtn("bash", "run.sh"))
          .child(tabBtn("kdl", "node.kdl"))
          .child(tabBtn("help", "?"))
          .when(isDirty, el =>
            el.child(
              h_flex()
                .id("mx-nv-unsaved-badge")
                .flex_none()
                .items_center()
                .gap(4)
                .px(6)
                .py(1.5)
                .rounded(4)
                .bg(alpha(AMBER, 0.18))
                .border(1)
                .border_color(alpha(AMBER, 0.68))
                .child(div().w(5).h(5).rounded_full().bg(AMBER))
                .child(div().text_size(10.5).font_weight(700).text_color(AMBER).child("unsaved · :w"))
            )
          )
      )
      .child(
        h_flex()
          .flex_none()
          .items_center()
          .gap(5)
          .when(hasErr, el =>
            el.child(
              div()
                .max_w(180)
                .truncate()
                .px(6)
                .py(1.5)
                .rounded(4)
                .bg(alpha(RED, 0.2))
                .border(1)
                .border_color(alpha(RED, 0.65))
                .text_size(10.5)
                .font_weight(600)
                .text_color(RED)
                .child(String(st.error || "error"))
            )
          )
          .child(
            iconBtn(
              "mx-nv-split",
              ICON_SPLIT,
              isSplit ? CYAN : MUTED,
              isSplit,
              () => sendMatrixAction({ action: "nvim_editor", op: "toggle_split" })
            )
          )
          .child(
            iconBtn(
              "mx-nv-full",
              isFull ? ICON_RESTORE : ICON_FULL,
              isFull ? CYAN : MUTED,
              isFull,
              () => sendMatrixAction({ action: "nvim_editor", op: "toggle_fullscreen" })
            )
          )
          .child(
            iconBtn(
              "mx-nv-close",
              ICON_CLOSE,
              WHITE,
              false,
              () => {
                const sent = sendMatrixAction({ action: "nvim_editor", op: "close" }, st);
                if (!sent) {
                  // Direct safe fallback if Matrix view isn't active on the current tab (zero error toast!)
                  try { if (st.overlayId) closeOverlay(st.overlayId); } catch (_) {}
                }
              }
            )
          )
      );
  }

  renderFooter(st, accent) {
    const isFull = Boolean(st.fullscreen);
    const isDirty = Boolean(st.dirty);
    const confirmClose = Boolean(st.confirmClose);

    if (confirmClose) {
      const btn = (id, label, col, bgA, onClick) =>
        div()
          .id(id)
          .px(10)
          .py(4)
          .rounded(5)
          .bg(alpha(col, bgA))
          .border(1)
          .border_color(alpha(col, 0.78))
          .text_size(11.5)
          .font_weight(700)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            onClick();
          })
          .child(label);

      return v_flex()
        .id("mx-nv-confirm-close")
        .size_full()
        .px(12)
        .py(6)
        .gap(5)
        .justify_center()
        .bg("#1a1408")
        .border_t(1.5)
        .border_color(AMBER)
        .child(
          h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(8)
            .child(
              h_flex()
                .items_center()
                .gap(6)
                .child(div().w(7).h(7).rounded_full().bg(AMBER))
                .child(
                  div()
                    .text_size(12)
                    .font_weight(700)
                    .text_color(AMBER)
                    .child("Unsaved changes — closing without :w will discard your edits")
                )
            )
        )
        .child(
          h_flex()
            .items_center()
            .gap(8)
            .child(btn("mx-nv-cfm-save", "Save & Close", GREEN, 0.24, () => sendMatrixAction({ action: "nvim_editor", op: "close_save" })))
            .child(btn("mx-nv-cfm-discard", "Discard & Close", RED, 0.24, () => sendMatrixAction({ action: "nvim_editor", op: "close_discard" })))
            .child(btn("mx-nv-cfm-cancel", "Cancel", MUTED, 0.14, () => sendMatrixAction({ action: "nvim_editor", op: "cancel_close" })))
        );
    }

    const hasErr = Boolean(st.error);
    const outLines = Array.isArray(st.outLines) ? st.outLines.slice(0, 2) : [];
    const errLines = Array.isArray(st.errLines) ? st.errLines.slice(0, 2) : [];
    const exitCode = st.exitCode;
    const durMs = st.durMs;
    const ok = !hasErr && (exitCode == null || exitCode === 0) && errLines.length === 0;
    const ledCol = hasErr || !ok ? RED : isDirty ? AMBER : outLines.length > 0 ? GREEN : DIM;
    const lines = hasErr
      ? [String(st.error)]
      : errLines.length > 0
        ? errLines
        : outLines.length > 0
          ? outLines
          : [
              isDirty
                ? "Unsaved changes — run :w to save & apply live in Matrix"
                : String(st.statusText || "Explicit save: run :w to apply edits live"),
            ];

    let footer = v_flex()
      .id("mx-nv-footer")
      .relative()
      .size_full()
      .px(10)
      .pr(isFull ? 10 : 24)
      .py(4)
      .gap(2)
      .justify_center()
      .bg(BG_FOOT)
      .border_t(1)
      .border_color(hasErr ? alpha(RED, 0.55) : isDirty ? alpha(AMBER, 0.45) : BORDER)
      .overflow_hidden()
      .child(
        h_flex()
          .w_full()
          .items_center()
          .justify_between()
          .gap(6)
          .child(
            h_flex()
              .items_center()
              .gap(5)
              .child(div().w(6).h(6).rounded_full().bg(ledCol))
              .child(
                div()
                  .text_size(10)
                  .font_weight(700)
                  .text_color(hasErr ? RED : isDirty ? AMBER : accent)
                  .child(hasErr ? "DIAGNOSTIC" : isDirty ? "UNSAVED (:w to apply)" : "LIVE OUTPUT")
              )
          )
          .when(!hasErr && exitCode != null, el =>
            el.child(
              div()
                .text_size(10)
                .font_weight(600)
                .text_color(exitCode === 0 ? GREEN : RED)
                .child(`exit ${exitCode}${durMs != null ? ` · ${durMs}ms` : ""}`)
            )
          )
      )
      .children(
        lines.map((ln, idx) =>
          div()
            .w_full()
            .truncate()
            .text_size(11)
            .text_color(hasErr || errLines.length > 0 ? RED : idx === 0 && outLines.length > 0 ? FG : DIM)
            .child(String(ln || " "))
        )
      )
      .when(!isFull, el =>
        el.child(
          div()
            .id("mx-nv-resize")
            .absolute()
            .right(2)
            .bottom(2)
            .w(18)
            .h(18)
            .rounded(3)
            .flex()
            .items_end()
            .justify_end()
            .p(2)
            .cursor_nwse_resize()
            .bg(this.resizing ? alpha(CYAN, 0.25) : "#00000000")
            .hover(s => s.bg(alpha(CYAN, 0.16)))
            .on_mouse_down("left", (ev, cx) => {
              cx.stop_propagation();
              this.startResize(st, ev, cx);
            })
            .child(
              v_flex()
                .items_end()
                .gap(2)
                .child(div().w(4).h(1.5).rounded_full().bg(this.resizing ? CYAN : MUTED))
                .child(div().w(8).h(1.5).rounded_full().bg(this.resizing ? CYAN : MUTED))
                .child(div().w(12).h(1.5).rounded_full().bg(this.resizing ? CYAN : MUTED))
            )
        )
      )
      .when(Boolean(this.resizing), el =>
        el
          .cursor_nwse_resize()
          .on_window_mouse_move((ev, cx) => this.onResizeMove(ev, cx))
          .on_window_mouse_up("left", (_ev, cx) => this.finishResize(cx))
      );

    return footer;
  }
}
