'use strict';

// Assert host little-endianness once at startup; DataView fallback is used if false.
const IS_LE = new Uint8Array(new Uint32Array([1]).buffer)[0] === 1;

const MAGIC_0 = 0x54; // 'T'
const MAGIC_1 = 0x52; // 'R'
const MAGIC_2 = 0x4b; // 'K'
const MAGIC_3 = 0x31; // '1'
const SUPPORTED_VERSION = 1;
const HEADER_BYTES = 32;

const CARD_W = 272;
const CARD_H = 128;
const DEFAULT_CELL_SIZE = 256;
const MAX_GRID_CELLS = 65536;

function validateHeader(buf, expectedRev) {
  if (!buf || buf.byteLength < HEADER_BYTES) {
    return { valid: false, reason: 'buffer too small' };
  }
  const u8 = new Uint8Array(buf, 0, 4);
  if (u8[0] !== MAGIC_0 || u8[1] !== MAGIC_1 || u8[2] !== MAGIC_2 || u8[3] !== MAGIC_3) {
    return { valid: false, reason: 'invalid magic' };
  }
  const dv = new DataView(buf, 0, HEADER_BYTES);
  const version = dv.getUint16(4, true);
  if (version !== SUPPORTED_VERSION) {
    return { valid: false, reason: `unsupported version ${version}` };
  }
  const flags = dv.getUint16(6, true);
  const rev = Number(dv.getBigUint64(8, true));
  if (expectedRev !== undefined && expectedRev !== null && rev !== Number(expectedRev)) {
    return { valid: false, reason: `stale revision ${rev} != ${expectedRev}` };
  }
  const nodeCount = dv.getUint32(16, true);
  const edgeCount = dv.getUint32(20, true);
  const stringPoolLen = dv.getUint32(24, true);
  const expectedLen = HEADER_BYTES + nodeCount * 30 + edgeCount * 9 + stringPoolLen;
  if (buf.byteLength < expectedLen) {
    return { valid: false, reason: `truncated body (${buf.byteLength} < ${expectedLen})` };
  }
  return {
    valid: true,
    version,
    flags,
    rev,
    nodeCount,
    edgeCount,
    stringPoolLen,
  };
}

function normalizeToLittleEndianBuffer(buf, meta) {
  if (IS_LE) return buf;
  // Big-endian host fallback: decode via DataView into a fresh LE-laid-out ArrayBuffer
  // (main thread uses IS_LE too, or DataView; normalizing keeps views consistent).
  const out = new ArrayBuffer(buf.byteLength);
  const srcDv = new DataView(buf);
  const dstDv = new DataView(out);
  const n = meta.nodeCount;
  const e = meta.edgeCount;
  const s = meta.stringPoolLen;

  new Uint8Array(out, 0, HEADER_BYTES).set(new Uint8Array(buf, 0, HEADER_BYTES));

  let off = HEADER_BYTES;
  for (let i = 0; i < n; i++, off += 8) {
    dstDv.setBigUint64(off, srcDv.getBigUint64(off, true), IS_LE);
  }
  for (let i = 0; i < n * 2; i++, off += 4) {
    dstDv.setFloat32(off, srcDv.getFloat32(off, true), IS_LE);
  }
  for (let i = 0; i < n * 3 + e * 2; i++, off += 4) {
    dstDv.setUint32(off, srcDv.getUint32(off, true), IS_LE);
  }
  const tailLen = n * 2 + e + s;
  new Uint8Array(out, off, tailLen).set(new Uint8Array(buf, off, tailLen));
  return out;
}

function buildSpatialGrid(xArr, yArr, nodeCount) {
  if (nodeCount === 0) {
    return {
      minX: 0,
      minY: 0,
      cellSize: DEFAULT_CELL_SIZE,
      gridCols: 1,
      gridRows: 1,
      cellOffsets: new Uint32Array(2),
      cellNodes: new Uint32Array(0),
      bounds: { width: 1200, height: 800 },
    };
  }

  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;

  for (let i = 0; i < nodeCount; i++) {
    const nx = xArr[i];
    const ny = yArr[i];
    if (nx < minX) minX = nx;
    if (ny < minY) minY = ny;
    if (nx + CARD_W > maxX) maxX = nx + CARD_W;
    if (ny + CARD_H > maxY) maxY = ny + CARD_H;
  }

  const spanW = Math.max(1, maxX - minX);
  const spanH = Math.max(1, maxY - minY);
  let cellSize = DEFAULT_CELL_SIZE;
  let gridCols = Math.max(1, Math.ceil(spanW / cellSize));
  let gridRows = Math.max(1, Math.ceil(spanH / cellSize));

  while (gridCols * gridRows > MAX_GRID_CELLS) {
    cellSize *= 2;
    gridCols = Math.max(1, Math.ceil(spanW / cellSize));
    gridRows = Math.max(1, Math.ceil(spanH / cellSize));
  }

  const numCells = gridCols * gridRows;
  const counts = new Uint32Array(numCells);

  // Pass 1: count cell memberships
  let totalRefs = 0;
  for (let i = 0; i < nodeCount; i++) {
    const nx = xArr[i];
    const ny = yArr[i];
    const cx0 = Math.max(0, Math.min(gridCols - 1, Math.floor((nx - minX) / cellSize)));
    const cy0 = Math.max(0, Math.min(gridRows - 1, Math.floor((ny - minY) / cellSize)));
    const cx1 = Math.max(0, Math.min(gridCols - 1, Math.floor((nx + CARD_W - minX) / cellSize)));
    const cy1 = Math.max(0, Math.min(gridRows - 1, Math.floor((ny + CARD_H - minY) / cellSize)));

    for (let cy = cy0; cy <= cy1; cy++) {
      const rowBase = cy * gridCols;
      for (let cx = cx0; cx <= cx1; cx++) {
        counts[rowBase + cx]++;
        totalRefs++;
      }
    }
  }

  // Prefix sum -> cellOffsets
  const cellOffsets = new Uint32Array(numCells + 1);
  for (let c = 0; c < numCells; c++) {
    cellOffsets[c + 1] = cellOffsets[c] + counts[c];
  }

  // Pass 2: populate flat CSR cellNodes
  const cellNodes = new Uint32Array(totalRefs);
  const cursor = new Uint32Array(cellOffsets);

  for (let i = 0; i < nodeCount; i++) {
    const nx = xArr[i];
    const ny = yArr[i];
    const cx0 = Math.max(0, Math.min(gridCols - 1, Math.floor((nx - minX) / cellSize)));
    const cy0 = Math.max(0, Math.min(gridRows - 1, Math.floor((ny - minY) / cellSize)));
    const cx1 = Math.max(0, Math.min(gridCols - 1, Math.floor((nx + CARD_W - minX) / cellSize)));
    const cy1 = Math.max(0, Math.min(gridRows - 1, Math.floor((ny + CARD_H - minY) / cellSize)));

    for (let cy = cy0; cy <= cy1; cy++) {
      const rowBase = cy * gridCols;
      for (let cx = cx0; cx <= cx1; cx++) {
        const cellIdx = rowBase + cx;
        cellNodes[cursor[cellIdx]++] = i;
      }
    }
  }

  return {
    minX,
    minY,
    cellSize,
    gridCols,
    gridRows,
    cellOffsets,
    cellNodes,
    bounds: {
      width: Math.max(800, maxX + 96),
      height: Math.max(500, maxY + 80),
    },
  };
}

// ─── OPFS / IndexedDB Cache Persistence ──────────────────────────────────────

function sanitizeCacheKey(key) {
  return String(key || 'default').replace(/[^a-zA-Z0-9._-]/g, '_').slice(0, 120);
}

async function persistToCache(cacheKey, bufCopy) {
  if (!cacheKey || !bufCopy) return;
  const safeName = `trk1_${sanitizeCacheKey(cacheKey)}.bin`;
  try {
    if (self.navigator && navigator.storage && typeof navigator.storage.getDirectory === 'function') {
      const root = await navigator.storage.getDirectory();
      const fh = await root.getFileHandle(safeName, { create: true });
      const writable = await fh.createWritable();
      await writable.write(bufCopy);
      await writable.close();
      return;
    }
  } catch (_) {
    // Fall through to IndexedDB
  }

  try {
    if (typeof indexedDB !== 'undefined') {
      await new Promise((resolve) => {
        const req = indexedDB.open('tarkik_bin_cache', 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains('frames')) {
            db.createObjectStore('frames');
          }
        };
        req.onsuccess = () => {
          try {
            const db = req.result;
            const tx = db.transaction('frames', 'readwrite');
            tx.objectStore('frames').put(bufCopy, safeName);
            tx.oncomplete = () => {
              db.close();
              resolve();
            };
            tx.onerror = () => {
              db.close();
              resolve();
            };
          } catch (_) {
            resolve();
          }
        };
        req.onerror = () => resolve();
      });
    }
  } catch (_) {
    // Ignore cache persistence errors
  }
}

async function readFromCache(cacheKey, expectedRev) {
  if (!cacheKey) return null;
  const safeName = `trk1_${sanitizeCacheKey(cacheKey)}.bin`;
  try {
    if (self.navigator && navigator.storage && typeof navigator.storage.getDirectory === 'function') {
      const root = await navigator.storage.getDirectory();
      const fh = await root.getFileHandle(safeName);
      const file = await fh.getFile();
      const buf = await file.arrayBuffer();
      if (validateHeader(buf, expectedRev).valid) {
        return buf;
      }
    }
  } catch (_) {
    // Cache miss or OPFS unavailable
  }

  try {
    if (typeof indexedDB !== 'undefined') {
      const buf = await new Promise((resolve) => {
        const req = indexedDB.open('tarkik_bin_cache', 1);
        req.onupgradeneeded = () => {
          const db = req.result;
          if (!db.objectStoreNames.contains('frames')) {
            db.createObjectStore('frames');
          }
        };
        req.onsuccess = () => {
          try {
            const db = req.result;
            const tx = db.transaction('frames', 'readonly');
            const getReq = tx.objectStore('frames').get(safeName);
            getReq.onsuccess = () => {
              db.close();
              resolve(getReq.result || null);
            };
            getReq.onerror = () => {
              db.close();
              resolve(null);
            };
          } catch (_) {
            resolve(null);
          }
        };
        req.onerror = () => resolve(null);
      });
      if (buf && validateHeader(buf, expectedRev).valid) {
        return buf;
      }
    }
  } catch (_) {
    // Ignore
  }
  return null;
}

function decodeAndBuildResponse(rawBuf, requestId, cacheKey, skipPersist) {
  const meta = validateHeader(rawBuf);
  if (!meta.valid) {
    self.postMessage({
      type: 'error',
      requestId,
      error: `Invalid TRK1 binary frame: ${meta.reason}`,
    });
    return;
  }

  const buf = normalizeToLittleEndianBuffer(rawBuf, meta);
  const n = meta.nodeCount;
  const xOff = HEADER_BYTES + n * 8;
  const yOff = xOff + n * 4;
  const xArr = new Float32Array(buf, xOff, n);
  const yArr = new Float32Array(buf, yOff, n);

  const grid = buildSpatialGrid(xArr, yArr, n);

  // Copy before transferring `buf` so background OPFS/IndexedDB write never reads a detached buffer.
  if (!skipPersist && cacheKey) {
    const copy = buf.slice(0);
    persistToCache(cacheKey, copy);
  }

  self.postMessage(
    {
      type: 'decoded',
      requestId,
      isLe: IS_LE,
      rev: meta.rev,
      flags: meta.flags,
      nodeCount: meta.nodeCount,
      edgeCount: meta.edgeCount,
      stringPoolLen: meta.stringPoolLen,
      buf,
      minX: grid.minX,
      minY: grid.minY,
      cellSize: grid.cellSize,
      gridCols: grid.gridCols,
      gridRows: grid.gridRows,
      cellOffsets: grid.cellOffsets,
      cellNodes: grid.cellNodes,
      bounds: grid.bounds,
    },
    [buf, grid.cellOffsets.buffer, grid.cellNodes.buffer]
  );
}

self.onmessage = async (ev) => {
  const msg = ev.data;
  if (!msg) return;

  if (msg.type === 'decode') {
    decodeAndBuildResponse(msg.buf, msg.requestId, msg.cacheKey, false);
  } else if (msg.type === 'read_cache') {
    const cachedBuf = await readFromCache(msg.cacheKey, msg.expectedRev);
    if (cachedBuf) {
      decodeAndBuildResponse(cachedBuf, msg.requestId, msg.cacheKey, true);
    } else {
      self.postMessage({ type: 'cache_miss', requestId: msg.requestId });
    }
  }
};
