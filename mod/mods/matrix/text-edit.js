// Native GPUI Input/Editor text editing, Save-as-Node commit, Factory Reset, and keyboard shortcuts.
import { InputState, EditorState } from "gpui-base";
import { CYAN, AMBER, GREEN, ORANGE, VIOLET, SKY, DIM, clamp, gridSpecForZoom } from "./theme.js";

export const textEditMethods = {
  // ---- Native GPUI Input / Editor text editing (LMB drag-select, copy, paste!) ----

  retireTextEdit(ed, cx = null) {
    if (!ed || ed.done) return;
    ed.done = true;
    const st = ed.state;
    ed.state = null;
    if (st) this.retireEditorState(st, cx);
  },

  beginInCwdEdit(node, inline, cx) {
    if (!node) return;
    this.sel = { nodeIds: [node.id], wireIds: [] };
    this.beginTextEdit({
      kind: "session_cwd",
      nodeId: node.id,
      field: "cwd",
      value: String(this.graph?.cwd || ""),
      placeholder: "Directory path (empty to reset)…",
      multiLine: false,
      inline: Boolean(inline),
      suggestPaths: true,
    }, cx);
  },

  setSessionCwd(cwd, cx) {
    this.dispatchCmd({ op: "set_session_cwd", cwd: String(cwd ?? "") }, cx);
  },

  beginInlineFieldEdit(node, fieldName, cx) {
    if (!node) return;
    const ctrl = (node.controls || []).find(c => c.field === fieldName);
    if (!ctrl || ctrl.wired) return;
    const isMulti = ctrl.widget === "code" || ((node.node_type === "script" || node.node_type === "block") && fieldName === "code");
    this.sel = { nodeIds: [node.id], wireIds: [] };
    if (isMulti) {
      this.inspectorOpen = true;
    }
    this.beginTextEdit({
      kind: "field",
      nodeId: node.id,
      field: fieldName,
      value: String(ctrl.value ?? ""),
      placeholder: ctrl.help || ctrl.label || "",
      multiLine: isMulti,
      inline: !isMulti,
      suggestPaths: ctrl.widget === "file" || ctrl.widget === "glob",
    }, cx);
  },

  beginTextEdit(spec, cx) {
    if (this.catEdit) {
      this.cancelCatEdit(cx, true);
    }
    if (this.textEdit) {
      this.commitActiveTextEdit(cx, true);
    }
    const val = String(spec.value ?? "");
    const isMulti = Boolean(spec.multiLine);
    let state = null;
    try {
      if (isMulti) {
        state = EditorState.new({
          language: "bash",
          value: val,
          line_numbers: true,
          folding: false,
          soft_wrap: true,
          syntax: {
            keyword: CYAN,
            string: GREEN,
            comment: DIM,
            function: AMBER,
            type: VIOLET,
            number: ORANGE,
            constant: SKY,
            variable: AMBER,
          },
        });
      } else {
        state = InputState.new({
          value: val,
          placeholder: spec.placeholder || "",
        });
      }
    } catch (_) {
      state = null;
    }

    const ed = {
      ...spec,
      origValue: val,
      value: val,
      state,
      focused: true,
      done: false,
    };
    this.textEdit = ed;
    this.pathSuggestions = [];

    if (state) {
      state.on("change", (_e, c) => {
        if (this.textEdit !== ed || ed.done) return;
        let next = ed.value;
        try { next = state.value(); } catch (_) {}
        ed.value = next;
        if (ed.kind === "palette_search") {
          this.paletteQuery = next;
          this.paletteScrollX = 0;
          try { if (this.palette) c.notify(this.palette); } catch (_) {}
        } else if (ed.suggestPaths) {
          this.queryPathSuggestions(next, c);
        } else if (ed.kind === "field" && ed.field === "extra_flags") {
          const toks = String(next || "").split(/\s+/);
          const lastTok = toks[toks.length - 1] || "";
          const liveNode = (this.graph?.nodes || []).find(n => n.id === ed.nodeId);
          if (liveNode && lastTok.startsWith("-")) {
            this.showFlagHints = true;
            const ntype = liveNode.node_type;
            const gen = ++this.flagHintGen;
            c.spawn(async c2 => {
              await c2.sleep(50);
              if (!this.alive || gen !== this.flagHintGen) return;
              await this.loadFlagHintsAwait(ntype, lastTok, c2);
            });
          }
        }
      });
      state.on("focus", () => { ed.focused = true; });
      if (!isMulti) {
        state.on("submit", (_e, c) => {
          if (this.textEdit !== ed || ed.done) return;
          if (ed.kind === "save_name") {
            this.commitSaveAsNode(ed.nodeIds, ed.scriptNodeId, c);
          } else {
            this.commitActiveTextEdit(c, false);
          }
        });
        state.on("blur", (_e, c) => {
          ed.focused = false;
          c.spawn(async c2 => {
            await c2.sleep(90);
            if (!this.alive || ed.done || ed.focused || this.textEdit !== ed) return;
            // Never auto-reparse the whole graph just because the user clicked away from the Bash bar!
            if (ed.kind === "bash") {
              this.cancelActiveTextEdit(c2, true);
              this.notifyAll(c2);
              return;
            }
            this.commitActiveTextEdit(c2, true);
          });
        });
      }
      try { state.focus(); } catch (_) {}
      if (ed.suggestPaths) {
        this.queryPathSuggestions(val, cx);
      }
    } else {
      this.focusSelf(cx);
    }
    this.notifyAll(cx);
  },

  cancelActiveTextEdit(cx, quiet = false) {
    const ed = this.textEdit;
    if (!ed) return;
    this.textEdit = null;
    this.pathSuggestions = [];
    if (ed.kind === "palette_search" && !quiet) {
      this.paletteQuery = "";
      this.paletteScrollX = 0;
    }
    this.retireTextEdit(ed, cx);
    if (!quiet) {
      this.focusSelf(cx);
      this.notifyAll(cx);
    }
  },

  commitActiveTextEdit(cx, quietFocus = false) {
    const ed = this.textEdit;
    if (!ed) return;
    let val = ed.value;
    try {
      if (ed.state) val = ed.state.value();
    } catch (_) {}
    this.textEdit = null;
    this.pathSuggestions = [];
    this.retireTextEdit(ed, cx);
    if (ed.kind === "palette_search") {
      this.paletteQuery = val;
      this.paletteScrollX = 0;
    } else if (ed.kind === "field") {
      if (val !== ed.origValue) {
        this.dispatchCmd({
          op: "set_field",
          node_id: ed.nodeId,
          field: ed.field,
          value: val,
        }, cx);
      }
    } else if (ed.kind === "session_cwd") {
      if (val !== ed.origValue) {
        this.dispatchCmd({ op: "set_session_cwd", cwd: val }, cx);
      }
    } else if (ed.kind === "bash") {
      if (val.trim() && val.trim() !== String(ed.origValue || "").trim()) {
        this.dispatchCmd({ op: "parse_bash_line", text: val, commit: true }, cx, () => {
          this.fitView();
        });
      }
    } else if (ed.kind === "save_name") {
      this.saveNodeNameDraft = val.trim() || "my-node";
    }
    if (!quietFocus) this.focusSelf(cx);
    this.notifyAll(cx);
  },

  commitSaveAsNode(nodeIds, scriptNodeId, cx) {
    if (this.textEdit?.kind === "save_name") {
      let val = this.textEdit.value;
      try { if (this.textEdit.state) val = this.textEdit.state.value(); } catch (_) {}
      this.saveNodeNameDraft = val.trim() || "my-node";
      const prev = this.textEdit;
      this.textEdit = null;
      this.retireTextEdit(prev, cx);
    } else if (this.textEdit?.kind === "field") {
      this.commitActiveTextEdit(cx, true);
    }
    const name = this.saveNodeNameDraft || "my-node";
    this.focusSelf(cx);
    this.dispatchCmd({
      op: "save_as_node",
      node_ids: nodeIds || [],
      script_node_id: scriptNodeId ?? null,
      name,
      family: this.defaultUnlockedCategoryId(),
      project_only: false,
    }, cx);
  },

  resetFactoryNode(nodeType, cx) {
    this.dispatchCmd({ op: "reset_factory_node", node_type: nodeType }, cx, (view, c) => {
      if (!view?.problems?.length) {
        this.statusMsg = { err: false, text: `Factory reset restored ${nodeType} bundle` };
        if (this.nvimEditors) {
          for (const ed of [...this.nvimEditors.values()]) {
            if (!ed.closed && ed.nodeType === nodeType) {
              c.spawn(async c2 => this.closeNvimEditorAwait(c2, { editorId: ed.editorId, save: false, quiet: true }));
            }
          }
        }
      }
    });
  },

  // ---- Keyboard handling ----------------------------------------------------

  onKeyDown(ev, cx) {
    const key = String(ev?.key || "");
    const mod = ev?.modifiers || {};
    const ctrl = Boolean(mod.control);

    if (this.closeModal) {
      if (key === "escape") {
        this.closeCloseModal(cx);
      } else if (key === "enter") {
        this.finishAndClose(ctrl, cx);
      } else if (key === "d" && !ctrl && !mod.alt) {
        this.discardAndClose(cx);
      }
      return;
    }

    if (this.deleteModal) {
      if (key === "escape") {
        this.closeDeleteModal(cx);
      } else if (key === "enter") {
        this.confirmDeleteModal(cx);
      }
      return;
    }

    if (this.quickAdd) {
      const qa = this.quickAdd;
      const items = this.getQuickAddItems();
      if (key === "escape") {
        this.closeQuickAdd(cx);
        return;
      }
      if (key === "enter") {
        const pick = items[clamp(qa.selectedIdx || 0, 0, Math.max(0, items.length - 1))];
        if (pick) this.commitQuickAdd(pick, cx);
        else this.closeQuickAdd(cx);
        return;
      }
      if (key === "up") {
        qa.selectedIdx = Math.max(0, (qa.selectedIdx || 0) - 1);
        this.notifyOverlayOnly(cx);
        return;
      }
      if (key === "down") {
        qa.selectedIdx = Math.min(Math.max(0, items.length - 1), (qa.selectedIdx || 0) + 1);
        this.notifyOverlayOnly(cx);
        return;
      }
      // Native GPUI InputState already edits `qa.query` via its "change" event;
      // only run manual key fallback when InputState failed to mount.
      if (!qa.inputState) {
        if (key === "backspace") {
          qa.query = (qa.query || "").slice(0, -1);
          qa.selectedIdx = 0;
          this.notifyOverlayOnly(cx);
          return;
        }
        const ch = typeof ev?.key_char === "string" && ev.key_char.length > 0
          ? ev.key_char
          : (key === "space" ? " " : key.length === 1 ? key : "");
        if (ch && !ctrl && !mod.alt && !mod.platform) {
          qa.query = (qa.query || "") + ch;
          qa.selectedIdx = 0;
          this.notifyOverlayOnly(cx);
        }
      }
      return;
    }

    if (this.catMenu || this.palNodeMenu) {
      if (key === "escape") {
        this.closeCategoryMenu(cx);
        this.closePaletteNodeMenu(cx);
      }
      return;
    }

    if (this.catEdit) {
      if (key === "escape") this.cancelCatEdit(cx);
      return;
    }

    const activeSearch = this.activePinnedWireSearch();
    if (activeSearch) {
      if (key === "escape") {
        this.clearOrBlurPinnedWireSearch(activeSearch.wid, cx);
      }
      return;
    }

    if (ctrl && key === "f" && this.pinnedWires?.size > 0 && !this.hasVisibleFloatingEditor() && !this.textEdit) {
      const keys = Array.from(this.pinnedWires.keys());
      const topWid = keys[keys.length - 1];
      if (topWid != null) {
        this.focusPinnedWireSearch(topWid, cx);
        return;
      }
    }

    if (this.textEdit) {
      // Native GPUI Input/Editor handles all editing, selection, copy/paste, and undo natively!
      if (key === "escape") {
        this.cancelActiveTextEdit(cx);
      }
      return;
    }

    if (!ctrl && !mod.alt) {
      if (key === "/" || ev?.key_char === "/") {
        if (!this.paletteOpen) this.togglePalette(cx);
        this.beginTextEdit({
          kind: "palette_search",
          value: this.paletteQuery || "",
          multiLine: false,
        }, cx);
        return;
      }
      if (key === "a") {
        if (!this.bashBarOpen) {
          this.toggleBashBar(cx);
        } else {
          this.beginTextEdit({
            kind: "bash",
            value: this.graph?.bash || "",
            multiLine: false,
          }, cx);
        }
        return;
      }
      if (key === "e" && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node && node.node_type !== "in" && node.node_type !== "out") {
          this.openFloatingEditor(node, { tab: "bash" }, cx);
          return;
        }
      }
      if ((key === "f1" || ev?.key_char === "?") && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node) {
          this.openFloatingEditor(node, { tab: "help" }, cx);
          return;
        }
      }
      if (key === "p") {
        this.togglePalette(cx);
        return;
      }
      if (key === "i") {
        this.toggleInspector(cx);
        return;
      }
      if (key === "f") {
        this.fitView();
        try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
        this.notifyWorldOverlays(cx);
        cx.notify();
        return;
      }
      if (key === "m" && this.sel.nodeIds.length > 0) {
        this.toggleSelectionMute(cx);
        return;
      }
      if (key === "s") {
        if (this.sel.nodeIds.length === 1) {
          const target = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
          if (target && target.node_type !== "in") {
            this.toggleNodeGate(target.id, cx);
            return;
          }
        }
        if (this.graph?.gate_node_id != null) {
          this.toggleNodeGate(null, cx);
          return;
        }
      }
      if (key === "left" || key === "right" || key === "up" || key === "down") {
        if (this.sel.nodeIds.length > 0) {
          const step = gridSpecForZoom(this.camera.zoom).snapUnits;
          const dx = key === "left" ? -step : key === "right" ? step : 0;
          const dy = key === "up" ? -step : key === "down" ? step : 0;
          this.nudgeSelection(dx, dy, cx);
          return;
        }
      }
      if (key === "enter" && this.sel.nodeIds.length === 1) {
        const node = (this.graph?.nodes || []).find(n => n.id === this.sel.nodeIds[0]);
        if (node?.can_split) {
          this.dispatchCmd({ op: "split_script", node_id: node.id }, cx);
          return;
        }
        if (node?.can_dive) {
          this.diveSubGrid(node.id, null, cx);
          return;
        }
      }
    }
  },

};
