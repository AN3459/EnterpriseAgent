(() => {
  const state = {
    daemonUrl: localStorage.getItem('ea_daemon_url') || 'http://127.0.0.1:9800',
    authToken: localStorage.getItem('ea_auth_token') || '',
    activeView: 'sessions',
    sessions: [],
    activeSessionId: null,
    activeSession: null,
    ws: null,
    lastSeqBySession: {},
    turnActive: false,
    currentTurnNodes: null,
    toolCards: {},
    config: null,
  };

  const els = {
    appShell: document.getElementById('app-shell'),
    daemonDot: document.getElementById('daemon-dot'),
    daemonLabel: document.getElementById('daemon-label'),
    sessionList: document.getElementById('session-list'),
    activeTitle: document.getElementById('active-session-title'),
    activeCwd: document.getElementById('active-session-cwd'),
    modeSwitch: document.getElementById('mode-switch'),
    providerBadge: document.getElementById('provider-badge'),
    usageBadge: document.getElementById('usage-badge'),
    btnCompact: document.getElementById('btn-compact'),
    btnStop: document.getElementById('btn-stop'),
    timeline: document.getElementById('timeline'),
    steerBanner: document.getElementById('steer-banner'),
    promptInput: document.getElementById('prompt-input'),
    composerHint: document.getElementById('composer-hint'),
    btnSend: document.getElementById('btn-send'),
    checkpointList: document.getElementById('checkpoint-list'),
    auditList: document.getElementById('audit-list'),
    settingsModal: document.getElementById('settings-modal'),
    inspectorDrawer: document.getElementById('inspector-drawer'),
  };

  function apiHeaders() {
    const h = { 'Content-Type': 'application/json' };
    if (state.authToken) h['Authorization'] = `Bearer ${state.authToken}`;
    return h;
  }

  async function apiFetch(path, opts = {}) {
    const base = state.daemonUrl.replace(/\/$/, '');
    const res = await fetch(`${base}${path}`, {
      ...opts,
      headers: { ...apiHeaders(), ...(opts.headers || {}) },
    });
    if (!res.ok) {
      const txt = await res.text();
      throw new Error(`HTTP ${res.status}: ${txt}`);
    }
    return res.json();
  }

  async function switchView(view) {
    state.activeView = view;
    document.querySelectorAll('.nav-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.view === view);
    });
    ['sessions', 'routines', 'mcp', 'extensions'].forEach((v) => {
      document.getElementById(`view-${v}`).classList.toggle('hidden', v !== view);
    });
    const isSessions = view === 'sessions';
    els.inspectorDrawer.classList.toggle('hidden', !isSessions);
    els.appShell.classList.toggle('wide-mode', !isSessions);

    if (view === 'routines') await refreshRoutines();
    if (view === 'mcp') await refreshMcp();
    if (view === 'extensions') await refreshExtensions();
  }

  async function refreshHealthAndConfig() {
    try {
      const health = await apiFetch('/api/health');
      els.daemonDot.className = 'status-dot dot-green';
      const hostLabel = new URL(state.daemonUrl).host;
      els.daemonLabel.textContent = `Connected (${hostLabel})`;
      els.providerBadge.textContent = health.default_provider?.model || 'unknown';
      state.config = await apiFetch('/api/config');
      return true;
    } catch (_err) {
      els.daemonDot.className = 'status-dot dot-red';
      els.daemonLabel.textContent = 'Daemon Offline';
      return false;
    }
  }

  async function refreshSessions() {
    try {
      state.sessions = await apiFetch('/api/sessions');
      renderSessionList();
      if (!state.activeSessionId && state.sessions.length > 0) {
        await selectSession(state.sessions[0].session_id);
      }
    } catch (_) {}
  }

  function renderSessionList() {
    els.sessionList.innerHTML = '';
    for (const s of state.sessions) {
      const btn = document.createElement('button');
      btn.className = `session-item ${s.session_id === state.activeSessionId ? 'active' : ''}`;
      btn.innerHTML = `
        <div class="session-item-title">${escapeHtml(s.title)}</div>
        <div class="session-item-path">${escapeHtml(s.cwd)}</div>
      `;
      btn.addEventListener('click', async () => {
        await switchView('sessions');
        await selectSession(s.session_id);
      });
      els.sessionList.appendChild(btn);
    }
  }

  async function createNewSession() {
    let picked = null;
    if (window.eaDesktop?.pickDirectory) {
      picked = await window.eaDesktop.pickDirectory();
    }
    if (!picked) return;

    const meta = await apiFetch('/api/sessions', {
      method: 'POST',
      body: JSON.stringify({ cwd: picked, mode: 'execute' }),
    });
    await refreshSessions();
    await switchView('sessions');
    await selectSession(meta.session_id);
  }

  async function selectSession(sessionId) {
    if (state.ws) {
      state.ws.close();
      state.ws = null;
    }
    state.activeSessionId = sessionId;
    state.activeSession = state.sessions.find((s) => s.session_id === sessionId) || null;
    state.toolCards = {};
    state.currentTurnNodes = null;
    state.turnActive = false;

    els.timeline.innerHTML = '';
    if (state.activeSession) {
      els.activeTitle.textContent = state.activeSession.title;
      els.activeCwd.textContent = state.activeSession.cwd;
      updateModeUI(state.activeSession.mode || 'execute');
      els.providerBadge.textContent = state.activeSession.provider?.model || '--';
    }
    renderSessionList();
    connectWebSocket(sessionId, 0);
    await refreshCheckpoints();
    await refreshAudit();
  }

  function connectWebSocket(sessionId, afterSeq) {
    const httpBase = state.daemonUrl.replace(/\/$/, '');
    const wsBase = httpBase.replace(/^http/, 'ws');
    const tokenParam = state.authToken ? `&token=${encodeURIComponent(state.authToken)}` : '';
    const url = `${wsBase}/ws?session_id=${encodeURIComponent(sessionId)}&after_seq=${afterSeq}${tokenParam}`;
    const ws = new WebSocket(url);

    ws.onmessage = (evt) => {
      try {
        const ev = JSON.parse(evt.data);
        if (ev.seq > 0) {
          const prev = state.lastSeqBySession[sessionId] || 0;
          if (ev.seq <= prev) return;
          state.lastSeqBySession[sessionId] = ev.seq;
        }
        handleEvent(ev);
      } catch (e) {
        console.error('WS parse error', e);
      }
    };

    ws.onclose = () => {
      if (state.activeSessionId === sessionId && state.ws === ws) {
        const resumeSeq = state.lastSeqBySession[sessionId] || 0;
        setTimeout(() => {
          if (state.activeSessionId === sessionId) {
            connectWebSocket(sessionId, resumeSeq);
          }
        }, 1200);
      }
    };

    state.ws = ws;
  }

  function sendOp(op) {
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN || !state.activeSessionId) return;
    state.ws.send(
      JSON.stringify({
        id: `sub_${Date.now()}`,
        session_id: state.activeSessionId,
        op,
      })
    );
  }

  function ensureTurnContainer() {
    if (!state.currentTurnNodes) {
      const reasoningDetails = document.createElement('details');
      reasoningDetails.className = 'trace-details hidden';
      reasoningDetails.innerHTML = `
        <summary class="trace-summary">
          <span>Reasoning Trace</span>
          <span class="badge badge-neutral">THINKING</span>
        </summary>
        <div class="trace-content"></div>
      `;

      const assistantCard = document.createElement('div');
      assistantCard.className = 'msg-card msg-assistant hidden';
      assistantCard.innerHTML = `
        <div class="msg-label">EnterpriseAgent</div>
        <div class="msg-body"></div>
      `;

      els.timeline.appendChild(reasoningDetails);
      els.timeline.appendChild(assistantCard);
      state.currentTurnNodes = {
        reasoningDetails,
        reasoningBody: reasoningDetails.querySelector('.trace-content'),
        assistantCard,
        assistantBody: assistantCard.querySelector('.msg-body'),
      };
    }
    return state.currentTurnNodes;
  }

  function handleEvent(ev) {
    const m = ev.msg;
    if (!m || !m.type) return;

    switch (m.type) {
      case 'session_configured': {
        state.activeSession = m.session;
        updateModeUI(m.session.mode);
        els.providerBadge.textContent = m.session.provider?.model || '--';
        break;
      }
      case 'turn_started': {
        state.turnActive = true;
        updateTurnControls();
        const userCard = document.createElement('div');
        userCard.className = 'msg-card msg-user';
        userCard.innerHTML = `
          <div class="msg-label">Operator</div>
          <div class="msg-body">${escapeHtml(m.user_prompt)}</div>
        `;
        els.timeline.appendChild(userCard);
        state.currentTurnNodes = null;
        scrollToBottom();
        break;
      }
      case 'steer_applied': {
        const card = document.createElement('div');
        card.className = 'msg-card msg-user';
        card.innerHTML = `
          <div class="msg-label">Mid-Turn Steer</div>
          <div class="msg-body">${escapeHtml(m.message)}</div>
        `;
        els.timeline.appendChild(card);
        state.currentTurnNodes = null;
        scrollToBottom();
        break;
      }
      case 'reasoning_delta': {
        const nodes = ensureTurnContainer();
        nodes.reasoningDetails.classList.remove('hidden');
        nodes.reasoningBody.textContent += m.delta;
        scrollToBottom();
        break;
      }
      case 'text_delta': {
        const nodes = ensureTurnContainer();
        nodes.assistantCard.classList.remove('hidden');
        nodes.assistantBody.textContent += m.delta;
        scrollToBottom();
        break;
      }
      case 'tool_call_started': {
        const det = document.createElement('details');
        det.className = 'trace-details';
        det.open = m.is_mutating;
        const badgeClass = m.is_mutating ? 'badge-amber' : 'badge-blue';
        det.innerHTML = `
          <summary class="trace-summary">
            <span class="mono">${escapeHtml(m.tool_name)} ${escapeHtml(m.args_summary)}</span>
            <span class="badge ${badgeClass}">${m.is_mutating ? 'MUTATING' : 'READ'}</span>
          </summary>
          <div class="trace-content"></div>
        `;
        els.timeline.appendChild(det);
        state.toolCards[m.call_id] = det;
        state.currentTurnNodes = null;
        scrollToBottom();
        break;
      }
      case 'tool_output_delta': {
        const det = state.toolCards[m.call_id];
        if (det) {
          det.querySelector('.trace-content').textContent += m.chunk;
          scrollToBottom();
        }
        break;
      }
      case 'file_diff_applied': {
        const det = state.toolCards[m.call_id] || els.timeline;
        const diffEl = document.createElement('div');
        diffEl.className = 'diff-block';
        diffEl.innerHTML = formatUnifiedDiff(m.unified_diff);
        det.appendChild(diffEl);
        scrollToBottom();
        break;
      }
      case 'approval_required': {
        const card = document.createElement('div');
        card.className = 'approval-card';
        card.dataset.approvalId = m.approval_id;
        card.innerHTML = `
          <div class="approval-head">
            <span class="approval-title">${escapeHtml(m.title)}</span>
            <span class="badge badge-amber">${escapeHtml(m.category)}</span>
          </div>
          <div class="panel-note">${escapeHtml(m.detail)}</div>
          <div class="approval-cmd">${escapeHtml(m.command_or_origin)}</div>
          <div class="approval-actions">
            <button class="btn-primary btn-apr" data-kind="approve_once">Approve Once</button>
            <button class="btn-outline btn-apr" data-kind="allow_for_session">Allow Session</button>
            <button class="btn-danger-outline btn-apr" data-kind="deny">Deny</button>
          </div>
        `;
        card.querySelectorAll('.btn-apr').forEach((b) => {
          b.addEventListener('click', () => {
            const kind = b.dataset.kind;
            const decision = kind === 'deny' ? { kind: 'deny', reason: 'Rejected in GUI' } : { kind };
            sendOp({ type: 'approval_decision', approval_id: m.approval_id, decision });
            card.querySelector('.approval-actions').innerHTML = `<span class="badge badge-neutral">${kind.toUpperCase()} SENT</span>`;
          });
        });
        els.timeline.appendChild(card);
        scrollToBottom();
        break;
      }
      case 'approval_resolved': {
        const card = els.timeline.querySelector(`[data-approval-id="${CSS.escape(m.approval_id)}"]`);
        if (card) {
          const resolvedKind = m.decision?.kind || 'resolved';
          const cls = resolvedKind === 'deny' ? 'badge-red' : 'badge-green';
          card.querySelector('.approval-actions').innerHTML = `<span class="badge ${cls}">${escapeHtml(resolvedKind)}</span>`;
        }
        refreshAudit();
        break;
      }
      case 'checkpoint_created': {
        refreshCheckpoints();
        break;
      }
      case 'checkpoint_restored': {
        const note = document.createElement('div');
        note.className = 'msg-card';
        note.innerHTML = `<span class="badge badge-green">RESTORED</span> Restored ${m.files_restored} files to checkpoint <span class="mono">${escapeHtml(m.checkpoint_id.slice(0, 10))}</span>.`;
        els.timeline.appendChild(note);
        refreshCheckpoints();
        scrollToBottom();
        break;
      }
      case 'context_compacted': {
        const note = document.createElement('div');
        note.className = 'msg-card';
        note.innerHTML = `<span class="badge badge-blue">COMPACTED</span> ${m.before_tokens} -> ${m.after_tokens} tokens`;
        els.timeline.appendChild(note);
        scrollToBottom();
        break;
      }
      case 'turn_completed': {
        state.turnActive = false;
        state.currentTurnNodes = null;
        updateTurnControls();
        const u = m.usage || {};
        const cachePct = u.prompt_tokens > 0 ? Math.round((u.cached_tokens / u.prompt_tokens) * 100) : 0;
        els.usageBadge.textContent = `CTX ${u.estimated_context_pct || 0}% | CACHE ${cachePct}%`;
        refreshAudit();
        break;
      }
      case 'error': {
        const err = document.createElement('div');
        err.className = 'msg-card';
        err.innerHTML = `<span class="badge badge-red">ERROR</span> <span class="mono">${escapeHtml(m.message)}</span>`;
        els.timeline.appendChild(err);
        scrollToBottom();
        break;
      }
    }
  }

  async function refreshCheckpoints() {
    if (!state.activeSessionId) return;
    try {
      const cps = await apiFetch(`/api/sessions/${encodeURIComponent(state.activeSessionId)}/checkpoints`);
      els.checkpointList.innerHTML = '';
      for (const cp of [...cps].reverse()) {
        const card = document.createElement('div');
        card.className = 'inspector-card';
        card.innerHTML = `
          <div class="inspector-card-title">${escapeHtml(cp.label)}</div>
          <div class="inspector-card-meta">${escapeHtml(cp.checkpoint_id.slice(0, 12))} (${cp.files_changed.length} changed)</div>
          <div class="inspector-card-actions">
            <button class="btn-outline btn-revert">Revert Here</button>
          </div>
        `;
        card.querySelector('.btn-revert').addEventListener('click', () => {
          sendOp({ type: 'undo_to_checkpoint', checkpoint_id: cp.checkpoint_id });
        });
        els.checkpointList.appendChild(card);
      }
    } catch (_) {}
  }

  async function refreshAudit() {
    try {
      const q = state.activeSessionId ? `?session_id=${encodeURIComponent(state.activeSessionId)}&limit=40` : '?limit=40';
      const rows = await apiFetch(`/api/audit${q}`);
      els.auditList.innerHTML = '';
      for (const r of rows) {
        const cls = r.decision === 'deny' ? 'badge-red' : r.decision === 'ask' ? 'badge-amber' : 'badge-green';
        const card = document.createElement('div');
        card.className = 'inspector-card';
        card.innerHTML = `
          <div class="inspector-card-title">
            <span class="badge ${cls}">${escapeHtml(r.decision)}</span>
            <span class="mono">${escapeHtml(r.category)}</span>
          </div>
          <div class="inspector-card-meta">${escapeHtml(r.target)}</div>
        `;
        els.auditList.appendChild(card);
      }
    } catch (_) {}
  }

  // =========================================================================
  // Routines & Webhooks Management
  // =========================================================================
  async function refreshRoutines() {
    const listEl = document.getElementById('routines-list');
    try {
      const routines = await apiFetch('/api/routines');
      listEl.innerHTML = '';
      for (const r of routines) {
        const card = document.createElement('div');
        card.className = 'item-card';
        const trigText =
          r.trigger.kind === 'cron'
            ? `cron: ${r.trigger.expr}`
            : r.trigger.kind === 'interval'
              ? `every ${r.trigger.seconds}s`
              : r.trigger.kind;
        const nextStr = r.next_run_ms ? new Date(r.next_run_ms).toLocaleString() : 'on webhook / manual';
        const webhookCurl = `curl -X POST ${state.daemonUrl.replace(/\/$/, '')}/api/webhooks/${r.id} -H "X-Webhook-Secret: ${r.webhook_secret}" -d '{"event":"trigger"}'`;
        card.innerHTML = `
          <div class="item-head">
            <div>
              <strong>${escapeHtml(r.name)}</strong>
              <span class="badge ${r.enabled ? 'badge-green' : 'badge-neutral'}">${r.enabled ? 'ENABLED' : 'PAUSED'}</span>
              <span class="badge badge-blue mono">${escapeHtml(trigText)}</span>
            </div>
            <div class="item-actions">
              <button class="btn-outline btn-run-now">Run Now</button>
              <button class="btn-outline btn-toggle">${r.enabled ? 'Pause' : 'Enable'}</button>
              ${r.last_session_id ? `<button class="btn-outline btn-open-sess">Open Session</button>` : ''}
              <button class="btn-danger-outline btn-del">Delete</button>
            </div>
          </div>
          <div class="inspector-card-meta">CWD: ${escapeHtml(r.cwd)} | Next: ${escapeHtml(nextStr)} | Last: ${escapeHtml(r.last_status || 'never')}</div>
          <div class="panel-note">${escapeHtml(r.prompt)}</div>
          <div class="approval-cmd mono">${escapeHtml(webhookCurl)}</div>
        `;
        card.querySelector('.btn-run-now').addEventListener('click', async () => {
          const res = await apiFetch(`/api/routines/${encodeURIComponent(r.id)}/run`, { method: 'POST' });
          await refreshSessions();
          await switchView('sessions');
          await selectSession(res.session_id);
        });
        card.querySelector('.btn-toggle').addEventListener('click', async () => {
          await apiFetch(`/api/routines/${encodeURIComponent(r.id)}`, {
            method: 'PATCH',
            body: JSON.stringify({ enabled: !r.enabled }),
          });
          await refreshRoutines();
        });
        const openBtn = card.querySelector('.btn-open-sess');
        if (openBtn) {
          openBtn.addEventListener('click', async () => {
            await refreshSessions();
            await switchView('sessions');
            await selectSession(r.last_session_id);
          });
        }
        card.querySelector('.btn-del').addEventListener('click', async () => {
          await apiFetch(`/api/routines/${encodeURIComponent(r.id)}`, { method: 'DELETE' });
          await refreshRoutines();
        });
        listEl.appendChild(card);
      }
    } catch (_) {}
  }

  // =========================================================================
  // MCP Connectors Management
  // =========================================================================
  async function refreshMcp() {
    const listEl = document.getElementById('mcp-list');
    try {
      const servers = await apiFetch('/api/mcp/servers');
      listEl.innerHTML = '';
      for (const st of servers) {
        const s = st.server;
        const card = document.createElement('div');
        card.className = 'item-card';
        const transportLabel =
          s.spec.transport === 'stdio'
            ? `stdio: ${s.spec.command} ${(s.spec.args || []).join(' ')}`
            : `http: ${s.spec.url}`;
        const pills = (st.tools || [])
          .map((t) => `<span class="badge badge-blue mono" title="${escapeHtml(t.description)}">${escapeHtml(t.qualified_name)}</span>`)
          .join('');
        card.innerHTML = `
          <div class="item-head">
            <div>
              <strong class="mono">${escapeHtml(s.name)}</strong>
              <span class="badge ${st.connected ? 'badge-green' : 'badge-red'}">${st.connected ? 'CONNECTED' : 'DISCONNECTED'}</span>
            </div>
            <div class="item-actions">
              <button class="btn-outline btn-refresh">Refresh</button>
              <button class="btn-danger-outline btn-del">Delete</button>
            </div>
          </div>
          <div class="inspector-card-meta">${escapeHtml(transportLabel)}</div>
          ${st.error ? `<div class="badge badge-red">${escapeHtml(st.error)}</div>` : ''}
          <div class="tool-pills">${pills || '<span class="panel-note">No tools discovered</span>'}</div>
        `;
        card.querySelector('.btn-refresh').addEventListener('click', async () => {
          await apiFetch(`/api/mcp/servers/${encodeURIComponent(s.id)}/refresh`, { method: 'POST' });
          await refreshMcp();
        });
        card.querySelector('.btn-del').addEventListener('click', async () => {
          await apiFetch(`/api/mcp/servers/${encodeURIComponent(s.id)}`, { method: 'DELETE' });
          await refreshMcp();
        });
        listEl.appendChild(card);
      }
    } catch (_) {}
  }

  // =========================================================================
  // Memory, Skills & Hooks Management
  // =========================================================================
  async function refreshExtensions() {
    const wsQuery = state.activeSession ? `?workspace_cwd=${encodeURIComponent(state.activeSession.cwd)}` : '';
    try {
      const mems = await apiFetch(`/api/memories${wsQuery}`);
      const memEl = document.getElementById('memory-list');
      memEl.innerHTML = '';
      for (const m of mems) {
        const card = document.createElement('div');
        card.className = 'inspector-card';
        card.innerHTML = `
          <div class="item-head">
            <div>
              <span class="badge ${m.scope === 'global' ? 'badge-blue' : 'badge-green'}">${escapeHtml(m.scope)}</span>
              <strong class="mono">${escapeHtml(m.key)}</strong>
            </div>
            <button class="btn-danger-outline btn-del-mem">Delete</button>
          </div>
          <div class="panel-note" style="margin-top:4px">${escapeHtml(m.content)}</div>
        `;
        card.querySelector('.btn-del-mem').addEventListener('click', async () => {
          await apiFetch(`/api/memories/${encodeURIComponent(m.id)}`, { method: 'DELETE' });
          await refreshExtensions();
        });
        memEl.appendChild(card);
      }
    } catch (_) {}

    try {
      const skills = await apiFetch(`/api/skills${wsQuery}`);
      const skEl = document.getElementById('skills-list');
      skEl.innerHTML = '';
      for (const s of skills) {
        const card = document.createElement('div');
        card.className = 'inspector-card';
        card.innerHTML = `
          <div class="item-head">
            <strong class="mono">${escapeHtml(s.name)}</strong>
            <span class="badge badge-neutral">${escapeHtml(s.scope)}</span>
          </div>
          <div class="panel-note">${escapeHtml(s.description)}</div>
          <div class="inspector-card-meta">${escapeHtml(s.path)}</div>
        `;
        skEl.appendChild(card);
      }
    } catch (_) {}

    try {
      const hooks = await apiFetch('/api/hooks');
      const hkEl = document.getElementById('hooks-list');
      hkEl.innerHTML = '';
      for (const h of hooks) {
        const card = document.createElement('div');
        card.className = 'inspector-card';
        card.innerHTML = `
          <div class="item-head">
            <div>
              <span class="badge badge-amber mono">${escapeHtml(h.event)}</span>
              <strong>${escapeHtml(h.name)}</strong>
            </div>
            <button class="btn-danger-outline btn-del-hk">Delete</button>
          </div>
          <div class="inspector-card-meta">Matcher: ${escapeHtml(h.tool_matcher || '*')} | Cmd: ${escapeHtml(h.command || h.webhook_url || '-')}</div>
        `;
        card.querySelector('.btn-del-hk').addEventListener('click', async () => {
          await apiFetch(`/api/hooks/${encodeURIComponent(h.id)}`, { method: 'DELETE' });
          await refreshExtensions();
        });
        hkEl.appendChild(card);
      }
    } catch (_) {}
  }

  function updateModeUI(mode) {
    els.modeSwitch.querySelectorAll('.seg-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.mode === mode);
    });
    els.composerHint.textContent = `Mode: ${mode === 'plan' ? 'Plan (Read-Only)' : 'Execute'} | Sandbox: macOS Seatbelt`;
  }

  function updateTurnControls() {
    els.btnStop.classList.toggle('hidden', !state.turnActive);
    els.steerBanner.classList.toggle('hidden', !state.turnActive);
    els.btnSend.textContent = state.turnActive ? 'Steer' : 'Send';
  }

  function submitPrompt() {
    const text = els.promptInput.value.trim();
    if (!text || !state.activeSessionId) return;
    els.promptInput.value = '';
    if (state.turnActive) {
      sendOp({ type: 'steer', message: text });
    } else {
      sendOp({ type: 'user_turn', prompt: text });
    }
  }

  function openSettings() {
    document.getElementById('cfg-daemon-url').value = state.daemonUrl;
    document.getElementById('cfg-daemon-token').value = state.authToken;
    const cfg = state.config || {
      provider: {
        kind: 'deep_seek',
        base_url: 'https://api.deepseek.com/v1',
        api_key: '',
        model: 'deepseek-reasoner',
        context_window: 128000,
      },
      security: 'auto_safe',
      allow_private_egress_ips: false,
      notification_webhook_url: '',
    };
    fillProviderFields(cfg.provider);
    document.getElementById('cfg-security').value = cfg.security || 'auto_safe';
    document.getElementById('cfg-private-ip').checked = Boolean(cfg.allow_private_egress_ips);
    document.getElementById('cfg-notify-webhook').value = cfg.notification_webhook_url || '';
    els.settingsModal.classList.remove('hidden');
  }

  function fillProviderFields(p) {
    document.getElementById('cfg-kind').value = p.kind;
    document.getElementById('cfg-model').value = p.model;
    document.getElementById('cfg-base-url').value = p.base_url;
    document.getElementById('cfg-api-key').value = p.api_key || '';
    document.getElementById('cfg-context').value = p.context_window;
  }

  async function saveSettings() {
    state.daemonUrl = document.getElementById('cfg-daemon-url').value.trim() || 'http://127.0.0.1:9800';
    state.authToken = document.getElementById('cfg-daemon-token').value.trim();
    localStorage.setItem('ea_daemon_url', state.daemonUrl);
    localStorage.setItem('ea_auth_token', state.authToken);

    const keyVal = document.getElementById('cfg-api-key').value.trim();
    const provider = {
      kind: document.getElementById('cfg-kind').value,
      base_url: document.getElementById('cfg-base-url').value.trim(),
      api_key: keyVal || null,
      model: document.getElementById('cfg-model').value.trim(),
      context_window: Number(document.getElementById('cfg-context').value) || 128000,
      max_output_tokens: 8192,
      temperature: null,
    };
    const security = document.getElementById('cfg-security').value;
    const allowPrivate = document.getElementById('cfg-private-ip').checked;
    const notifyUrl = document.getElementById('cfg-notify-webhook').value.trim() || null;

    const payload = {
      provider,
      security,
      allowed_egress_hosts: state.config?.allowed_egress_hosts || ['github.com', 'crates.io', 'registry.npmjs.org'],
      allow_private_egress_ips: allowPrivate,
      notification_webhook_url: notifyUrl,
    };

    await apiFetch('/api/config', {
      method: 'PUT',
      body: JSON.stringify(payload),
    });

    if (state.activeSessionId) {
      sendOp({ type: 'configure_session', mode: null, security, provider });
    }

    await refreshHealthAndConfig();
    els.settingsModal.classList.add('hidden');
  }

  function formatUnifiedDiff(diffText) {
    return diffText
      .split('\n')
      .map((line) => {
        if (line.startsWith('+') && !line.startsWith('+++')) {
          return `<span class="diff-line-add">${escapeHtml(line)}</span>`;
        }
        if (line.startsWith('-') && !line.startsWith('---')) {
          return `<span class="diff-line-del">${escapeHtml(line)}</span>`;
        }
        return `<span class="diff-line-ctx">${escapeHtml(line)}</span>`;
      })
      .join('');
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function scrollToBottom() {
    els.timeline.scrollTop = els.timeline.scrollHeight;
  }

  // Wire navigation & global controls
  document.querySelectorAll('.nav-btn').forEach((btn) => {
    btn.addEventListener('click', () => switchView(btn.dataset.view));
  });

  document.getElementById('btn-new-session').addEventListener('click', createNewSession);
  document.getElementById('btn-empty-new').addEventListener('click', createNewSession);
  document.getElementById('btn-open-settings').addEventListener('click', openSettings);
  document.getElementById('btn-empty-settings').addEventListener('click', openSettings);
  document.getElementById('btn-daemon-target').addEventListener('click', openSettings);
  document.getElementById('btn-close-settings').addEventListener('click', () => els.settingsModal.classList.add('hidden'));
  document.getElementById('btn-cancel-settings').addEventListener('click', () => els.settingsModal.classList.add('hidden'));
  document.getElementById('btn-save-settings').addEventListener('click', saveSettings);

  document.querySelectorAll('.preset-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const p = btn.dataset.preset;
      if (p === 'deepseek_reasoner') {
        fillProviderFields({
          kind: 'deep_seek',
          base_url: 'https://api.deepseek.com/v1',
          api_key: document.getElementById('cfg-api-key').value,
          model: 'deepseek-reasoner',
          context_window: 128000,
        });
      } else if (p === 'deepseek_chat') {
        fillProviderFields({
          kind: 'deep_seek',
          base_url: 'https://api.deepseek.com/v1',
          api_key: document.getElementById('cfg-api-key').value,
          model: 'deepseek-chat',
          context_window: 128000,
        });
      } else if (p === 'mac_studio_qwen') {
        fillProviderFields({
          kind: 'open_ai_compat',
          base_url: 'http://mac-studio.local:8000/v1',
          api_key: '',
          model: 'qwen3.8-next',
          context_window: 262144,
        });
        document.getElementById('cfg-private-ip').checked = true;
      } else if (p === 'mock') {
        fillProviderFields({
          kind: 'mock',
          base_url: 'mock://local',
          api_key: '',
          model: 'ea-mock-coder',
          context_window: 128000,
        });
      }
    });
  });

  els.modeSwitch.querySelectorAll('.seg-btn').forEach((b) => {
    b.addEventListener('click', () => {
      const mode = b.dataset.mode;
      updateModeUI(mode);
      sendOp({ type: 'configure_session', mode, security: null, provider: null });
    });
  });

  els.btnCompact.addEventListener('click', () => sendOp({ type: 'compact_now' }));
  els.btnStop.addEventListener('click', () => sendOp({ type: 'interrupt' }));
  els.btnSend.addEventListener('click', submitPrompt);
  els.promptInput.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      submitPrompt();
    }
  });

  document.querySelectorAll('.tab-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      document.querySelectorAll('.tab-btn').forEach((b) => b.classList.remove('active'));
      btn.classList.add('active');
      const tab = btn.dataset.tab;
      document.getElementById('panel-checkpoints').classList.toggle('hidden', tab !== 'checkpoints');
      document.getElementById('panel-audit').classList.toggle('hidden', tab !== 'audit');
    });
  });

  // Wire Routines / MCP / Extensions forms
  document.getElementById('btn-rtn-pick').addEventListener('click', async () => {
    if (window.eaDesktop?.pickDirectory) {
      const d = await window.eaDesktop.pickDirectory();
      if (d) document.getElementById('rtn-cwd').value = d;
    }
  });

  document.getElementById('btn-create-routine').addEventListener('click', async () => {
    const name = document.getElementById('rtn-name').value.trim();
    const cwd = document.getElementById('rtn-cwd').value.trim();
    const prompt = document.getElementById('rtn-prompt').value.trim();
    const kind = document.getElementById('rtn-trigger-kind').value;
    const val = document.getElementById('rtn-trigger-val').value.trim();
    const mode = document.getElementById('rtn-mode').value;
    if (!name || !cwd || !prompt) return;

    const trigger =
      kind === 'cron'
        ? { kind: 'cron', expr: val || '0 9 * * 1-5' }
        : kind === 'interval'
          ? { kind: 'interval', seconds: Number(val) || 3600 }
          : { kind: 'webhook' };

    await apiFetch('/api/routines', {
      method: 'POST',
      body: JSON.stringify({ name, cwd, prompt, mode, trigger, enabled: true }),
    });
    document.getElementById('rtn-name').value = '';
    document.getElementById('rtn-prompt').value = '';
    await refreshRoutines();
  });

  document.getElementById('btn-create-mcp').addEventListener('click', async () => {
    const name = document.getElementById('mcp-name').value.trim();
    const transport = document.getElementById('mcp-transport').value;
    const target = document.getElementById('mcp-target').value.trim();
    const extra = document.getElementById('mcp-extra').value.trim();
    if (!name || !target) return;

    const spec =
      transport === 'stdio'
        ? { transport: 'stdio', command: target, args: extra ? extra.split(/\s+/) : [], env: {} }
        : { transport: 'http', url: target, headers: extra ? JSON.parse(extra) : {} };

    await apiFetch('/api/mcp/servers', {
      method: 'POST',
      body: JSON.stringify({ name, enabled: true, spec }),
    });
    document.getElementById('mcp-name').value = '';
    document.getElementById('mcp-target').value = '';
    document.getElementById('mcp-extra').value = '';
    await refreshMcp();
  });

  document.getElementById('btn-mcp-refresh-all').addEventListener('click', async () => {
    const list = await apiFetch('/api/mcp/servers');
    for (const s of list) {
      await apiFetch(`/api/mcp/servers/${encodeURIComponent(s.server.id)}/refresh`, { method: 'POST' });
    }
    await refreshMcp();
  });

  document.getElementById('btn-save-memory').addEventListener('click', async () => {
    const key = document.getElementById('mem-key').value.trim();
    const content = document.getElementById('mem-content').value.trim();
    const scope = document.getElementById('mem-scope').value;
    const tags = document
      .getElementById('mem-tags')
      .value.split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    if (!key || !content) return;

    await apiFetch('/api/memories', {
      method: 'POST',
      body: JSON.stringify({
        scope,
        workspace_cwd: scope === 'workspace' ? state.activeSession?.cwd || null : null,
        key,
        content,
        tags,
      }),
    });
    document.getElementById('mem-key').value = '';
    document.getElementById('mem-content').value = '';
    await refreshExtensions();
  });

  document.getElementById('btn-save-skill').addEventListener('click', async () => {
    const name = document.getElementById('skill-name').value.trim();
    const description = document.getElementById('skill-desc').value.trim();
    const instructions = document.getElementById('skill-inst').value.trim();
    if (!name || !instructions) return;

    await apiFetch('/api/skills', {
      method: 'POST',
      body: JSON.stringify({ name, description, instructions }),
    });
    document.getElementById('skill-name').value = '';
    document.getElementById('skill-desc').value = '';
    document.getElementById('skill-inst').value = '';
    await refreshExtensions();
  });

  document.getElementById('btn-save-hook').addEventListener('click', async () => {
    const name = document.getElementById('hook-name').value.trim();
    const event = document.getElementById('hook-event').value;
    const tool_matcher = document.getElementById('hook-matcher').value.trim() || null;
    const command = document.getElementById('hook-command').value.trim() || null;
    if (!name || !command) return;

    await apiFetch('/api/hooks', {
      method: 'POST',
      body: JSON.stringify({ name, event, tool_matcher, command, webhook_url: null, enabled: true }),
    });
    document.getElementById('hook-name').value = '';
    document.getElementById('hook-command').value = '';
    await refreshExtensions();
  });

  // Boot sequence
  async function boot() {
    const ok = await refreshHealthAndConfig();
    if (window.eaDesktop?.isSmokeTest) {
      try {
        if (!ok) throw new Error('daemon health check failed');
        const ws = await window.eaDesktop.getDefaultWorkspace();
        document.getElementById('rtn-cwd').value = ws;

        await apiFetch('/api/routines');
        await apiFetch('/api/mcp/servers');
        await apiFetch('/api/memories');
        await apiFetch('/api/skills');
        await apiFetch('/api/hooks');

        const created = await apiFetch('/api/sessions', {
          method: 'POST',
          body: JSON.stringify({
            title: 'Smoke Verification',
            cwd: ws,
            mode: 'execute',
            provider: {
              kind: 'mock',
              base_url: 'mock://local',
              api_key: null,
              model: 'ea-mock-coder',
              context_window: 128000,
              max_output_tokens: 4096,
              temperature: 0,
            },
          }),
        });
        await new Promise((resolve, reject) => {
          const wsUrl = `${state.daemonUrl.replace(/^http/, 'ws')}/ws?session_id=${encodeURIComponent(created.session_id)}&after_seq=0`;
          const sock = new WebSocket(wsUrl);
          sock.onmessage = (msg) => {
            const ev = JSON.parse(msg.data);
            if (ev.msg?.type === 'session_configured') {
              sock.close();
              resolve();
            }
          };
          sock.onerror = () => reject(new Error('ws connection failed'));
          setTimeout(() => reject(new Error('ws smoke timeout')), 5000);
        });
        window.eaDesktop.notifySmokeReady({ ok: true });
      } catch (err) {
        window.eaDesktop.notifySmokeReady({ ok: false, error: err.message });
      }
      return;
    }

    if (window.eaDesktop?.getDefaultWorkspace) {
      const defWs = await window.eaDesktop.getDefaultWorkspace();
      document.getElementById('rtn-cwd').value = defWs;
    }
    await refreshSessions();
  }

  boot();
})();
