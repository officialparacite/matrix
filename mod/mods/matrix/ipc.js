// Isolated Herdr IPC action dispatcher for Matrix UI, Neovim editors, and interactive PTY.
import { exec, hc } from "herdr";
import {
  GRID_UNIT, MIN_ZOOM, MAX_ZOOM, MIN_INSP_W, MAX_INSP_W,
  BINDINGS, KEY_CONTEXT, KEY_CONTEXT_EDIT,
  clamp, snapGridUnits, screenToWorld, nodeScreenRect, nodeGridUnits,
  classifyDropIntent, portScreenPos, decodeB64UrlUtf8, safeJson,
} from "./theme.js";

export const ipcMethods = {
  // ---- Automated Visual-Test IPC (100% isolated, zero wtype) ----------------

  async handleIpc(raw, cx) {
    const rawStr = String(raw || "");
    const msg = rawStr.startsWith("{")
      ? safeJson(rawStr)
      : (safeJson(decodeB64UrlUtf8(rawStr)) || safeJson(rawStr));
    if (!msg) return;
    if (msg.action === "sync") {
      this.syncFromOpenShared(cx);
      return;
    }
    if (msg.action === "sync_visibility") {
      this.syncNvimTabVisibility(cx);
      this.syncRunPtyTabVisibility(cx);
      return;
    }
    if (msg.action === "key" && typeof msg.keystroke === "string") {
      const ks = String(msg.keystroke);
      const ctx = this.isTextEditing() ? KEY_CONTEXT_EDIT : KEY_CONTEXT;
      const bound = BINDINGS.find(b => b.context === ctx && b.keystroke === ks);
      if (bound && this.handleAction?.(bound.action, cx)) {
        this.notifyAll(cx);
        return;
      }
      const parts = ks.split("-");
      const key = parts[parts.length - 1] || ks;
      const ev = {
        key,
        keystroke: ks,
        key_char: msg.key_char ?? (key.length === 1 && !parts.includes("ctrl") && !parts.includes("alt") && !parts.includes("cmd") ? key : null),
        modifiers: {
          control: parts.includes("ctrl") || parts.includes("control"),
          alt: parts.includes("alt"),
          shift: parts.includes("shift"),
          platform: parts.includes("cmd") || parts.includes("platform"),
        },
      };
      this.onKeyDown(ev, cx);
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "run_pty") {
      if (msg.op === "stop") {
        await this.stopRunPtyAwait(cx);
      } else if (msg.op === "send_keys" && typeof msg.keys === "string" && this.runPty?.tid) {
        try { await hc(["send", this.runPty.tid, msg.keys]); } catch (_) {}
      }
      if (typeof msg.dumpTo === "string" && msg.dumpTo.startsWith("/tmp/")) {
        const rp = this.runPty;
        await this.dumpTempJson(msg.dumpTo, rp ? {
          running: !rp.closed,
          tid: rp.tid,
          overlayId: rp.overlayId,
          isStep: Boolean(rp.isStep),
          nodeId: rp.nodeId ?? null,
          title: rp.title,
        } : {
          running: false,
          lastRun: this.graph?.last_run || null,
          debug: this.graph?.debug || null,
        });
      }
      return;
    }
    if (msg.action === "nvim_editor") {
      const targetId = typeof msg.editorId === "string" ? msg.editorId : null;
      if (msg.op === "tab" && msg.tab) {
        await this.switchNvimTabAwait(String(msg.tab), cx, targetId);
      } else if (msg.op === "toggle_split") {
        await this.toggleNvimSplitAwait(cx, targetId);
      } else if (msg.op === "toggle_fullscreen") {
        await this.toggleNvimFullscreenAwait(cx, targetId);
      } else if (msg.op === "resize") {
        await this.resizeNvimOverlayAwait(Number(msg.width), Number(msg.height), Boolean(msg.done), cx, targetId, Boolean(msg.reset));
      } else if (msg.op === "send_keys" && typeof msg.keys === "string") {
        const ed = this.resolveNvimEditor(targetId);
        if (ed && !ed.closed) {
          try {
            await exec("nvim", ["--server", ed.sock, "--remote-send", msg.keys], { timeout: 1500 });
            if (cx?.sleep) await cx.sleep(160);
            await this.refreshNvimDirtyStateAwait(ed);
          } catch (_) {}
        }
      } else if (msg.op === "close") {
        await this.requestCloseNvimEditorAwait(cx, targetId);
      } else if (msg.op === "close_save") {
        await this.closeNvimEditorAwait(cx, { editorId: targetId, save: true, quiet: false });
      } else if (msg.op === "close_discard") {
        await this.closeNvimEditorAwait(cx, { editorId: targetId, save: false, discardNew: true, quiet: false });
      } else if (msg.op === "close_all") {
        await this.closeAllFloatingEditorsAwait(cx, false);
      } else if (msg.op === "cancel_close") {
        const ed = this.resolveNvimEditor(targetId);
        if (ed && !ed.closed) {
          ed.confirmClose = false;
          this.syncNvimState();
        }
      } else if (msg.op === "open") {
        if (msg.newNode === true) {
          const targetFamily = this.defaultUnlockedCategoryId(msg.family || null);
          await this.openNvimEditorAwait(null, { isNew: true, family: targetFamily, tab: msg.tab || "bash", split: Boolean(msg.split), fullscreen: Boolean(msg.fullscreen) }, cx);
        } else if (msg.nodeId != null) {
          const node = (this.graph?.nodes || []).find(n => n.id === Number(msg.nodeId));
          if (node) await this.openNvimEditorAwait(node, { tab: msg.tab || "bash", split: Boolean(msg.split), fullscreen: Boolean(msg.fullscreen) }, cx);
        }
      }
      if (typeof msg.dumpTo === "string" && msg.dumpTo.startsWith("/tmp/")) {
        const allOpen = this.nvimEditors ? [...this.nvimEditors.values()].filter(e => !e.closed) : [];
        const isCloseOp = msg.op === "close" || msg.op === "close_save" || msg.op === "close_discard" || msg.op === "close_all";
        const ed = this.resolveNvimEditor(targetId) || (isCloseOp ? this.resolveNvimEditor(null) : null);
        await this.dumpTempJson(msg.dumpTo, ed ? {
          open: !ed.closed,
          openCount: allOpen.length,
          openEditors: allOpen.map(e => ({ editorId: e.editorId, nodeType: e.nodeType, tid: e.tid, dirty: Boolean(e.dirty), overlayId: e.overlayId })),
          editorId: ed.editorId,
          nodeId: ed.nodeId,
          nodeType: ed.nodeType,
          tab: ed.tab,
          split: Boolean(ed.split),
          fullscreen: Boolean(ed.fullscreen),
          dirty: Boolean(ed.dirty),
          confirmClose: Boolean(ed.confirmClose),
          hiddenByTab: Boolean(ed.hiddenByTab),
          width: ed.width,
          height: ed.height,
          tid: ed.tid,
          overlayId: ed.overlayId,
          dir: ed.paths?.dir || null,
          error: ed.error,
        } : {
          open: false,
          openCount: allOpen.length,
          openEditors: allOpen.map(e => ({ editorId: e.editorId, nodeType: e.nodeType, tid: e.tid, dirty: Boolean(e.dirty), overlayId: e.overlayId })),
        });
      }
      return;
    }
    if (msg.action === "cmd" && msg.payload) {
      if (msg.payload.op === "open_session" && msg.payload.session_id) {
        this.sessionId = String(msg.payload.session_id);
        this.sel = { nodeIds: [], wireIds: [] };
      }
      await this.dispatchCmdAwait(msg.payload, cx);
      if (msg.fit) {
        this.fitView();
        this.notifyAll(cx);
      }
      return;
    }
    if (msg.action === "select") {
      this.sel = {
        nodeIds: Array.isArray(msg.node_ids) ? msg.node_ids : [],
        wireIds: Array.isArray(msg.wire_ids) ? msg.wire_ids : [],
      };
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "ui") {
      if (typeof msg.palette === "boolean") this.paletteOpen = msg.palette;
      if (typeof msg.inspector === "boolean") this.inspectorOpen = msg.inspector;
      if (typeof msg.cat === "string") this.activeCat = msg.cat;
      if (typeof msg.query === "string") {
        this.paletteQuery = msg.query;
        this.paletteScrollX = 0;
      }
      if (msg.fit) this.fitView();
      if (typeof msg.zoom === "number") this.camera.zoom = clamp(msg.zoom, MIN_ZOOM, MAX_ZOOM);
      if (msg.pan && typeof msg.pan === "object") {
        if (typeof msg.pan.x === "number") this.camera.panX = msg.pan.x;
        if (typeof msg.pan.y === "number") this.camera.panY = msg.pan.y;
        if (typeof msg.pan.dx === "number") this.camera.panX += msg.pan.dx;
        if (typeof msg.pan.dy === "number") this.camera.panY += msg.pan.dy;
      }
      if (typeof msg.inspectorWidth === "number") {
        const nextW = clamp(Math.round(msg.inspectorWidth), MIN_INSP_W, MAX_INSP_W);
        if (nextW !== this.inspectorWidth) {
          const deltaW = nextW - this.inspectorWidth;
          this.inspectorWidth = nextW;
          if (this.inspectorOpen) {
            this.camera.panX = Math.round(this.camera.panX - deltaW);
            this.stageWinOrigin = { x: this.stageWinOrigin.x + deltaW, y: this.stageWinOrigin.y };
          }
        }
      }
      if (typeof msg.bashBar === "boolean") this.bashBarOpen = msg.bashBar;
      if (typeof msg.showGrid === "boolean") this.showGrid = msg.showGrid;
      if (typeof msg.liveOutTab === "string") {
        this.liveOutTab = msg.liveOutTab;
        this.liveOutScroll = 0;
      }
      if (typeof msg.liveOutScroll === "number") this.liveOutScroll = Math.max(0, Math.round(msg.liveOutScroll));
      if (typeof msg.showFlagHints === "boolean") {
        this.showFlagHints = msg.showFlagHints;
        if (msg.showFlagHints) {
          const selNode = (this.graph?.nodes || []).find(n => this.sel.nodeIds.includes(n.id));
          if (selNode?.supports_extra_flags) {
            await this.loadFlagHintsAwait(selNode.node_type, "", cx);
          }
        }
      }
      if (msg.inspScrollTarget !== undefined) this.scrollInspectorTo(msg.inspScrollTarget);
      if (msg.runHere === true) {
        await this.dispatchCmdAwait({ op: "run_in_matrix", force: Boolean(msg.force) }, cx);
        this.sel = { nodeIds: [], wireIds: [] };
        this.inspectorOpen = true;
        this.scrollInspectorTo(0);
        this.liveOutScroll = 0;
      }
      if (msg.runNode != null) {
        await this.dispatchCmdAwait({ op: "run_node", node_id: Number(msg.runNode), force: Boolean(msg.force) }, cx);
        this.handlePendingInteractiveStep(cx, true);
      }
      if (msg.runInteractive === true) {
        this.runHereConfirm = Boolean(msg.force);
        this.runInMatrix(cx);
      }
      if (msg.toggleBreakpoint != null) {
        await this.dispatchCmdAwait({ op: "toggle_breakpoint", node_id: Number(msg.toggleBreakpoint) }, cx);
      }
      if (msg.debugStep === true) {
        await this.dispatchCmdAwait({ op: "debug_step" }, cx);
        this.handlePendingInteractiveStep(cx, false);
      }
      if (msg.debugContinue === true) {
        await this.dispatchCmdAwait({ op: "debug_continue", force: Boolean(msg.force) }, cx);
        this.handlePendingInteractiveStep(cx, true);
      }
      if (msg.debugReset === true) {
        await this.stopRunPtyAwait(cx);
        await this.dispatchCmdAwait({ op: "debug_reset" }, cx);
      }
      if (typeof msg.setSessionCwd === "string") {
        await this.dispatchCmdAwait({ op: "set_session_cwd", cwd: msg.setSessionCwd }, cx);
      }
      if (typeof msg.openPalNodeMenu === "string") {
        const allPal = (this.graph?.palette || []).flatMap(c => c.nodes || []);
        const pn = allPal.find(n => n.node_type === msg.openPalNodeMenu);
        if (pn) {
          this.openPaletteNodeMenu(pn, { position: { x: 320, y: 145 } }, cx);
        }
      } else if (msg.openPalNodeMenu === false) {
        this.closePaletteNodeMenu(cx);
      }
      if (typeof msg.dumpStateTo === "string" && msg.dumpStateTo.startsWith("/tmp/")) {
        const scopes = this.graph?.scopes || {};
        await this.dumpTempJson(msg.dumpStateTo, {
          cwd: this.graph?.cwd || "",
          orig_cwd: this.graph?.orig_cwd || "",
          bash: this.graph?.bash || "",
          has_interactive: Boolean(this.graph?.has_interactive),
          has_breakpoints: Boolean(this.graph?.has_breakpoints),
          stale_count: Number(this.graph?.stale_count || 0),
          cached_count: Number(this.graph?.cached_count || 0),
          debug: this.graph?.debug || null,
          last_run: this.graph?.last_run || null,
          zoom: this.camera?.zoom ?? 1,
          nodes: (this.graph?.nodes || []).map(n => {
            const sc = scopes[n.id] || scopes[String(n.id)] || null;
            return {
              id: n.id,
              node_type: n.node_type,
              breakpoint: Boolean(n.breakpoint),
              cache_state: n.cache_state || "idle",
              out_lines: sc ? Number(sc.out_lines || 0) : 0,
              debug_state: n.debug_state || null,
            };
          }),
        });
      }
      if (typeof msg.centerNodeId === "number") {
        const cn = (this.graph?.nodes || []).find(n => n.id === msg.centerNodeId);
        if (cn) {
          const z = this.camera.zoom || 1;
          const { gw, gh } = nodeGridUnits(cn);
          const cxW = (cn.gx + gw / 2) * GRID_UNIT;
          const cyW = (cn.gy + gh / 2) * GRID_UNIT;
          this.camera.panX = Math.round((this.canvasSize.w || 960) / 2 - cxW * z);
          this.camera.panY = Math.round((this.canvasSize.h || 520) / 2 - cyW * z);
        }
      }
      if (msg.gateNodeId !== undefined) {
        await this.dispatchCmdAwait({ op: "set_gate", node_id: msg.gateNodeId === null ? null : Number(msg.gateNodeId) }, cx);
      }
      if (msg.toggleCategoryLock && typeof msg.toggleCategoryLock === "object") {
        await this.dispatchCmdAwait({
          op: "toggle_category_lock",
          id: String(msg.toggleCategoryLock.id || ""),
          locked: Boolean(msg.toggleCategoryLock.locked),
        }, cx);
      }
      if (msg.moveNodeToCategory && typeof msg.moveNodeToCategory === "object") {
        await this.dispatchCmdAwait({
          op: "move_node_to_category",
          node_type: String(msg.moveNodeToCategory.nodeType || ""),
          target_category: String(msg.moveNodeToCategory.targetCategory || ""),
        }, cx);
      }
      if (msg.copyNodeToCategory && typeof msg.copyNodeToCategory === "object") {
        await this.dispatchCmdAwait({
          op: "copy_node_to_category",
          node_id: Number(msg.copyNodeToCategory.nodeId),
          target_category: String(msg.copyNodeToCategory.targetCategory || ""),
        }, cx);
      }
      if (typeof msg.inspectorOpen === "boolean" && msg.inspectorOpen !== this.inspectorOpen) {
        this.toggleInspector(cx);
      }
      if (msg.previewPaletteGhost && typeof msg.previewPaletteGhost === "object") {
        const pg = msg.previewPaletteGhost;
        if (pg.clear) {
          this.drag = null;
        } else {
          const allPal = (this.graph?.palette || []).flatMap(c => c.nodes || []);
          const pNode = allPal.find(n => n.node_type === pg.nodeType) || allPal[0];
          if (pNode) {
            const gwU = pNode.default_gw || 16;
            const ghU = pNode.default_gh || 8;
            let rawGx = Number(pg.gx ?? 22);
            let rawGy = Number(pg.gy ?? 14);
            let sx = Math.round((rawGx + gwU / 2) * GRID_UNIT * (this.camera.zoom || 1) + this.camera.panX);
            let sy = Math.round((rawGy + ghU / 2) * GRID_UNIT * (this.camera.zoom || 1) + this.camera.panY);
            if (pg.targetNodeId != null) {
              const tn = (this.graph?.nodes || []).find(n => n.id === Number(pg.targetNodeId));
              if (tn) {
                const r = nodeScreenRect(tn, this.camera);
                if (pg.mode === "port" && pg.portId) {
                  const pt = portScreenPos(tn, String(pg.portId), pg.portSide === "out" ? "out" : "in", this.camera);
                  sx = pt.x;
                  sy = pt.y;
                } else if (pg.mode === "edge") {
                  sx = pg.side === "left" ? r.x + 2 : r.x + r.w - 2;
                  sy = r.y + r.h / 2;
                } else if (pg.mode === "body") {
                  sx = r.x + r.w / 2;
                  sy = r.y + r.h / 2;
                }
                const wpt = screenToWorld(sx, sy, this.camera);
                rawGx = snapGridUnits((wpt.x - (gwU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
                rawGy = snapGridUnits((wpt.y - (ghU * GRID_UNIT) / 2) / GRID_UNIT, this.camera.zoom);
              }
            }
            const intent = classifyDropIntent(this.graph, this.camera, sx, sy, {
              dragName: pNode.name,
              dragNodeType: pNode.node_type,
              dragGx: rawGx,
              dragGy: rawGy,
              dragGw: gwU,
              dragGh: ghU,
              dragPortsIn: pNode.ports_in_view || pNode.ports_in || [],
              dragPortsOut: pNode.ports_out_view || pNode.ports_out || [],
              excludeNodeId: null,
              autoWire: pg.shift ? false : true,
              allowSplice: true,
            });
            const dockTarget = intent.kind === "module_edge" ? intent.dockTarget : null;
            const snapGx = intent.kind === "empty_canvas" ? intent.snapGx : (dockTarget ? dockTarget.targetGx : rawGx);
            const snapGy = intent.kind === "empty_canvas" ? intent.snapGy : (dockTarget ? dockTarget.targetGy : rawGy);
            this.drag = {
              kind: "palette",
              paletteNode: pNode,
              moved: true,
              sx,
              sy,
              snapGx,
              snapGy,
              dropIntent: intent,
              dockTarget,
              highlight: null,
              wireTarget: intent.kind === "wire_splice" ? intent.wireTarget : null,
              livePositions: null,
            };
            if (typeof pg.dumpTo === "string" && pg.dumpTo.startsWith("/tmp/")) {
              await this.dumpTempJson(pg.dumpTo, {
                stageOff: this.stageOffsetsFromRoot(),
                intentKind: intent.kind,
                snapGx,
                snapGy,
                docked: intent.kind === "module_edge",
                dockSide: dockTarget?.side || null,
                targetNodeId: intent.targetNode?.id ?? null,
                targetPort: intent.port?.id ?? null,
                vSnapped: Boolean(intent.vSnapped),
                livePushCount: 0,
              });
            }
          }
        }
      }
      if (typeof msg.dumpCameraTo === "string" && msg.dumpCameraTo.startsWith("/tmp/")) {
        await this.dumpTempJson(msg.dumpCameraTo, {
          panX: this.camera.panX,
          panY: this.camera.panY,
          zoom: this.camera.zoom,
          inspectorWidth: this.inspectorWidth,
          inspectorOpen: this.inspectorOpen,
          paletteOpen: this.paletteOpen,
        });
      }
      if (msg.newKdl === true) {
        this.openNewKdlMaker(cx);
        return;
      }
      if (msg.hover && typeof msg.hover === "object") {
        if (msg.hover.kind === "wire" && msg.hover.wireId != null) {
          const w = (this.graph?.wires || []).find(x => x.id === msg.hover.wireId);
          if (w) {
            const fn = (this.graph?.nodes || []).find(n => n.id === w.from_node) || null;
            const tn = (this.graph?.nodes || []).find(n => n.id === w.to_node) || null;
            const p0 = fn ? portScreenPos(fn, w.from_port, "out", this.camera) : { x: 240, y: 180 };
            const p1 = tn ? portScreenPos(tn, w.to_port, "in", this.camera) : { x: 420, y: 180 };
            this.hoverTarget = { kind: "wire", wire: w, fromNode: fn, toNode: tn, x: (p0.x + p1.x) / 2, y: (p0.y + p1.y) / 2 };
            this.hoverKey = `wire:${w.id}`;
          }
        } else if (msg.hover.kind === "node" && msg.hover.nodeId != null) {
          const n = (this.graph?.nodes || []).find(x => x.id === msg.hover.nodeId);
          if (n) {
            this.hoverTarget = { kind: "node", node: n };
            this.hoverKey = `node:${n.id}`;
            this.altDown = Boolean(msg.hover.alt);
          }
        } else {
          this.hoverTarget = null;
          this.hoverKey = "";
          this.altDown = false;
        }
      } else if (msg.hover === null) {
        this.hoverTarget = null;
        this.hoverKey = "";
        this.altDown = false;
      }
      if (msg.pinWire !== undefined) {
        if (msg.pinWire === null) {
          this.clearPinnedWires(cx, true);
        } else {
          this.pinWire(Number(msg.pinWire), cx, true);
        }
      }
      if (msg.pinWireOpts && typeof msg.pinWireOpts === "object") {
        const po = msg.pinWireOpts;
        const wid = Number(po.wireId);
        if (wid) {
          if (!this.pinnedWires?.has(wid)) this.pinWire(wid, cx, true);
          const st = this.pinnedWires?.get(wid);
          if (st) {
            if (typeof po.w === "number") st.w = clamp(Math.round(po.w), 340, Math.round(Math.max(1200, (this.canvasSize.w || 960) - 16)));
            if (typeof po.h === "number") st.h = clamp(Math.round(po.h), 210, Math.round(Math.max(820, (this.canvasSize.h || 520) - 16)));
            if (typeof po.wx === "number") st.wx = Math.round(po.wx);
            if (typeof po.wy === "number") st.wy = Math.round(po.wy);
            if (typeof po.wrap === "boolean") st.wrap = po.wrap;
            if (typeof po.filterMode === "boolean") st.filterMode = po.filterMode;
            if (typeof po.maximized === "boolean") {
              if (po.maximized !== st.maximized) this.togglePinnedWireMaximize(wid, cx);
            }
            if (typeof po.query === "string") {
              st.query = po.query;
              st.activeMatch = 0;
              try { st.searchState?.set_value?.(po.query); } catch (_) {}
              this.scrollPinnedWireToActiveMatch(wid);
            }
            if (po.focusSearch === true) {
              this.focusPinnedWireSearch(wid, cx);
            }
            if (typeof po.scrollToItem === "number") {
              try { st.scrollHandle?.scroll_to_item?.(Math.max(0, Math.round(po.scrollToItem))); } catch (_) {}
            }
            if (typeof po.stepMatch === "number" && po.stepMatch !== 0) {
              this.stepPinnedWireMatch(wid, po.stepMatch, cx);
            }
            if (typeof po.dumpTo === "string" && po.dumpTo.startsWith("/tmp/")) {
              let qVal = st.query || "";
              try { if (st.searchState) qVal = st.searchState.value(); } catch (_) {}
              let scrollOff = { x: 0, y: 0 };
              let contentSz = { width: 0, height: 0 };
              let vpSz = { width: 0, height: 0 };
              try {
                if (st.scrollHandle) {
                  scrollOff = st.scrollHandle.offset();
                  contentSz = st.scrollHandle.content_size();
                  vpSz = st.scrollHandle.viewport_size();
                }
              } catch (_) {}
              const lines = this.getPinnedWireLines(wid);
              const meta = this.computePinnedWireSearch(lines, qVal, st.filterMode);
              await this.dumpTempJson(po.dumpTo, {
                wireId: wid,
                wx: st.wx,
                wy: st.wy,
                w: st.w,
                h: st.h,
                maximized: st.maximized,
                wrap: st.wrap,
                filterMode: st.filterMode,
                query: qVal,
                searchFocused: Boolean(st.searchFocused),
                totalLines: lines.length,
                matchCount: meta.matchLineIndices.length,
                displayCount: meta.displayRows.length,
                activeMatch: st.activeMatch,
                scrollOffset: scrollOff,
                contentSize: contentSz,
                viewportSize: vpSz,
              });
            }
          }
        }
      }
      if (msg.tapOpts && typeof msg.tapOpts === "object") {
        const nid = Number(msg.tapOpts.nodeId);
        if (nid) {
          const cur = this.getTapOpts(nid);
          this.tapOpts[nid] = {
            ...cur,
            ...(typeof msg.tapOpts.wrap === "boolean" ? { wrap: msg.tapOpts.wrap } : {}),
            ...(typeof msg.tapOpts.lineNums === "boolean" ? { lineNums: msg.tapOpts.lineNums } : {}),
          };
        }
      }
      if (typeof msg.inspOutWrap === "boolean") {
        this.inspOutWrap = msg.inspOutWrap;
      }
      if (msg.dropExternalFile && typeof msg.dropExternalFile === "object") {
        await this.applyExternalFileDrop(
          msg.dropExternalFile.paths || [],
          msg.dropExternalFile.targetNodeId != null
            ? { kind: "node", node: (this.graph?.nodes || []).find(n => n.id === msg.dropExternalFile.targetNodeId) }
            : { kind: "inspector" },
          cx
        );
      }
      if (typeof msg.hoverRun === "boolean") {
        this.setGlobalHint("mx-btn-run-here", this.runButtonHintText(), "^r", msg.hoverRun);
      }
      if (msg.inlineEdit && typeof msg.inlineEdit === "object") {
        const node = (this.graph?.nodes || []).find(n => n.id === msg.inlineEdit.nodeId);
        if (node) this.beginInlineFieldEdit(node, msg.inlineEdit.field, cx);
      } else if (msg.inlineEdit === false && this.textEdit?.inline) {
        this.cancelActiveTextEdit(cx);
      }
      if (msg.reloadBundles === true) {
        await this.reloadOpenBundlesAwait(cx);
      }
      if (msg.closeModal === true) {
        this.closeModal = {
          mode: this.openReq?.mode || this.graph?.mode || "block",
          bash: (this.graph?.bash || "").trim(),
          blockId: this.openReq?.blockId ?? null,
        };
      } else if (msg.closeModal === false) {
        this.closeModal = null;
      }
      if (msg.deleteModal) this.deleteModal = msg.deleteModal;
      else if (msg.deleteModal === null) this.deleteModal = null;
      if (typeof msg.openCatMenu === "string") {
        const cat = (this.graph?.palette || []).find(c => c.id === msg.openCatMenu);
        if (cat) {
          this.openCategoryMenu(
            {
              id: cat.id,
              label: cat.label,
              isCustom: Boolean(cat.is_custom),
              locked: Boolean(cat.locked),
              count: (cat.nodes || []).length,
              virtual: false,
            },
            { position: { x: 110, y: 120 } },
            cx
          );
        }
      } else if (msg.openCatMenu === false) {
        this.closeCategoryMenu(cx);
      }
      if (typeof msg.createCategory === "string" && msg.createCategory.trim()) {
        await this.dispatchCmdAwait({ op: "create_category", name: msg.createCategory.trim() }, cx);
      }
      if (msg.renameCategory && typeof msg.renameCategory === "object") {
        await this.dispatchCmdAwait({ op: "rename_category", id: String(msg.renameCategory.id || ""), name: String(msg.renameCategory.name || "") }, cx);
      }
      if (msg.deleteCategory && typeof msg.deleteCategory === "object") {
        await this.dispatchCmdAwait({ op: "delete_category", id: String(msg.deleteCategory.id || ""), delete_nodes: Boolean(msg.deleteCategory.deleteNodes) }, cx);
      }
      if (msg.quickAdd === true) {
        this.openQuickAdd(Math.round((this.canvasSize.w || 960) * 0.45), Math.round((this.canvasSize.h || 520) * 0.32), null, cx);
        return;
      } else if (msg.quickAdd === false) {
        this.closeQuickAdd(cx);
      }
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "disconnect_to_node" && msg.node_id != null) {
      const targetId = Number(msg.node_id);
      const wires = (this.graph?.wires || []).filter(w => w.to_node === targetId);
      for (const w of wires) {
        await this.dispatchCmdAwait({ op: "disconnect_wire", wire_id: w.id }, cx);
      }
      if (msg.fit) this.fitView();
      this.notifyAll(cx);
      return;
    }
    if (msg.action === "close_keep") {
      this.closeKeepSession(cx);
      return;
    }
    if (msg.action === "done") {
      this.finishAndClose(Boolean(msg.run), cx);
    }
  },

};
