// Grid, camera, card/port metrics, Bezier curves, hit-testing, spotlight, and minimap geometry.
import { GRID_UNIT, CARD_HEADER_H, CARD_FOOTER_H, clamp } from "./tokens.js";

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

export function nodeGridUnits(node) {
  return {
    gw: Math.max(14, node?.gw || 16),
    gh: Math.max(8, node?.gh || 8),
  };
}

export function nodeWorldRect(node) {
  const { gw, gh } = nodeGridUnits(node);
  return {
    x: node.gx * GRID_UNIT,
    y: node.gy * GRID_UNIT,
    w: gw * GRID_UNIT,
    h: gh * GRID_UNIT,
  };
}

export function resizeGripSize(zoom) {
  return Math.max(12, Math.round(18 * (zoom || 1)));
}

export function cardBodyHeight(rh, cam) {
  const { borderW, headerH, footerH } = cardPortMetrics(cam);
  return Math.max(12, Math.round(rh - 2 * borderW - headerH - footerH));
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
 * Exact screen-space center of a port jack under Bitwig uniform 2D vector scaling.
 * Matches `nodecard.js` absolute port rails 1:1 at every zoom (15%–300%) with 0.0px drift!
 */
export function portScreenPos(node, portId, side, cam) {
  const rect = nodeScreenRect(node, cam);
  const rx = Math.round(rect.x);
  const ry = Math.round(rect.y);
  const rw = Math.max(18, Math.round(rect.w));
  const rh = Math.max(12, Math.round(rect.h));
  const { borderW, padOuter, dotSize, headerH } = cardPortMetrics(cam);
  const list = staticPortsForNode(node, side);
  let idx = list.findIndex(p => p.id === portId);
  if (idx < 0) idx = 0;
  const bodyTop = ry + borderW + headerH;
  const bodyH = cardBodyHeight(rh, cam);
  const y = bodyTop + Math.round(portLocalY(idx, list.length, bodyH));
  const x = side === "in"
    ? rx + borderW + padOuter + dotSize / 2
    : rx + rw - borderW - padOuter - dotSize / 2;
  return { x, y };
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

export function distPointToSegment(px, py, ax, ay, bx, by) {
  const dx = bx - ax;
  const dy = by - ay;
  const lenSq = dx * dx + dy * dy;
  if (lenSq < 1e-6) return Math.hypot(px - ax, py - ay);
  const t = clamp(((px - ax) * dx + (py - ay) * dy) / lenSq, 0, 1);
  return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}


/**
 * Return all wire IDs crossed by a right-drag curved polyline knife trail `[{x,y}, ...]`.
 */
export function knifeTrailHitWires(graph, cam, trail) {
  if (!graph || !Array.isArray(graph.wires) || !Array.isArray(trail) || trail.length < 2) return [];
  let tMinX = Infinity, tMinY = Infinity, tMaxX = -Infinity, tMaxY = -Infinity;
  for (let ti = 0; ti < trail.length; ti++) {
    const p = trail[ti];
    if (p.x < tMinX) tMinX = p.x;
    if (p.y < tMinY) tMinY = p.y;
    if (p.x > tMaxX) tMaxX = p.x;
    if (p.y > tMaxY) tMaxY = p.y;
  }
  const nodeById = graph._nodeById || new Map((graph.nodes || []).map(n => [n.id, n]));
  const hits = [];
  for (let wi = 0; wi < graph.wires.length; wi++) {
    const w = graph.wires[wi];
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    let cut = false;
    if (isFlushDocked(fn, tn, p0, p1, cam.zoom)) {
      if (Math.max(p0.x, p1.x) < tMinX || Math.min(p0.x, p1.x) > tMaxX || Math.max(p0.y, p1.y) < tMinY || Math.min(p0.y, p1.y) > tMaxY) {
        continue;
      }
      for (let ti = 1; ti < trail.length; ti++) {
        const ta = trail[ti - 1];
        const tb = trail[ti];
        if (segmentsIntersect(ta.x, ta.y, tb.x, tb.y, p0.x, p0.y, p1.x, p1.y)) {
          cut = true;
          break;
        }
      }
    } else {
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
      if (
        Math.max(p0.x, p1.x, c1x, c2x) < tMinX ||
        Math.min(p0.x, p1.x, c1x, c2x) > tMaxX ||
        Math.max(p0.y, p1.y, c1y, c2y) < tMinY ||
        Math.min(p0.y, p1.y, c1y, c2y) > tMaxY
      ) {
        continue;
      }
      let prev = p0;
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
    }
    if (cut) hits.push(w.id);
  }
  return hits;
}

function orient2d(ax, ay, bx, by, cx, cy) {
  return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
}

function onSegment(ax, ay, bx, by, px, py) {
  const eps = 1e-6;
  return (
    px >= Math.min(ax, bx) - eps &&
    px <= Math.max(ax, bx) + eps &&
    py >= Math.min(ay, by) - eps &&
    py <= Math.max(ay, by) + eps
  );
}

export function segmentsIntersect(ax, ay, bx, by, cx, cy, dx, dy) {
  if (
    Math.max(ax, bx) < Math.min(cx, dx) - 1e-6 ||
    Math.max(cx, dx) < Math.min(ax, bx) - 1e-6 ||
    Math.max(ay, by) < Math.min(cy, dy) - 1e-6 ||
    Math.max(cy, dy) < Math.min(ay, by) - 1e-6
  ) {
    return false;
  }
  const o1 = orient2d(ax, ay, bx, by, cx, cy);
  const o2 = orient2d(ax, ay, bx, by, dx, dy);
  const o3 = orient2d(cx, cy, dx, dy, ax, ay);
  const o4 = orient2d(cx, cy, dx, dy, bx, by);
  const eps = 1e-6;
  if (((o1 > eps && o2 < -eps) || (o1 < -eps && o2 > eps)) && ((o3 > eps && o4 < -eps) || (o3 < -eps && o4 > eps))) {
    return true;
  }
  if (Math.abs(o1) <= eps && onSegment(ax, ay, bx, by, cx, cy)) return true;
  if (Math.abs(o2) <= eps && onSegment(ax, ay, bx, by, dx, dy)) return true;
  if (Math.abs(o3) <= eps && onSegment(cx, cy, dx, dy, ax, ay)) return true;
  if (Math.abs(o4) <= eps && onSegment(cx, cy, dx, dy, bx, by)) return true;
  return false;
}


export function hitTestWire(graph, cam, px, py, maxDist = 11) {
  if (!graph || !Array.isArray(graph.wires)) return null;
  const nodeById = graph._nodeById || new Map((graph.nodes || []).map(n => [n.id, n]));
  let best = null;
  let bestDist = Infinity;
  for (let wi = 0; wi < graph.wires.length; wi++) {
    const w = graph.wires[wi];
    const fn = nodeById.get(w.from_node);
    const tn = nodeById.get(w.to_node);
    if (!fn || !tn) continue;
    const p0 = portScreenPos(fn, w.from_port, "out", cam);
    const p1 = portScreenPos(tn, w.to_port, "in", cam);
    if (isFlushDocked(fn, tn, p0, p1, cam.zoom)) {
      const flushTol = Math.max(12, maxDist + 2);
      const minX = Math.min(p0.x, p1.x) - flushTol;
      const maxX = Math.max(p0.x, p1.x) + flushTol;
      const minY = Math.min(p0.y, p1.y) - flushTol;
      const maxY = Math.max(p0.y, p1.y) + flushTol;
      if (px < minX || px > maxX || py < minY || py > maxY) continue;
      const d = distPointToSegment(px, py, p0.x, p0.y, p1.x, p1.y);
      if (d <= flushTol && d < bestDist) {
        bestDist = d;
        best = w;
      }
      continue;
    }
    const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
    const minX = Math.min(p0.x, p1.x, c1x, c2x) - maxDist;
    const maxX = Math.max(p0.x, p1.x, c1x, c2x) + maxDist;
    const minY = Math.min(p0.y, p1.y, c1y, c2y) - maxDist;
    const maxY = Math.max(p0.y, p1.y, c1y, c2y) + maxDist;
    if (px < minX || px > maxX || py < minY || py > maxY) continue;
    let prev = p0;
    for (let s = 1; s <= 18; s++) {
      const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 18);
      const d = distPointToSegment(px, py, prev.x, prev.y, pt.x, pt.y);
      if (d <= maxDist && d < bestDist) {
        bestDist = d;
        best = w;
      }
      prev = pt;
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

  // 2. Ports (top priority over card body!) with fast screen-space AABB pre-rejection
  const portR = Math.max(10, Math.min(16, 13 * Math.max(0.75, cam.zoom)));
  const portPad = portR + 18;
  let bestPort = null;
  let bestPortD = portR;
  for (let i = graph.nodes.length - 1; i >= 0; i--) {
    const n = graph.nodes[i];
    const r = nodeScreenRect(n, cam);
    if (sx < r.x - portPad || sx > r.x + r.w + portPad || sy < r.y - portPad || sy > r.y + r.h + portPad) {
      continue;
    }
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

  // 3. Resizable card corner handle (matches nodecard.js `resizeGripSize(z)` 1:1!) + 4. Card body
  const gripSz = resizeGripSize(cam.zoom);
  for (let i = graph.nodes.length - 1; i >= 0; i--) {
    const n = graph.nodes[i];
    const r = nodeScreenRect(n, cam);
    if (sx >= r.x && sx <= r.x + r.w && sy >= r.y && sy <= r.y + r.h) {
      if (n.resizable && sx >= r.x + r.w - gripSz && sy >= r.y + r.h - gripSz) {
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
    let touched = false;
    if (isFlushDocked(fn, tn, p0, p1, cam.zoom)) {
      touched = segmentIntersectsRect(p0.x, p0.y, p1.x, p1.y, x0, y0, x1, y1);
    } else {
      const { c1x, c1y, c2x, c2y } = wireControlPoints(p0, p1, cam.zoom);
      let prev = p0;
      for (let s = 1; s <= 20; s++) {
        const pt = bezierPointAndTangent(p0.x, p0.y, c1x, c1y, c2x, c2y, p1.x, p1.y, s / 20);
        if (segmentIntersectsRect(prev.x, prev.y, pt.x, pt.y, x0, y0, x1, y1)) {
          touched = true;
          break;
        }
        prev = pt;
      }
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
  // Exact Liang-Barsky parametric clipping against [x0, x1] x [y0, y1]
  const dx = bx - ax;
  const dy = by - ay;
  let t0 = 0;
  let t1 = 1;
  const clip = (p, q) => {
    if (Math.abs(p) < 1e-9) return q >= 0;
    const r = q / p;
    if (p < 0) {
      if (r > t1) return false;
      if (r > t0) t0 = r;
    } else {
      if (r < t0) return false;
      if (r < t1) t1 = r;
    }
    return true;
  };
  return (
    clip(-dx, ax - x0) &&
    clip(dx, x1 - ax) &&
    clip(-dy, ay - y0) &&
    clip(dy, y1 - ay)
  );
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

