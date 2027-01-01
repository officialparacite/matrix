// Minimal opinionated chrome (draggable titlebar + live micro-output bar)
// for Matrix's embedded chromeless Neovim floating window (`openOverlay kind: "window"`).
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { props, shared, run } from "herdr";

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
const PINK = "#ff6eb4";

function alpha(hex, a) {
  const s = String(hex || CYAN).slice(0, 7);
  const v = Math.round(Math.max(0, Math.min(1, a)) * 255).toString(16).padStart(2, "0");
  return s + v;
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

function sendMatrixAction(payload) {
  try {
    run(`matrix.ipc:${encodeIpc(payload)}`, {});
  } catch (_) {}
}

export default class MatrixEditorChrome extends View {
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
      .border_color(BORDER)
      .cursor_grab()
      .child(
        h_flex()
          .flex_1()
          .min_w(0)
          .items_center()
          .gap(7)
          .child(div().w(8).h(8).flex_none().rounded_full().bg(hasErr ? RED : accent))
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
              () => sendMatrixAction({ action: "nvim_editor", op: "close" })
            )
          )
      );
  }

  renderFooter(st, accent) {
    const hasErr = Boolean(st.error);
    const outLines = Array.isArray(st.outLines) ? st.outLines.slice(0, 2) : [];
    const errLines = Array.isArray(st.errLines) ? st.errLines.slice(0, 2) : [];
    const exitCode = st.exitCode;
    const durMs = st.durMs;
    const ok = !hasErr && (exitCode == null || exitCode === 0) && errLines.length === 0;
    const ledCol = hasErr || !ok ? RED : outLines.length > 0 ? GREEN : DIM;
    const lines = hasErr
      ? [String(st.error)]
      : errLines.length > 0
        ? errLines
        : outLines.length > 0
          ? outLines
          : [String(st.statusText || "Edit run.sh or node.kdl · auto-syncs live on Esc / :w")];

    return v_flex()
      .id("mx-nv-footer")
      .size_full()
      .px(10)
      .py(4)
      .gap(2)
      .justify_center()
      .bg(BG_FOOT)
      .border_t(1)
      .border_color(hasErr ? alpha(RED, 0.55) : BORDER)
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
                  .text_color(hasErr ? RED : accent)
                  .child(hasErr ? "DIAGNOSTIC" : "LIVE OUTPUT")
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
      );
  }
}
