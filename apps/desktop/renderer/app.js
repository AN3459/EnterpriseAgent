(() => {
  const state = {
    daemonUrl: localStorage.getItem('ea_daemon_url') || 'http://127.0.0.1:9800',
    authToken: localStorage.getItem('ea_auth_token') || '',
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
    emptyState: document.getElementById('empty-state'),
    steerBanner: document.getElementById('steer-banner'),
    promptInput: document.getElementById('prompt-input'),
    composerHint: document.getElementById('composer-hint'),
    btnSend: document.getElementById('btn-send'),
    checkpointList: document.getElementById('checkpoint-list'),
    auditList: document.getElementById('audit-list'),
    settingsModal: document.getElementById('settings-modal'),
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

  async function refreshHealthAndConfig() {
    try {
      const health = await apiFetch('/api/health');
      els.daemonDot.className = 'status-dot dot-green';
      const hostLabel = new URL(state.daemonUrl).host;
      els.daemonLabel.textContent = `Connected (${hostLabel})`;
      els.providerBadge.textContent = health.default_provider?.model || 'unknown';
      state.config = await apiFetch('/api/config');
      return true;
    } catch (err) {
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
      btn.addEventListener('click', () => selectSession(s.session_id));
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
      body: JSON.stringify({
        cwd: picked,
        mode: 'execute',
      }),
    });
    await refreshSessions();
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
    if (!state.ws || state.ws.readyState !== WebSocket.OPEN || !state.activeSessionId) {
      return;
    }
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
          const content = det.querySelector('.trace-content');
          content.textContent += m.chunk;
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
            sendOp({
              type: 'approval_decision',
              approval_id: m.approval_id,
              decision,
            });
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
          const actions = card.querySelector('.approval-actions');
          const resolvedKind = m.decision?.kind || 'resolved';
          const cls = resolvedKind === 'deny' ? 'badge-red' : 'badge-green';
          actions.innerHTML = `<span class="badge ${cls}">${escapeHtml(resolvedKind)}</span>`;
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
    };
    fillProviderFields(cfg.provider);
    document.getElementById('cfg-security').value = cfg.security || 'auto_safe';
    document.getElementById('cfg-private-ip').checked = Boolean(cfg.allow_private_egress_ips);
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

    const payload = {
      provider,
      security,
      allowed_egress_hosts: state.config?.allowed_egress_hosts || ['github.com', 'crates.io', 'registry.npmjs.org'],
      allow_private_egress_ips: allowPrivate,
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

  // Wire DOM events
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

  // Boot sequence
  async function boot() {
    const ok = await refreshHealthAndConfig();
    if (window.eaDesktop?.isSmokeTest) {
      try {
        if (!ok) throw new Error('daemon health check failed');
        const ws = await window.eaDesktop.getDefaultWorkspace();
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

    await refreshSessions();
  }

  boot();
})();
