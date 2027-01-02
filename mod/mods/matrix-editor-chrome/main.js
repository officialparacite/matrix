// Minimal opinionated chrome (draggable titlebar + unsaved indicator + live micro-output bar
// + rock-solid commit-on-mouseup corner resize grip + unsaved-changes confirmation bar)
// for Matrix's multi-instance embedded Neovim AND interactive PTY Run floating windows.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { props, shared, setShared, run, hc, closeOverlay, spaces, settings as hostSettings } from "herdr";

const NVIM_STATE_KEY = "matrix.nvim.state";
const RUN_PTY_STATE_KEY = "matrix.runpty.state";
const ICON_SPLIT = "mods/matrix-editor-chrome/icons/split.svg";
const ICON_FULL = "mods/matrix-editor-chrome/icons/fullscreen.svg";
const ICON_RESTORE = "mods/matrix-editor-chrome/icons/restore.svg";
const ICON_CLOSE = "mods/matrix-editor-chrome/icons/close.svg";

const BG_BAR = "#0c1410";
const BG_FOOT = "#080d0a";
const INPUT_BG = "#08100c";
const BORDER = "#22362b";
const BORDER_SUB = "#16231c";
const WHITE = "#f3faf5";
const FG = "#ddf7e5";
const MUTED = "#92b89d";
const DIM = "#5f7f6b";
const CYAN = "#6fe3d3";
const GREEN = "#7ee2a0";
const AMBER = "#ffb547";
const RED = "#ff6b6b";

function alpha(hex, a) {
  let s = String(hex || CYAN).trim();
  if (/^#[0-9a-fA-F]{3}$/.test(s)) {
    s = `#${s[1]}${s[1]}${s[2]}${s[2]}${s[3]}${s[3]}`;
  } else {
    s = s.slice(0, 7);
  }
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
    let cp = raw.codePointAt(i);
    if (cp > 0xffff) i++;
    if (cp < 0x80) bytes.push(cp);
    else if (cp < 0x800) bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    else if (cp < 0x10000) bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    else bytes.push(0xf0 | (cp >> 18), 0x80 | ((cp >> 12) & 0x3f), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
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

function sendMatrixAction(payload, st = null, allowCrossTab = false) {
  if (!shared("matrix.open")) return false;
  const onOwnerTab = !st || isOwnerTabActive(st);
  if (!onOwnerTab) {
    if (!allowCrossTab) return false;
    try {
      const now = Date.now();
      const cur = shared("matrix.chrome.req");
      const list = Array.isArray(cur)
        ? cur.filter(x => x && (now - Number(x.at || 0)) < 15000).slice(-15)
        : [];
      list.push({ at: now, payload });
      setShared("matrix.chrome.req", list);
      return true;
    } catch (_) {
      return false;
    }
  }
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
    this.lastGripClickAt = 0;
  }

  close() {
    this.resizing = null;
  }

  startResize(st, propEditorId, ev, cx) {
    const edId = propEditorId || st.editorId || null;
    const now = Date.now();
    // Double-click corner grip resets back to clean default dimensions (preserving split auto-size)!
    if (now - (this.lastGripClickAt || 0) < 340) {
      this.lastGripClickAt = 0;
      const defW = st.split ? 1040 : 740;
      const defH = st.split ? 620 : 490;
      sendMatrixAction(
        { action: "nvim_editor", op: "resize", editorId: edId, width: defW, height: defH, reset: true, done: true },
        st
      );
      return;
    }
    this.lastGripClickAt = now;
    const z = uiZoom();
    const x = Number(ev?.position?.x ?? 0) / z;
    const y = Number(ev?.position?.y ?? 0) / z;
    const origW = Number(st.width) || (st.split ? 1040 : 740);
    const origH = Number(st.height) || (st.split ? 620 : 490);
    this.resizing = {
      editorId: edId,
      ownerTab: st.ownerTab || null,
      startX: x,
      startY: y,
      origW,
      origH,
      curW: origW,
      curH: origH,
    };
    cx.notify();
  }

  onResizeMove(ev, cx) {
    const r = this.resizing;
    if (!r) return;
    const raw = shared(NVIM_STATE_KEY) || {};
    const st = (raw?.byId && r.editorId ? raw.byId[r.editorId] : raw) || {};
    if (st.confirmClose || st.fullscreen) {
      this.resizing = null;
      cx.notify();
      return;
    }
    if (ev?.pressed_button !== "left") {
      this.finishResize(cx);
      return;
    }
    const z = uiZoom();
    const x = Number(ev?.position?.x ?? 0) / z;
    const y = Number(ev?.position?.y ?? 0) / z;
    const nextW = clamp(Math.round(r.origW + (x - r.startX)), 460, 1680);
    const nextH = clamp(Math.round(r.origH + (y - r.startY)), 300, 980);
    // Stay mounted during the entire drag — NEVER recreate the overlay until mouse-up!
    if (nextW !== r.curW || nextH !== r.curH) {
      r.curW = nextW;
      r.curH = nextH;
      cx.notify();
    }
  }

  finishResize(cx) {
    const r = this.resizing;
    if (!r) return;
    this.resizing = null;
    if (r.curW !== r.origW || r.curH !== r.origH) {
      sendMatrixAction(
        { action: "nvim_editor", op: "resize", editorId: r.editorId, width: r.curW, height: r.curH, done: true },
        { ownerTab: r.ownerTab }
      );
    }
    cx.notify();
  }

  render() {
    const p = props() || {};
    if (p.role === "run_pty_titlebar") {
      return this.renderRunPtyTitlebar();
    }
    const role = p.role === "footer" ? "footer" : "titlebar";
    const raw = shared(NVIM_STATE_KEY) || {};
    const editorId = p.editorId || null;
    const st = (raw?.byId && editorId ? raw.byId[editorId] : raw) || {};
    const accent = st.accent || CYAN;

    if (role === "footer") {
      return this.renderFooter(st, accent, editorId);
    }
    return this.renderTitlebar(st, accent, editorId);
  }

  renderRunPtyTitlebar() {
    const st = shared(RUN_PTY_STATE_KEY) || {};
    const title = String(st.title || "Interactive Run");
    const isStep = Boolean(st.isStep);
    return h_flex()
      .id("mx-runpty-titlebar")
      .size_full()
      .px(10)
      .gap(8)
      .items_center()
      .justify_between()
      .bg(BG_BAR)
      .border_b(1)
      .border_color(alpha(CYAN, 0.65))
      .cursor_grab()
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(7)
          .child(div().w(8).h(8).flex_none().rounded_full().bg(isStep ? AMBER : GREEN))
          .child(
            div()
              .text_size(12)
              .font_weight(700)
              .text_color(WHITE)
              .truncate()
              .child(title)
          )
          .child(
            div()
              .px(6)
              .py(1.5)
              .rounded(4)
              .bg(alpha(CYAN, 0.14))
              .border(1)
              .border_color(alpha(CYAN, 0.45))
              .text_size(10)
              .font_weight(600)
              .text_color(CYAN)
              .child(isStep ? "INTERACTIVE STEP" : "INTERACTIVE PTY")
          )
      )
      .child(
        div()
          .id("mx-runpty-stop")
          .px(9)
          .py(3)
          .rounded(4)
          .bg(alpha(RED, 0.22))
          .border(1)
          .border_color(alpha(RED, 0.72))
          .text_size(11)
          .font_weight(700)
          .text_color(WHITE)
          .cursor_pointer()
          .on_mouse_down("left", (_e, cx) => {
            cx.stop_propagation();
            // Never gate Stop on active tab — MatrixView must kill the live PTY process cleanly!
            const sent = sendMatrixAction({ action: "run_pty", op: "stop" }, st, true);
            if (!sent) {
              const ovId = st.overlayId || props()?.overlay;
              if (st.tid) { try { hc(["kill", st.tid]).catch(() => {}); } catch (_) {} }
              if (ovId) { try { closeOverlay(ovId); } catch (_) {} }
            }
          })
          .child("■ Stop")
      );
  }

  renderTitlebar(st, accent, propEditorId = null) {
    const edId = propEditorId || st.editorId || null;
    const activeTab = st.tab || "bash";
    const isSplit = Boolean(st.split);
    const isFull = Boolean(st.fullscreen);
    const isDirty = Boolean(st.dirty);
    const hasErr = Boolean(st.error);
    const name = String(st.name || st.nodeType || "Node");

    const tabBtn = (tid, label) => {
      const active = isSplit ? (tid === "bash" || tid === "kdl") : (activeTab === tid);
      return div()
        .id(`mx-nv-tab-${edId || "0"}-${tid}`)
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
          sendMatrixAction({ action: "nvim_editor", op: "tab", editorId: edId, tab: tid }, st);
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

    return h_flex()
      .id(`mx-nv-titlebar-${edId || "0"}`)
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
                .id(`mx-nv-unsaved-badge-${edId || "0"}`)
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
              `mx-nv-split-${edId || "0"}`,
              ICON_SPLIT,
              isSplit ? CYAN : MUTED,
              isSplit,
              () => sendMatrixAction({ action: "nvim_editor", op: "toggle_split", editorId: edId }, st)
            )
          )
          .child(
            iconBtn(
              `mx-nv-full-${edId || "0"}`,
              isFull ? ICON_RESTORE : ICON_FULL,
              isFull ? CYAN : MUTED,
              isFull,
              () => sendMatrixAction({ action: "nvim_editor", op: "toggle_fullscreen", editorId: edId }, st)
            )
          )
          .child(
            iconBtn(
              `mx-nv-close-${edId || "0"}`,
              ICON_CLOSE,
              WHITE,
              false,
              () => {
                // Never gate Close on active tab — MatrixView must clean up the live nvim process!
                const sent = sendMatrixAction({ action: "nvim_editor", op: "close", editorId: edId }, st, true);
                if (!sent) {
                  const ovId = st.overlayId || props()?.overlay;
                  if (st.tid) { try { hc(["kill", st.tid]).catch(() => {}); } catch (_) {} }
                  try { if (ovId) closeOverlay(ovId); } catch (_) {}
                }
              }
            )
          )
      );
  }

  renderFooter(st, accent, propEditorId = null) {
    const edId = propEditorId || st.editorId || null;
    const isFull = Boolean(st.fullscreen);
    const isDirty = Boolean(st.dirty);
    const confirmClose = Boolean(st.confirmClose);
    if ((confirmClose || isFull) && this.resizing) {
      this.resizing = null;
    }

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
        .id(`mx-nv-confirm-close-${edId || "0"}`)
        .size_full()
        .px(12)
        .py(6)
        .gap(5)
        .justify_center()
        .bg("#1a1408")
        .border_t(1.5)
        .border_color(AMBER)
        .overflow_hidden()
        .child(
          h_flex()
            .w_full()
            .min_w(0)
            .items_center()
            .gap(6)
            .child(div().w(7).h(7).flex_none().rounded_full().bg(AMBER))
            .child(
              div()
                .flex_1()
                .min_w(0)
                .truncate()
                .text_size(11.5)
                .font_weight(700)
                .text_color(AMBER)
                .child("Unsaved edits — closing without :w discards changes")
            )
        )
        .child(
          h_flex()
            .items_center()
            .gap(8)
            .child(btn(`mx-nv-cfm-save-${edId || "0"}`, "Save & Close", GREEN, 0.24, () => sendMatrixAction({ action: "nvim_editor", op: "close_save", editorId: edId }, st, true)))
            .child(btn(`mx-nv-cfm-discard-${edId || "0"}`, "Discard & Close", RED, 0.24, () => sendMatrixAction({ action: "nvim_editor", op: "close_discard", editorId: edId }, st, true)))
            .child(btn(`mx-nv-cfm-cancel-${edId || "0"}`, "Cancel", MUTED, 0.14, () => sendMatrixAction({ action: "nvim_editor", op: "cancel_close", editorId: edId }, st, true)))
        );
    }

    const r = this.resizing;
    const hasErr = Boolean(st.error);
    const outLines = Array.isArray(st.outLines) ? st.outLines.slice(0, 2) : [];
    const errLines = Array.isArray(st.errLines) ? st.errLines.slice(0, 2) : [];
    const exitCode = st.exitCode;
    const durMs = st.durMs;
    const ok = !hasErr && (exitCode == null || exitCode === 0) && errLines.length === 0;
    const ledCol = r ? CYAN : (hasErr || !ok ? RED : isDirty ? AMBER : outLines.length > 0 ? GREEN : DIM);
    const lines = r
      ? [`Drag to size · release to apply ${r.curW} × ${r.curH} (double-click corner to reset)`]
      : hasErr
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
      .id(`mx-nv-footer-${edId || "0"}`)
      .relative()
      .size_full()
      .px(10)
      .pr(isFull ? 10 : 26)
      .py(4)
      .gap(2)
      .justify_center()
      .bg(r ? "#081b1a" : BG_FOOT)
      .border_t(1)
      .border_color(r ? CYAN : hasErr ? alpha(RED, 0.55) : isDirty ? alpha(AMBER, 0.45) : BORDER)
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
                  .text_color(r ? CYAN : hasErr ? RED : isDirty ? AMBER : accent)
                  .child(r ? `RESIZING · ${r.curW} × ${r.curH}` : hasErr ? "DIAGNOSTIC" : isDirty ? "UNSAVED (:w to apply)" : "LIVE OUTPUT")
              )
          )
          .when(!r && !hasErr && exitCode != null, el =>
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
            .text_color(r ? CYAN : hasErr || errLines.length > 0 ? RED : idx === 0 && outLines.length > 0 ? FG : DIM)
            .child(String(ln || " "))
        )
      )
      .when(!isFull, el =>
        el.child(
          div()
            .id(`mx-nv-resize-${edId || "0"}`)
            .absolute()
            .right(2)
            .bottom(2)
            .w(20)
            .h(20)
            .rounded(3)
            .flex()
            .items_end()
            .justify_end()
            .p(2.5)
            .cursor_nwse_resize()
            .bg(r ? alpha(CYAN, 0.3) : "#00000000")
            .hover(s => s.bg(alpha(CYAN, 0.18)))
            .on_mouse_down("left", (ev, cx) => {
              cx.stop_propagation();
              this.startResize(st, edId, ev, cx);
            })
            .child(
              v_flex()
                .items_end()
                .gap(2)
                .child(div().w(4).h(1.5).rounded_full().bg(r ? CYAN : MUTED))
                .child(div().w(8).h(1.5).rounded_full().bg(r ? CYAN : MUTED))
                .child(div().w(12).h(1.5).rounded_full().bg(r ? CYAN : MUTED))
            )
        )
      )
      .when(Boolean(r), el =>
        el
          .cursor_nwse_resize()
          .on_window_mouse_move((ev, cx) => this.onResizeMove(ev, cx))
          .on_window_mouse_up("left", (_ev, cx) => this.finishResize(cx))
      );

    return footer;
  }
}
