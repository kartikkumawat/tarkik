(() => {
  'use strict';

  const SNAPSHOT = typeof window !== 'undefined' ? (window.__TARKIK_SNAPSHOT__ || null) : null;

  const state = {
    overview: null,
    workflow: null,
    schemas: null,
    selectedNodeId: null,
    selectedDetail: null,
    activeView: 'workflow',
    activeDrawerTab: 'overview',
    scope: 'file',
    rootFile: null,
    rootSymbolId: null,
    depth: 4,
    includeDb: true,
    includeUnresolved: false,
    highlightCritical: false,
    collapsedNodes: new Set(),
    hiddenSubtree: new Set(),
    // Camera transform
    scale: 1,
    tx: 48,
    ty: 56,
    isPanning: false,
    panStartX: 0,
    panStartY: 0,
    panMoved: false,
    panDownX: 0,
    panDownY: 0,
    layoutNodes: new Map(),
    layoutBounds: { width: 1200, height: 800 },
    // Wire tracing & edge indexing
    edgesByUid: new Map(),
    edgesByPair: new Map(),
    inAdj: new Map(),
    outAdj: new Map(),
    trace: null,
    traceMode: 'full', // 'full' | '1hop'
    inspectedEdgeUid: null,
    traceAnimRafId: null,
    traceDashOffset: 0,
    canvasHoverRafPending: false,
    lastCanvasPointer: null,
  };

  const CARD_W = 272;
  const CARD_H = 128;
  const COL_GAP = 108;
  const ROW_GAP = 28;

  // VIEWPORT BUFFER: render nodes that are within this many px of the viewport
  const VIRT_BUFFER_PX = 300;

  // Cached viewport dimensions avoiding forced layout reflow during pan/zoom
  let cachedVpRect = { width: 1200, height: 800, left: 0, top: 0 };
  function updateCachedVpRect() {
    const vp = $('viewport');
    if (vp) {
      const rect = vp.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        cachedVpRect = { width: rect.width, height: rect.height, left: rect.left, top: rect.top };
      }
    }
  }

  // ─── Canvas2D + Worker CSR Spatial Grid Engine ──────────────────────────────
  const IS_LE = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1;
  const TEXT_DECODER = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
  const MAX_LABEL_CACHE = 2000;
  const KIND_NAMES = ['function', 'method', 'entrypoint', 'module_entry', 'database', 'validator', 'external'];
  const CONF_NAMES = ['Confirmed', 'Inferred', 'Unresolved'];

  const canvasGraph = {
    active: false,
    rev: 0,
    flags: 0,
    nodeCount: 0,
    edgeCount: 0,
    buf: null,
    symbolId: null,
    x: null,
    y: null,
    layer: null,
    labelOff: null,
    labelLen: null,
    edgeSrc: null,
    edgeDst: null,
    kind: null,
    confidence: null,
    edgeMeta: null,
    stringPool: null,
    // Worker-built 2-array CSR spatial hash grid
    minX: 0,
    minY: 0,
    cellSize: 256,
    gridCols: 1,
    gridRows: 1,
    cellOffsets: null,
    cellNodes: null,
    seenStamp: new Uint32Array(0),
    stampGen: 1,
    labelCache: new Map(),
    selectedIndex: -1,
    hoveredIndex: -1,
    hoveredEdgeIdx: -1,
    rafId: null,
  };

  function prefersReducedMotion() {
    return typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  }

  function pairKey(src, dst) {
    return `${src}\0${dst}`;
  }

  // ─── Edge Indexing (stable _uid = idx, edgesByUid, edgesByPair, inAdj, outAdj) ─
  function buildEdgeIndex(edges) {
    const edgesByUid = new Map();
    const edgesByPair = new Map();
    const inAdj = new Map();
    const outAdj = new Map();
    const list = edges || [];
    for (let idx = 0; idx < list.length; idx++) {
      const e = list[idx];
      e._uid = idx;
      edgesByUid.set(idx, e);
      const pk = pairKey(e.source, e.target);
      if (!edgesByPair.has(pk)) edgesByPair.set(pk, []);
      edgesByPair.get(pk).push(e);
      if (!outAdj.has(e.source)) outAdj.set(e.source, []);
      outAdj.get(e.source).push(e);
      if (!inAdj.has(e.target)) inAdj.set(e.target, []);
      inAdj.get(e.target).push(e);
    }
    return { edgesByUid, edgesByPair, inAdj, outAdj };
  }

  function indexWorkflowEdges(wf) {
    if (!wf || !Array.isArray(wf.edges)) {
      state.edgesByUid = new Map();
      state.edgesByPair = new Map();
      state.inAdj = new Map();
      state.outAdj = new Map();
      return;
    }
    const idx = buildEdgeIndex(wf.edges);
    state.edgesByUid = idx.edgesByUid;
    state.edgesByPair = idx.edgesByPair;
    state.inAdj = idx.inAdj;
    state.outAdj = idx.outAdj;
  }

  // ─── Pure Connected Trace BFS (1-Hop / Full Chain, cycle & self-loop safe) ───
  function computeConnectedTrace(spec) {
    if (!spec) return null;
    const mode = spec.mode === '1hop' ? '1hop' : 'full';
    const inAdj = spec.inAdj || state.inAdj;
    const outAdj = spec.outAdj || state.outAdj;
    const edgesByUid = spec.edgesByUid || state.edgesByUid;

    const endpointNodeIds = new Set();
    const upstreamNodeIds = new Set();
    const downstreamNodeIds = new Set();
    const selectedEdgeUids = new Set();
    const upstreamEdgeUids = new Set();
    const downstreamEdgeUids = new Set();

    const visitedUpstream = new Set();
    const visitedDownstream = new Set();
    const upQueue = [];
    const downQueue = [];

    const hasEdgeUid = spec.edgeUid !== undefined && spec.edgeUid !== null;
    const kind = spec.type || (hasEdgeUid ? 'edge' : 'node');

    if (kind === 'edge') {
      const clicked = edgesByUid ? edgesByUid.get(spec.edgeUid) : null;
      if (!clicked) return null;
      selectedEdgeUids.add(clicked._uid);
      endpointNodeIds.add(clicked.source);
      endpointNodeIds.add(clicked.target);
      // Upstream BFS starts ONLY from source A; downstream BFS starts ONLY from target B.
      visitedUpstream.add(clicked.source);
      upQueue.push({ id: clicked.source, depth: 0 });
      visitedDownstream.add(clicked.target);
      downQueue.push({ id: clicked.target, depth: 0 });
    } else {
      const nid = spec.nodeId;
      if (nid === undefined || nid === null) return null;
      endpointNodeIds.add(nid);
      visitedUpstream.add(nid);
      upQueue.push({ id: nid, depth: 0 });
      visitedDownstream.add(nid);
      downQueue.push({ id: nid, depth: 0 });
    }

    const maxDepth = mode === '1hop' ? 1 : Infinity;

    while (upQueue.length > 0) {
      const { id, depth } = upQueue.shift();
      if (depth >= maxDepth) continue;
      const incoming = inAdj ? (inAdj.get(id) || []) : [];
      for (let i = 0; i < incoming.length; i++) {
        const e = incoming[i];
        if (!selectedEdgeUids.has(e._uid)) {
          upstreamEdgeUids.add(e._uid);
        }
        if (!visitedUpstream.has(e.source)) {
          visitedUpstream.add(e.source);
          upstreamNodeIds.add(e.source);
          upQueue.push({ id: e.source, depth: depth + 1 });
        }
      }
    }

    while (downQueue.length > 0) {
      const { id, depth } = downQueue.shift();
      if (depth >= maxDepth) continue;
      const outgoing = outAdj ? (outAdj.get(id) || []) : [];
      for (let i = 0; i < outgoing.length; i++) {
        const e = outgoing[i];
        if (!selectedEdgeUids.has(e._uid)) {
          downstreamEdgeUids.add(e._uid);
        }
        if (!visitedDownstream.has(e.target)) {
          visitedDownstream.add(e.target);
          downstreamNodeIds.add(e.target);
          downQueue.push({ id: e.target, depth: depth + 1 });
        }
      }
    }

    // Node priority: endpoint > downstream > upstream
    const nodeRole = new Map();
    for (const id of upstreamNodeIds) nodeRole.set(id, 'upstream');
    for (const id of downstreamNodeIds) nodeRole.set(id, 'downstream');
    for (const id of endpointNodeIds) nodeRole.set(id, 'endpoint');

    // Edge priority: trace-selected > trace-downstream > trace-upstream
    const edgeRole = new Map();
    for (const uid of upstreamEdgeUids) edgeRole.set(uid, 'trace-upstream');
    for (const uid of downstreamEdgeUids) edgeRole.set(uid, 'trace-downstream');
    for (const uid of selectedEdgeUids) edgeRole.set(uid, 'trace-selected');

    const activeNodeIds = new Set(nodeRole.keys());
    const activeEdgeUids = new Set(edgeRole.keys());

    // Trace Pill counts exclude clicked endpoints so isolated edge shows "0 upstream · 0 downstream"
    let upstreamCount = 0;
    for (const id of visitedUpstream) {
      if (!endpointNodeIds.has(id)) upstreamCount++;
    }
    let downstreamCount = 0;
    for (const id of visitedDownstream) {
      if (!endpointNodeIds.has(id)) downstreamCount++;
    }

    return {
      type: kind,
      mode,
      edgeUid: kind === 'edge' ? spec.edgeUid : null,
      nodeId: kind === 'node' ? spec.nodeId : null,
      endpointNodeIds,
      upstreamNodeIds,
      downstreamNodeIds,
      activeNodeIds,
      nodeRole,
      selectedEdgeUids,
      upstreamEdgeUids,
      downstreamEdgeUids,
      activeEdgeUids,
      edgeRole,
      upstreamCount,
      downstreamCount,
    };
  }

  // ─── Shared Cubic Bezier Geometry (SVG, Canvas2D & Hit-Test) ────────────────
  function computeEdgeBezier(edge, sPos, tPos, pairCount = 1, pairIdx = 0) {
    const sh = (sPos && sPos.h) || CARD_H;
    const th = (tPos && tPos.h) || CARD_H;
    const x1 = sPos.x + CARD_W;
    const y1 = sPos.y + sh * 0.5;
    const x2 = tPos.x;
    const y2 = tPos.y + th * 0.5;

    const count = pairCount > 0 ? pairCount : 1;
    const idx = pairIdx >= 0 ? pairIdx : 0;
    const offset = count > 1 ? (idx - (count - 1) / 2) * 26 : 0;
    const isBackward = Boolean(edge && edge.is_cycle) || x2 <= x1;

    let cp1x, cp1y, cp2x, cp2y, lx, ly;
    if (isBackward) {
      const minTop = Math.min(sPos.y, tPos.y);
      const loopY = minTop - 56 - (count > 1 ? idx * 24 : 0);
      const pullX = Math.max(70, Math.abs(x1 - x2) * 0.35 + 48);
      cp1x = x1 + pullX;
      cp1y = loopY;
      cp2x = x2 - pullX;
      cp2y = loopY;
      lx = 0.125 * x1 + 0.375 * cp1x + 0.375 * cp2x + 0.125 * x2;
      ly = 0.125 * y1 + 0.375 * cp1y + 0.375 * cp2y + 0.125 * y2 - 4;
    } else {
      const dx = Math.max(48, (x2 - x1) * 0.5);
      cp1x = x1 + dx;
      cp1y = y1 + offset;
      cp2x = x2 - dx;
      cp2y = y2 + offset;
      lx = (x1 + x2) * 0.5;
      ly = 0.125 * y1 + 0.375 * cp1y + 0.375 * cp2y + 0.125 * y2 - 6;
    }

    return {
      x1,
      y1,
      cp1x,
      cp1y,
      cp2x,
      cp2y,
      x2,
      y2,
      lx,
      ly,
      isBackward,
      d: `M ${x1} ${y1} C ${cp1x} ${cp1y}, ${cp2x} ${cp2y}, ${x2} ${y2}`,
    };
  }

  function pointToSegmentDist(px, py, ax, ay, bx, by) {
    const abx = bx - ax;
    const aby = by - ay;
    const lenSq = abx * abx + aby * aby;
    if (lenSq === 0) return Math.hypot(px - ax, py - ay);
    let t = ((px - ax) * abx + (py - ay) * aby) / lenSq;
    if (t < 0) t = 0;
    else if (t > 1) t = 1;
    const projX = ax + t * abx;
    const projY = ay + t * aby;
    return Math.hypot(px - projX, py - projY);
  }

  function bezierPointDist(px, py, bz, steps = 20) {
    let minD = Infinity;
    let prevX = bz.x1;
    let prevY = bz.y1;
    for (let i = 1; i <= steps; i++) {
      const t = i / steps;
      const mt = 1 - t;
      const mt2 = mt * mt;
      const t2 = t * t;
      const x = mt2 * mt * bz.x1 + 3 * mt2 * t * bz.cp1x + 3 * mt * t2 * bz.cp2x + t2 * t * bz.x2;
      const y = mt2 * mt * bz.y1 + 3 * mt2 * t * bz.cp1y + 3 * mt * t2 * bz.cp2y + t2 * t * bz.y2;
      const d = pointToSegmentDist(px, py, prevX, prevY, x, y);
      if (d < minD) minD = d;
      prevX = x;
      prevY = y;
    }
    return minD;
  }

  function hitTestCanvasEdge(wx, wy, opts) {
    const scale = (opts && opts.scale) || state.scale || 1;
    const worldTolerance = Math.min(24, Math.max(4, 8 / scale));
    const activeSet = (opts && opts.activeEdgeUids) || (state.trace ? state.trace.activeEdgeUids : null);

    let bestUid = -1;
    let bestDist = Infinity;
    let bestIsActive = false;

    if (opts && opts.edges && opts.layoutNodes) {
      let pairGroups = opts.edgesByPair;
      if (!pairGroups) {
        pairGroups = new Map();
        for (let i = 0; i < opts.edges.length; i++) {
          const e = opts.edges[i];
          const pk = pairKey(e.source, e.target);
          if (!pairGroups.has(pk)) pairGroups.set(pk, []);
          pairGroups.get(pk).push(e);
        }
      }
      for (let i = 0; i < opts.edges.length; i++) {
        const edge = opts.edges[i];
        const uid = edge._uid !== undefined ? edge._uid : i;
        const sPos = opts.layoutNodes.get(edge.source);
        const tPos = opts.layoutNodes.get(edge.target);
        if (!sPos || !tPos) continue;
        const group = pairGroups.get(pairKey(edge.source, edge.target)) || [edge];
        const pairIdx = Math.max(0, group.indexOf(edge));
        const bz = computeEdgeBezier(edge, sPos, tPos, group.length, pairIdx);
        const minX = Math.min(bz.x1, bz.cp1x, bz.cp2x, bz.x2) - worldTolerance;
        const maxX = Math.max(bz.x1, bz.cp1x, bz.cp2x, bz.x2) + worldTolerance;
        const minY = Math.min(bz.y1, bz.cp1y, bz.cp2y, bz.y2) - worldTolerance;
        const maxY = Math.max(bz.y1, bz.cp1y, bz.cp2y, bz.y2) + worldTolerance;
        if (wx < minX || wx > maxX || wy < minY || wy > maxY) continue;

        const dist = bezierPointDist(wx, wy, bz, 20);
        if (dist > worldTolerance) continue;
        const isActive = Boolean(activeSet && activeSet.has(uid));
        if (
          dist < bestDist - 0.5 ||
          (Math.abs(dist - bestDist) <= 0.5 && isActive && !bestIsActive) ||
          (Math.abs(dist - bestDist) <= 0.5 && isActive === bestIsActive && dist < bestDist)
        ) {
          bestDist = dist;
          bestUid = uid;
          bestIsActive = isActive;
        }
      }
      return bestUid;
    }

    if (!canvasGraph.active || canvasGraph.edgeCount === 0) return -1;
    const xArr = canvasGraph.x;
    const yArr = canvasGraph.y;
    const edgeSrc = canvasGraph.edgeSrc;
    const edgeDst = canvasGraph.edgeDst;
    const edgeMeta = canvasGraph.edgeMeta;

    for (let e = 0; e < canvasGraph.edgeCount; e++) {
      const s = edgeSrc[e];
      const d = edgeDst[e];
      const sPos = { x: xArr[s], y: yArr[s], h: CARD_H };
      const tPos = { x: xArr[d], y: yArr[d], h: CARD_H };
      const isCycle = (edgeMeta[e] & 0x40) !== 0;
      const bz = computeEdgeBezier({ is_cycle: isCycle }, sPos, tPos, 1, 0);
      const minX = Math.min(bz.x1, bz.cp1x, bz.cp2x, bz.x2) - worldTolerance;
      const maxX = Math.max(bz.x1, bz.cp1x, bz.cp2x, bz.x2) + worldTolerance;
      const minY = Math.min(bz.y1, bz.cp1y, bz.cp2y, bz.y2) - worldTolerance;
      const maxY = Math.max(bz.y1, bz.cp1y, bz.cp2y, bz.y2) + worldTolerance;
      if (wx < minX || wx > maxX || wy < minY || wy > maxY) continue;

      const dist = bezierPointDist(wx, wy, bz, 20);
      if (dist > worldTolerance) continue;
      const isActive = Boolean(activeSet && activeSet.has(e));
      if (
        dist < bestDist - 0.5 ||
        (Math.abs(dist - bestDist) <= 0.5 && isActive && !bestIsActive) ||
        (Math.abs(dist - bestDist) <= 0.5 && isActive === bestIsActive && dist < bestDist)
      ) {
        bestDist = dist;
        bestUid = e;
        bestIsActive = isActive;
      }
    }
    return bestUid;
  }

  let workflowAbortController = null;
  let workerRequestSeq = 0;
  let pendingFitCamera = false;
  let graphWorker = null;

  if (!SNAPSHOT && typeof Worker !== 'undefined') {
    try {
      graphWorker = new Worker('/worker.js');
      graphWorker.onmessage = (ev) => {
        const msg = ev.data;
        if (!msg) return;
        if (msg.type === 'decoded') {
          if (msg.requestId !== workerRequestSeq) return;
          applyDecodedBinaryGraph(msg);
        } else if (msg.type === 'error') {
          console.warn('Worker decode error:', msg.error);
        }
      };
    } catch (e) {
      console.warn('Could not start graph worker, falling back to DOM renderer:', e);
      graphWorker = null;
    }
  }

  function getLazyLabel(idx) {
    const cached = canvasGraph.labelCache.get(idx);
    if (cached !== undefined) return cached;
    if (!canvasGraph.stringPool || !TEXT_DECODER) return '';
    const off = canvasGraph.labelOff[idx];
    const len = canvasGraph.labelLen[idx];
    const label = len > 0
      ? TEXT_DECODER.decode(canvasGraph.stringPool.subarray(off, off + len))
      : '';
    if (canvasGraph.labelCache.size >= MAX_LABEL_CACHE) {
      const oldestKey = canvasGraph.labelCache.keys().next().value;
      if (oldestKey !== undefined) canvasGraph.labelCache.delete(oldestKey);
    }
    canvasGraph.labelCache.set(idx, label);
    return label;
  }

  function applyDecodedBinaryGraph(msg) {
    const { buf, nodeCount, edgeCount, stringPoolLen } = msg;
    let off = 32;
    const symbolId = new BigUint64Array(buf, off, nodeCount); off += nodeCount * 8;
    const x = new Float32Array(buf, off, nodeCount); off += nodeCount * 4;
    const y = new Float32Array(buf, off, nodeCount); off += nodeCount * 4;
    const layer = new Uint32Array(buf, off, nodeCount); off += nodeCount * 4;
    const labelOff = new Uint32Array(buf, off, nodeCount); off += nodeCount * 4;
    const labelLen = new Uint32Array(buf, off, nodeCount); off += nodeCount * 4;
    const edgeSrc = new Uint32Array(buf, off, edgeCount); off += edgeCount * 4;
    const edgeDst = new Uint32Array(buf, off, edgeCount); off += edgeCount * 4;
    const kind = new Uint8Array(buf, off, nodeCount); off += nodeCount;
    const confidence = new Uint8Array(buf, off, nodeCount); off += nodeCount;
    const edgeMeta = new Uint8Array(buf, off, edgeCount); off += edgeCount;
    const stringPool = new Uint8Array(buf, off, stringPoolLen);

    canvasGraph.active = true;
    canvasGraph.rev = msg.rev;
    canvasGraph.flags = msg.flags;
    canvasGraph.nodeCount = nodeCount;
    canvasGraph.edgeCount = edgeCount;
    canvasGraph.buf = buf;
    canvasGraph.symbolId = symbolId;
    canvasGraph.x = x;
    canvasGraph.y = y;
    canvasGraph.layer = layer;
    canvasGraph.labelOff = labelOff;
    canvasGraph.labelLen = labelLen;
    canvasGraph.edgeSrc = edgeSrc;
    canvasGraph.edgeDst = edgeDst;
    canvasGraph.kind = kind;
    canvasGraph.confidence = confidence;
    canvasGraph.edgeMeta = edgeMeta;
    canvasGraph.stringPool = stringPool;
    canvasGraph.minX = msg.minX;
    canvasGraph.minY = msg.minY;
    canvasGraph.cellSize = msg.cellSize;
    canvasGraph.gridCols = msg.gridCols;
    canvasGraph.gridRows = msg.gridRows;
    canvasGraph.cellOffsets = msg.cellOffsets;
    canvasGraph.cellNodes = msg.cellNodes;
    if (canvasGraph.seenStamp.length < nodeCount) {
      canvasGraph.seenStamp = new Uint32Array(nodeCount);
      canvasGraph.stampGen = 1;
    }
    canvasGraph.labelCache.clear();
    canvasGraph.hoveredIndex = -1;
    canvasGraph.hoveredEdgeIdx = -1;

    // Build edge index for Canvas2D wire tracing parity
    const binEdges = [];
    for (let e = 0; e < edgeCount; e++) {
      const meta = edgeMeta[e];
      binEdges.push({
        _uid: e,
        source: String(edgeSrc[e]),
        target: String(edgeDst[e]),
        is_cycle: (meta & 0x40) !== 0,
        is_critical_path: (meta & 0x80) !== 0,
        kind_code: meta & 0x0f,
        conf_code: (meta >> 4) & 0x03,
      });
    }
    const idx = buildEdgeIndex(binEdges);
    state.edgesByUid = idx.edgesByUid;
    state.edgesByPair = idx.edgesByPair;
    state.inAdj = idx.inAdj;
    state.outAdj = idx.outAdj;
    clearTrace(true);

    // Switch viewport to Canvas2D mode
    const stage = $('stage');
    const canvas = $('graphCanvas');
    if (stage) stage.style.display = 'none';
    if (canvas) canvas.style.display = 'block';
    const banner = $('graphBanner');
    if (banner) banner.classList.add('hidden');

    state.layoutBounds = msg.bounds || { width: 1200, height: 800 };
    updateCachedVpRect();
    renderMinimap();

    if (pendingFitCamera) {
      pendingFitCamera = false;
      fitToViewport();
    } else {
      scheduleCanvasRender();
    }
  }

  function hitTestCanvas(clientX, clientY) {
    if (!canvasGraph.active || !canvasGraph.cellOffsets || canvasGraph.nodeCount === 0) return -1;
    const wx = (clientX - cachedVpRect.left - state.tx) / state.scale;
    const wy = (clientY - cachedVpRect.top - state.ty) / state.scale;
    const cx = Math.floor((wx - canvasGraph.minX) / canvasGraph.cellSize);
    const cy = Math.floor((wy - canvasGraph.minY) / canvasGraph.cellSize);
    if (cx < 0 || cx >= canvasGraph.gridCols || cy < 0 || cy >= canvasGraph.gridRows) return -1;

    const cellIdx = cy * canvasGraph.gridCols + cx;
    const start = canvasGraph.cellOffsets[cellIdx];
    const end = canvasGraph.cellOffsets[cellIdx + 1];
    const xArr = canvasGraph.x;
    const yArr = canvasGraph.y;
    const cellNodes = canvasGraph.cellNodes;

    for (let k = end - 1; k >= start; k--) {
      const idx = cellNodes[k];
      const nx = xArr[idx];
      const ny = yArr[idx];
      if (wx >= nx && wx <= nx + CARD_W && wy >= ny && wy <= ny + CARD_H) {
        return idx;
      }
    }
    return -1;
  }

  function scheduleCanvasRender() {
    if (!canvasGraph.active || canvasGraph.rafId) return;
    canvasGraph.rafId = requestAnimationFrame(() => {
      canvasGraph.rafId = null;
      renderCanvasFrame();
    });
  }

  function stopTraceAnimLoop() {
    if (state.traceAnimRafId) {
      cancelAnimationFrame(state.traceAnimRafId);
      state.traceAnimRafId = null;
    }
  }

  function startTraceAnimLoop() {
    if (state.traceAnimRafId || !canvasGraph.active || !state.trace || prefersReducedMotion()) return;
    const tick = () => {
      if (!canvasGraph.active || !state.trace || prefersReducedMotion()) {
        state.traceAnimRafId = null;
        return;
      }
      state.traceDashOffset = (state.traceDashOffset + 0.6) % 28;
      renderCanvasFrame();
      state.traceAnimRafId = requestAnimationFrame(tick);
    };
    state.traceAnimRafId = requestAnimationFrame(tick);
  }

  function traceRoleColor(role) {
    if (role === 'trace-selected' || role === 'endpoint') return '#38bdf8';
    if (role === 'trace-downstream' || role === 'downstream') return '#34d399';
    if (role === 'trace-upstream' || role === 'upstream') return '#f59e0b';
    return '#38bdf8';
  }

  function renderCanvasFrame() {
    const canvas = $('graphCanvas');
    if (!canvas || !canvasGraph.active) return;
    const vpW = cachedVpRect.width || 1200;
    const vpH = cachedVpRect.height || 800;
    const dpr = window.devicePixelRatio || 1;
    const targetW = Math.max(1, Math.round(vpW * dpr));
    const targetH = Math.max(1, Math.round(vpH * dpr));
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }

    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, vpW, vpH);

    ctx.save();
    ctx.translate(state.tx, state.ty);
    ctx.scale(state.scale, state.scale);

    const pad = 64;
    const wx0 = (-state.tx - pad) / state.scale;
    const wy0 = (-state.ty - pad) / state.scale;
    const wx1 = (vpW - state.tx + pad) / state.scale;
    const wy1 = (vpH - state.ty + pad) / state.scale;

    const xArr = canvasGraph.x;
    const yArr = canvasGraph.y;
    const kindArr = canvasGraph.kind;
    const edgeSrc = canvasGraph.edgeSrc;
    const edgeDst = canvasGraph.edgeDst;
    const edgeMeta = canvasGraph.edgeMeta;
    const trace = state.trace;

    // 1. Edges: 1 Path2D per visual style with viewport AABB culling (using shared computeEdgeBezier)
    const confirmedEdgePath = new Path2D();
    const inferredEdgePath = new Path2D();
    const dbEdgePath = new Path2D();
    const highlightEdgePath = new Path2D();
    const activeTraceEdges = [];
    let hasConfirmedE = false;
    let hasInferredE = false;
    let hasDbE = false;
    let hasHighlightE = false;

    const selIdx = canvasGraph.selectedIndex;
    for (let e = 0; e < canvasGraph.edgeCount; e++) {
      const s = edgeSrc[e];
      const d = edgeDst[e];
      const sx = xArr[s];
      const sy = yArr[s];
      const tx = xArr[d];
      const ty = yArr[d];

      const minEx = sx < tx ? sx : tx;
      const maxEx = (sx > tx ? sx : tx) + CARD_W;
      const minEy = (sy < ty ? sy : ty) - 72;
      const maxEy = (sy > ty ? sy : ty) + CARD_H + 40;
      if (maxEx < wx0 || minEx > wx1 || maxEy < wy0 || minEy > wy1) continue;

      const meta = edgeMeta[e];
      const eKind = meta & 0x0f;
      const eConf = (meta >> 4) & 0x03;
      const isCycle = (meta & 0x40) !== 0;
      const isCritical = (meta & 0x80) !== 0;

      const sPos = { x: sx, y: sy, h: CARD_H };
      const tPos = { x: tx, y: ty, h: CARD_H };
      const bz = computeEdgeBezier({ is_cycle: isCycle }, sPos, tPos, 1, 0);

      if (trace && trace.activeEdgeUids.has(e)) {
        activeTraceEdges.push({ bz, role: trace.edgeRole.get(e) || 'trace-selected' });
        continue;
      }

      let bucket;
      if ((selIdx >= 0 && (s === selIdx || d === selIdx)) || (state.highlightCritical && isCritical) || isCycle) {
        bucket = highlightEdgePath;
        hasHighlightE = true;
      } else if (eKind >= 1 && eKind <= 4) {
        bucket = dbEdgePath;
        hasDbE = true;
      } else if (eConf !== 0 || eKind === 5) {
        bucket = inferredEdgePath;
        hasInferredE = true;
      } else {
        bucket = confirmedEdgePath;
        hasConfirmedE = true;
      }

      bucket.moveTo(bz.x1, bz.y1);
      bucket.bezierCurveTo(bz.cp1x, bz.cp1y, bz.cp2x, bz.cp2y, bz.x2, bz.y2);
    }

    ctx.save();
    if (trace) ctx.globalAlpha = 0.16;
    ctx.lineCap = 'round';
    ctx.lineWidth = 1.6;
    if (hasConfirmedE) { ctx.strokeStyle = 'rgba(63, 185, 80, 0.7)'; ctx.stroke(confirmedEdgePath); }
    if (hasInferredE) { ctx.strokeStyle = 'rgba(210, 153, 34, 0.65)'; ctx.stroke(inferredEdgePath); }
    if (hasDbE) { ctx.strokeStyle = 'rgba(57, 197, 207, 0.72)'; ctx.stroke(dbEdgePath); }
    if (hasHighlightE) { ctx.lineWidth = 2.4; ctx.strokeStyle = '#f59e0b'; ctx.stroke(highlightEdgePath); }
    ctx.restore();

    // Render active trace edges on top with glow + animated flow
    if (activeTraceEdges.length > 0) {
      const reduced = prefersReducedMotion();
      for (let i = 0; i < activeTraceEdges.length; i++) {
        const { bz, role } = activeTraceEdges[i];
        const color = traceRoleColor(role);
        const p = new Path2D();
        p.moveTo(bz.x1, bz.y1);
        p.bezierCurveTo(bz.cp1x, bz.cp1y, bz.cp2x, bz.cp2y, bz.x2, bz.y2);

        ctx.save();
        ctx.lineCap = 'round';
        ctx.globalAlpha = 0.24;
        ctx.strokeStyle = color;
        ctx.lineWidth = 7;
        ctx.stroke(p);

        ctx.globalAlpha = 0.95;
        ctx.lineWidth = role === 'trace-selected' ? 3.2 : 2.4;
        ctx.stroke(p);

        if (!reduced) {
          ctx.globalAlpha = 0.85;
          ctx.strokeStyle = '#ffffff';
          ctx.lineWidth = 1.6;
          ctx.setLineDash([7, 7]);
          ctx.lineDashOffset = -state.traceDashOffset;
          ctx.stroke(p);
        }
        ctx.restore();
      }
    }

    // 2. Nodes: query worker-built CSR spatial grid & batch into 1 Path2D per visual style
    const defaultNodePath = new Path2D();
    const entryNodePath = new Path2D();
    const dbNodePath = new Path2D();
    const highlightNodePath = new Path2D();
    const dimmedNodePath = new Path2D();
    const traceNodePaths = { endpoint: new Path2D(), downstream: new Path2D(), upstream: new Path2D() };
    let hasDefaultN = false;
    let hasEntryN = false;
    let hasDbN = false;
    let hasHighlightN = false;
    let hasDimmedN = false;
    const hasTraceN = { endpoint: false, downstream: false, upstream: false };

    const visibleIndices = [];
    if (canvasGraph.cellOffsets && canvasGraph.nodeCount > 0) {
      let gen = ++canvasGraph.stampGen;
      if (gen === 0xffffffff) {
        canvasGraph.seenStamp.fill(0);
        gen = canvasGraph.stampGen = 1;
      }
      const cx0 = Math.max(0, Math.min(canvasGraph.gridCols - 1, Math.floor((wx0 - canvasGraph.minX) / canvasGraph.cellSize)));
      const cy0 = Math.max(0, Math.min(canvasGraph.gridRows - 1, Math.floor((wy0 - canvasGraph.minY) / canvasGraph.cellSize)));
      const cx1 = Math.max(0, Math.min(canvasGraph.gridCols - 1, Math.floor((wx1 - canvasGraph.minX) / canvasGraph.cellSize)));
      const cy1 = Math.max(0, Math.min(canvasGraph.gridRows - 1, Math.floor((wy1 - canvasGraph.minY) / canvasGraph.cellSize)));

      for (let cy = cy0; cy <= cy1; cy++) {
        const rowBase = cy * canvasGraph.gridCols;
        for (let cx = cx0; cx <= cx1; cx++) {
          const cellIdx = rowBase + cx;
          const start = canvasGraph.cellOffsets[cellIdx];
          const end = canvasGraph.cellOffsets[cellIdx + 1];
          for (let k = start; k < end; k++) {
            const idx = canvasGraph.cellNodes[k];
            if (canvasGraph.seenStamp[idx] === gen) continue;
            canvasGraph.seenStamp[idx] = gen;
            const nx = xArr[idx];
            const ny = yArr[idx];
            if (nx + CARD_W < wx0 || nx > wx1 || ny + CARD_H < wy0 || ny > wy1) continue;
            visibleIndices.push(idx);

            const kv = kindArr[idx];
            const baseKind = kv & 0x0f;
            const isCrit = (kv & 0x10) !== 0;
            const isEntry = (kv & 0x20) !== 0 || baseKind === 2 || baseKind === 3;

            if (trace) {
              const role = trace.nodeRole.get(String(idx));
              if (role && traceNodePaths[role]) {
                traceNodePaths[role].rect(nx, ny, CARD_W, CARD_H);
                hasTraceN[role] = true;
              } else {
                dimmedNodePath.rect(nx, ny, CARD_W, CARD_H);
                hasDimmedN = true;
              }
              continue;
            }

            let p;
            if (idx === selIdx || idx === canvasGraph.hoveredIndex || (state.highlightCritical && isCrit)) {
              p = highlightNodePath;
              hasHighlightN = true;
            } else if (baseKind === 4 || baseKind === 5) {
              p = dbNodePath;
              hasDbN = true;
            } else if (isEntry) {
              p = entryNodePath;
              hasEntryN = true;
            } else {
              p = defaultNodePath;
              hasDefaultN = true;
            }
            p.rect(nx, ny, CARD_W, CARD_H);
          }
        }
      }
    }

    ctx.lineWidth = 1.5;
    if (hasDimmedN) {
      ctx.save();
      ctx.globalAlpha = 0.22;
      ctx.fillStyle = '#161b22';
      ctx.fill(dimmedNodePath);
      ctx.strokeStyle = '#30363d';
      ctx.stroke(dimmedNodePath);
      ctx.restore();
    }
    if (hasDefaultN) {
      ctx.fillStyle = '#161b22';
      ctx.fill(defaultNodePath);
      ctx.strokeStyle = '#30363d';
      ctx.stroke(defaultNodePath);
    }
    if (hasEntryN) {
      ctx.fillStyle = '#13231a';
      ctx.fill(entryNodePath);
      ctx.strokeStyle = '#3fb950';
      ctx.stroke(entryNodePath);
    }
    if (hasDbN) {
      ctx.fillStyle = '#11222a';
      ctx.fill(dbNodePath);
      ctx.strokeStyle = '#39c5cf';
      ctx.stroke(dbNodePath);
    }
    if (hasHighlightN) {
      ctx.fillStyle = '#241e12';
      ctx.fill(highlightNodePath);
      ctx.strokeStyle = '#f59e0b';
      ctx.lineWidth = 2.2;
      ctx.stroke(highlightNodePath);
    }
    for (const role of ['upstream', 'downstream', 'endpoint']) {
      if (!hasTraceN[role]) continue;
      ctx.fillStyle = '#181f28';
      ctx.fill(traceNodePaths[role]);
      ctx.strokeStyle = traceRoleColor(role);
      ctx.lineWidth = role === 'endpoint' ? 2.6 : 2.0;
      ctx.stroke(traceNodePaths[role]);
    }

    // 3. Zoom-level LOD: hide fillText below scale threshold
    if (state.scale >= 0.35 && visibleIndices.length > 0) {
      ctx.font = '600 13px -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
      ctx.textBaseline = 'top';
      const showSub = state.scale >= 0.55;
      for (let i = 0; i < visibleIndices.length; i++) {
        const idx = visibleIndices[i];
        const inTrace = !trace || trace.activeNodeIds.has(String(idx));
        ctx.fillStyle = inTrace ? '#e6edf3' : 'rgba(230, 237, 243, 0.22)';
        const nx = xArr[idx];
        const ny = yArr[idx];
        const label = getLazyLabel(idx);
        ctx.fillText(label || '(unnamed)', nx + 14, ny + 16, CARD_W - 28);
      }
      if (showSub) {
        ctx.font = '500 11px ui-monospace, SFMono-Regular, Menlo, monospace';
        const layerArr = canvasGraph.layer;
        const confArr = canvasGraph.confidence;
        for (let i = 0; i < visibleIndices.length; i++) {
          const idx = visibleIndices[i];
          const inTrace = !trace || trace.activeNodeIds.has(String(idx));
          ctx.fillStyle = inTrace ? '#8b949e' : 'rgba(139, 148, 158, 0.22)';
          const nx = xArr[idx];
          const ny = yArr[idx];
          const baseKind = kindArr[idx] & 0x0f;
          const kName = KIND_NAMES[baseKind] || 'symbol';
          const cName = CONF_NAMES[confArr[idx]] || '';
          ctx.fillText(`L${layerArr[idx]} · ${kName} · ${cName}`, nx + 14, ny + 40, CARD_W - 28);
        }
      }
    }

    ctx.restore();
    updateMinimapBox();
  }

  // ─── Virtual DOM state ───────────────────────────────────────────────────────
  const vdom = {
    allNodes: [],          // [{node, x, y, h}] — full layout, never touched during pan
    allEdges: [],          // all visible edges from computeVisibleGraph
    edgesByNode: new Map(),// nodeId → Array of edge objects for O(1) virtual edge lookups
    renderedIds: new Set(),// node IDs currently in DOM
    nodeEls: new Map(),    // nodeId → DOM element
    recyclePool: [],       // detached elements available for reuse
    rafId: null,
    pendingTransform: false,
  };

  // Per-file color accent for quick cross-file tracing
  const FILE_HUE_CACHE = new Map();
  function fileHue(filePath) {
    if (!filePath) return 220;
    if (FILE_HUE_CACHE.has(filePath)) return FILE_HUE_CACHE.get(filePath);
    let hash = 0;
    for (let i = 0; i < filePath.length; i++) hash = (hash * 31 + filePath.charCodeAt(i)) | 0;
    const hue = ((hash >>> 0) % 300) + 30; // 30–330 range (skip pure reds)
    FILE_HUE_CACHE.set(filePath, hue);
    return hue;
  }

  // Kind → emoji icon mapping
  function nodeIcon(node) {
    if (node.route) return '🌐';
    switch (node.node_kind) {
      case 'database': return '🗄️';
      case 'validator': return '🛡️';
      case 'external': return '📦';
      case 'entrypoint': return '⚡';
      case 'module_entry': return '📂';
      default: return node.is_async ? '⏳' : node.is_entrypoint ? '🚀' : '⚙️';
    }
  }

  // Split a file path into (filename, dir)
  function splitPath(filePath) {
    if (!filePath) return { name: 'unknown', dir: '' };
    const parts = filePath.replace(/\\/g, '/').split('/');
    const name = parts.pop() || '';
    const dir = parts.length > 0 ? parts.join('/') + '/' : '';
    return { name, dir };
  }

  // Node hover tooltips
  function showNodeTooltip(ev, node) {
    const tip = $('nodeTooltip');
    if (!tip) return;
    const { name: fName } = splitPath(node.file_path);
    const parts = [
      `<div><strong style="color:var(--text);font-size:12px;">${esc(node.label)}</strong> <span class="mini-pill" style="margin-left:4px">${esc(node.node_kind)}</span></div>`,
      `<div class="mono" style="font-size:10px;color:var(--accent);margin-top:3px;"><strong>${esc(fName)}</strong> <span class="muted">:line ${node.line || 1}</span></div>`,
    ];
    if (node.qualified_name && node.qualified_name !== node.label) {
      parts.push(`<div class="mono muted" style="font-size:9.5px;margin-top:2px;">${esc(truncateStr(node.qualified_name, 48))}</div>`);
    }
    if (node.route) {
      parts.push(`<div style="margin-top:3px;"><span class="mini-pill pill-green">${esc(node.route.kind)} ${esc(node.route.path)}</span></div>`);
    }
    if (node.param_count > 0 && node.node_kind !== 'database' && node.node_kind !== 'validator') {
      parts.push(`<div style="font-size:10px;margin-top:3px;color:#93c5fd">${node.param_count} param${node.param_count > 1 ? 's' : ''} ${node.default_param_count ? `(${node.default_param_count} default)` : ''}</div>`);
    }
    if (node.return_type) {
      parts.push(`<div class="mono" style="font-size:9.5px;color:var(--purple);margin-top:2px;">→ ${esc(truncateStr(node.return_type, 36))}</div>`);
    }
    if (node.input_validators && node.input_validators.length) {
      parts.push(`<div style="font-size:10px;color:var(--purple);margin-top:2px;">🛡️ Val: ${esc(node.input_validators.join(', '))}</div>`);
    }
    if (node.db_read_count + node.db_write_count > 0) {
      parts.push(`<div style="font-size:10px;color:var(--cyan);margin-top:2px;">🗄️ SQL: ${node.db_read_count} R / ${node.db_write_count} W</div>`);
    }
    if (node.condition_count > 0) {
      parts.push(`<div style="font-size:10px;color:var(--amber);margin-top:2px;">⚡ ${node.condition_count} branch condition${node.condition_count > 1 ? 's' : ''}</div>`);
    }
    tip.innerHTML = parts.join('');
    tip.style.display = 'block';
    moveNodeTooltip(ev);
  }

  function moveNodeTooltip(ev) {
    const tip = $('nodeTooltip');
    if (!tip || tip.style.display === 'none') return;
    const pad = 14;
    let x = ev.clientX + pad;
    let y = ev.clientY + pad;
    if (x + 300 > window.innerWidth) x = Math.max(10, ev.clientX - 300);
    if (y + 180 > window.innerHeight) y = Math.max(10, ev.clientY - 180);
    tip.style.left = `${x}px`;
    tip.style.top = `${y}px`;
  }

  function hideNodeTooltip() {
    const tip = $('nodeTooltip');
    if (tip) tip.style.display = 'none';
  }

  // DOM helpers
  const $ = (id) => document.getElementById(id);

  function esc(str) {
    if (str === null || str === undefined) return '';
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  async function apiGet(path) {
    const res = await fetch(path);
    if (!res.ok) {
      const msg = await res.text();
      throw new Error(msg || `HTTP ${res.status}`);
    }
    return res.json();
  }

  function confBadge(conf) {
    const c = (conf || 'unresolved').toLowerCase();
    const cls = c === 'confirmed' ? 'pill-green' : c === 'inferred' ? 'pill-amber' : 'pill-red';
    return `<span class="mini-pill ${cls}">${esc(conf)}</span>`;
  }

  function truncateStr(s, n) {
    if (!s) return '';
    return s.length > n ? s.slice(0, n - 1) + '…' : s;
  }

  // Initialization
  async function init() {
    updateCachedVpRect();
    window.addEventListener('resize', () => {
      updateCachedVpRect();
      if (state.activeView === 'workflow') {
        if (canvasGraph.active) {
          scheduleCanvasRender();
        } else {
          updateVirtualViewport();
        }
      }
    });

    bindUiEvents();

    if (SNAPSHOT) {
      $('liveBadge').textContent = '● Offline Snapshot';
      $('liveBadge').classList.add('offline');
      $('exportBtn').classList.add('hidden');
      state.overview = SNAPSHOT.overview;
      state.schemas = SNAPSHOT.schemas;
      state.workflow = SNAPSHOT.workflow;
      state.rootFile = SNAPSHOT.workflow.root_file;
      populateOverview(state.overview);
      renderWorkflow(state.workflow, true);
      renderSchemas(state.schemas);
      return;
    }

    await reloadAll(true);
    connectSse();
  }

  async function reloadAll(fitCamera) {
    // Clear file hue cache on reload so stale colors don't persist across different roots
    FILE_HUE_CACHE.clear();
    const overview = await apiGet('/api/overview');
    state.overview = overview;
    if (!state.rootFile) {
      state.rootFile = overview.active_root_file || overview.all_files[0] || '';
    }
    populateOverview(overview);

    // Eagerly load workflow; schemas and entrypoints are lazily loaded on tab click
    await loadWorkflow(fitCamera);
  }

  function connectSse() {
    if (!window.EventSource) return;
    const es = new EventSource('/api/events');
    es.addEventListener('ready', () => {
      $('liveBadge').textContent = '● Live Watch';
      $('liveBadge').classList.remove('offline');
    });
    es.addEventListener('update', async () => {
      await reloadAll(false);
      if (state.selectedNodeId) {
        await refreshSelectedDrawer();
      }
    });
    es.onerror = () => {
      $('liveBadge').textContent = '● Reconnecting…';
      $('liveBadge').classList.add('offline');
    };
  }

  function populateOverview(ov) {
    $('repoName').textContent = `Tarkik · ${ov.repo_name}`;
    const langText = (ov.languages || []).map((l) => `${l.language}: ${l.files}`).join(' | ');
    $('repoStats').textContent =
      `rev #${ov.revision} • ${ov.total_files} files (${ov.total_lines} LOC) • ${ov.total_symbols} symbols • ${ov.total_schemas} schemas • ${langText}`;

    const sel = $('rootFileSelect');
    const prevVal = state.rootFile || ov.active_root_file || '';
    const optHtml = [];

    if (ov.root_candidates && ov.root_candidates.length > 0) {
      optHtml.push('<optgroup label="Detected Entrypoints">');
      for (const c of ov.root_candidates) {
        optHtml.push(
          `<option value="${esc(c.file_path)}">${esc(c.file_path)} (${esc(c.reason)})</option>`
        );
      }
      optHtml.push('</optgroup>');
    }

    const candSet = new Set((ov.root_candidates || []).map((c) => c.file_path));
    const others = (ov.all_files || []).filter((f) => !candSet.has(f));
    if (others.length > 0) {
      optHtml.push('<optgroup label="All Source Files">');
      const maxOthers = 150;
      for (const f of others.slice(0, maxOthers)) {
        optHtml.push(`<option value="${esc(f)}">${esc(f)}</option>`);
      }
      if (others.length > maxOthers) {
        optHtml.push(`<option disabled>... and ${others.length - maxOthers} more files</option>`);
      }
      optHtml.push('</optgroup>');
    }

    sel.innerHTML = optHtml.join('');
    if (prevVal) sel.value = prevVal;

    renderEntrypoints(ov.entrypoints || []);
  }

  async function loadWorkflow(fitCamera = false) {
    if (SNAPSHOT) {
      canvasGraph.active = false;
      if ($('graphCanvas')) $('graphCanvas').style.display = 'none';
      if ($('stage')) $('stage').style.display = 'block';
      renderWorkflow(SNAPSHOT.workflow, fitCamera);
      return;
    }

    if (graphWorker) {
      try {
        await loadWorkflowBinary(fitCamera);
        return;
      } catch (err) {
        if (err && err.name === 'AbortError') return;
        console.warn('Binary workflow fetch failed, falling back to paged JSON:', err);
      }
    }

    canvasGraph.active = false;
    if ($('graphCanvas')) $('graphCanvas').style.display = 'none';
    if ($('stage')) $('stage').style.display = 'block';

    // Try paginated endpoint first; fall back to classic /api/workflow
    try {
      await loadWorkflowPaged(fitCamera);
    } catch (_) {
      const params = new URLSearchParams();
      params.set('scope', state.scope || 'file');
      if (state.rootFile) params.set('root_file', state.rootFile);
      if (state.rootSymbolId) params.set('root_symbol', String(state.rootSymbolId));
      params.set('depth', String(state.depth));
      params.set('include_db', state.includeDb ? 'true' : 'false');
      params.set('include_unresolved', state.includeUnresolved ? 'true' : 'false');
      const wf = await apiGet(`/api/workflow?${params.toString()}`);
      state.workflow = wf;
      if (wf && wf.scope) {
        state.scope = wf.scope;
        if ($('scopeSelect')) $('scopeSelect').value = wf.scope;
      }
      renderWorkflow(wf, fitCamera);
    }
  }

  async function loadWorkflowBinary(fitCamera = false) {
    if (workflowAbortController) {
      workflowAbortController.abort();
    }
    workflowAbortController = new AbortController();
    const signal = workflowAbortController.signal;

    const params = new URLSearchParams();
    params.set('scope', state.scope || 'file');
    if (state.rootFile) params.set('root_file', state.rootFile);
    if (state.rootSymbolId) params.set('root_symbol', String(state.rootSymbolId));
    params.set('depth', String(state.depth));
    params.set('include_db', state.includeDb ? 'true' : 'false');
    params.set('include_unresolved', state.includeUnresolved ? 'true' : 'false');

    const queryStr = params.toString();
    const res = await fetch(`/api/workflow/bin?${queryStr}`, { signal });
    if (!res.ok) {
      throw new Error(`HTTP ${res.status}`);
    }
    const buf = await res.arrayBuffer();
    if (signal.aborted) return;

    const reqId = ++workerRequestSeq;
    pendingFitCamera = Boolean(fitCamera);
    graphWorker.postMessage(
      { type: 'decode', buf, requestId: reqId, cacheKey: queryStr },
      [buf]
    );
  }

  async function loadWorkflowPaged(fitCamera = false) {
    const params = new URLSearchParams();
    params.set('scope', state.scope || 'file');
    if (state.rootFile) params.set('root_file', state.rootFile);
    if (state.rootSymbolId) params.set('root_symbol', String(state.rootSymbolId));
    params.set('depth', String(state.depth));
    params.set('include_db', state.includeDb ? 'true' : 'false');
    params.set('include_unresolved', state.includeUnresolved ? 'true' : 'false');

    // Load first page (chunk 0)
    const page0 = await apiGet(`/api/workflow/page?${params.toString()}&page=0&page_size=60`);
    state.workflow = page0;
    if (page0 && page0.scope) {
      state.scope = page0.scope;
      if ($('scopeSelect')) $('scopeSelect').value = page0.scope;
    }
    renderWorkflow(page0, fitCamera);

    // Load remaining pages asynchronously in background chunk batches without freezing UI
    if (page0.total_pages && page0.total_pages > 1) {
      setTimeout(async () => {
        let hasNew = false;
        const existingIds = new Set(state.workflow.nodes.map((n) => n.id));
        const existingEdgeKeys = new Set(state.workflow.edges.map((e) => `${e.source}→${e.target}`));

        for (let p = 1; p < page0.total_pages; p++) {
          try {
            const pageN = await apiGet(`/api/workflow/page?${params.toString()}&page=${p}&page_size=60`);
            if (pageN && pageN.nodes) {
              for (const n of pageN.nodes) {
                if (!existingIds.has(n.id)) {
                  state.workflow.nodes.push(n);
                  existingIds.add(n.id);
                  hasNew = true;
                }
              }
            }
            if (pageN && pageN.edges) {
              for (const e of pageN.edges) {
                const key = `${e.source}→${e.target}`;
                if (!existingEdgeKeys.has(key)) {
                  state.workflow.edges.push(e);
                  existingEdgeKeys.add(key);
                  hasNew = true;
                }
              }
            }
          } catch (_) {
            break;
          }
        }

        if (hasNew) {
          // Re-render only once after all background chunks have loaded
          renderWorkflow(state.workflow, false);
        }
      }, 250);
    }
  }

  function mergeWorkflowPage(pageN) {
    if (!state.workflow || !pageN) return;
    const existingIds = new Set(state.workflow.nodes.map((n) => n.id));
    for (const n of pageN.nodes) {
      if (!existingIds.has(n.id)) {
        state.workflow.nodes.push(n);
      }
    }
    const existingEdgeKeys = new Set(state.workflow.edges.map((e) => `${e.source}→${e.target}`));
    for (const e of pageN.edges) {
      const key = `${e.source}→${e.target}`;
      if (!existingEdgeKeys.has(key)) {
        state.workflow.edges.push(e);
      }
    }
    renderWorkflow(state.workflow, false);
  }

  async function loadSchemas() {
    if (SNAPSHOT) return;
    const schemas = await apiGet('/api/schemas');
    state.schemas = schemas;
    renderSchemas(schemas);
  }

  // Compute hidden descendant set from manually collapsed nodes
  function computeVisibleGraph(wf) {
    const childrenMap = new Map();
    for (const e of wf.edges) {
      if (!e.is_cycle) {
        if (!childrenMap.has(e.source)) childrenMap.set(e.source, []);
        childrenMap.get(e.source).push(e.target);
      }
    }

    // BFS from layer-0 roots respecting collapsedNodes
    const roots = wf.nodes.filter((n) => n.layer === 0).map((n) => n.id);
    const visibleIds = new Set(roots);
    const queue = [...roots];

    while (queue.length > 0) {
      const cur = queue.shift();
      if (state.collapsedNodes.has(cur)) continue;
      for (const nxt of childrenMap.get(cur) || []) {
        if (!visibleIds.has(nxt)) {
          visibleIds.add(nxt);
          queue.push(nxt);
        }
      }
    }

    return {
      nodes: wf.nodes.filter((n) => visibleIds.has(n.id)),
      edges: wf.edges.filter((e) => visibleIds.has(e.source) && visibleIds.has(e.target)),
    };
  }

  // ─── Object Pool: acquire / release node elements ───────────────────────────
  function acquireNodeEl() {
    return vdom.recyclePool.pop() || document.createElement('div');
  }

  function releaseNodeEl(el) {
    el.className = 'wf-node';
    el.innerHTML = '';
    el.style.cssText = '';
    el.dataset.nodeId = '';
    vdom.recyclePool.push(el);
  }

  function applyNodeTraceClasses(el, nodeId) {
    el.classList.remove('dimmed', 'trace-endpoint', 'trace-downstream', 'trace-upstream');
    if (!state.trace) return;
    const role = state.trace.nodeRole.get(nodeId);
    if (role === 'endpoint') el.classList.add('trace-endpoint');
    else if (role === 'downstream') el.classList.add('trace-downstream');
    else if (role === 'upstream') el.classList.add('trace-upstream');
    else el.classList.add('dimmed');
  }

  // ─── Create a fully populated node card element ──────────────────────────────
  function createNodeElement(node) {
    const el = acquireNodeEl();
    el.className = 'wf-node';
    if (node.is_entrypoint || node.route) el.classList.add('kind-entrypoint');
    else if (node.node_kind === 'module_entry') el.classList.add('kind-module_entry');
    if (node.node_kind === 'database') el.classList.add('kind-database');
    if (node.node_kind === 'validator') el.classList.add('kind-validator');
    if (node.node_kind === 'external') el.classList.add('kind-external');
    if (state.highlightCritical && node.is_critical_path) el.classList.add('critical-highlight');
    if (node.id === state.selectedNodeId) el.classList.add('selected');
    applyNodeTraceClasses(el, node.id);
    el.dataset.nodeId = node.id;

    const badges = [];
    if (node.route) {
      badges.push(`<span class="mini-pill pill-green">${esc(node.route.kind)} ${esc(node.route.path)}</span>`);
    } else if (node.is_entrypoint) {
      badges.push('<span class="mini-pill pill-green">ROOT</span>');
    } else if (node.node_kind === 'module_entry') {
      badges.push('<span class="mini-pill pill-purple">MODULE</span>');
    } else if (node.node_kind === 'validator') {
      badges.push('<span class="mini-pill pill-purple">VALIDATOR</span>');
    }
    if (node.is_critical_path) {
      badges.push('<span class="mini-pill pill-amber" title="Critical Execution Path (DP Longest Chain)">⚡ CP</span>');
    }
    if (node.is_async) badges.push('<span class="mini-pill pill-purple">async</span>');
    if (node.param_count > 0 && node.node_kind !== 'database' && node.node_kind !== 'validator') {
      const pTxt = node.default_param_count > 0
        ? `${node.param_count} params (${node.default_param_count} def)`
        : `${node.param_count} params`;
      badges.push(`<span class="mini-pill pill-blue">${esc(pTxt)}</span>`);
    }
    if (node.input_validators && node.input_validators.length) {
      badges.push(`<span class="mini-pill pill-purple" title="Input Validator: ${esc(node.input_validators.join(', '))}">val: ${esc(node.input_validators[0])}</span>`);
    }
    if (node.return_type) {
      badges.push(`<span class="mini-pill" title="Returns: ${esc(node.return_type)}">→ ${esc(truncateStr(node.return_type, 14))}</span>`);
    }
    if (node.condition_count > 0) {
      badges.push(`<span class="mini-pill pill-amber">${node.condition_count} cond</span>`);
    }
    if (node.db_read_count > 0) {
      badges.push(`<span class="mini-pill" style="color:var(--cyan)">SQL R:${node.db_read_count}</span>`);
    }
    if (node.db_write_count > 0) {
      badges.push(`<span class="mini-pill pill-red">SQL W:${node.db_write_count}</span>`);
    }

    const isCollapsed = state.collapsedNodes.has(node.id);
    const canCollapse = node.callee_count > 0 && node.node_kind !== 'database';
    const icon = nodeIcon(node);
    const { name: fName, dir: fDir } = splitPath(node.file_path);
    const hue = fileHue(node.file_path);
    const accentColor = `hsl(${hue},70%,58%)`;

    el.innerHTML = `
      <span class="wf-port wf-port-in" aria-hidden="true"></span>
      <span class="wf-port wf-port-out" aria-hidden="true"></span>
      <div class="wf-node-accent" style="background:${esc(accentColor)}"></div>
      <div class="wf-node-inner">
        <div class="wf-node-head">
          <div class="wf-node-title-row">
            <span class="wf-node-icon" aria-hidden="true">${icon}</span>
            <span class="wf-node-title" title="${esc(node.qualified_name)}">${esc(node.label)}</span>
          </div>
          ${confBadge(node.confidence)}
        </div>
        <div class="wf-node-file-row">
          <span class="wf-node-filename" title="${esc(node.file_path)}" style="color:${esc(accentColor)}">${esc(fName)}</span>
          ${fDir ? `<span class="wf-node-filepath" title="${esc(node.file_path)}">${esc(truncateStr(fDir, 28))}</span>` : ''}
          <span class="wf-node-lineno">:${node.line || 1}</span>
        </div>
        <div class="wf-badge-row">${badges.join('')}</div>
        ${node.summary ? `<div class="wf-node-summary">${esc(node.summary)}</div>` : ''}
        <div class="wf-node-actions">
          <span>L${node.layer}${node.downstream_depth ? ` · D:${node.downstream_depth}` : ''} · ${node.callee_count} out / ${node.caller_count} in</span>
          <div style="display:flex;gap:4px;">
            ${canCollapse ? `<button class="node-btn js-collapse" type="button">${isCollapsed ? '+ Show' : '− Hide'}</button>` : ''}
            ${node.has_more_children ? '<button class="node-btn js-deeper" type="button">+ Deeper</button>' : ''}
          </div>
        </div>
      </div>
    `;

    el.addEventListener('click', (ev) => {
      if (state.panMoved) return;
      if (ev.target.closest('.js-collapse')) {
        ev.stopPropagation();
        if (state.collapsedNodes.has(node.id)) state.collapsedNodes.delete(node.id);
        else state.collapsedNodes.add(node.id);
        renderWorkflow(state.workflow, false);
        return;
      }
      if (ev.target.closest('.js-deeper')) {
        ev.stopPropagation();
        if (node.symbol_id) {
          setRootSymbol(node.symbol_id);
        } else {
          state.depth = Math.min(12, state.depth + 2);
          $('depthSelect').value = String(state.depth);
          loadWorkflow(false);
        }
        return;
      }
      onNodeClicked(node);
    });

    el.addEventListener('mouseenter', (ev) => {
      document.querySelectorAll(`.wf-edge-path[data-source="${CSS.escape(node.id)}"], .wf-edge-path[data-target="${CSS.escape(node.id)}"]`)
        .forEach((p) => p.classList.add('hover-highlight'));
      showNodeTooltip(ev, node);
    });
    el.addEventListener('mousemove', (ev) => {
      moveNodeTooltip(ev);
    });
    el.addEventListener('mouseleave', () => {
      document.querySelectorAll('.wf-edge-path.hover-highlight')
        .forEach((p) => p.classList.remove('hover-highlight'));
      hideNodeTooltip();
    });

    return el;
  }

  // ─── Viewport bounds in world (canvas) coordinates (reflow-free) ─────────────
  function getViewportBoundsInWorld() {
    const w = cachedVpRect.width || 1200;
    const h = cachedVpRect.height || 800;
    const x0 = (-state.tx - VIRT_BUFFER_PX) / state.scale;
    const y0 = (-state.ty - VIRT_BUFFER_PX) / state.scale;
    const x1 = (w - state.tx + VIRT_BUFFER_PX) / state.scale;
    const y1 = (h - state.ty + VIRT_BUFFER_PX) / state.scale;
    return { x0, y0, x1, y1 };
  }

  // ─── Virtual viewport update (called every RAF during pan/zoom) ──────────────
  function updateVirtualViewport() {
    if (vdom.rafId) return; // already scheduled
    vdom.rafId = requestAnimationFrame(() => {
      vdom.rafId = null;
      const vb = getViewportBoundsInWorld();
      const nodeLayer = $('nodeLayer');

      // Determine which nodes should be visible
      const shouldShow = new Set();
      for (const entry of vdom.allNodes) {
        if (
          entry.x + CARD_W >= vb.x0 && entry.x <= vb.x1 &&
          entry.y + entry.h >= vb.y0 && entry.y <= vb.y1
        ) {
          shouldShow.add(entry.node.id);
        }
      }

      // Remove nodes that scrolled out
      for (const id of vdom.renderedIds) {
        if (!shouldShow.has(id)) {
          const el = vdom.nodeEls.get(id);
          if (el) {
            nodeLayer.removeChild(el);
            vdom.nodeEls.delete(id);
            releaseNodeEl(el);
          }
          vdom.renderedIds.delete(id);
        }
      }

      // Add nodes that scrolled into view
      const frag = document.createDocumentFragment();
      for (const id of shouldShow) {
        if (!vdom.renderedIds.has(id)) {
          const entry = state.layoutNodes.get(id);
          if (entry) {
            const el = createNodeElement(entry.node);
            el.style.position = 'absolute';
            el.style.left = `${entry.x}px`;
            el.style.top = `${entry.y}px`;
            vdom.nodeEls.set(id, el);
            vdom.renderedIds.add(id);
            frag.appendChild(el);
          }
        }
      }
      nodeLayer.appendChild(frag);

      // Render ONLY visible edges (true virtualization)
      renderVirtualEdges(shouldShow);

      // Update minimap indicator without re-rendering canvas
      updateMinimapBox();
    });
  }

  // ─── Ensure SVG marker definitions exist once ──────────────────────────────
  function ensureSvgDefs() {
    const defs = $('edgeDefs');
    if (defs && defs.children.length === 0) {
      defs.innerHTML = `
        <marker id="arrow-green" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#3fb950"/>
        </marker>
        <marker id="arrow-amber" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#d29922"/>
        </marker>
        <marker id="arrow-cyan" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#39c5cf"/>
        </marker>
        <marker id="arrow-red" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#f85149"/>
        </marker>
        <marker id="arrow-purple" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#bc8cff"/>
        </marker>
        <marker id="arrow-gray" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#6e7681"/>
        </marker>
        <marker id="arrow-critical" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#f59e0b"/>
        </marker>
        <marker id="arrow-trace-selected" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#38bdf8"/>
        </marker>
        <marker id="arrow-trace-upstream" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#f59e0b"/>
        </marker>
        <marker id="arrow-trace-downstream" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" markerUnits="userSpaceOnUse" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#34d399"/>
        </marker>
      `;
    }
  }

  // ─── Render ONLY visible edges into SVG (Zero hidden DOM paths) ─────────────
  function renderVirtualEdges(visibleNodeIds) {
    const group = $('edgePathsGroup');
    const activeGroup = $('activeEdgesGroup');
    if (!group) return;

    if (!visibleNodeIds.size) {
      group.innerHTML = '';
      if (activeGroup) activeGroup.innerHTML = '';
      return;
    }

    const visibleEdges = new Set();
    for (const id of visibleNodeIds) {
      const edges = vdom.edgesByNode.get(id);
      if (edges) {
        for (const e of edges) {
          visibleEdges.add(e);
        }
      }
    }

    const trace = state.trace;
    let baseMarkup = '';
    let activeMarkup = '';
    let i = 0;

    for (const edge of visibleEdges) {
      const result = buildEdgePathData(edge);
      if (!result) continue;
      const { d, cls, marker, extraTexts } = result;
      const uid = edge._uid !== undefined ? edge._uid : i;
      const role = trace ? trace.edgeRole.get(uid) : null;
      const isTraceActive = Boolean(role);
      const isDimmed = Boolean(trace && !isTraceActive);
      const pathCls = `wf-edge-path ${cls}${role ? ` ${role}` : ''}${isDimmed ? ' dimmed' : ''}`;
      const effectiveMarker = role || marker;

      let groupMarkup = `<g class="wf-edge-group${role ? ` ${role}` : ''}" data-uid="${uid}" data-source="${esc(edge.source)}" data-target="${esc(edge.target)}">`;
      groupMarkup += `<path class="wf-edge-hit" d="${d}"/>`;
      if (isTraceActive) {
        groupMarkup += `<path class="wf-edge-glow ${role}" d="${d}"/>`;
      }
      groupMarkup += `<path id="e_${uid}" class="${pathCls}" data-uid="${uid}" data-source="${esc(edge.source)}" data-target="${esc(edge.target)}" d="${d}" marker-end="url(#${effectiveMarker === role ? `arrow-${role}` : effectiveMarker})"/>`;
      if (isTraceActive) {
        groupMarkup += `<path class="wf-edge-flow ${role}" d="${d}"/>`;
      }
      for (const txt of extraTexts) {
        groupMarkup += txt;
      }
      groupMarkup += '</g>';

      if (isTraceActive && activeGroup) {
        activeMarkup += groupMarkup;
      } else {
        baseMarkup += groupMarkup;
      }
      i++;
    }

    group.innerHTML = baseMarkup;
    if (activeGroup) activeGroup.innerHTML = activeMarkup;
  }

  // ─── Build SVG edge path string for a single edge ───────────────────────────
  function buildEdgePathData(edge) {
    const sPos = state.layoutNodes.get(edge.source);
    const tPos = state.layoutNodes.get(edge.target);
    if (!sPos || !tPos) return null;

    const pairGroup = state.edgesByPair.get(pairKey(edge.source, edge.target)) || [edge];
    const pairIdx = Math.max(0, pairGroup.indexOf(edge));
    const bz = computeEdgeBezier(edge, sPos, tPos, pairGroup.length, pairIdx);
    const d = bz.d;

    const extraTexts = []; // label/condition text elements
    if (edge.condition) {
      extraTexts.push(`<text class="wf-edge-condition" x="${bz.lx}" y="${edge.label ? bz.ly - 10 : bz.ly}" text-anchor="middle">[${esc(edge.condition)}]</text>`);
    }
    if (edge.label) {
      extraTexts.push(`<text class="wf-edge-label" x="${bz.lx}" y="${bz.ly}" text-anchor="middle">${esc(edge.label)}</text>`);
    }

    let cls = 'confirmed';
    let marker = 'arrow-green';
    if (edge.is_cycle) {
      cls = 'cycle';
      marker = 'arrow-purple';
    } else if (edge.kind === 'VALIDATES_WITH') {
      cls = 'validates';
      marker = 'arrow-purple';
    } else if (edge.kind === 'READS_FROM') {
      cls = 'reads';
      marker = 'arrow-cyan';
    } else if (edge.kind === 'WRITES_TO' || edge.kind === 'DDL') {
      cls = 'writes';
      marker = 'arrow-red';
    } else if (edge.confidence === 'Inferred') {
      cls = 'inferred';
      marker = 'arrow-amber';
    } else if (edge.confidence === 'Unresolved') {
      cls = 'unresolved';
      marker = 'arrow-gray';
    }

    if (state.highlightCritical && edge.is_critical_path) {
      cls += ' critical-edge';
      marker = 'arrow-critical';
    }

    if (state.selectedNodeId && (edge.source === state.selectedNodeId || edge.target === state.selectedNodeId)) {
      cls += ' highlighted';
    }

    return { d, cls, marker, extraTexts };
  }

  // ─── Compute layout for ALL nodes (2-pass deterministic barycenter) ──────────
  function computeLayout(nodes, edges) {
    const columns = new Map();
    for (const n of nodes) {
      if (!columns.has(n.layer)) columns.set(n.layer, []);
      columns.get(n.layer).push(n);
    }

    state.layoutNodes.clear();
    const sortedLayers = Array.from(columns.keys()).sort((a, b) => a - b);

    // Build adjacency for barycenter ordering
    const predsByNode = new Map();
    const succsByNode = new Map();
    for (const e of (edges || [])) {
      if (e.is_cycle || e.source === e.target) continue;
      if (!predsByNode.has(e.target)) predsByNode.set(e.target, []);
      predsByNode.get(e.target).push(e.source);
      if (!succsByNode.has(e.source)) succsByNode.set(e.source, []);
      succsByNode.get(e.source).push(e.target);
    }

    // Initial deterministic sort per column
    const colArrays = sortedLayers.map((layerKey) => {
      const colNodes = columns.get(layerKey) || [];
      colNodes.sort((a, b) => {
        const aDb = a.node_kind === 'database' ? 1 : 0;
        const bDb = b.node_kind === 'database' ? 1 : 0;
        if (aDb !== bDb) return aDb - bDb;
        return (a.file_path || '').localeCompare(b.file_path || '')
          || ((a.line || 0) - (b.line || 0))
          || (a.label || '').localeCompare(b.label || '');
      });
      return colNodes;
    });

    const rankInCol = new Map();
    const refreshRanks = (colIdx) => {
      const arr = colArrays[colIdx];
      for (let i = 0; i < arr.length; i++) rankInCol.set(arr[i].id, i);
    };
    for (let c = 0; c < colArrays.length; c++) refreshRanks(c);

    const sortByBarycenter = (colIdx, neighborMap) => {
      const arr = colArrays[colIdx];
      if (!arr || arr.length <= 1) return;
      const scored = arr.map((node, curIdx) => {
        const neighbors = neighborMap.get(node.id) || [];
        let sum = 0;
        let cnt = 0;
        for (let i = 0; i < neighbors.length; i++) {
          const r = rankInCol.get(neighbors[i]);
          if (r !== undefined && !Number.isNaN(r)) {
            sum += r;
            cnt++;
          }
        }
        const bary = cnt > 0 ? sum / cnt : curIdx;
        return { node, curIdx, bary: Number.isNaN(bary) ? curIdx : bary };
      });
      scored.sort((a, b) => (a.bary - b.bary) || (a.curIdx - b.curIdx));
      colArrays[colIdx] = scored.map((s) => s.node);
      refreshRanks(colIdx);
    };

    // Pass 1: forward sweep
    for (let c = 1; c < colArrays.length; c++) {
      sortByBarycenter(c, predsByNode);
    }
    // Pass 2: backward sweep
    for (let c = colArrays.length - 2; c >= 0; c--) {
      sortByBarycenter(c, succsByNode);
    }

    let maxX = 800;
    let maxY = 500;
    vdom.allNodes = [];

    colArrays.forEach((colNodes, colIdx) => {
      const x = 40 + colIdx * (CARD_W + COL_GAP);
      let curY = 40;

      for (const node of colNodes) {
        const h = CARD_H;
        state.layoutNodes.set(node.id, { node, x, y: curY, h });
        vdom.allNodes.push({ node, x, y: curY, h });
        curY += h + ROW_GAP;
      }

      maxX = Math.max(maxX, x + CARD_W + 96);
      maxY = Math.max(maxY, curY + 80);
    });

    state.layoutBounds = { width: maxX, height: maxY };
    return { maxX, maxY };
  }

  // ─── Main renderWorkflow: layout + initial virtual render ───────────────────
  function renderWorkflow(wf, fitCamera) {
    indexWorkflowEdges(wf);
    clearTrace(true);

    const banner = $('graphBanner');
    if (wf.notice) {
      banner.textContent = wf.notice;
      banner.classList.remove('hidden');
    } else if (wf.truncated) {
      banner.textContent = `Showing up to depth ${wf.max_depth} (${wf.nodes.length} nodes). Increase Depth or click "+ Expand" / "Set as Root" on boundary cards to explore deeper.`;
      banner.classList.remove('hidden');
    } else {
      banner.classList.add('hidden');
    }

    const { nodes, edges } = computeVisibleGraph(wf);

    // Dispose old vdom state
    if (vdom.rafId) {
      cancelAnimationFrame(vdom.rafId);
      vdom.rafId = null;
    }
    vdom.renderedIds.clear();
    vdom.nodeEls.clear();
    if (vdom.recyclePool.length > 100) vdom.recyclePool.length = 50;

    // Clear node layer
    const nodeLayer = $('nodeLayer');
    nodeLayer.innerHTML = '';

    ensureSvgDefs();

    // Index edges by node for fast O(1) retrieval during virtualization
    vdom.allEdges = edges;
    vdom.edgesByNode.clear();
    for (const edge of edges) {
      if (!vdom.edgesByNode.has(edge.source)) vdom.edgesByNode.set(edge.source, []);
      vdom.edgesByNode.get(edge.source).push(edge);
      if (!vdom.edgesByNode.has(edge.target)) vdom.edgesByNode.set(edge.target, []);
      vdom.edgesByNode.get(edge.target).push(edge);
    }

    // 1. Compute layout positions (no DOM writes)
    const { maxX, maxY } = computeLayout(nodes, edges);

    const svg = $('edgeLayer');
    if (svg) {
      svg.setAttribute('width', String(maxX));
      svg.setAttribute('height', String(maxY));
    }

    updateCachedVpRect();
    renderMinimap();
    maybeShowDiscoverHint();

    if (fitCamera) {
      fitToViewport();
    } else {
      applyTransform();
    }

    updateVirtualViewport();
  }

  // ─── Trace UI, Discover Hint & Edge Tooltip ─────────────────────────────────
  function maybeShowDiscoverHint() {
    const hint = $('discoverHint');
    if (!hint) return;
    let dismissed = false;
    try {
      dismissed = localStorage.getItem('tarkik_discover_dismissed') === '1';
    } catch (_) {
      dismissed = false;
    }
    if (dismissed) {
      hint.classList.add('hidden');
      return;
    }
    hint.classList.remove('hidden');
  }

  function dismissDiscoverHint() {
    const hint = $('discoverHint');
    if (hint) hint.classList.add('hidden');
    try {
      localStorage.setItem('tarkik_discover_dismissed', '1');
    } catch (_) {}
  }

  function updateTracePill() {
    const pill = $('tracePill');
    const modeBtn = $('traceModeBtn');
    const countsEl = $('traceCounts');
    if (modeBtn) {
      modeBtn.textContent = state.traceMode === '1hop' ? '1-Hop' : 'Full Chain';
    }
    if (!pill) return;
    if (!state.trace) {
      pill.classList.add('hidden');
      return;
    }
    pill.classList.remove('hidden');
    if (countsEl) {
      countsEl.textContent = `${state.trace.upstreamCount} upstream · ${state.trace.downstreamCount} downstream`;
    }
  }

  function applyTraceState(trace) {
    state.trace = trace || null;
    if (trace) dismissDiscoverHint();
    updateTracePill();

    if (canvasGraph.active) {
      if (state.trace && !prefersReducedMotion()) {
        startTraceAnimLoop();
      } else {
        stopTraceAnimLoop();
      }
      scheduleCanvasRender();
      return;
    }

    for (const [id, el] of vdom.nodeEls.entries()) {
      applyNodeTraceClasses(el, id);
    }
    const visibleIds = new Set(vdom.renderedIds);
    renderVirtualEdges(visibleIds);
  }

  function clearTrace(silent = false) {
    state.trace = null;
    state.inspectedEdgeUid = null;
    stopTraceAnimLoop();
    updateTracePill();
    if (silent) return;

    if (canvasGraph.active) {
      scheduleCanvasRender();
      return;
    }
    for (const [id, el] of vdom.nodeEls.entries()) {
      applyNodeTraceClasses(el, id);
    }
    renderVirtualEdges(new Set(vdom.renderedIds));
  }

  function toggleTraceMode() {
    state.traceMode = state.traceMode === '1hop' ? 'full' : '1hop';
    if (state.trace) {
      const next = computeConnectedTrace({
        type: state.trace.type,
        edgeUid: state.trace.edgeUid,
        nodeId: state.trace.nodeId,
        mode: state.traceMode,
        inAdj: state.inAdj,
        outAdj: state.outAdj,
        edgesByUid: state.edgesByUid,
      });
      applyTraceState(next);
    } else {
      updateTracePill();
    }
  }

  function fitTraceToViewport() {
    updateCachedVpRect();
    if (!state.trace || state.trace.activeNodeIds.size === 0) {
      fitToViewport();
      return;
    }

    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (const id of state.trace.activeNodeIds) {
      if (canvasGraph.active) {
        const idx = Number(id);
        if (idx >= 0 && idx < canvasGraph.nodeCount) {
          const nx = canvasGraph.x[idx];
          const ny = canvasGraph.y[idx];
          minX = Math.min(minX, nx);
          minY = Math.min(minY, ny);
          maxX = Math.max(maxX, nx + CARD_W);
          maxY = Math.max(maxY, ny + CARD_H);
        }
      } else {
        const entry = state.layoutNodes.get(id);
        if (entry) {
          minX = Math.min(minX, entry.x);
          minY = Math.min(minY, entry.y);
          maxX = Math.max(maxX, entry.x + CARD_W);
          maxY = Math.max(maxY, entry.y + (entry.h || CARD_H));
        }
      }
    }

    if (!Number.isFinite(minX)) {
      fitToViewport();
      return;
    }

    const drawer = $('inspectorDrawer');
    const drawerW = (drawer && !drawer.classList.contains('hidden')) ? (drawer.getBoundingClientRect().width || 0) : 0;
    const vpWidth = Math.max(240, (cachedVpRect.width || 1200) - drawerW);
    const vpHeight = cachedVpRect.height || 800;

    const bw = Math.max(CARD_W, maxX - minX);
    const bh = Math.max(CARD_H, maxY - minY);
    const padX = 72;
    const padY = 84;
    const s = Math.min(1.25, Math.max(0.18, Math.min((vpWidth - padX * 2) / bw, (vpHeight - padY * 2) / bh)));
    state.scale = s;
    const cx = (minX + maxX) / 2;
    const cy = (minY + maxY) / 2;
    state.tx = vpWidth / 2 - cx * s;
    state.ty = vpHeight / 2 - cy * s;
    applyTransform();
  }

  function focusNodeById(nodeId) {
    let nx = null, ny = null, nh = CARD_H;
    if (canvasGraph.active) {
      const idx = Number(nodeId);
      if (idx >= 0 && idx < canvasGraph.nodeCount) {
        nx = canvasGraph.x[idx];
        ny = canvasGraph.y[idx];
      }
    } else {
      const entry = state.layoutNodes.get(nodeId);
      if (entry) {
        nx = entry.x;
        ny = entry.y;
        nh = entry.h || CARD_H;
      }
    }
    if (nx === null) return;

    const drawer = $('inspectorDrawer');
    const drawerW = (drawer && !drawer.classList.contains('hidden')) ? (drawer.getBoundingClientRect().width || 0) : 0;
    const vpWidth = Math.max(240, (cachedVpRect.width || 1200) - drawerW);
    const vpHeight = cachedVpRect.height || 800;
    state.tx = vpWidth / 2 - (nx + CARD_W / 2) * state.scale;
    state.ty = vpHeight / 2 - (ny + nh / 2) * state.scale;
    applyTransform();

    if (!canvasGraph.active) {
      requestAnimationFrame(() => {
        const el = vdom.nodeEls.get(nodeId);
        if (el) {
          el.classList.remove('focus-pulse');
          void el.offsetWidth;
          el.classList.add('focus-pulse');
          setTimeout(() => el.classList.remove('focus-pulse'), 1100);
        }
      });
    }
  }

  function getNodeDisplayInfo(nodeId) {
    if (canvasGraph.active) {
      const idx = Number(nodeId);
      const label = (idx >= 0 && idx < canvasGraph.nodeCount) ? getLazyLabel(idx) : String(nodeId);
      const baseKind = (idx >= 0 && idx < canvasGraph.nodeCount) ? (canvasGraph.kind[idx] & 0x0f) : 0;
      return { id: String(nodeId), label: label || String(nodeId), node_kind: KIND_NAMES[baseKind] || 'symbol', file_path: '', line: 1 };
    }
    const entry = state.layoutNodes.get(nodeId);
    if (entry && entry.node) return entry.node;
    return { id: nodeId, label: String(nodeId), node_kind: 'symbol', file_path: '', line: 1 };
  }

  function showEdgeTooltip(ev, edge) {
    const tip = $('edgeTooltip');
    if (!tip || !edge) return;
    const srcInfo = getNodeDisplayInfo(edge.source);
    const dstInfo = getNodeDisplayInfo(edge.target);
    const kindStr = edge.kind || (edge.kind_code !== undefined ? (edge.kind_code >= 1 && edge.kind_code <= 4 ? 'DB_OP' : 'CALLS') : 'CALLS');
    const confStr = edge.confidence || (edge.conf_code !== undefined ? (CONF_NAMES[edge.conf_code] || 'Confirmed') : 'Confirmed');
    const condHtml = edge.condition ? `<div class="mono" style="color:var(--amber);margin-top:3px;">[${esc(edge.condition)}]</div>` : '';
    const locHtml = edge.file_path ? `<div class="mono muted" style="font-size:10px;margin-top:2px;">${esc(edge.file_path)}:${edge.line || 1}</div>` : '';
    const argsCount = edge.passed_arguments ? edge.passed_arguments.length : 0;
    const argsHtml = argsCount > 0 ? `<div class="muted" style="font-size:10px;margin-top:2px;">${argsCount} argument${argsCount > 1 ? 's' : ''} passed</div>` : '';

    tip.innerHTML = `
      <div><strong>${esc(srcInfo.label)}</strong> → <strong>${esc(dstInfo.label)}</strong></div>
      <div style="margin-top:3px;display:flex;gap:5px;align-items:center;">
        <span class="mini-pill pill-blue">${esc(kindStr)}</span>
        ${confBadge(confStr)}
      </div>
      ${condHtml}
      ${locHtml}
      ${argsHtml}
    `;
    tip.classList.remove('hidden');
    tip.style.display = 'block';
    moveEdgeTooltip(ev);
  }

  function moveEdgeTooltip(ev) {
    const tip = $('edgeTooltip');
    if (!tip || tip.classList.contains('hidden') || tip.style.display === 'none') return;
    const pad = 14;
    const drawer = $('inspectorDrawer');
    const drawerRect = (drawer && !drawer.classList.contains('hidden')) ? drawer.getBoundingClientRect() : null;
    const maxRight = drawerRect ? Math.min(window.innerWidth, drawerRect.left) : window.innerWidth;
    const tipW = tip.offsetWidth || 260;
    const tipH = tip.offsetHeight || 96;

    let x = ev.clientX + pad;
    let y = ev.clientY + pad;
    if (x + tipW + 10 > maxRight) x = Math.max(10, ev.clientX - tipW - pad);
    if (y + tipH + 10 > window.innerHeight) y = Math.max(10, ev.clientY - tipH - pad);
    x = Math.max(10, Math.min(x, Math.max(10, maxRight - tipW - 10)));
    y = Math.max(10, Math.min(y, Math.max(10, window.innerHeight - tipH - 10)));

    tip.style.left = `${x}px`;
    tip.style.top = `${y}px`;
  }

  function hideEdgeTooltip() {
    const tip = $('edgeTooltip');
    if (!tip) return;
    tip.classList.add('hidden');
    tip.style.display = 'none';
  }

  function cycleParallelEdge(delta) {
    if (state.inspectedEdgeUid === null || state.inspectedEdgeUid === undefined) return;
    const current = state.edgesByUid.get(state.inspectedEdgeUid);
    if (!current) return;
    const pairGroup = state.edgesByPair.get(pairKey(current.source, current.target)) || [];
    if (pairGroup.length <= 1) return;
    const curIdx = Math.max(0, pairGroup.indexOf(current));
    const nextIdx = (curIdx + delta + pairGroup.length) % pairGroup.length;
    onEdgeClicked(pairGroup[nextIdx]);
  }

  function onEdgeClicked(edge) {
    if (!edge) return;
    hideEdgeTooltip();
    const uid = edge._uid;
    state.inspectedEdgeUid = uid;

    const trace = computeConnectedTrace({
      type: 'edge',
      edgeUid: uid,
      mode: state.traceMode,
      inAdj: state.inAdj,
      outAdj: state.outAdj,
      edgesByUid: state.edgesByUid,
    });
    applyTraceState(trace);

    const drawer = $('inspectorDrawer');
    if (!drawer) return;
    drawer.classList.remove('hidden');
    if ($('setAsRootBtn')) $('setAsRootBtn').classList.add('hidden');
    state.selectedDetail = null;

    const srcInfo = getNodeDisplayInfo(edge.source);
    const dstInfo = getNodeDisplayInfo(edge.target);
    const kindStr = edge.kind || 'CALLS';
    const confStr = edge.confidence || (edge.conf_code !== undefined ? (CONF_NAMES[edge.conf_code] || 'Confirmed') : 'Confirmed');

    $('drawerKindBadge').textContent = `WIRE · ${kindStr}`;
    $('drawerTitle').textContent = `${srcInfo.label} → ${dstInfo.label}`;
    $('drawerSubtitle').textContent = edge.file_path
      ? `Call site: ${edge.file_path}:${edge.line || 1}`
      : `${srcInfo.label} → ${dstInfo.label}`;

    const pairGroup = state.edgesByPair.get(pairKey(edge.source, edge.target)) || [edge];
    const pairIdx = Math.max(0, pairGroup.indexOf(edge));

    const switcherHtml = pairGroup.length > 1
      ? `<div class="edge-pair-switcher">
           <button class="node-btn js-edge-prev" type="button" title="Previous parallel call ([)">← Prev</button>
           <span class="mono" style="font-size:11px;">Call <strong>${pairIdx + 1}</strong> of <strong>${pairGroup.length}</strong></span>
           <button class="node-btn js-edge-next" type="button" title="Next parallel call (])">Next →</button>
         </div>`
      : '';

    const argsHtml = edge.passed_arguments && edge.passed_arguments.length
      ? `<div class="arg-chips">${edge.passed_arguments.map((a) => `
          <span class="arg-chip">${a.keyword ? `<span class="arg-kw">${esc(a.keyword)}=</span>` : ''}${esc(a.expression)}</span>
        `).join('')}</div>`
      : '<div class="muted" style="font-size:11px;">No explicit arguments captured</div>';

    const incomingToSource = (state.inAdj.get(edge.source) || []).filter((e) => e._uid !== uid);
    const outgoingFromTarget = (state.outAdj.get(edge.target) || []).filter((e) => e._uid !== uid);

    const renderChainList = (list, dir) => {
      if (!list.length) return `<p class="muted" style="font-size:11px;">None</p>`;
      return `<div class="edge-chain-list">${list.slice(0, 25).map((ce) => {
        const peerId = dir === 'in' ? ce.source : ce.target;
        const peer = getNodeDisplayInfo(peerId);
        return `<button class="edge-chain-item js-step-edge" data-edge-uid="${ce._uid}" type="button">
          <span class="mono">${dir === 'in' ? '←' : '→'} ${esc(peer.label)}</span>
          <span class="mini-pill">${esc(ce.kind || 'CALLS')}</span>
        </button>`;
      }).join('')}</div>`;
    };

    $('drawerBody').innerHTML = `
      ${switcherHtml}
      <div class="edge-inspector-card">
        <div class="call-card-head">
          <span class="mini-pill pill-blue">${esc(kindStr)}</span>
          <div>${confBadge(confStr)} ${edge.file_path ? `<span class="mono muted">${esc(edge.file_path)}:${edge.line || 1}</span>` : ''}</div>
        </div>
        ${edge.condition ? `<div style="margin-top:8px;"><span class="cond-badge">[${esc(edge.condition)}]</span></div>` : ''}
        <div style="margin-top:10px;display:grid;gap:8px;">
          <div class="call-card" style="margin:0;">
            <div class="call-card-head">
              <div><span class="mini-pill pill-amber">SOURCE</span> <strong style="margin-left:4px;">${esc(srcInfo.label)}</strong></div>
              <button class="node-btn js-focus-node" data-node-id="${esc(edge.source)}" type="button">Focus Source</button>
            </div>
            ${srcInfo.file_path ? `<div class="mono muted" style="font-size:10.5px;margin-top:4px;">${esc(srcInfo.file_path)}:${srcInfo.line || 1}</div>` : ''}
          </div>
          <div class="call-card" style="margin:0;">
            <div class="call-card-head">
              <div><span class="mini-pill pill-green">TARGET</span> <strong style="margin-left:4px;">${esc(dstInfo.label)}</strong></div>
              <button class="node-btn js-focus-node" data-node-id="${esc(edge.target)}" type="button">Focus Target</button>
            </div>
            ${dstInfo.file_path ? `<div class="mono muted" style="font-size:10.5px;margin-top:4px;">${esc(dstInfo.file_path)}:${dstInfo.line || 1}</div>` : ''}
          </div>
        </div>
      </div>

      <div class="panel-block" style="margin-top:14px;">
        <h4>Passed Arguments</h4>
        ${argsHtml}
      </div>

      <div class="panel-block">
        <h4>Incoming to Source (${incomingToSource.length})</h4>
        ${renderChainList(incomingToSource, 'in')}
      </div>

      <div class="panel-block">
        <h4>Outgoing from Target (${outgoingFromTarget.length})</h4>
        ${renderChainList(outgoingFromTarget, 'out')}
      </div>
    `;

    const body = $('drawerBody');
    const prevBtn = body.querySelector('.js-edge-prev');
    const nextBtn = body.querySelector('.js-edge-next');
    if (prevBtn) prevBtn.addEventListener('click', () => cycleParallelEdge(-1));
    if (nextBtn) nextBtn.addEventListener('click', () => cycleParallelEdge(1));

    body.querySelectorAll('.js-focus-node').forEach((btn) => {
      btn.addEventListener('click', () => focusNodeById(btn.dataset.nodeId));
    });
    body.querySelectorAll('.js-step-edge').forEach((btn) => {
      btn.addEventListener('click', () => {
        const nextUid = Number(btn.dataset.edgeUid);
        const nextEdge = state.edgesByUid.get(nextUid);
        if (nextEdge) onEdgeClicked(nextEdge);
      });
    });
  }

  async function onNodeClicked(node) {
    state.selectedNodeId = node.id;
    state.inspectedEdgeUid = null;
    document.querySelectorAll('.wf-node.selected').forEach((n) => n.classList.remove('selected'));
    const el = vdom.nodeEls.get(node.id);
    if (el) el.classList.add('selected');

    const trace = computeConnectedTrace({
      type: 'node',
      nodeId: node.id,
      mode: state.traceMode,
      inAdj: state.inAdj,
      outAdj: state.outAdj,
      edgesByUid: state.edgesByUid,
    });
    if (trace) applyTraceState(trace);

    if (node.node_kind === 'database' || node.node_kind === 'validator') {
      openDatabaseNodeDrawer(node);
      return;
    }

    if (node.node_kind === 'external') {
      openExternalNodeDrawer(node);
      return;
    }

    await openSymbolOrEntryDrawer(node);
  }

  async function refreshSelectedDrawer() {
    const found = state.layoutNodes.get(state.selectedNodeId);
    if (found) await onNodeClicked(found.node);
  }

  async function openSymbolOrEntryDrawer(node) {
    const drawer = $('inspectorDrawer');
    drawer.classList.remove('hidden');

    let detail;
    if (node.symbol_id) {
      if (SNAPSHOT) {
        detail = SNAPSHOT.symbolDetails[String(node.symbol_id)];
        if (!detail) {
          openExternalNodeDrawer(node);
          return;
        }
      } else {
        detail = await apiGet(`/api/symbol/${node.symbol_id}`);
      }
      $('setAsRootBtn').classList.remove('hidden');
      $('setAsRootBtn').onclick = () => setRootSymbol(node.symbol_id);
    } else if (node.id.startsWith('entry:')) {
      const fileId = node.id.split(':')[1];
      if (SNAPSHOT) {
        openExternalNodeDrawer(node);
        return;
      }
      detail = await apiGet(`/api/entry/${fileId}`);
      $('setAsRootBtn').classList.add('hidden');
    }

    state.selectedDetail = detail;
    $('drawerKindBadge').textContent = detail.kind;
    $('drawerTitle').textContent = detail.name;
    $('drawerSubtitle').textContent = `File: ${detail.file_path} (L${detail.line}-${detail.end_line})`;
    renderDrawerBody();
  }

  function openDatabaseNodeDrawer(node) {
    const schema = (state.schemas?.schemas || []).find((s) => s.id === node.schema_id);
    const drawer = $('inspectorDrawer');
    drawer.classList.remove('hidden');
    $('setAsRootBtn').classList.add('hidden');
    state.selectedDetail = null;

    $('drawerKindBadge').textContent = schema ? schema.kind : 'database';
    $('drawerTitle').textContent = node.label;
    $('drawerSubtitle').textContent = schema ? `File: ${schema.file_path} (L${schema.line})` : 'Unresolved Schema';

    if (!schema) {
      $('drawerBody').innerHTML = `
        <div class="panel-block">
          <h4>Unresolved Table / Model</h4>
          <p class="muted">No matching CREATE TABLE, SQLAlchemy model, Django model, or Pydantic schema was found in the repository for <code>${esc(node.label)}</code>.</p>
        </div>
      `;
      return;
    }

    $('drawerBody').innerHTML = renderSingleSchemaHtml(schema);
    bindDrawerLinks();
  }

  function openExternalNodeDrawer(node) {
    const drawer = $('inspectorDrawer');
    drawer.classList.remove('hidden');
    $('setAsRootBtn').classList.add('hidden');
    state.selectedDetail = null;
    $('drawerKindBadge').textContent = node.node_kind;
    $('drawerTitle').textContent = node.label;
    const loc = node.file_path && node.file_path !== 'external / unresolved'
      ? `File: ${node.file_path} (L${node.line || 1})`
      : node.qualified_name;
    $('drawerSubtitle').textContent = loc;
    $('drawerBody').innerHTML = `
      <div class="drawer-file-banner">
        <div><strong>File Path:</strong> <span class="mono">${esc(node.file_path || 'unknown')}</span>${node.line ? ` <span class="muted">· Line ${node.line}</span>` : ''}</div>
        <div><strong>Qualified:</strong> <span class="mono muted">${esc(node.qualified_name || node.label)}</span></div>
      </div>
      <div class="panel-block">
        <h4>Details</h4>
        <p class="muted">${esc(node.summary || 'External, imported module, or offline-unloaded symbol.')}</p>
      </div>
    `;
  }

  function renderDrawerBody() {
    const d = state.selectedDetail;
    if (!d) return;
    const tab = state.activeDrawerTab;
    const body = $('drawerBody');

    if (tab === 'overview') {
      const paramRows = d.parameters.length
        ? `<table class="data-table">
             <thead><tr><th>Parameter</th><th>Type</th><th>Default Value</th><th>Required</th></tr></thead>
             <tbody>
               ${d.parameters.map((p) => `
                 <tr>
                   <td class="mono"><strong>${esc(p.name)}</strong></td>
                   <td class="mono muted">${esc(p.type_annotation || '—')}</td>
                   <td class="mono">${p.default_value ? `<span class="mini-pill pill-green">${esc(p.default_value)}</span>` : '<span class="muted">none</span>'}</td>
                   <td>${p.required ? '<span class="mini-pill pill-amber">Required</span>' : '<span class="mini-pill">Optional</span>'}</td>
                 </tr>`).join('')}
             </tbody>
           </table>`
        : '<p class="muted">No formal parameters declared.</p>';

      const decoratorsHtml = d.decorators && d.decorators.length
        ? `<div class="panel-block"><h4>Decorators / Attributes</h4><div class="arg-chips">${d.decorators.map((dec) => `<span class="arg-chip">${esc(dec)}</span>`).join('')}</div></div>`
        : '';

      const callersHtml = d.incoming_callers.length
        ? d.incoming_callers.map((c) => renderCallSiteCard(c, 'incoming')).join('')
        : '<p class="muted">No incoming callers detected inside this repository.</p>';

      const calleesHtml = d.outgoing_calls.length
        ? d.outgoing_calls.map((c) => renderCallSiteCard(c, 'outgoing')).join('')
        : '<p class="muted">No outgoing function calls inside this body.</p>';

      body.innerHTML = `
        <div class="drawer-file-banner">
          <div><strong>Source File:</strong> <span class="mono">${esc(d.file_path)}</span> <span class="muted">(Lines ${d.line}–${d.end_line})</span></div>
          <div><strong>Qualified Name:</strong> <span class="mono muted">${esc(d.qualified_name)}</span></div>
        </div>
        <div class="panel-block">
          <h4>Signature &amp; Return Type</h4>
          <div class="code-box">${esc(d.signature || d.name)}</div>
          ${d.return_type ? `<div style="margin-top:6px;font-size:11.5px;">Returns: <code class="mono">${esc(d.return_type)}</code></div>` : ''}
          ${d.route ? `<div style="margin-top:6px;"><span class="mini-pill pill-green">${esc(d.route.framework)}: ${esc(d.route.kind)} ${esc(d.route.path)}</span></div>` : ''}
        </div>
        ${decoratorsHtml}
        <div class="panel-block">
          <h4>Functionality / Docstring</h4>
          ${d.docstring ? `<div class="doc-box">${esc(d.docstring)}</div>` : '<p class="muted">No docstring / doc comment present.</p>'}
        </div>
        <div class="panel-block">
          <h4>Parameters &amp; Defaults (${d.parameters.length})</h4>
          ${paramRows}
        </div>
        <div class="panel-block">
          <h4>Incoming Callers — Arguments Passed In (${d.incoming_callers.length})</h4>
          ${callersHtml}
        </div>
        <div class="panel-block">
          <h4>Outgoing Calls — Arguments Passed Out (${d.outgoing_calls.length})</h4>
          ${calleesHtml}
        </div>
        ${d.validators && d.validators.length ? `
        <div class="panel-block">
          <h4>Input Validators &amp; Pydantic Schemas (${d.validators.length})</h4>
          ${d.validators.map((v) => `
            <div class="validator-card">
              <div class="call-card-head">
                <div>
                  <span class="mini-pill pill-purple">VALIDATOR</span>
                  <strong style="margin-left:6px;">${esc(v.schema_name)}</strong>
                  ${v.target_field ? `<span class="muted" style="margin-left:6px;">target: <code>${esc(v.target_field)}</code></span>` : ''}
                </div>
                <span class="mono muted">${esc(v.file_path)}:${v.line}</span>
              </div>
              <div class="code-box" style="margin-top:6px;font-size:11px;">${esc(v.rule_expression)}</div>
            </div>
          `).join('')}
        </div>` : ''}
      `;
    } else if (tab === 'conditions') {
      const list = d.conditions || [];
      body.innerHTML = `
        <div class="panel-block">
          <h4>Control Flow Conditions, Loops &amp; Exits (${list.length})</h4>
          ${list.length ? list.map((c) => `
            <div class="cond-card" style="margin-left:${Math.min(4, c.depth || 0) * 14}px;">
              <div class="call-card-head">
                <span class="mini-pill pill-amber">${esc(String(c.kind).toUpperCase())}</span>
                <span class="mono muted">line ${c.line}${c.end_line > c.line ? '-' + c.end_line : ''}</span>
              </div>
              ${c.condition ? `<div class="mono" style="margin-top:5px;"><strong>Condition:</strong> ${esc(c.condition)}</div>` : ''}
              ${c.outcome ? `<div class="mono muted" style="margin-top:4px;">→ ${esc(c.outcome)}</div>` : ''}
            </div>
          `).join('') : '<p class="muted">Linear function body — no branches, loops, or explicit early exits extracted.</p>'}
        </div>
      `;
    } else if (tab === 'database') {
      const ops = d.database_operations || [];
      body.innerHTML = `
        <div class="panel-block">
          <h4>SQL Queries, ORM Calls &amp; Expected Schema Data (${ops.length})</h4>
          ${ops.length ? ops.map((op) => `
            <div class="dbop-card">
              <div class="call-card-head">
                <div>
                  <span class="mini-pill ${op.is_write ? 'pill-red' : 'pill-blue'}">${esc(op.kind.toUpperCase())}</span>
                  <strong style="margin-left:5px;">${esc(op.table_or_model)}</strong>
                  ${op.matched_schema_name ? `<span class="muted">→ ${esc(op.matched_schema_name)}</span>` : ''}
                </div>
                <div>${confBadge(op.confidence)} <span class="mono muted">L${op.line}</span></div>
              </div>
              <div class="code-box" style="margin-top:7px;">${esc(op.raw_query)}</div>
              ${op.bound_parameters.length ? `<div class="arg-chips" style="margin-top:6px;"><span class="muted" style="font-size:11px;">Bound:</span> ${op.bound_parameters.map((bp) => `<span class="arg-chip">${esc(bp)}</span>`).join('')}</div>` : ''}
              ${op.expected_data.length ? `
                <div style="margin-top:8px;">
                  <div class="muted" style="font-size:11px;font-weight:600;margin-bottom:4px;">Expected Data According to Schema:</div>
                  <table class="data-table">
                    <thead><tr><th>Field</th><th>Type</th><th>Null</th><th>Default / Constraint</th></tr></thead>
                    <tbody>
                      ${op.expected_data.map((f) => `
                        <tr>
                          <td class="mono"><strong>${esc(f.name)}</strong></td>
                          <td class="mono">${esc(f.field_type || 'unknown')}</td>
                          <td>${f.nullable ? 'YES' : '<strong>NO</strong>'}</td>
                          <td class="mono">${esc([f.default_value ? `default=${f.default_value}` : '', f.constraint || ''].filter(Boolean).join(' · ') || '—')}</td>
                        </tr>`).join('')}
                    </tbody>
                  </table>
                </div>` : ''}
            </div>
          `).join('') : '<p class="muted">No SQL queries or ORM operations detected inside this function.</p>'}
        </div>
      `;
    } else if (tab === 'source') {
      const imp = d.impact;
      body.innerHTML = `
        ${imp ? `
          <div class="panel-block">
            <h4>Change Impact &amp; Blast Radius</h4>
            <div class="call-card">
              <div>Severity: <span class="mini-pill ${imp.severity === 'breaking' ? 'pill-red' : imp.severity === 'subsystem' ? 'pill-amber' : 'pill-green'}">${esc(imp.severity.toUpperCase())}</span> · Risk Score: <strong>${imp.risk_score.toFixed(1)}/100</strong></div>
              <div class="muted" style="margin-top:5px;">Direct callers: ${imp.direct_callers} · Transitive callers: ${imp.transitive_callers} · Affected tests: ${imp.affected_tests.length}</div>
              ${imp.recommended_test_command ? `<div class="code-box" style="margin-top:6px;">${esc(imp.recommended_test_command)}</div>` : ''}
            </div>
          </div>` : ''}
        <div class="panel-block">
          <h4>Authoritative Source Code (${esc(d.file_path)}:${d.line}-${d.end_line})</h4>
          <pre class="code-box">${esc(d.source_snippet || '// Source unavailable')}</pre>
        </div>
      `;
    }

    bindDrawerLinks();
  }

  function renderCallSiteCard(c, dir) {
    const argsHtml = c.passed_arguments && c.passed_arguments.length
      ? `<div class="arg-chips">${c.passed_arguments.map((a) => `
          <span class="arg-chip">${a.keyword ? `<span class="arg-kw">${esc(a.keyword)}=</span>` : ''}${esc(a.expression)}</span>
        `).join('')}</div>`
      : '<div class="muted" style="font-size:11px;margin-top:4px;">Called with () — 0 arguments passed</div>';

    const condHtml = c.condition
      ? `<div style="margin-top:5px;"><span class="cond-badge">[${esc(c.condition)}]</span></div>`
      : '';

    const titleEl = c.symbol_id
      ? `<button class="link-btn js-jump-sym" data-sym-id="${c.symbol_id}" type="button">${esc(c.qualified_name || c.name)}</button>`
      : `<span class="mono"><strong>${esc(c.receiver ? `${c.receiver}.${c.name}` : c.name)}</strong></span>`;

    return `
      <div class="call-card">
        <div class="call-card-head">
          ${titleEl}
          <div>${confBadge(c.confidence)} <span class="mono muted">${c.file_path ? esc(c.file_path) + ':' : 'L'}${c.line}</span></div>
        </div>
        ${condHtml}
        <div class="muted" style="font-size:10.5px;margin-top:2px;">${dir === 'incoming' ? 'Passed into this function:' : 'Arguments passed by this call:'}</div>
        ${argsHtml}
      </div>
    `;
  }

  function bindDrawerLinks() {
    document.querySelectorAll('.js-jump-sym').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const sid = Number(btn.dataset.symId);
        if (!sid) return;
        await jumpToSymbol(sid);
      });
    });
  }

  async function onCanvasNodeClicked(idx) {
    if (idx < 0 || idx >= canvasGraph.nodeCount) return;
    canvasGraph.selectedIndex = idx;
    state.inspectedEdgeUid = null;

    const trace = computeConnectedTrace({
      type: 'node',
      nodeId: String(idx),
      mode: state.traceMode,
      inAdj: state.inAdj,
      outAdj: state.outAdj,
      edgesByUid: state.edgesByUid,
    });
    if (trace) applyTraceState(trace);
    else scheduleCanvasRender();

    const symId = Number(canvasGraph.symbolId[idx]);
    const baseKind = canvasGraph.kind[idx] & 0x0f;
    const label = getLazyLabel(idx);
    const kindName = KIND_NAMES[baseKind] || 'function';

    if (baseKind === 4 || baseKind === 5) {
      if (!state.schemas && !SNAPSHOT) {
        try { state.schemas = await apiGet('/api/schemas'); } catch (_) {}
      }
      const schema = (state.schemas?.schemas || []).find((s) => s.name === label || s.table_name === label);
      openDatabaseNodeDrawer({
        label,
        node_kind: kindName,
        schema_id: schema ? schema.id : null,
      });
      return;
    }

    if (symId > 0) {
      await openSymbolOrEntryDrawer({
        id: `sym:${symId}`,
        symbol_id: symId,
        label,
        node_kind: kindName,
      });
    } else {
      openExternalNodeDrawer({
        id: `bin:${idx}`,
        label,
        node_kind: kindName,
        qualified_name: label,
        file_path: 'external / module',
        line: 1,
      });
    }
  }

  async function jumpToSymbol(symbolId) {
    if (canvasGraph.active && canvasGraph.symbolId) {
      const target = BigInt(symbolId);
      for (let i = 0; i < canvasGraph.nodeCount; i++) {
        if (canvasGraph.symbolId[i] === target) {
          centerOnPoint(canvasGraph.x[i] + CARD_W / 2, canvasGraph.y[i] + CARD_H / 2);
          await onCanvasNodeClicked(i);
          return;
        }
      }
    }
    const key = `sym:${symbolId}`;
    if (state.layoutNodes.has(key)) {
      const entry = state.layoutNodes.get(key);
      centerOnPoint(entry.x + CARD_W / 2, entry.y + (entry.h || CARD_H) / 2);
      await onNodeClicked(entry.node);
    } else if (!SNAPSHOT) {
      const det = await apiGet(`/api/symbol/${symbolId}`);
      state.selectedDetail = det;
      $('inspectorDrawer').classList.remove('hidden');
      $('drawerKindBadge').textContent = det.kind;
      $('drawerTitle').textContent = det.name;
      $('drawerSubtitle').textContent = `File: ${det.file_path} (L${det.line}-${det.end_line})`;
      $('setAsRootBtn').classList.remove('hidden');
      $('setAsRootBtn').onclick = () => setRootSymbol(symbolId);
      renderDrawerBody();
    }
  }

  function renderSchemas(payload) {
    const grid = $('schemaGrid');
    const filter = ($('schemaFilterInput').value || '').trim().toLowerCase();
    const list = (payload?.schemas || []).filter((s) => {
      if (!filter) return true;
      return (
        s.name.toLowerCase().includes(filter) ||
        (s.table_name && s.table_name.toLowerCase().includes(filter)) ||
        s.fields.some((f) => f.name.toLowerCase().includes(filter))
      );
    });

    if (!list.length) {
      grid.innerHTML = '<p class="muted">No database tables, SQLAlchemy/Django models, or Pydantic schemas matched.</p>';
      return;
    }

    const maxSchemas = 100; // bumped from 60 to 100; "Load More" for the rest
    const visibleList = list.slice(0, maxSchemas);
    let html = visibleList.map((s) => `<div class="schema-card">${renderSingleSchemaHtml(s)}</div>`).join('');
    if (list.length > maxSchemas) {
      html += `
        <div style="grid-column: 1 / -1; padding: 16px; text-align: center;">
          <p class="muted" style="margin-bottom:8px;">Showing ${maxSchemas} of ${list.length} schemas. Use the filter box above to narrow results.</p>
          <button class="btn btn-subtle" id="loadMoreSchemasBtn" type="button">Load More (${list.length - maxSchemas} remaining)</button>
        </div>`;
    }
    grid.innerHTML = html;
    bindDrawerLinks();

    const loadMoreBtn = $('loadMoreSchemasBtn');
    if (loadMoreBtn) {
      loadMoreBtn.addEventListener('click', () => {
        const extra = list.slice(maxSchemas).map((s) => `<div class="schema-card">${renderSingleSchemaHtml(s)}</div>`).join('');
        loadMoreBtn.parentElement.remove();
        grid.insertAdjacentHTML('beforeend', extra);
        bindDrawerLinks();
      });
    }
  }

  function renderSingleSchemaHtml(s) {
    const rows = s.fields.map((f) => {
      const badges = [];
      if (f.primary_key) badges.push('PK');
      if (f.unique) badges.push('UNIQUE');
      if (f.foreign_key) badges.push(`FK→${f.foreign_key}`);
      if (f.default_value) badges.push(`def=${f.default_value}`);
      return `
        <tr>
          <td class="mono"><strong>${esc(f.name)}</strong></td>
          <td class="mono">${esc(f.field_type || f.sql_type || '—')}</td>
          <td>${f.nullable ? 'YES' : '<strong>NO</strong>'}</td>
          <td class="mono muted">${esc(badges.join(', ') || '—')}</td>
        </tr>
      `;
    }).join('');

    const usersHtml = (arr, label, cls) => arr && arr.length
      ? `<div style="margin-top:8px;"><span class="mini-pill ${cls}">${label} (${arr.length})</span> <span style="font-size:11.5px;">${arr.map((u) => u.symbol_id ? `<button class="link-btn js-jump-sym" data-sym-id="${u.symbol_id}" type="button">${esc(u.name)}</button>` : esc(u.name)).join(' · ')}</span></div>`
      : '';

    return `
      <div class="schema-card-head">
        <div>
          <strong style="font-size:14px;">${esc(s.name)}</strong>
          ${s.table_name ? `<span class="mini-pill pill-blue" style="margin-left:6px;">table: ${esc(s.table_name)}</span>` : ''}
          <div class="mono muted" style="font-size:11px;margin-top:2px;">${esc(s.file_path)}:${s.line}</div>
        </div>
        <span class="mini-pill pill-purple">${esc(s.kind)}</span>
      </div>
      <table class="data-table">
        <thead><tr><th>Field</th><th>Type</th><th>Null</th><th>Constraints / Defaults</th></tr></thead>
        <tbody>${rows || '<tr><td colspan="4" class="muted">No columns extracted</td></tr>'}</tbody>
      </table>
      ${usersHtml(s.readers, 'Readers', 'pill-blue')}
      ${usersHtml(s.writers, 'Writers', 'pill-red')}
    `;
  }

  function renderEntrypoints(entries) {
    const el = $('entrypointList');
    if (!entries.length) {
      el.innerHTML = '<p class="muted">No explicit main(), route decorators, or __main__ blocks found yet.</p>';
      return;
    }
    const maxEntries = 100;
    const visibleEntries = entries.slice(0, maxEntries);
    let html = visibleEntries.map((e) => `
      <div class="entry-row" data-file="${esc(e.file_path)}" data-sym="${e.symbol_id}">
        <div>
          <span class="mini-pill ${e.entry_kind === 'Route' ? 'pill-green' : 'pill-blue'}">${esc(e.entry_kind)}</span>
          <strong style="margin-left:8px;">${esc(e.qualified_name)}</strong>
          ${e.route ? `<span class="mini-pill pill-green" style="margin-left:6px;">${esc(e.route.kind)} ${esc(e.route.path)}</span>` : ''}
        </div>
        <div class="mono muted">${esc(e.file_path)}:${e.line}</div>
      </div>
    `).join('');

    if (entries.length > maxEntries) {
      html += `
        <div style="padding: 12px; text-align: center;">
          <p class="muted" style="margin-bottom:8px;">Showing top ${maxEntries} of ${entries.length} entrypoints</p>
          <button class="btn btn-subtle" id="loadMoreEntriesBtn" type="button">Load More (${entries.length - maxEntries} remaining)</button>
        </div>`;
    }
    el.innerHTML = html;

    el.querySelectorAll('.entry-row').forEach((row) => {
      row.addEventListener('click', async () => {
        state.scope = 'file';
        if ($('scopeSelect')) $('scopeSelect').value = 'file';
        state.rootFile = row.dataset.file;
        state.rootSymbolId = Number(row.dataset.sym) || null;
        $('rootFileSelect').value = state.rootFile;
        $('clearRootSymbolBtn').classList.toggle('hidden', !state.rootSymbolId);
        switchView('workflow');
        await loadWorkflow(true);
      });
    });

    const loadMoreBtn = $('loadMoreEntriesBtn');
    if (loadMoreBtn) {
      loadMoreBtn.addEventListener('click', () => {
        const extra = entries.slice(maxEntries).map((e) => `
          <div class="entry-row" data-file="${esc(e.file_path)}" data-sym="${e.symbol_id}">
            <div>
              <span class="mini-pill ${e.entry_kind === 'Route' ? 'pill-green' : 'pill-blue'}">${esc(e.entry_kind)}</span>
              <strong style="margin-left:8px;">${esc(e.qualified_name)}</strong>
              ${e.route ? `<span class="mini-pill pill-green" style="margin-left:6px;">${esc(e.route.kind)} ${esc(e.route.path)}</span>` : ''}
            </div>
            <div class="mono muted">${esc(e.file_path)}:${e.line}</div>
          </div>
        `).join('');
        loadMoreBtn.parentElement.remove();
        el.insertAdjacentHTML('beforeend', extra);
        // Rebind click events on new rows
        el.querySelectorAll('.entry-row').forEach((row) => {
          if (!row._bound) {
            row._bound = true;
            row.addEventListener('click', async () => {
              state.scope = 'file';
              if ($('scopeSelect')) $('scopeSelect').value = 'file';
              state.rootFile = row.dataset.file;
              state.rootSymbolId = Number(row.dataset.sym) || null;
              $('rootFileSelect').value = state.rootFile;
              $('clearRootSymbolBtn').classList.toggle('hidden', !state.rootSymbolId);
              switchView('workflow');
              await loadWorkflow(true);
            });
          }
        });
      });
    }
  }

  function downloadOfflineMarkdown() {
    if (!SNAPSHOT) return;
    const ov = SNAPSHOT.overview || {};
    const wf = SNAPSHOT.workflow || {};
    const detailsMap = SNAPSHOT.symbolDetails || {};
    const schemas = (SNAPSHOT.schemas && SNAPSHOT.schemas.schemas) || [];
    const lines = [];
    const cell = (v) => String(v ?? '').replace(/\\/g, '\\\\').replace(/\r?\n/g, ' ').replace(/\|/g, '\\|');
    lines.push(`# ${ov.repo_name || 'Repository'} — Technical & Workflow Documentation`);
    lines.push('');
    lines.push(`> Revision \`r${ov.revision || 1}\` • Offline Snapshot Export`);
    lines.push('');
    lines.push('## Execution Workflow Diagram');
    lines.push('');
    lines.push('```mermaid');
    lines.push('flowchart LR');
    for (const n of (wf.nodes || []).slice(0, 120)) {
      const mid = `N_${String(n.id).replace(/[^A-Za-z0-9_]/g, '_')}`;
      lines.push(`  ${mid}["${String(n.label).replace(/"/g, '#quot;')} (${cell(n.file_path)}:${n.line || 1})"]`);
    }
    for (const e of (wf.edges || []).slice(0, 200)) {
      const s = `N_${String(e.source).replace(/[^A-Za-z0-9_]/g, '_')}`;
      const t = `N_${String(e.target).replace(/[^A-Za-z0-9_]/g, '_')}`;
      lines.push(`  ${s} -- "${cell(e.kind)}" --> ${t}`);
    }
    lines.push('```');
    lines.push('');
    lines.push('## Function Documentation');
    lines.push('');
    for (const d of Object.values(detailsMap)) {
      lines.push(`### \`${d.name}\` (\`${d.file_path}:${d.line}-${d.end_line}\`)`);
      lines.push('');
      if (d.docstring) lines.push(`> ${String(d.docstring).replace(/\r?\n/g, '\n> ')}\n`);
      if (d.parameters && d.parameters.length) {
        lines.push('| Parameter | Type | Required | Default |');
        lines.push('|---|---|---|---|');
        for (const p of d.parameters) {
          lines.push(`| \`${cell(p.name)}\` | \`${cell(p.type_annotation || '—')}\` | ${p.required ? 'Yes' : 'No'} | \`${cell(p.default_value || '—')}\` |`);
        }
        lines.push('');
      }
      if (d.conditions && d.conditions.length) {
        lines.push('| Line | Step | Condition | Outcome |');
        lines.push('|---|---|---|---|');
        for (const c of d.conditions) {
          lines.push(`| L${c.line} | \`${cell(c.kind)}\` | \`${cell(c.condition || '—')}\` | \`${cell(c.outcome || '—')}\` |`);
        }
        lines.push('');
      }
    }
    if (schemas.length) {
      lines.push('## Database Schemas');
      lines.push('');
      for (const s of schemas) {
        lines.push(`### \`${s.name}\` (\`${s.file_path}:${s.line}\`)`);
        lines.push('');
        lines.push('| Field | Column | Type | Null |');
        lines.push('|---|---|---|---|');
        for (const f of s.fields || []) {
          lines.push(`| \`${cell(f.name)}\` | \`${cell(f.column_name)}\` | \`${cell(f.field_type || f.sql_type || '—')}\` | ${f.nullable ? 'NULL' : 'NOT NULL'} |`);
        }
        lines.push('');
      }
    }
    const blob = new Blob([lines.join('\n')], { type: 'text/markdown;charset=utf-8' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'tarkik-technical-docs.md';
    a.click();
    // Revoke immediately to free memory
    URL.revokeObjectURL(a.href);
  }

  function setRootSymbol(symbolId) {
    state.rootSymbolId = symbolId;
    $('clearRootSymbolBtn').classList.remove('hidden');
    loadWorkflow(true);
  }

  async function switchView(viewName) {
    state.activeView = viewName;
    document.querySelectorAll('.tab-btn').forEach((b) => b.classList.toggle('active', b.dataset.view === viewName));
    document.querySelectorAll('.view-panel').forEach((p) => p.classList.toggle('active', p.id === `view-${viewName}`));
    if (viewName === 'schemas') {
      if (!state.schemas) {
        await loadSchemas();
      } else {
        renderSchemas(state.schemas);
      }
    } else if (viewName === 'entrypoints') {
      if (state.overview) {
        renderEntrypoints(state.overview.entrypoints || []);
      }
    } else if (viewName === 'workflow') {
      updateCachedVpRect();
      if (canvasGraph.active) {
        scheduleCanvasRender();
      } else {
        updateVirtualViewport();
      }
    }
  }

  function syncDotGrid() {
    const vp = $('viewport');
    if (!vp) return;
    let step = 22 * state.scale;
    while (step < 14) step *= 2;
    while (step > 56) step /= 2;
    const gx = ((state.tx % step) + step) % step;
    const gy = ((state.ty % step) + step) % step;
    const alpha = state.scale < 0.35
      ? Math.max(0, ((state.scale - 0.14) / (0.35 - 0.14)) * 0.16)
      : 0.16;
    vp.style.setProperty('--grid-size', `${step.toFixed(2)}px`);
    vp.style.setProperty('--grid-x', `${gx.toFixed(2)}px`);
    vp.style.setProperty('--grid-y', `${gy.toFixed(2)}px`);
    vp.style.setProperty('--grid-alpha', alpha.toFixed(3));
  }

  // ─── Camera Pan, Zoom & Minimap ───────────────────────────────────────────────
  function applyTransform() {
    if (!vdom.pendingTransform) {
      vdom.pendingTransform = true;
      requestAnimationFrame(() => {
        vdom.pendingTransform = false;
        $('zoomReadout').textContent = `${Math.round(state.scale * 100)}%`;
        syncDotGrid();
        if (canvasGraph.active) {
          renderCanvasFrame();
        } else {
          $('stage').style.transform = `translate(${state.tx}px, ${state.ty}px) scale(${state.scale})`;
          updateVirtualViewport();
        }
      });
    }
  }

  function zoomAt(factor, clientX, clientY) {
    const vpWidth = cachedVpRect.width || 1200;
    const vpHeight = cachedVpRect.height || 800;
    const cx = clientX !== undefined ? clientX : vpWidth / 2;
    const cy = clientY !== undefined ? clientY : vpHeight / 2;
    const prev = state.scale;
    const next = Math.min(2.4, Math.max(0.14, prev * factor));
    const ratio = next / prev;
    state.tx = cx - (cx - state.tx) * ratio;
    state.ty = cy - (cy - state.ty) * ratio;
    state.scale = next;
    applyTransform();
  }

  function fitToViewport() {
    updateCachedVpRect();
    const vpWidth = cachedVpRect.width || 1200;
    const vpHeight = cachedVpRect.height || 800;
    if (vpWidth < 10 || vpHeight < 10) return;
    const bw = Math.max(320, state.layoutBounds.width);
    const bh = Math.max(240, state.layoutBounds.height);
    const s = Math.min(1.05, Math.max(0.18, Math.min((vpWidth - 80) / bw, (vpHeight - 90) / bh)));
    state.scale = s;
    state.tx = 40;
    state.ty = 48;
    applyTransform();
  }

  function centerOnPoint(wx, wy) {
    const vpWidth = cachedVpRect.width || 1200;
    const vpHeight = cachedVpRect.height || 800;
    state.tx = vpWidth / 2 - wx * state.scale;
    state.ty = vpHeight / 2 - wy * state.scale;
    applyTransform();
  }

  function renderMinimap() {
    const canvas = $('minimapCanvas');
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    const w = canvas.width;
    const h = canvas.height;
    ctx.clearRect(0, 0, w, h);

    const bw = Math.max(1, state.layoutBounds.width);
    const bh = Math.max(1, state.layoutBounds.height);
    const ms = Math.min(w / bw, h / bh);

    if (canvasGraph.active) {
      const nw = Math.max(4, CARD_W * ms);
      const nh = Math.max(3, CARD_H * ms);
      for (let i = 0; i < canvasGraph.nodeCount; i++) {
        const kv = canvasGraph.kind[i];
        const baseKind = kv & 0x0f;
        const isEntry = (kv & 0x20) !== 0 || baseKind === 2 || baseKind === 3;
        ctx.fillStyle = (baseKind === 4 || baseKind === 5) ? '#39c5cf' : isEntry ? '#3fb950' : '#58a6ff';
        ctx.fillRect(canvasGraph.x[i] * ms, canvasGraph.y[i] * ms, nw, nh);
      }
    } else {
      for (const { node, x, y, h: nodeH } of state.layoutNodes.values()) {
        ctx.fillStyle = node.node_kind === 'database' ? '#39c5cf' : node.is_entrypoint ? '#3fb950' : '#58a6ff';
        ctx.fillRect(x * ms, y * ms, Math.max(4, CARD_W * ms), Math.max(3, (nodeH || CARD_H) * ms));
      }
    }

    updateMinimapBox();
  }

  function updateMinimapBox() {
    const box = $('minimapViewport');
    const canvas = $('minimapCanvas');
    if (!box || !canvas) return;
    const w = canvas.width;
    const h = canvas.height;
    const bw = Math.max(1, state.layoutBounds.width);
    const bh = Math.max(1, state.layoutBounds.height);
    const ms = Math.min(w / bw, h / bh);

    const vpWidth = cachedVpRect.width || 1200;
    const vpHeight = cachedVpRect.height || 800;
    const viewX = (-state.tx / state.scale) * ms;
    const viewY = (-state.ty / state.scale) * ms;
    const viewW = (vpWidth / state.scale) * ms;
    const viewH = (vpHeight / state.scale) * ms;

    box.style.left = `${Math.max(0, viewX)}px`;
    box.style.top = `${Math.max(0, viewY)}px`;
    box.style.width = `${Math.min(w, Math.max(10, viewW))}px`;
    box.style.height = `${Math.min(h, Math.max(10, viewH))}px`;
  }

  function bindUiEvents() {
    document.querySelectorAll('.tab-btn').forEach((btn) => {
      btn.addEventListener('click', () => switchView(btn.dataset.view));
    });

    if ($('scopeSelect')) {
      $('scopeSelect').addEventListener('change', (e) => {
        state.scope = e.target.value === 'project' ? 'project' : 'file';
        state.rootSymbolId = null;
        state.collapsedNodes.clear();
        $('clearRootSymbolBtn').classList.add('hidden');
        loadWorkflow(true);
      });
    }

    $('rootFileSelect').addEventListener('change', async (e) => {
      state.scope = 'file';
      if ($('scopeSelect')) $('scopeSelect').value = 'file';
      state.rootFile = e.target.value;
      state.rootSymbolId = null;
      state.collapsedNodes.clear();
      $('clearRootSymbolBtn').classList.add('hidden');
      if (!SNAPSHOT) {
        await apiGet(`/api/set-root?file=${encodeURIComponent(state.rootFile)}`);
      }
      await loadWorkflow(true);
    });

    $('clearRootSymbolBtn').addEventListener('click', () => {
      state.rootSymbolId = null;
      $('clearRootSymbolBtn').classList.add('hidden');
      loadWorkflow(true);
    });

    $('depthSelect').addEventListener('change', (e) => {
      state.depth = Number(e.target.value) || 4;
      loadWorkflow(true);
    });

    $('toggleDb').addEventListener('change', (e) => {
      state.includeDb = e.target.checked;
      loadWorkflow(false);
    });

    $('toggleUnresolved').addEventListener('change', (e) => {
      state.includeUnresolved = e.target.checked;
      loadWorkflow(false);
    });

    if ($('toggleCritical')) {
      $('toggleCritical').addEventListener('change', (e) => {
        state.highlightCritical = e.target.checked;
        if (canvasGraph.active) {
          scheduleCanvasRender();
        } else if (state.workflow) {
          renderWorkflow(state.workflow, false);
        }
      });
    }

    if ($('exportMdBtn')) {
      $('exportMdBtn').addEventListener('click', () => {
        if (SNAPSHOT) {
          downloadOfflineMarkdown();
          return;
        }
        const p = new URLSearchParams();
        p.set('scope', state.scope || 'file');
        if (state.rootFile) p.set('root_file', state.rootFile);
        p.set('depth', String(state.depth));
        window.location.href = `/api/export-md?${p.toString()}`;
      });
    }

    $('exportBtn').addEventListener('click', () => {
      const p = new URLSearchParams();
      p.set('scope', state.scope || 'file');
      if (state.rootFile) p.set('root_file', state.rootFile);
      p.set('depth', String(state.depth));
      window.location.href = `/api/export?${p.toString()}`;
    });

    $('schemaFilterInput').addEventListener('input', () => renderSchemas(state.schemas));

    // Drawer controls
    $('closeDrawerBtn').addEventListener('click', () => $('inspectorDrawer').classList.add('hidden'));
    document.querySelectorAll('.dtab').forEach((t) => {
      t.addEventListener('click', () => {
        state.activeDrawerTab = t.dataset.dtab;
        document.querySelectorAll('.dtab').forEach((x) => x.classList.toggle('active', x === t));
        renderDrawerBody();
      });
    });

    // Zoom toolbar
    $('zoomInBtn').addEventListener('click', () => zoomAt(1.22));
    $('zoomOutBtn').addEventListener('click', () => zoomAt(0.82));
    $('zoomFitBtn').addEventListener('click', fitToViewport);
    $('zoomResetBtn').addEventListener('click', () => {
      state.scale = 1;
      state.tx = 40;
      state.ty = 48;
      applyTransform();
    });

    // Trace Pill controls
    if ($('traceModeBtn')) {
      $('traceModeBtn').addEventListener('click', () => toggleTraceMode());
    }
    if ($('fitTraceBtn')) {
      $('fitTraceBtn').addEventListener('click', () => fitTraceToViewport());
    }
    if ($('clearTraceBtn')) {
      $('clearTraceBtn').addEventListener('click', () => clearTrace(false));
    }

    // Delegated SVG wire interactions on #edgeLayer (NOT #edgePathsGroup)
    const edgeLayer = $('edgeLayer');
    if (edgeLayer) {
      edgeLayer.addEventListener('click', (e) => {
        if (state.panMoved) return;
        const grp = e.target.closest('.wf-edge-group');
        if (!grp) return;
        e.stopPropagation();
        const uid = Number(grp.dataset.uid);
        const edge = state.edgesByUid.get(uid);
        if (edge) onEdgeClicked(edge);
      });
      edgeLayer.addEventListener('pointerover', (e) => {
        const grp = e.target.closest('.wf-edge-group');
        if (!grp) return;
        const uid = Number(grp.dataset.uid);
        const edge = state.edgesByUid.get(uid);
        if (edge) showEdgeTooltip(e, edge);
      });
      edgeLayer.addEventListener('pointermove', (e) => {
        const grp = e.target.closest('.wf-edge-group');
        if (!grp) {
          hideEdgeTooltip();
          return;
        }
        moveEdgeTooltip(e);
      });
      edgeLayer.addEventListener('pointerout', (e) => {
        const grp = e.target.closest('.wf-edge-group');
        if (!grp) return;
        if (!e.relatedTarget || !grp.contains(e.relatedTarget)) {
          hideEdgeTooltip();
        }
      });
    }

    // Pan & wheel zoom on viewport (pointer events)
    const vp = $('viewport');
    vp.addEventListener('wheel', (e) => {
      e.preventDefault();
      hideEdgeTooltip();
      zoomAt(e.deltaY < 0 ? 1.12 : 0.89, e.clientX, e.clientY);
    }, { passive: false });

    vp.addEventListener('pointerdown', (e) => {
      hideEdgeTooltip();
      if (e.button !== 0) return;
      if (e.target.closest('.wf-node, .zoom-toolbar, .minimap-wrap, #tracePill, #discoverHint')) return;
      state.isPanning = true;
      state.panStartX = e.clientX - state.tx;
      state.panStartY = e.clientY - state.ty;
      state.panMoved = false;
      state.panDownX = e.clientX;
      state.panDownY = e.clientY;
      vp.classList.add('is-panning');
      vp.classList.add('panning');
    });

    function processCanvasHover(e) {
      const canvas = $('graphCanvas');
      if (!canvas || !canvasGraph.active) return;
      const hitNode = hitTestCanvas(e.clientX, e.clientY);
      if (hitNode !== canvasGraph.hoveredIndex) {
        canvasGraph.hoveredIndex = hitNode;
        scheduleCanvasRender();
      }
      if (hitNode >= 0) {
        canvas.style.cursor = 'pointer';
        hideEdgeTooltip();
        const label = getLazyLabel(hitNode);
        const baseKind = canvasGraph.kind[hitNode] & 0x0f;
        showNodeTooltip(e, {
          label,
          node_kind: KIND_NAMES[baseKind] || 'symbol',
          file_path: '',
          line: 1,
          qualified_name: '',
          param_count: 0,
          default_param_count: 0,
          db_read_count: 0,
          db_write_count: 0,
          condition_count: 0,
        });
        return;
      }

      hideNodeTooltip();
      const wx = (e.clientX - cachedVpRect.left - state.tx) / state.scale;
      const wy = (e.clientY - cachedVpRect.top - state.ty) / state.scale;
      const hitEdge = hitTestCanvasEdge(wx, wy);
      if (hitEdge !== canvasGraph.hoveredEdgeIdx) {
        canvasGraph.hoveredEdgeIdx = hitEdge;
      }
      if (hitEdge >= 0) {
        canvas.style.cursor = 'pointer';
        const edge = state.edgesByUid.get(hitEdge);
        if (edge) showEdgeTooltip(e, edge);
      } else {
        canvas.style.cursor = 'grab';
        hideEdgeTooltip();
      }
    }

    window.addEventListener('pointermove', (e) => {
      if (state.isPanning) {
        if (Math.hypot(e.clientX - state.panDownX, e.clientY - state.panDownY) > 4) {
          state.panMoved = true;
        }
        state.tx = e.clientX - state.panStartX;
        state.ty = e.clientY - state.panStartY;
        applyTransform();
        return;
      }
      if (canvasGraph.active && e.target === $('graphCanvas')) {
        state.lastCanvasPointer = { clientX: e.clientX, clientY: e.clientY };
        if (!state.canvasHoverRafPending) {
          state.canvasHoverRafPending = true;
          requestAnimationFrame(() => {
            state.canvasHoverRafPending = false;
            if (state.lastCanvasPointer) {
              processCanvasHover(state.lastCanvasPointer);
            }
          });
        }
      }
    });

    function finishPan(e, cancelled) {
      const wasPanning = state.isPanning;
      const moved = state.panMoved;
      state.isPanning = false;
      vp.classList.remove('is-panning');
      vp.classList.remove('panning');
      if (cancelled || !wasPanning || moved) return;

      if (canvasGraph.active && e.target === $('graphCanvas')) {
        const hitNode = hitTestCanvas(e.clientX, e.clientY);
        if (hitNode >= 0) {
          onCanvasNodeClicked(hitNode);
          return;
        }
        const wx = (e.clientX - cachedVpRect.left - state.tx) / state.scale;
        const wy = (e.clientY - cachedVpRect.top - state.ty) / state.scale;
        const hitEdge = hitTestCanvasEdge(wx, wy);
        if (hitEdge >= 0) {
          const edge = state.edgesByUid.get(hitEdge);
          if (edge) onEdgeClicked(edge);
          return;
        }
        if (state.trace) clearTrace(false);
      } else if (!e.target.closest('.wf-node, .wf-edge-group, .zoom-toolbar, .minimap-wrap, #tracePill, #discoverHint')) {
        if (state.trace) clearTrace(false);
      }
    }

    window.addEventListener('pointerup', (e) => finishPan(e, false));
    window.addEventListener('pointercancel', (e) => finishPan(e, true));

    // Copy Qualified Name to Clipboard
    if ($('copyQnBtn')) {
      $('copyQnBtn').addEventListener('click', () => {
        let text = '';
        if (state.selectedDetail) {
          text = state.selectedDetail.qualified_name || state.selectedDetail.name || '';
        } else if (state.selectedNodeId) {
          const lnode = state.layoutNodes.get(state.selectedNodeId);
          if (lnode) {
            text = lnode.node.qualified_name || lnode.node.label || '';
          }
        }
        if (text && navigator.clipboard) {
          navigator.clipboard.writeText(text).then(() => {
            const btn = $('copyQnBtn');
            const orig = btn.textContent;
            btn.textContent = '✓ Copied!';
            btn.classList.add('copy-flash');
            setTimeout(() => {
              btn.textContent = orig;
              btn.classList.remove('copy-flash');
            }, 1200);
          });
        }
      });
    }

    // Minimap Interactive Pan & Click-to-Center
    const mmWrap = $('minimapWrap');
    if (mmWrap) {
      let mmActive = false;
      function panFromMinimap(e) {
        const rect = mmWrap.getBoundingClientRect();
        const clickX = e.clientX - rect.left;
        const clickY = e.clientY - rect.top;
        const bw = Math.max(1, state.layoutBounds.width);
        const bh = Math.max(1, state.layoutBounds.height);
        const ms = Math.min(rect.width / bw, rect.height / bh);
        const wx = clickX / ms;
        const wy = clickY / ms;
        centerOnPoint(wx, wy);
      }
      mmWrap.addEventListener('mousedown', (e) => {
        mmActive = true;
        panFromMinimap(e);
      });
      window.addEventListener('mousemove', (e) => {
        if (mmActive) panFromMinimap(e);
      });
      window.addEventListener('mouseup', () => {
        mmActive = false;
      });
    }

    // Live Search
    let searchTimer = null;
    $('searchInput').addEventListener('input', (e) => {
      clearTimeout(searchTimer);
      const q = e.target.value.trim();
      const dd = $('searchResults');
      if (!q) {
        dd.classList.add('hidden');
        return;
      }
      searchTimer = setTimeout(async () => {
        if (SNAPSHOT) return;
        const hits = await apiGet(`/api/search?q=${encodeURIComponent(q)}&limit=15`);
        if (!hits.length) {
          dd.innerHTML = '<div class="search-item muted">No matching symbols or tables</div>';
        } else {
          dd.innerHTML = hits.map((h) => `
            <div class="search-item" data-type="${esc(h.hit_type)}" data-sym="${h.symbol_id || 0}" data-schema="${h.schema_id || 0}">
              <div class="search-item-title">
                <span>${esc(h.name)}</span>
                <span class="mini-pill pill-blue">${esc(h.kind)}</span>
              </div>
              <div class="search-item-meta">${esc(h.file_path)}:${h.line}</div>
            </div>
          `).join('');
          dd.querySelectorAll('.search-item').forEach((item) => {
            item.addEventListener('click', async () => {
              dd.classList.add('hidden');
              const symId = Number(item.dataset.sym);
              if (symId) {
                switchView('workflow');
                await jumpToSymbol(symId);
              } else {
                switchView('schemas');
              }
            });
          });
        }
        dd.classList.remove('hidden');
      }, 150);
    });

    document.addEventListener('click', (e) => {
      if (!e.target.closest('.search-wrap')) {
        $('searchResults').classList.add('hidden');
      }
    });

    document.addEventListener('keydown', (e) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const active = document.activeElement;
      const tag = active ? active.tagName : '';
      const isEditing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (active && active.isContentEditable);

      if (e.key === 'Escape') {
        hideEdgeTooltip();
        $('inspectorDrawer').classList.add('hidden');
        $('searchResults').classList.add('hidden');
        if (state.trace) clearTrace(false);
        return;
      }

      if (isEditing) return;

      if (e.key === '/') {
        e.preventDefault();
        $('searchInput').focus();
      } else if (e.key === 'f' || e.key === 'F') {
        if (state.trace) fitTraceToViewport();
        else fitToViewport();
      } else if (e.key === 'h' || e.key === 'H') {
        toggleTraceMode();
      } else if (e.key === '[') {
        cycleParallelEdge(-1);
      } else if (e.key === ']') {
        cycleParallelEdge(1);
      }
    });
  }

  if (typeof document !== 'undefined') {
    init().catch((err) => {
      console.error('Tarkik Explorer init failed:', err);
      const rs = $('repoStats');
      if (rs) rs.textContent = `Error: ${err.message}`;
    });
  }

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = { computeConnectedTrace, hitTestCanvasEdge, computeEdgeBezier };
  }
})();
