(() => {
  'use strict';

  const SNAPSHOT = window.__TARKIK_SNAPSHOT__ || null;

  const state = {
    overview: null,
    workflow: null,
    schemas: null,
    selectedNodeId: null,
    selectedDetail: null,
    activeView: 'workflow',
    activeDrawerTab: 'overview',
    rootFile: null,
    rootSymbolId: null,
    depth: 4,
    includeDb: true,
    includeUnresolved: false,
    collapsedNodes: new Set(),
    hiddenSubtree: new Set(),
    // Camera transform
    scale: 1,
    tx: 48,
    ty: 56,
    isPanning: false,
    panStartX: 0,
    panStartY: 0,
    layoutNodes: new Map(),
    layoutBounds: { width: 1200, height: 800 },
  };

  const CARD_W = 256;
  const CARD_H = 118;
  const COL_GAP = 105;
  const ROW_GAP = 26;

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

  // Initialization
  async function init() {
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
    const overview = await apiGet('/api/overview');
    state.overview = overview;
    if (!state.rootFile) {
      state.rootFile = overview.active_root_file || overview.all_files[0] || '';
    }
    populateOverview(overview);

    await Promise.all([
      loadWorkflow(fitCamera),
      loadSchemas(),
    ]);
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
      for (const f of others) {
        optHtml.push(`<option value="${esc(f)}">${esc(f)}</option>`);
      }
      optHtml.push('</optgroup>');
    }

    sel.innerHTML = optHtml.join('');
    if (prevVal) sel.value = prevVal;

    renderEntrypoints(ov.entrypoints || []);
  }

  async function loadWorkflow(fitCamera = false) {
    if (SNAPSHOT) {
      renderWorkflow(SNAPSHOT.workflow, fitCamera);
      return;
    }
    const params = new URLSearchParams();
    if (state.rootFile) params.set('root_file', state.rootFile);
    if (state.rootSymbolId) params.set('root_symbol', String(state.rootSymbolId));
    params.set('depth', String(state.depth));
    params.set('include_db', state.includeDb ? 'true' : 'false');
    params.set('include_unresolved', state.includeUnresolved ? 'true' : 'false');

    const wf = await apiGet(`/api/workflow?${params.toString()}`);
    state.workflow = wf;
    renderWorkflow(wf, fitCamera);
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

  function renderWorkflow(wf, fitCamera) {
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

    // Group nodes into vertical layer columns
    const columns = new Map();
    for (const n of nodes) {
      if (!columns.has(n.layer)) columns.set(n.layer, []);
      columns.get(n.layer).push(n);
    }

    const sortedLayers = Array.from(columns.keys()).sort((a, b) => a - b);
    state.layoutNodes.clear();

    let maxY = 200;
    let maxX = 400;

    sortedLayers.forEach((layer, colIdx) => {
      const colNodes = columns.get(layer);
      // Keep DB nodes grouped neatly at bottom of their column
      colNodes.sort((a, b) => {
        const aDb = a.node_kind === 'database' ? 1 : 0;
        const bDb = b.node_kind === 'database' ? 1 : 0;
        if (aDb !== bDb) return aDb - bDb;
        return (a.line || 0) - (b.line || 0);
      });

      const x = 40 + colIdx * (CARD_W + COL_GAP);
      colNodes.forEach((node, rowIdx) => {
        const y = 40 + rowIdx * (CARD_H + ROW_GAP);
        state.layoutNodes.set(node.id, { node, x, y });
        maxY = Math.max(maxY, y + CARD_H + 80);
      });
      maxX = Math.max(maxX, x + CARD_W + 80);
    });

    state.layoutBounds = { width: maxX, height: maxY };

    // Render nodes
    const nodeLayer = $('nodeLayer');
    nodeLayer.innerHTML = '';

    for (const { node, x, y } of state.layoutNodes.values()) {
      const el = document.createElement('div');
      el.className = 'wf-node';
      if (node.is_entrypoint || node.route) el.classList.add('kind-entrypoint');
      if (node.node_kind === 'database') el.classList.add('kind-database');
      if (node.node_kind === 'external') el.classList.add('kind-external');
      if (node.id === state.selectedNodeId) el.classList.add('selected');
      el.style.left = `${x}px`;
      el.style.top = `${y}px`;
      el.dataset.nodeId = node.id;

      const badges = [];
      if (node.route) {
        badges.push(`<span class="mini-pill pill-green">${esc(node.route.kind)} ${esc(node.route.path)}</span>`);
      } else if (node.is_entrypoint) {
        badges.push('<span class="mini-pill pill-green">ROOT</span>');
      }
      if (node.is_async) badges.push('<span class="mini-pill pill-purple">async</span>');
      if (node.param_count > 0 && node.node_kind !== 'database') {
        const pTxt = node.default_param_count > 0
          ? `${node.param_count} params (${node.default_param_count} def)`
          : `${node.param_count} params`;
        badges.push(`<span class="mini-pill pill-blue">${esc(pTxt)}</span>`);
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

      el.innerHTML = `
        <div class="wf-node-head">
          <span class="wf-node-title" title="${esc(node.qualified_name)}">${esc(node.label)}</span>
          ${confBadge(node.confidence)}
        </div>
        <div class="wf-node-file" title="${esc(node.file_path)}:${node.line}">${esc(node.file_path)}:${node.line || 1}</div>
        <div class="wf-badge-row">${badges.join('')}</div>
        ${node.summary ? `<div class="wf-node-summary">${esc(node.summary)}</div>` : ''}
        <div class="wf-node-actions">
          <span>L${node.layer} · ${node.callee_count} out / ${node.caller_count} in</span>
          <div style="display:flex;gap:4px;">
            ${canCollapse ? `<button class="node-btn js-collapse" type="button">${isCollapsed ? '+ Show' : '− Hide'}</button>` : ''}
            ${node.has_more_children ? '<button class="node-btn js-deeper" type="button">+ Deeper</button>' : ''}
          </div>
        </div>
      `;

      el.addEventListener('click', (ev) => {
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

      nodeLayer.appendChild(el);
    }

    // Render SVG edges
    const svg = $('edgeLayer');
    svg.setAttribute('width', String(maxX));
    svg.setAttribute('height', String(maxY));

    const defs = `
      <defs>
        <marker id="arrow-green" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#3fb950"/>
        </marker>
        <marker id="arrow-amber" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#d29922"/>
        </marker>
        <marker id="arrow-cyan" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#39c5cf"/>
        </marker>
        <marker id="arrow-red" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#f85149"/>
        </marker>
        <marker id="arrow-purple" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#bc8cff"/>
        </marker>
        <marker id="arrow-gray" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto">
          <path d="M 0 1 L 10 5 L 0 9 z" fill="#6e7681"/>
        </marker>
      </defs>
    `;

    const paths = [];
    for (const edge of edges) {
      const sPos = state.layoutNodes.get(edge.source);
      const tPos = state.layoutNodes.get(edge.target);
      if (!sPos || !tPos) continue;

      const x1 = sPos.x + CARD_W;
      const y1 = sPos.y + CARD_H * 0.45;
      const x2 = tPos.x;
      const y2 = tPos.y + CARD_H * 0.45;

      let d;
      if (edge.is_cycle || x2 <= x1) {
        // Arc neatly above back-edges
        const midX = (x1 + x2) / 2;
        const arcY = Math.min(sPos.y, tPos.y) - 48;
        d = `M ${sPos.x + CARD_W * 0.5} ${sPos.y} C ${sPos.x + CARD_W * 0.5} ${arcY}, ${tPos.x + CARD_W * 0.5} ${arcY}, ${tPos.x + CARD_W * 0.5} ${tPos.y}`;
        if (edge.label) {
          paths.push(`<text class="wf-edge-label" x="${midX}" y="${arcY + 12}" text-anchor="middle">${esc(edge.label)}</text>`);
        }
      } else {
        const dx = Math.max(48, (x2 - x1) * 0.5);
        d = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
        if (edge.label) {
          const lx = (x1 + x2) / 2;
          const ly = (y1 + y2) / 2 - 6;
          paths.push(`<text class="wf-edge-label" x="${lx}" y="${ly}" text-anchor="middle">${esc(edge.label)}</text>`);
        }
      }

      let cls = 'confirmed';
      let marker = 'arrow-green';
      if (edge.is_cycle) {
        cls = 'cycle';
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

      if (state.selectedNodeId && (edge.source === state.selectedNodeId || edge.target === state.selectedNodeId)) {
        cls += ' highlighted';
      }

      paths.unshift(`<path class="wf-edge-path ${cls}" d="${d}" marker-end="url(#${marker})"/>`);
    }

    svg.innerHTML = defs + paths.join('');

    if (fitCamera) {
      fitToViewport();
    } else {
      applyTransform();
    }
  }

  async function onNodeClicked(node) {
    state.selectedNodeId = node.id;
    document.querySelectorAll('.wf-node.selected').forEach((n) => n.classList.remove('selected'));
    const el = document.querySelector(`.wf-node[data-node-id="${CSS.escape(node.id)}"]`);
    if (el) el.classList.add('selected');

    if (node.node_kind === 'database') {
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
    $('drawerSubtitle').textContent = `${detail.file_path}:${detail.line}-${detail.end_line}`;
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
    $('drawerSubtitle').textContent = schema ? `${schema.file_path}:${schema.line}` : 'Unresolved Schema';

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
    $('drawerSubtitle').textContent = node.qualified_name;
    $('drawerBody').innerHTML = `
      <div class="panel-block">
        <h4>Details</h4>
        <p class="muted">${esc(node.summary || 'External or offline-unloaded symbol.')}</p>
        <p><strong>Location:</strong> <span class="mono">${esc(node.file_path)}:${node.line}</span></p>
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

    const titleEl = c.symbol_id
      ? `<button class="link-btn js-jump-sym" data-sym-id="${c.symbol_id}" type="button">${esc(c.qualified_name || c.name)}</button>`
      : `<span class="mono"><strong>${esc(c.receiver ? `${c.receiver}.${c.name}` : c.name)}</strong></span>`;

    return `
      <div class="call-card">
        <div class="call-card-head">
          ${titleEl}
          <div>${confBadge(c.confidence)} <span class="mono muted">${c.file_path ? esc(c.file_path) + ':' : 'L'}${c.line}</span></div>
        </div>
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

  async function jumpToSymbol(symbolId) {
    const key = `sym:${symbolId}`;
    if (state.layoutNodes.has(key)) {
      const entry = state.layoutNodes.get(key);
      centerOnPoint(entry.x + CARD_W / 2, entry.y + CARD_H / 2);
      await onNodeClicked(entry.node);
    } else if (!SNAPSHOT) {
      const det = await apiGet(`/api/symbol/${symbolId}`);
      state.selectedDetail = det;
      $('inspectorDrawer').classList.remove('hidden');
      $('drawerKindBadge').textContent = det.kind;
      $('drawerTitle').textContent = det.name;
      $('drawerSubtitle').textContent = `${det.file_path}:${det.line}-${det.end_line}`;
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

    grid.innerHTML = list.map((s) => `<div class="schema-card">${renderSingleSchemaHtml(s)}</div>`).join('');
    bindDrawerLinks();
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
    el.innerHTML = entries.map((e) => `
      <div class="entry-row" data-file="${esc(e.file_path)}" data-sym="${e.symbol_id}">
        <div>
          <span class="mini-pill ${e.entry_kind === 'Route' ? 'pill-green' : 'pill-blue'}">${esc(e.entry_kind)}</span>
          <strong style="margin-left:8px;">${esc(e.qualified_name)}</strong>
          ${e.route ? `<span class="mini-pill pill-green" style="margin-left:6px;">${esc(e.route.kind)} ${esc(e.route.path)}</span>` : ''}
        </div>
        <div class="mono muted">${esc(e.file_path)}:${e.line}</div>
      </div>
    `).join('');

    el.querySelectorAll('.entry-row').forEach((row) => {
      row.addEventListener('click', async () => {
        state.rootFile = row.dataset.file;
        state.rootSymbolId = Number(row.dataset.sym) || null;
        $('rootFileSelect').value = state.rootFile;
        $('clearRootSymbolBtn').classList.toggle('hidden', !state.rootSymbolId);
        switchView('workflow');
        await loadWorkflow(true);
      });
    });
  }

  function setRootSymbol(symbolId) {
    state.rootSymbolId = symbolId;
    $('clearRootSymbolBtn').classList.remove('hidden');
    loadWorkflow(true);
  }

  function switchView(viewName) {
    state.activeView = viewName;
    document.querySelectorAll('.tab-btn').forEach((b) => b.classList.toggle('active', b.dataset.view === viewName));
    document.querySelectorAll('.view-panel').forEach((p) => p.classList.toggle('active', p.id === `view-${viewName}`));
  }

  // Camera Pan, Zoom & Minimap
  function applyTransform() {
    $('stage').style.transform = `translate(${state.tx}px, ${state.ty}px) scale(${state.scale})`;
    $('zoomReadout').textContent = `${Math.round(state.scale * 100)}%`;
    renderMinimap();
  }

  function zoomAt(factor, clientX, clientY) {
    const vp = $('viewport').getBoundingClientRect();
    const cx = clientX !== undefined ? clientX - vp.left : vp.width / 2;
    const cy = clientY !== undefined ? clientY - vp.top : vp.height / 2;
    const prev = state.scale;
    const next = Math.min(2.4, Math.max(0.14, prev * factor));
    const ratio = next / prev;
    state.tx = cx - (cx - state.tx) * ratio;
    state.ty = cy - (cy - state.ty) * ratio;
    state.scale = next;
    applyTransform();
  }

  function fitToViewport() {
    const vp = $('viewport').getBoundingClientRect();
    if (vp.width < 10 || vp.height < 10) return;
    const bw = Math.max(320, state.layoutBounds.width);
    const bh = Math.max(240, state.layoutBounds.height);
    const s = Math.min(1.05, Math.max(0.18, Math.min((vp.width - 80) / bw, (vp.height - 90) / bh)));
    state.scale = s;
    state.tx = 40;
    state.ty = 48;
    applyTransform();
  }

  function centerOnPoint(wx, wy) {
    const vp = $('viewport').getBoundingClientRect();
    state.tx = vp.width / 2 - wx * state.scale;
    state.ty = vp.height / 2 - wy * state.scale;
    applyTransform();
  }

  function renderMinimap() {
    const canvas = $('minimapCanvas');
    const ctx = canvas.getContext('2d');
    const w = canvas.width;
    const h = canvas.height;
    ctx.clearRect(0, 0, w, h);

    const bw = Math.max(1, state.layoutBounds.width);
    const bh = Math.max(1, state.layoutBounds.height);
    const ms = Math.min(w / bw, h / bh);

    for (const { node, x, y } of state.layoutNodes.values()) {
      ctx.fillStyle = node.node_kind === 'database' ? '#39c5cf' : node.is_entrypoint ? '#3fb950' : '#58a6ff';
      ctx.fillRect(x * ms, y * ms, Math.max(4, CARD_W * ms), Math.max(3, CARD_H * ms));
    }

    const vp = $('viewport').getBoundingClientRect();
    const viewX = (-state.tx / state.scale) * ms;
    const viewY = (-state.ty / state.scale) * ms;
    const viewW = (vp.width / state.scale) * ms;
    const viewH = (vp.height / state.scale) * ms;

    const box = $('minimapViewport');
    box.style.left = `${Math.max(0, viewX)}px`;
    box.style.top = `${Math.max(0, viewY)}px`;
    box.style.width = `${Math.min(w, Math.max(10, viewW))}px`;
    box.style.height = `${Math.min(h, Math.max(10, viewH))}px`;
  }

  function bindUiEvents() {
    document.querySelectorAll('.tab-btn').forEach((btn) => {
      btn.addEventListener('click', () => switchView(btn.dataset.view));
    });

    $('rootFileSelect').addEventListener('change', async (e) => {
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

    $('exportBtn').addEventListener('click', () => {
      const p = new URLSearchParams();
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

    // Pan & wheel zoom on viewport
    const vp = $('viewport');
    vp.addEventListener('wheel', (e) => {
      e.preventDefault();
      zoomAt(e.deltaY < 0 ? 1.12 : 0.89, e.clientX, e.clientY);
    }, { passive: false });

    vp.addEventListener('mousedown', (e) => {
      if (e.target.closest('.wf-node, .zoom-toolbar, .minimap-wrap')) return;
      state.isPanning = true;
      state.panStartX = e.clientX - state.tx;
      state.panStartY = e.clientY - state.ty;
      vp.classList.add('panning');
    });

    window.addEventListener('mousemove', (e) => {
      if (!state.isPanning) return;
      state.tx = e.clientX - state.panStartX;
      state.ty = e.clientY - state.panStartY;
      applyTransform();
    });

    window.addEventListener('mouseup', () => {
      state.isPanning = false;
      $('viewport').classList.remove('panning');
    });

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
      if (e.key === 'Escape') {
        $('inspectorDrawer').classList.add('hidden');
        $('searchResults').classList.add('hidden');
      } else if (e.key === '/' && document.activeElement !== $('searchInput')) {
        e.preventDefault();
        $('searchInput').focus();
      } else if ((e.key === 'f' || e.key === 'F') && document.activeElement.tagName !== 'INPUT') {
        fitToViewport();
      }
    });
  }

  init().catch((err) => {
    console.error('Tarkik Explorer init failed:', err);
    $('repoStats').textContent = `Error: ${err.message}`;
  });
})();

