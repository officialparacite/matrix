// Port compatibility, cycle guard, wire-insert, flush docking, and Bitwig 4-mode DropIntent classifier.
import { HIGHLIGHT_RADIUS, clamp } from "./tokens.js";
import {
  nodeScreenRect, staticPortsForNode, portScreenPos, wireControlPoints,
  bezierPointAndTangent, isFlushDocked, distPointToSegment,
} from "./geometry.js";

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
  const pad = bestDist + 18;
  for (let ni = 0; ni < graph.nodes.length; ni++) {
    const n = graph.nodes[ni];
    const r = nodeScreenRect(n, cam);
    if (sx < r.x - pad || sx > r.x + r.w + pad || sy < r.y - pad || sy > r.y + r.h + pad) continue;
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
  if (graph._forbiddenSet instanceof Set) {
    return graph._forbiddenSet.has(`${fromNodeId}:${toNodeId}`);
  }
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
  const pad = bestDist + 18;

  for (let ni = 0; ni < graph.nodes.length; ni++) {
    const n = graph.nodes[ni];
    if (excludeNodeId != null && n.id === excludeNodeId) continue;
    const r = nodeScreenRect(n, cam);
    if (sx < r.x - pad || sx > r.x + r.w + pad || sy < r.y - pad || sy > r.y + r.h + pad) continue;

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


/**
 * Find the nearest patch cord under `(px, py)` for Drag-to-Insert (splicing a module onto a wire).
 * Uses point-to-segment distance across the cubic polyline so long wires have zero dead zones.
 */
export function findWireInsertTarget(graph, cam, px, py, excludeNodeId = null) {
  if (!graph || !Array.isArray(graph.wires)) return null;
  const nodeById = graph._nodeById || new Map((graph.nodes || []).map(n => [n.id, n]));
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
    if (isFlushDocked(fn, tn, p0, p1, cam.zoom)) {
      const minX = Math.min(p0.x, p1.x) - bestDist;
      const maxX = Math.max(p0.x, p1.x) + bestDist;
      const minY = Math.min(p0.y, p1.y) - bestDist;
      const maxY = Math.max(p0.y, p1.y) + bestDist;
      if (px < minX || px > maxX || py < minY || py > maxY) continue;
      const d = distPointToSegment(px, py, p0.x, p0.y, p1.x, p1.y);
      if (d < bestDist) {
        bestDist = d;
        best = { wire: w, fromNode: fn, toNode: tn, x: (p0.x + p1.x) / 2, y: (p0.y + p1.y) / 2 };
      }
      continue;
    }
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    const minX = Math.min(p0.x, p1.x, c1x, c2x) - bestDist;
    const maxX = Math.max(p0.x, p1.x, c1x, c2x) + bestDist;
    const minY = Math.min(p0.y, p1.y, c1y, c2y) - bestDist;
    const maxY = Math.max(p0.y, p1.y, c1y, c2y) + bestDist;
    if (px < minX || px > maxX || py < minY || py > maxY) continue;
    let prev = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 1 / 16);
    for (let s = 2; s <= 15; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 16);
      const d = distPointToSegment(px, py, prev.x, prev.y, pt.x, pt.y);
      if (d < bestDist) {
        bestDist = d;
        const mid = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, 0.5);
        best = { wire: w, fromNode: fn, toNode: tn, x: mid.x, y: mid.y };
      }
      prev = pt;
    }
  }
  return best;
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
  const nodeById = graph?._nodeById || new Map(nodes.map(n => [n.id, n]));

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
    const portPad = portRadius + 18;
    let bestPort = null;
    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      if (excludeNodeId != null && n.id === excludeNodeId) continue;
      const r = nodeScreenRect(n, cam);
      if (sx < r.x - portPad || sx > r.x + r.w + portPad || sy < r.y - portPad || sy > r.y + r.h + portPad) continue;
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

  // 3. Module Center Body Swap/Replace Zone (strictly excludes edge bands so failed edge docks never fall through to destructive Swap!)
  const dragIsBoundary = dragNodeType === "in" || dragNodeType === "out" || dragNodeType === "container";
  if (hasPointer && !dragIsBoundary) {
    for (let i = nodes.length - 1; i >= 0; i--) {
      const n = nodes[i];
      if (excludeNodeId != null && n.id === excludeNodeId) continue;
      if (n.node_type === "in" || n.node_type === "out" || n.node_type === "container") continue;
      const r = nodeScreenRect(n, cam);
      const bodyInset = Math.min(edgeBand, Math.max(0, r.w * 0.25));
      if (sx > r.x + bodyInset && sx < r.x + r.w - bodyInset && sy >= r.y && sy <= r.y + r.h) {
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

