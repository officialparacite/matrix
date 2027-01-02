// Multi-instance embedded Neovim floating editor lifecycle, tab scoping, and explicit-save polling.
import { shared, setShared, exec, hc, openOverlay, closeOverlay, terminals, home, readTextFile } from "herdr";
import { MATRIX_OPEN_KEY, MATRIX_NVIM_STATE_KEY, familyColor, clamp, safeJson } from "./theme.js";

const MAX_NVIM_EDITORS = 4;

export const nvimEditorMethods = {
  hasActiveFloatingEditor() {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return false;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed) return true;
    }
    return false;
  },

  hasVisibleFloatingEditor() {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return false;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed && !ed.hiddenByTab) return true;
    }
    return false;
  },

  isNvimEditorOpenForNode(nodeId, tab = null) {
    if (!this.nvimEditors || this.nvimEditors.size === 0 || nodeId == null) return false;
    for (const ed of this.nvimEditors.values()) {
      if (ed.closed) continue;
      if (ed.nodeId === nodeId && (!tab || ed.tab === tab)) return true;
    }
    return false;
  },

  resolveNvimEditor(editorId = null) {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return null;
    if (editorId) {
      const exact = this.nvimEditors.get(editorId);
      return exact && !exact.closed ? exact : null;
    }
    if (this.activeNvimId) {
      const act = this.nvimEditors.get(this.activeNvimId);
      if (act && !act.closed) return act;
    }
    let last = null;
    for (const ed of this.nvimEditors.values()) {
      if (!ed.closed) last = ed;
    }
    return last;
  },

  allocateNvimSlot() {
    const used = new Set();
    if (this.nvimEditors) {
      for (const ed of this.nvimEditors.values()) {
        if (!ed.closed) used.add(ed.slot);
      }
    }
    for (let s = 0; s < MAX_NVIM_EDITORS; s++) {
      if (!used.has(s)) return s;
    }
    return 0;
  },

  openFloatingEditorForPaletteNode(palNode, cx) {
    if (!palNode) return;
    const liveMatch = (this.graph?.nodes || []).find(n => n.node_type === palNode.node_type);
    if (liveMatch) {
      this.openFloatingEditor(liveMatch, { tab: "bash" }, cx);
      return;
    }
    this.openFloatingEditor({
      id: null,
      node_type: palNode.node_type,
      name: palNode.name || palNode.node_type,
      family: palNode.family || "yours",
      effect: palNode.effect || "pure",
      run_sh: palNode.run_sh || "",
      kdl_source: palNode.kdl_source || "",
      readme_md: palNode.readme_md || "",
    }, { tab: "bash" }, cx);
  },

  pickUniqueNewNodeSlug() {
    const used = new Set();
    for (const cat of (this.graph?.palette || [])) {
      for (const n of (cat.nodes || [])) used.add(n.node_type);
    }
    if (!used.has("my-node")) return "my-node";
    for (let i = 2; i <= 99; i++) {
      const cand = `my-node-${i}`;
      if (!used.has(cand)) return cand;
    }
    return `my-node-${Date.now() % 10000}`;
  },

  openNvimOverlayWindow(ed) {
    const isFull = Boolean(ed.fullscreen);
    const isSplit = Boolean(ed.split);
    const slot = Number(ed.slot) || 0;
    const w = clamp(Math.round(Number(ed.width) || (isSplit ? 1040 : 740)), 460, 1680);
    const h = clamp(Math.round(Number(ed.height) || (isSplit ? 620 : 490)), 300, 980);
    const key = isFull
      ? (slot === 0 ? "matrix-nvim-full" : `matrix-nvim-full-${slot}`)
      : isSplit
        ? (slot === 0 ? "matrix-nvim-split" : `matrix-nvim-split-${slot}`)
        : (slot === 0 ? "matrix-nvim-float" : `matrix-nvim-float-${slot}`);
    return openOverlay({
      kind: "window",
      key,
      width: isFull ? 0.96 : w,
      height: isFull ? 0.94 : h,
      layout: {
        type: "column",
        children: [
          { type: "block", size: { px: 34 }, content: { mod: "matrix-editor-chrome", props: { role: "titlebar", editorId: ed.editorId } } },
          { type: "block", content: { terminal: ed.tid } },
          { type: "block", size: { px: 66 }, content: { mod: "matrix-editor-chrome", props: { role: "footer", editorId: ed.editorId } } },
        ],
      },
    });
  },

  async reattachNvimOverlayAwait(ed, cx = null) {
    if (!ed || ed.closed || ed.hiddenByTab) return;
    ed.isTogglingFullscreen = true;
    try {
      const oldOv = ed.overlayId;
      try {
        if (oldOv) closeOverlay(oldOv);
      } catch (_) {}
      try {
        ed.overlayId = this.openNvimOverlayWindow(ed);
      } catch (_) {}
      this.syncNvimState();
      if (cx?.sleep) await cx.sleep(60);
    } finally {
      ed.isTogglingFullscreen = false;
    }
  },

  async readNvimStateFileAwait(ed) {
    if (!ed || !ed.stateFile) return null;
    try {
      const raw = await readTextFile(ed.stateFile);
      const parts = String(raw || "").trim().split(/\s+/);
      if (parts.length < 2) return null;
      return { dirty: parts[0] === "1", saveSeq: Number(parts[1]) || 0 };
    } catch (_) {
      return null;
    }
  },

  async refreshNvimDirtyStateAwait(ed) {
    if (!ed || ed.closed) return false;
    const st = await this.readNvimStateFileAwait(ed);
    if (!st || ed.closed) return Boolean(ed.dirty);
    if (st.saveSeq > 0) ed.everSaved = true;
    const changed = Boolean(ed.dirty) !== st.dirty;
    ed.dirty = st.dirty;
    if (!st.dirty && ed.confirmClose) ed.confirmClose = false;
    if (changed) this.syncNvimState();
    return st.dirty;
  },

  cleanupUnsavedDraftDir(ed, asyncMode = false) {
    if (!ed || !ed.isNew || ed.everSaved || !ed.paths?.dir) return null;
    const userRoot = `${home()}/.config/matrix/nodes/`;
    if (!ed.paths.dir.startsWith(userRoot) || ed.paths.dir.length <= userRoot.length) return null;
    if (asyncMode) {
      return exec("rm", ["-rf", ed.paths.dir], { timeout: 800 }).catch(() => {});
    }
    try { exec("rm", ["-rf", ed.paths.dir], { timeout: 600 }).catch(() => {}); } catch (_) {}
    return null;
  },

  findEditorError(ed, problems) {
    if (!ed) return null;
    const ntPrefix = ed.nodeType ? `${ed.nodeType}/` : "";
    const ntSlash = ed.nodeType ? `/${ed.nodeType}/` : "";
    const prob = (problems || []).find(p => {
      if (p.severity !== "error") return false;
      if (ed.nodeId != null && p.node_id === ed.nodeId) return true;
      if (ntPrefix && String(p.message || "").startsWith(ntPrefix)) return true;
      if (ntSlash && String(p.help || "").includes(ntSlash)) return true;
      return false;
    });
    return prob ? prob.message : null;
  },

  buildNvimSnapshot(ed) {
    const g = this.graph;
    const liveNode = ed.nodeId != null
      ? (g?.nodes || []).find(n => n.id === ed.nodeId)
      : (g?.nodes || []).find(n => n.node_type === ed.nodeType);
    const scope = liveNode
      ? (g?.scopes?.[liveNode.id] || g?.scopes?.[String(liveNode.id)])
      : null;
    const errText = ed.error || this.findEditorError(ed, g?.problems);
    return {
      editorId: ed.editorId,
      slot: ed.slot,
      nodeId: liveNode?.id ?? ed.nodeId ?? null,
      nodeType: ed.nodeType,
      name: liveNode?.name || ed.name || ed.nodeType,
      accent: familyColor(liveNode?.family || ed.family || "yours"),
      tab: ed.tab || "bash",
      split: Boolean(ed.split),
      fullscreen: Boolean(ed.fullscreen),
      dirty: Boolean(ed.dirty),
      confirmClose: Boolean(ed.confirmClose),
      width: ed.width,
      height: ed.height,
      overlayId: ed.overlayId || null,
      tid: ed.tid || null,
      ownerTab: ed.ownerTab || null,
      error: errText,
      exitCode: scope?.exit_code ?? null,
      durMs: scope?.duration_ms ?? null,
      outLines: (scope?.out_head || []).slice(0, 2),
      errLines: (scope?.stderr_head || []).slice(0, 2),
      statusText: scope?.status_text || (ed.isNew ? "New node · run :w to save & add to Mods" : "Explicit save: run :w to apply edits live"),
    };
  },

  syncNvimState() {
    const openList = this.nvimEditors ? [...this.nvimEditors.values()].filter(e => !e.closed) : [];
    if (openList.length === 0) {
      this.activeNvimId = null;
      try { setShared(MATRIX_NVIM_STATE_KEY, null); } catch (_) {}
      return;
    }
    const byId = {};
    const overlayIds = [];
    for (let i = 0; i < openList.length; i++) {
      const ed = openList[i];
      byId[ed.editorId] = this.buildNvimSnapshot(ed);
      if (ed.overlayId) overlayIds.push(ed.overlayId);
    }
    const activeEd = this.resolveNvimEditor(null) || openList[openList.length - 1];
    this.activeNvimId = activeEd.editorId;
    const activeSnap = byId[activeEd.editorId];
    try {
      setShared(MATRIX_NVIM_STATE_KEY, {
        ...activeSnap,
        activeId: activeEd.editorId,
        count: openList.length,
        overlayIds,
        byId,
        at: Date.now(),
      });
    } catch (_) {}
  },

  openFloatingEditor(node, opts = {}, cx) {
    if (!cx?.spawn) return;
    if (this.textEdit?.kind === "field") this.commitActiveTextEdit(cx, true);
    cx.spawn(async c => {
      await this.openNvimEditorAwait(node, opts, c);
    });
  },

  async openNvimEditorAwait(node, opts = {}, cx) {
    if (!this.alive || this.nvimLaunching) return null;
    if (this.textEdit?.kind === "field") this.commitActiveTextEdit(cx, true);
    const isNew = Boolean(opts.isNew || !node);
    const tab = opts.tab === "kdl" ? "kdl" : opts.tab === "help" ? "help" : "bash";

    // If this exact node is ALREADY open in any floating editor, unhide, raise, focus & switch its tab instead of duplicating!
    if (!isNew && node && this.nvimEditors) {
      for (const existing of this.nvimEditors.values()) {
        if (!existing.closed && !existing.closing && existing.nodeType === node.node_type) {
          const needRaise = this.nvimEditors.size > 1 && this.activeNvimId !== existing.editorId && !existing.hiddenByTab;
          this.activeNvimId = existing.editorId;
          if (node.id != null) existing.nodeId = node.id;
          if (opts.error) existing.error = opts.error;
          if (existing.hiddenByTab) {
            existing.hiddenByTab = false;
            try { existing.overlayId = this.openNvimOverlayWindow(existing); } catch (_) {}
          } else if (needRaise) {
            await this.reattachNvimOverlayAwait(existing, cx);
          }
          // Preserve split view when re-clicking Edit (`run.sh` / `node.kdl` are both already open in split)
          if (existing.split && tab !== "help") {
            existing.tab = tab;
            this.syncNvimState();
          } else {
            await this.switchNvimTabAwait(tab, cx, existing.editorId);
          }
          return existing;
        }
      }
    }

    const myNvimGen = (this.nvimLaunchGen || 0) + 1;
    this.nvimLaunchGen = myNvimGen;
    const isCancelled = () => !this.alive || this.nvimLaunchGen !== myNvimGen || !shared(MATRIX_OPEN_KEY);
    this.nvimLaunching = true;
    try {
      if (this.textEdit?.kind === "field") this.commitActiveTextEdit(cx, true);
      else if (this.textEdit) this.cancelActiveTextEdit(cx, true);
      this.closeQuickAdd(cx, true);

      // Enforce bounded multi-editor cap (`MAX_NVIM_EDITORS = 4`): recycle oldest clean window if full
      if (this.nvimEditors && this.nvimEditors.size >= MAX_NVIM_EDITORS) {
        const cleanVictim = [...this.nvimEditors.values()].find(e => !e.closed && !e.dirty);
        if (cleanVictim) {
          await this.closeNvimEditorAwait(cx, { editorId: cleanVictim.editorId, save: false, quiet: true });
        } else {
          this.statusMsg = { err: true, text: `Max ${MAX_NVIM_EDITORS} node editors open with unsaved edits — save or close one first.` };
          this.notifyAll(cx);
          return null;
        }
      }

      const newFamily = String(opts.family || this.defaultUnlockedCategoryId());
      const nodeType = isNew ? this.pickUniqueNewNodeSlug() : String(node.node_type || "custom");
      let draftKdl = null;
      let draftSh = null;
      let draftMd = null;
      if (isNew) {
        draftKdl = String(this.graph?.starter_kdl || "")
          .replace(/node\s+"[^"]*"/, `node "${nodeType}"`)
          .replace(/family="[^"]*"/, `family="${newFamily}"`);
        draftSh = String(this.graph?.starter_run_sh || "#!/usr/bin/env bash\nset -euo pipefail\ncat\n");
        draftMd = String(this.graph?.starter_readme_md || `# ${nodeType}\n`);
      }

      const view = await this.dispatchCmdAwait({
        op: "materialize_node_bundle",
        node_type: nodeType,
        kdl_source: draftKdl,
        run_sh: draftSh,
        readme_md: draftMd,
      }, cx);
      const paths = view?.materialized_bundle;
      if (isCancelled()) {
        if (isNew && paths?.dir) {
          await this.cleanupUnsavedDraftDir({ isNew: true, everSaved: false, paths }, true);
        }
        return null;
      }
      if (!paths || !paths.dir) {
        this.statusMsg = { err: true, text: "Could not materialize node bundle for Neovim" };
        this.notifyAll(cx);
        return null;
      }

      // Place Neovim RPC socket & state file inside 0700 private runtime dir (never world-writable /tmp!)
      let nvimDir = "";
      try {
        const dr = await exec(
          "sh",
          [
            "-c",
            'umask 077; root="${XDG_RUNTIME_DIR:-/tmp/matrix-uid-$(id -u)}"; d="$root/matrix-nvim"; [ ! -L "$root" ] && [ ! -L "$d" ] && mkdir -p "$d" && chmod 700 "$root" "$d" && [ -O "$d" ] && printf "%s" "$d"',
          ],
          { timeout: 1000 }
        );
        if (dr?.code === 0 && dr.stdout?.trim()) nvimDir = dr.stdout.trim();
      } catch (_) {}
      if (!nvimDir) {
        if (isNew) await this.cleanupUnsavedDraftDir({ isNew: true, everSaved: false, paths }, true);
        this.statusMsg = { err: true, text: "Could not create private Neovim socket directory" };
        this.notifyAll(cx);
        return null;
      }

      const editorId = `ed${++this.nvimSeq}`;
      const slot = this.allocateNvimSlot();
      const stamp = Date.now();
      const safeSlug = String(paths.node_type || "node").replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 32) || "node";
      const sock = `${nvimDir}/mx_nvim_${safeSlug}_${editorId}_${stamp}.sock`;
      const stateFile = `${nvimDir}/mx_nvim_${safeSlug}_${editorId}_${stamp}.state`;
      const luaPath = `${home()}/.config/matrix/nvim_embed.lua`;
      const wantSplit = Boolean(opts.split);
      const fileOrder = wantSplit
        ? ["-O", paths.run_sh, paths.node_kdl]
        : tab === "kdl"
          ? [paths.node_kdl, paths.run_sh, paths.readme_md]
          : tab === "help"
            ? [paths.readme_md, paths.run_sh, paths.node_kdl]
            : [paths.run_sh, paths.node_kdl, paths.readme_md];

      let hcRes = null;
      try {
        hcRes = await hc([
          "run", "--bg", "--no-parent", "--no-notify", "--rm", "--json",
          "--cwd", paths.dir, "--",
          "env", `MATRIX_NVIM_STATE_FILE=${stateFile}`,
          "nvim", "-n", "--listen", sock, "-u", luaPath, ...fileOrder,
        ]);
      } catch (_) {
        hcRes = null;
      }
      const spawned = safeJson(hcRes?.stdout);
      const tid = spawned?.address ? String(spawned.address) : null;
      if (isCancelled()) {
        if (tid) { try { await hc(["kill", tid]); } catch (_) {} }
        try { await exec("rm", ["-f", sock, stateFile, `${stateFile}.tmp`], { timeout: 400 }); } catch (_) {}
        if (isNew) await this.cleanupUnsavedDraftDir({ isNew: true, everSaved: false, paths }, true);
        return null;
      }
      if (!tid) {
        try { await exec("rm", ["-f", sock, stateFile, `${stateFile}.tmp`], { timeout: 400 }); } catch (_) {}
        if (isNew) await this.cleanupUnsavedDraftDir({ isNew: true, everSaved: false, paths }, true);
        this.statusMsg = { err: true, text: "Failed to launch embedded Neovim (is nvim installed?)" };
        this.notifyAll(cx);
        return null;
      }

      const ownerTab = String(this.openReq?.tab || this.activeHerdrTabId() || "");
      const ed = {
        editorId,
        slot,
        key: isNew ? `new:${paths.node_type}` : (node.id != null ? `node:${node.id}` : `pal:${paths.node_type}`),
        isNew,
        everSaved: false,
        nodeId: (!isNew && node?.id != null) ? node.id : null,
        nodeType: paths.node_type,
        name: isNew ? paths.node_type : (node.name || paths.node_type),
        family: isNew ? newFamily : (node.family || this.defaultUnlockedCategoryId()),
        tab,
        split: wantSplit,
        fullscreen: Boolean(opts.fullscreen),
        userResized: false,
        width: wantSplit ? 1040 : 740,
        height: wantSplit ? 620 : 490,
        dirty: false,
        confirmClose: false,
        ownerTab,
        hiddenByTab: false,
        isTogglingFullscreen: false,
        overlayId: null,
        tid,
        sock,
        stateFile,
        paths,
        error: opts.error || null,
        closed: false,
      };
      if (!this.nvimEditors) this.nvimEditors = new Map();
      this.nvimEditors.set(editorId, ed);
      this.activeNvimId = editorId;
      try {
        ed.overlayId = this.openNvimOverlayWindow(ed);
      } catch (_) {}
      this.syncNvimState();
      this.notifyAll(cx);
      this.startNvimEditorPoll(ed, cx);
      return ed;
    } finally {
      this.nvimLaunching = false;
    }
  },

  async switchNvimTabAwait(tab, cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.isTogglingFullscreen) return;
    this.activeNvimId = ed.editorId;
    const nextTab = tab === "kdl" ? "kdl" : tab === "help" ? "help" : "bash";
    const targetFile = nextTab === "kdl"
      ? ed.paths.node_kdl
      : nextTab === "help"
        ? ed.paths.readme_md
        : ed.paths.run_sh;
    const wasSplit = Boolean(ed.split);
    ed.tab = nextTab;
    ed.split = false;
    ed.confirmClose = false;
    if (wasSplit && !ed.fullscreen && !ed.userResized) {
      ed.width = 740;
      ed.height = 490;
      await this.reattachNvimOverlayAwait(ed, cx);
    } else {
      this.syncNvimState();
    }
    // Escape `<` as `<LT>` so Vim `--remote-send` keycode parsing can never be injected via file paths!
    const luaStr = s => JSON.stringify(String(s || "")).replace(/</g, "<LT>");
    // Explicit-save-only (`set hidden`): switch buffers WITHOUT `:wa`!
    try {
      await exec("nvim", [
        "--server", ed.sock,
        "--remote-send", `<C-\\><C-n>:lua _G.MatrixSwitchTab(${luaStr(targetFile)})<CR>`,
      ], { timeout: 1500 });
    } catch (_) {}
    try { if (this.canvas) cx.notify(this.canvas); } catch (_) {}
  },

  async toggleNvimSplitAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.isTogglingFullscreen) return;
    this.activeNvimId = ed.editorId;
    const nextSplit = !Boolean(ed.split);
    ed.split = nextSplit;
    ed.confirmClose = false;
    if (nextSplit && ed.tab === "help") ed.tab = "bash";
    if (!ed.fullscreen && !ed.userResized) {
      ed.width = nextSplit ? 1040 : 740;
      ed.height = nextSplit ? 620 : 490;
      await this.reattachNvimOverlayAwait(ed, cx);
    } else {
      this.syncNvimState();
    }
    const luaStr = s => JSON.stringify(String(s || "")).replace(/</g, "<LT>");
    const activeFile = ed.tab === "kdl" ? ed.paths.node_kdl : ed.paths.run_sh;
    const cmd = nextSplit
      ? `<C-\\><C-n>:lua _G.MatrixOpenSplit(${luaStr(ed.paths.run_sh)},${luaStr(ed.paths.node_kdl)})<CR>`
      : `<C-\\><C-n>:lua _G.MatrixSwitchTab(${luaStr(activeFile)})<CR>`;
    try {
      await exec("nvim", ["--server", ed.sock, "--remote-send", cmd], { timeout: 1500 });
    } catch (_) {}
    cx?.notify?.();
  },

  async toggleNvimFullscreenAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.isTogglingFullscreen) return;
    this.activeNvimId = ed.editorId;
    ed.fullscreen = !ed.fullscreen;
    await this.reattachNvimOverlayAwait(ed, cx);
    if (ed.split) {
      try {
        await exec("nvim", ["--server", ed.sock, "--remote-send", "<C-\\><C-n>:wincmd =<CR>"], { timeout: 1000 });
      } catch (_) {}
    }
    cx?.notify?.();
  },

  async resizeNvimOverlayAwait(width, height, done, cx, editorId = null, reset = false) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed || ed.hiddenByTab || ed.isTogglingFullscreen || !Number.isFinite(width) || !Number.isFinite(height)) return;
    this.activeNvimId = ed.editorId;
    const nextW = clamp(Math.round(width), 460, 1680);
    const nextH = clamp(Math.round(height), 300, 980);
    if (nextW === ed.width && nextH === ed.height && !ed.fullscreen) {
      if (reset) ed.userResized = false;
      return;
    }
    ed.width = nextW;
    ed.height = nextH;
    ed.fullscreen = false;
    ed.userResized = !reset;
    await this.reattachNvimOverlayAwait(ed, cx);
    if (done && ed.split) {
      try {
        await exec("nvim", ["--server", ed.sock, "--remote-send", "<C-\\><C-n>:wincmd =<CR>"], { timeout: 1000 });
      } catch (_) {}
    }
  },

  async requestCloseNvimEditorAwait(cx, editorId = null) {
    const ed = this.resolveNvimEditor(editorId);
    if (!ed || ed.closed) return;
    const isDirty = await this.refreshNvimDirtyStateAwait(ed);
    if (isDirty) {
      ed.confirmClose = true;
      this.syncNvimState();
      return;
    }
    await this.closeNvimEditorAwait(cx, {
      editorId: ed.editorId,
      save: false,
      discardNew: Boolean(ed.isNew && !ed.everSaved),
      quiet: false,
    });
  },

  syncNvimTabVisibility(cx = null) {
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    const curTab = this.activeHerdrTabId();
    const mOpen = shared(MATRIX_OPEN_KEY);
    let changed = false;
    for (const ed of [...this.nvimEditors.values()]) {
      if (ed.closed) continue;
      if (ed.ownerTab && !this.herdrTabExists(ed.ownerTab)) {
        if (cx?.spawn) {
          cx.spawn(async c => {
            await this.closeNvimEditorAwait(c, {
              editorId: ed.editorId,
              save: false,
              discardNew: Boolean(ed.isNew && !ed.everSaved),
              quiet: true,
            });
          });
        } else {
          this.closeSingleEditorSync(ed);
        }
        continue;
      }
      const matrixVisibleOnOwner = Boolean(
        mOpen && typeof mOpen === "object"
        && (!ed.ownerTab || !curTab || (curTab === ed.ownerTab && (!mOpen.tab || mOpen.tab === ed.ownerTab)))
      );
      if (!matrixVisibleOnOwner) {
        if (!ed.hiddenByTab) {
          ed.hiddenByTab = true;
          const ov = ed.overlayId;
          ed.overlayId = null;
          try { if (ov) closeOverlay(ov); } catch (_) {}
          changed = true;
        }
      } else if (ed.hiddenByTab) {
        ed.hiddenByTab = false;
        try { ed.overlayId = this.openNvimOverlayWindow(ed); } catch (_) {}
        changed = true;
      }
    }
    if (changed) this.syncNvimState();
  },


  openBrokenBundleEditor(bb, cx) {
    if (!bb || !bb.folder) return;
    this.openFloatingEditor({
      id: null,
      node_type: bb.folder,
      name: bb.folder,
      family: "custom",
      effect: "pure",
      run_sh: "",
      kdl_source: "",
      readme_md: "",
    }, { tab: "kdl", isNew: false }, cx);
  },

  deleteBrokenBundle(folder, cx) {
    if (!folder) return;
    this.dispatchCmd({ op: "delete_broken_bundle", folder: String(folder) }, cx);
  },

  closeSingleEditorSync(ed) {
    if (!ed || ed.closed) return;
    ed.closed = true;
    this.nvimEditors?.delete(ed.editorId);
    if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
    try { if (ed.overlayId) closeOverlay(ed.overlayId); } catch (_) {}
    try { hc(["kill", ed.tid]).catch(() => {}); } catch (_) {}
    const sf = ed.stateFile || "";
    try { exec("rm", ["-f", ed.sock, sf, sf ? `${sf}.tmp` : ""].filter(Boolean), { timeout: 400 }).catch(() => {}); } catch (_) {}
    this.cleanupUnsavedDraftDir(ed, false);
  },

  async closeAllFloatingEditorsAwait(cx, quiet = false) {
    this.nvimLaunchGen = (this.nvimLaunchGen || 0) + 1;
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    const all = [...this.nvimEditors.values()];
    for (let i = 0; i < all.length; i++) {
      await this.closeNvimEditorAwait(cx, {
        editorId: all[i].editorId,
        save: false,
        discardNew: Boolean(all[i].isNew && !all[i].everSaved),
        quiet: quiet || i < all.length - 1,
      });
    }
  },

  closeAllFloatingEditors(cx = null, quiet = false) {
    this.nvimLaunchGen = (this.nvimLaunchGen || 0) + 1;
    if (!this.nvimEditors || this.nvimEditors.size === 0) return;
    if (cx?.spawn) {
      cx.spawn(async c => {
        await this.closeAllFloatingEditorsAwait(c, quiet);
      });
    } else {
      for (const ed of [...this.nvimEditors.values()]) {
        this.closeSingleEditorSync(ed);
      }
      this.syncNvimState();
    }
  },

  async closeNvimEditorAwait(cx, opts = {}) {
    const save = typeof opts === "boolean" ? false : Boolean(opts.save);
    const discardNew = typeof opts === "boolean" ? false : Boolean(opts.discardNew);
    const quiet = typeof opts === "boolean" ? opts : Boolean(opts.quiet);
    const targetId = typeof opts === "object" ? (opts.editorId || null) : null;
    const ed = this.resolveNvimEditor(targetId);
    if (!ed || ed.closed || ed.closing) return;
    ed.closing = true;
    let exited = false;
    let confirmedSaved = false;
    try {
      const preSt = save ? await this.readNvimStateFileAwait(ed) : null;
      const preSaveSeq = preSt?.saveSeq || 0;
      if (ed.closed) return;

      if (!save && ed.overlayId) {
        const ov = ed.overlayId;
        ed.overlayId = null;
        try { closeOverlay(ov); } catch (_) {}
      }

      // Explicit-save-only: ONLY write (`:wa`) when user explicitly chose "Save & Close"!
      // Avoid `:silent! wa` / `:qa!` when saving so write errors are never silently treated as saved.
      const quitCmd = save ? "<C-\\><C-n>:wa<CR>:qa<CR>" : "<C-\\><C-n>:qa!<CR>";
      try {
        await exec("nvim", ["--server", ed.sock, "--remote-send", quitCmd], { timeout: 1200 });
      } catch (_) {}

      if (cx?.sleep) {
        const maxWaitMs = save ? 2000 : 120;
        const deadline = Date.now() + maxWaitMs;
        while (Date.now() < deadline) {
          await cx.sleep(50);
          const liveTerms = terminals() || [];
          const stillLive = liveTerms.some(t => (t.id === ed.tid || t.address === ed.tid) && t.state !== "exited");
          if (save) {
            const curSt = await this.readNvimStateFileAwait(ed);
            if (curSt && curSt.saveSeq > preSaveSeq) {
              confirmedSaved = true;
            }
          }
          if (!stillLive) {
            exited = true;
            break;
          }
        }
      }
      if (save && confirmedSaved) {
        ed.everSaved = true;
      }
    } finally {
      ed.closed = true;
      ed.closing = false;
      this.nvimEditors?.delete(ed.editorId);
      if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
      if (ed.overlayId) {
        const ov = ed.overlayId;
        ed.overlayId = null;
        try { closeOverlay(ov); } catch (_) {}
      }
      this.syncNvimState();
      if (!exited) {
        try { await hc(["kill", ed.tid]); } catch (_) {}
      }
      const sf = ed.stateFile || "";
      try { await exec("rm", ["-f", ed.sock, sf, sf ? `${sf}.tmp` : ""].filter(Boolean), { timeout: 500 }); } catch (_) {}
      // If discarding a brand-new `+ New Node` draft that was never explicitly saved, clean up the draft folder!
      if ((discardNew && !save) || (save && !ed.everSaved && ed.isNew)) {
        await this.cleanupUnsavedDraftDir(ed, true);
      }
    }

    if (this.alive && !quiet) {
      await this.reloadOpenBundlesAwait(cx);
      const curTab = this.activeHerdrTabId();
      if (!this.hasVisibleFloatingEditor() && (!ed.ownerTab || !curTab || curTab === ed.ownerTab)) {
        this.focusSelf(cx);
      }
      this.notifyAll(cx);
    }
  },

  startNvimEditorPoll(ed, cx) {
    cx.spawn(async c => {
      let lastSaveSeq = 0;
      let seenLive = false;
      let missCount = 0;
      let ticks = 0;
      try {
        while (this.alive && this.nvimEditors?.get(ed.editorId) === ed && !ed.closed) {
          ticks += 1;

          // 1. Check if user exited Neovim directly via `:q` / `:wq`
          if (!ed.isTogglingFullscreen) {
            const liveTerms = terminals() || [];
            const inTerms = liveTerms.some(t => (t.id === ed.tid || t.address === ed.tid) && t.state !== "exited");
            if (inTerms) {
              seenLive = true;
              missCount = 0;
            } else if (seenLive || ticks >= 8) {
              missCount += 1;
              if (missCount >= 2) {
                let reallyLive = false;
                try {
                  const res = await hc(["ls", "--json"]);
                  const parsed = safeJson(res?.stdout);
                  const arr = Array.isArray(parsed?.terminals) ? parsed.terminals : [];
                  reallyLive = arr.some(t => t.address === ed.tid && t.state === "live");
                } catch (_) {
                  reallyLive = true;
                }
                if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
                if (reallyLive) {
                  seenLive = true;
                  missCount = 0;
                } else {
                  // Final state-file check BEFORE deleting a new-node draft (prevents :w + fast :q race!)
                  const finalSt = await this.readNvimStateFileAwait(ed);
                  if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
                  if (finalSt && finalSt.saveSeq > 0) ed.everSaved = true;
                  ed.closed = true;
                  this.nvimEditors?.delete(ed.editorId);
                  if (this.activeNvimId === ed.editorId) this.activeNvimId = null;
                  try { if (ed.overlayId) closeOverlay(ed.overlayId); } catch (_) {}
                  this.syncNvimState();
                  const sf = ed.stateFile || "";
                  try { await exec("rm", ["-f", ed.sock, sf, sf ? `${sf}.tmp` : ""].filter(Boolean), { timeout: 500 }); } catch (_) {}
                  await this.cleanupUnsavedDraftDir(ed, true);
                  await this.reloadOpenBundlesAwait(c);
                  const nowTab = this.activeHerdrTabId();
                  if (!this.hasVisibleFloatingEditor() && (!ed.ownerTab || !nowTab || nowTab === ed.ownerTab)) {
                    this.focusSelf(c);
                  }
                  this.notifyAll(c);
                  break;
                }
              }
            }
          }

          // 3. Event-driven dirty (`● unsaved`) & explicit `:w` save detection via tiny state file!
          if (!ed.hiddenByTab) {
            const st = await this.readNvimStateFileAwait(ed);
            if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
            if (st) {
              if (st.dirty !== Boolean(ed.dirty)) {
                ed.dirty = st.dirty;
                if (!st.dirty && ed.confirmClose) ed.confirmClose = false;
                this.syncNvimState();
              }
              if (st.saveSeq > lastSaveSeq) {
                lastSaveSeq = st.saveSeq;
                ed.everSaved = true;
                ed.confirmClose = false;
                await c.sleep(60);
                if (!this.alive || this.nvimEditors?.get(ed.editorId) !== ed || ed.closed) break;
                await this.reloadOpenBundlesAwait(c);
              }
            }
          }
          await c.sleep(360);
        }
      } catch (_) {}
    });
  },

  async reloadOpenBundlesAwait(cx) {
    const view = await this.dispatchCmdAwait({ op: "reload_node_bundles" }, cx);
    if (!this.alive || !view) return;
    if (this.nvimEditors && this.nvimEditors.size > 0) {
      for (const ed of this.nvimEditors.values()) {
        if (!ed.closed) ed.error = this.findEditorError(ed, view.problems);
      }
      this.syncNvimState();
    }
    this.notifyAll(cx);
  },

};
