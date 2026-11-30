/**
 * EnterpriseAgent Desktop Renderer — Adapted from Grok Bot 0.75.0 UI Workflows
 *
 * Implements:
 * 1. Dual Agent Archetype Sidebar (Personal Assistants vs shared Team Bots / Digital Employees)
 * 2. Employee Principal Switcher (Owner / Collaborator / Approver RBAC enforcement)
 * 3. TeamBotTeammateIntro hero with clickable resource pills & quick task suggestions
 * 4. Live WebSocket transcript with <think> reasoning, tool/diff cards, SettledMessageCard & approval escalation
 * 5. Collapsible right InfoPane (Overview, Skills, Memories + Promote to Team Bot, Automations, Secrets, Access, Diff/Git)
 */
(() => {
  const state = {
    daemonUrl: localStorage.getItem('ea_daemon_url') || 'http://127.0.0.1:9800',
    authToken: localStorage.getItem('ea_auth_token') || '',
    principalId: localStorage.getItem('ea_principal_id') || 'usr_alice',
    theme: localStorage.getItem('ea_theme') || 'dark',

    principals: [],
    agents: [],
    sessions: [],
    skills: [],
    memories: [],
    routines: [],
    secrets: [],
    auditLogs: [],
    checkpoints: [],
    worktreeDiff: null,
    mcpServers: [],
    hooks: [],
    config: null,

    activeAgentId: null,
    activeSessionId: null,
    infoTab: 'overview',
    infoOpen: true,

    ws: null,
    lastSeqBySession: {},
    turnActive: false,
    currentTurnNodes: null,
    toolCards: {},
  };

  const els = {
    appShell: document.getElementById('app-shell'),
    principalSelect: document.getElementById('principal-select'),
    daemonDot: document.getElementById('daemon-dot'),
    daemonLabel: document.getElementById('daemon-label'),
    personalBotsList: document.getElementById('personal-bots-list'),
    teamBotsList: document.getElementById('team-bots-list'),
    headerAvatar: document.getElementById('header-avatar'),
    activeAgentName: document.getElementById('active-agent-name'),
    activeAgentHandle: document.getElementById('active-agent-handle'),
    activeKindBadge: document.getElementById('active-kind-badge'),
    btnWorktreePill: document.getElementById('btn-worktree-pill'),
    activeSessionCwd: document.getElementById('active-session-cwd'),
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
    infoPane: document.getElementById('info-pane'),
    infoPaneTitle: document.getElementById('info-pane-title'),
    infoPaneSub: document.getElementById('info-pane-sub'),
    infoPaneBody: document.getElementById('info-pane-body'),
  };

  // --- Utilities ---

  function escapeHtml(str) {
    return String(str ?? '')
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;')
      .replaceAll("'", '&#39;');
  }

  function avatarGlyph(shape) {
    switch (shape) {
      case 'shield': return '◈';
      case 'hexagon': return '⬡';
      case 'diamond': return '◇';
      default: return '●';
    }
  }

  function avatarColorClass(color) {
    if (['blue', 'purple', 'green', 'amber'].includes(color)) return `avatar-${color}`;
    return 'avatar-blue';
  }

  function apiHeaders() {
    const h = {
      'Content-Type': 'application/json',
      'X-EA-Principal': state.principalId || 'usr_alice',
    };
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

  function activeAgent() {
    return state.agents.find((a) => a.id === state.activeAgentId) || null;
  }

  function activeSession() {
    return state.sessions.find((s) => s.session_id === state.activeSessionId) || null;
  }

  function canManageAgent(agent) {
    if (!agent) return false;
    return agent.owner_id === state.principalId || (agent.managers || []).includes(state.principalId);
  }

  function canApproveAgent(agent) {
    if (!agent) return true;
    if (agent.kind === 'personal') return agent.owner_id === state.principalId;
    const approvers = agent.approver_ids || [];
    if (approvers.length === 0) return canManageAgent(agent);
    return canManageAgent(agent) || approvers.includes(state.principalId);
  }

  function applyTheme(theme) {
    state.theme = theme;
    localStorage.setItem('ea_theme', theme);
    document.documentElement.setAttribute('data-theme', theme);
  }

  // --- Data Refresh ---

  async function refreshHealthAndPrincipals() {
    try {
      const health = await apiFetch('/api/health');
      els.daemonDot.className = 'status-dot dot-green';
      const hostLabel = new URL(state.daemonUrl).host;
      els.daemonLabel.textContent = `Connected (${hostLabel})`;
      els.providerBadge.textContent = health.default_provider?.model || 'unknown';
      state.config = await apiFetch('/api/config');
      state.principals = await apiFetch('/api/principals');
      renderPrincipalsSelect();
      return true;
    } catch (_err) {
      els.daemonDot.className = 'status-dot dot-red';
      els.daemonLabel.textContent = 'Daemon Offline';
      return false;
    }
  }

  function renderPrincipalsSelect() {
    els.principalSelect.innerHTML = '';
    for (const p of state.principals) {
      const opt = document.createElement('option');
      opt.value = p.id;
      opt.textContent = `${p.display_name} (${p.role_title})`;
      if (p.id === state.principalId) opt.selected = true;
      els.principalSelect.appendChild(opt);
    }
  }

  async function refreshRosterAndSessions() {
    const [agents, sessions, mcpServers] = await Promise.all([
      apiFetch('/api/agents'),
      apiFetch('/api/sessions'),
      apiFetch('/api/mcp/servers').catch(() => []),
    ]);
    state.agents = agents;
    state.sessions = sessions;
    state.mcpServers = mcpServers;

    if (!state.activeAgentId || !agents.some((a) => a.id === state.activeAgentId)) {
      const preferred =
        agents.find((a) => a.kind === 'team_bot') || agents[0] || null;
      state.activeAgentId = preferred ? preferred.id : null;
      state.activeSessionId = null;
    }
    if (state.activeSessionId && !sessions.some((s) => s.session_id === state.activeSessionId)) {
      state.activeSessionId = null;
    }
    if (!state.activeSessionId && state.activeAgentId) {
      const firstMatch = sessions.find((s) => s.agent_id === state.activeAgentId);
      if (firstMatch) state.activeSessionId = firstMatch.session_id;
    }

    renderSidebarRoster();
    renderHeader();
    if (state.activeSessionId) {
      await connectSessionWs(state.activeSessionId);
    } else {
      renderEmptyAgentIntro();
    }
    await refreshActiveAgentResources();
  }

  async function refreshActiveAgentResources() {
    const agent = activeAgent();
    const sess = activeSession();
    const ws = sess?.cwd || (window.eaDesktop ? await window.eaDesktop.getDefaultWorkspace() : '');
    const qsWs = ws ? `workspace_cwd=${encodeURIComponent(ws)}` : '';
    const agentId = agent?.id || '';

    const [skills, memories, routines, secrets, auditLogs] = await Promise.all([
      apiFetch(`/api/skills${qsWs ? `?${qsWs}` : ''}`).catch(() => []),
      apiFetch(`/api/memories?${[qsWs, agentId ? `agent_id=${encodeURIComponent(agentId)}` : ''].filter(Boolean).join('&')}`).catch(() => []),
      apiFetch(`/api/routines${agentId ? `?agent_id=${encodeURIComponent(agentId)}` : ''}`).catch(() => []),
      agentId ? apiFetch(`/api/agents/${encodeURIComponent(agentId)}/secrets`).catch(() => []) : Promise.resolve([]),
      apiFetch(`/api/audit${sess ? `?session_id=${encodeURIComponent(sess.session_id)}&limit=30` : '?limit=20'}`).catch(() => []),
    ]);

    state.skills = skills;
    state.memories = memories;
    state.routines = routines;
    state.secrets = secrets;
    state.auditLogs = auditLogs;

    if (sess) {
      const [cps, wtDiff] = await Promise.all([
        apiFetch(`/api/sessions/${encodeURIComponent(sess.session_id)}/checkpoints`).catch(() => []),
        apiFetch(`/api/sessions/${encodeURIComponent(sess.session_id)}/worktree-diff`).catch(() => null),
      ]);
      state.checkpoints = cps;
      state.worktreeDiff = wtDiff;
    } else {
      state.checkpoints = [];
      state.worktreeDiff = null;
    }

    renderHeader();
    renderInfoPane();
    if (!state.activeSessionId) {
      renderEmptyAgentIntro();
    }
  }

  // --- Sidebar Rendering (Personal Assistants vs Team Bots) ---

  function renderSidebarRoster() {
    const personal = state.agents.filter((a) => a.kind === 'personal');
    const team = state.agents.filter((a) => a.kind === 'team_bot');

    renderAgentGroupList(els.personalBotsList, personal);
    renderAgentGroupList(els.teamBotsList, team);
  }

  function renderAgentGroupList(container, list) {
    container.innerHTML = '';
    if (list.length === 0) {
      container.innerHTML = '<div style="padding:4px 8px;font-size:11px;color:var(--text-quaternary);">None visible</div>';
      return;
    }
    for (const agent of list) {
      const group = document.createElement('div');
      group.className = 'agent-group';

      const isSelectedAgent = agent.id === state.activeAgentId;
      const agentThreads = state.sessions.filter((s) => s.agent_id === agent.id);

      const btn = document.createElement('button');
      btn.className = `agent-row ${isSelectedAgent ? 'active' : ''}`;
      btn.innerHTML = `
        <span class="avatar-badge avatar-sm ${avatarColorClass(agent.avatar_color)}">${avatarGlyph(agent.avatar_shape)}</span>
        <span class="agent-row-meta">
          <div class="agent-row-name">${escapeHtml(agent.name)}</div>
          <div class="agent-row-sub">
            <span class="mono">@${escapeHtml(agent.handle)}</span>
            ${agent.isolate_worktree ? '<span>· worktree</span>' : ''}
            ${agent.kind === 'team_bot' && !agent.published ? '<span style="color:var(--cursor-modified);">· draft</span>' : ''}
          </div>
        </span>
      `;
      btn.addEventListener('click', async () => {
        state.activeAgentId = agent.id;
        const latest = agentThreads[0] || null;
        state.activeSessionId = latest ? latest.session_id : null;
        renderSidebarRoster();
        renderHeader();
        if (state.activeSessionId) {
          await connectSessionWs(state.activeSessionId);
        } else {
          disconnectWs();
          renderEmptyAgentIntro();
        }
        await refreshActiveAgentResources();
      });
      group.appendChild(btn);

      if (isSelectedAgent && agentThreads.length > 0) {
        const sub = document.createElement('div');
        sub.className = 'thread-sublist';
        for (const t of agentThreads.slice(0, 6)) {
          const tBtn = document.createElement('button');
          tBtn.className = `thread-row ${t.session_id === state.activeSessionId ? 'active' : ''}`;
          tBtn.innerHTML = `
            <span class="thread-title">${escapeHtml(t.title)}</span>
            ${t.source_repo_cwd ? '<span class="wt-mini">WT</span>' : ''}
          `;
          tBtn.addEventListener('click', async () => {
            state.activeAgentId = agent.id;
            state.activeSessionId = t.session_id;
            renderSidebarRoster();
            await connectSessionWs(t.session_id);
            await refreshActiveAgentResources();
          });
          sub.appendChild(tBtn);
        }
        group.appendChild(sub);
      }
      container.appendChild(group);
    }
  }

  // --- Header & Empty TeamBotTeammateIntro Hero ---

  function renderHeader() {
    const agent = activeAgent();
    const sess = activeSession();
    if (!agent) {
      els.activeAgentName.textContent = 'Select an Agent';
      return;
    }

    els.headerAvatar.className = `avatar-badge avatar-sm ${avatarColorClass(agent.avatar_color)}`;
    els.headerAvatar.textContent = avatarGlyph(agent.avatar_shape);
    els.activeAgentName.textContent = agent.name;
    els.activeAgentHandle.textContent = `@${agent.handle}`;
    els.activeKindBadge.textContent = agent.kind === 'team_bot' ? 'TEAM BOT' : 'PERSONAL';
    els.activeKindBadge.className = `kind-pill ${agent.kind === 'team_bot' ? 'team' : ''}`;

    if (sess) {
      const wtFlag = Boolean(sess.source_repo_cwd);
      els.btnWorktreePill.classList.toggle('hidden', !wtFlag);
      els.activeSessionCwd.textContent = wtFlag
        ? `${sess.cwd} (cloned from ${sess.source_repo_cwd})`
        : sess.cwd;
      updateModeButtons(sess.mode);
      els.providerBadge.textContent = sess.provider?.model || state.config?.provider?.model || '--';
    } else {
      els.btnWorktreePill.classList.add('hidden');
      els.activeSessionCwd.textContent = `${agent.description}`;
      updateModeButtons(agent.default_mode || 'execute');
      els.providerBadge.textContent = state.config?.provider?.model || '--';
    }
  }

  function updateModeButtons(mode) {
    document.querySelectorAll('#mode-switch .seg-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.mode === mode);
    });
    const isPlan = mode === 'plan';
    els.composerHint.textContent = isPlan
      ? 'Mode: Plan (READ-ONLY) | Sandbox: Seatbelt'
      : 'Mode: Execute | Sandbox: Seatbelt';
  }

  /**
   * Renders Grok Bot's TeamBotTeammateIntro centered stage when no active transcript is open
   * for the chosen agent, complete with clickable resource pills -> InfoPane tabs and starter prompts.
   */
  function renderEmptyAgentIntro() {
    const agent = activeAgent();
    if (!agent) return;
    els.timeline.innerHTML = '';

    const hero = document.createElement('div');
    hero.className = 'teammate-intro';
    hero.innerHTML = `
      <div class="avatar-badge avatar-xl ${avatarColorClass(agent.avatar_color)}">${avatarGlyph(agent.avatar_shape)}</div>
      <h2 class="intro-title">${escapeHtml(agent.name)}</h2>
      <p class="intro-desc">${escapeHtml(agent.description)}</p>
      <div class="intro-byline">
        ${agent.kind === 'team_bot'
          ? `Team Bot managed by <strong>${escapeHtml(agent.owner_display_name)}</strong>${agent.service_account_label ? ` · Service Account: <span class="mono">${escapeHtml(agent.service_account_label)}</span>` : ''}`
          : `Private Personal Assistant for <strong>${escapeHtml(agent.owner_display_name)}</strong>`}
      </div>
      <div class="resource-pills-row">
        <button class="resource-pill-btn" data-jump-tab="skills">Skills (${agent.skill_names?.length || state.skills.length})</button>
        <button class="resource-pill-btn" data-jump-tab="secrets">Secrets (${state.secrets.length})</button>
        <button class="resource-pill-btn" data-jump-tab="memories">Memories (${state.memories.filter((m) => m.agent_id === agent.id).length})</button>
        <button class="resource-pill-btn" data-jump-tab="automations">Automations (${state.routines.length})</button>
      </div>
    `;

    hero.querySelectorAll('[data-jump-tab]').forEach((btn) => {
      btn.addEventListener('click', () => {
        openInfoPaneTab(btn.dataset.jumpTab);
      });
    });

    const prompts = agent.suggested_prompts || [];
    if (prompts.length > 0) {
      const grid = document.createElement('div');
      grid.className = 'suggestions-grid';
      for (const text of prompts) {
        const chip = document.createElement('button');
        chip.className = 'suggestion-chip';
        chip.textContent = text;
        chip.addEventListener('click', () => {
          els.promptInput.value = text;
          sendPrompt();
        });
        grid.appendChild(chip);
      }
      hero.appendChild(grid);
    }

    els.timeline.appendChild(hero);
  }

  // --- WebSocket Session Lifecycle & Transcript Plane ---

  function disconnectWs() {
    if (state.ws) {
      try { state.ws.close(); } catch (_) {}
      state.ws = null;
    }
    setTurnActive(false);
  }

  function setTurnActive(active) {
    state.turnActive = active;
    els.btnStop.classList.toggle('hidden', !active);
    els.steerBanner.classList.toggle('hidden', !active);
    els.btnSend.textContent = active ? 'Steer' : 'Send';
  }

  async function connectSessionWs(sessionId) {
    disconnectWs();
    els.timeline.innerHTML = '';
    state.currentTurnNodes = null;
    state.toolCards = {};
    const afterSeq = 0;
    const wsBase = state.daemonUrl.replace(/\/$/, '').replace(/^http/, 'ws');
    const q = new URLSearchParams({
      session_id: sessionId,
      after_seq: String(afterSeq),
      principal_id: state.principalId,
    });
    if (state.authToken) q.set('token', state.authToken);

    const sock = new WebSocket(`${wsBase}/ws?${q.toString()}`);
    state.ws = sock;
    sock.onmessage = (evt) => {
      try {
        const ev = JSON.parse(evt.data);
        if (ev.seq > 0) {
          state.lastSeqBySession[sessionId] = ev.seq;
        }
        renderEvent(ev);
      } catch (_) {}
    };

    // Wait until WebSocket open (or fail/timeout) so callers can immediately submit turns without races.
    return new Promise((resolve) => {
      let settled = false;
      const done = () => {
        if (!settled) {
          settled = true;
          resolve();
        }
      };
      sock.addEventListener('open', done, { once: true });
      sock.addEventListener('error', done, { once: true });
      sock.addEventListener('close', done, { once: true });
      setTimeout(done, 1500);
    });
  }

  function ensureTurnNode() {
    if (state.currentTurnNodes) return state.currentTurnNodes;
    const wrap = document.createElement('div');
    wrap.className = 'turn-assistant';

    const reasoningDetails = document.createElement('details');
    reasoningDetails.className = 'reasoning-box hidden';
    reasoningDetails.innerHTML = '<summary>Reasoning Trace (&lt;think&gt;)</summary><pre class="reasoning-pre"></pre>';
    const reasoningPre = reasoningDetails.querySelector('.reasoning-pre');

    const toolsWrap = document.createElement('div');
    toolsWrap.className = 'stack-sm';

    const prose = document.createElement('div');
    prose.className = 'assistant-prose';

    wrap.appendChild(reasoningDetails);
    wrap.appendChild(toolsWrap);
    wrap.appendChild(prose);
    els.timeline.appendChild(wrap);

    state.currentTurnNodes = { wrap, reasoningDetails, reasoningPre, toolsWrap, prose };
    return state.currentTurnNodes;
  }

  function scrollTimeline() {
    els.timeline.scrollTop = els.timeline.scrollHeight;
  }

  function renderEvent(ev) {
    const m = ev.msg;
    if (!m) return;

    switch (m.type) {
      case 'session_configured': {
        const idx = state.sessions.findIndex((s) => s.session_id === m.session.session_id);
        if (idx >= 0) state.sessions[idx] = m.session;
        else state.sessions.unshift(m.session);
        renderHeader();
        break;
      }
      case 'turn_started': {
        setTurnActive(true);
        const u = document.createElement('div');
        u.className = 'msg-user';
        u.textContent = m.user_prompt;
        els.timeline.appendChild(u);
        state.currentTurnNodes = null;
        ensureTurnNode();
        scrollTimeline();
        break;
      }
      case 'reasoning_delta': {
        const nodes = ensureTurnNode();
        nodes.reasoningDetails.classList.remove('hidden');
        nodes.reasoningPre.textContent += m.delta;
        scrollTimeline();
        break;
      }
      case 'text_delta': {
        const nodes = ensureTurnNode();
        nodes.prose.textContent += m.delta;
        scrollTimeline();
        break;
      }
      case 'tool_call_started': {
        const nodes = ensureTurnNode();
        const card = document.createElement('div');
        card.className = 'tool-card';
        card.innerHTML = `
          <div class="tool-card-head">
            <span><span class="tool-card-name">${escapeHtml(m.tool_name)}</span> <span class="mono" style="color:var(--text-tertiary)">${escapeHtml(m.args_summary)}</span></span>
            <span class="badge badge-neutral">${m.is_mutating ? 'MUTATE' : 'READ'}</span>
          </div>
          <pre class="tool-card-out"></pre>
        `;
        nodes.toolsWrap.appendChild(card);
        state.toolCards[m.call_id] = card.querySelector('.tool-card-out');
        scrollTimeline();
        break;
      }
      case 'tool_output_delta': {
        const pre = state.toolCards[m.call_id];
        if (pre) {
          pre.textContent += m.chunk;
        }
        scrollTimeline();
        break;
      }
      case 'file_diff_applied': {
        const nodes = ensureTurnNode();
        const card = document.createElement('div');
        card.className = 'diff-card';
        card.innerHTML = `
          <div class="diff-card-head">PATCHED · ${escapeHtml(m.path)}</div>
          <pre class="diff-pre">${escapeHtml(m.unified_diff)}</pre>
        `;
        nodes.toolsWrap.appendChild(card);
        scrollTimeline();
        break;
      }
      case 'approval_required': {
        const agent = activeAgent();
        const allowed = canApproveAgent(agent);
        const card = document.createElement('div');
        card.className = 'approval-card';
        card.dataset.approvalId = m.approval_id;
        card.innerHTML = `
          <div class="approval-title">Sentinel Approval Required · ${escapeHtml(m.title)}</div>
          <div style="font-size:12px;color:var(--text-secondary)">${escapeHtml(m.detail)}</div>
          <pre class="approval-cmd">${escapeHtml(m.command_or_origin)}</pre>
          <div class="approval-actions">
            <button class="btn-primary-sm" data-dec="approve_once" ${allowed ? '' : 'disabled'}>Approve Once</button>
            <button class="btn-outline-sm" data-dec="allow_session" ${allowed ? '' : 'disabled'}>Allow for Session</button>
            <button class="btn-danger-sm" data-dec="deny">Deny</button>
            ${!allowed ? `<span class="escalation-note">Collaborator role cannot approve Team Bot actions. Switch to an approver (${escapeHtml((agent?.approver_ids || []).join(', '))}).</span>` : ''}
          </div>
        `;
        card.querySelectorAll('button[data-dec]').forEach((btn) => {
          btn.addEventListener('click', () => {
            submitApprovalDecision(m.approval_id, btn.dataset.dec);
          });
        });
        els.timeline.appendChild(card);
        scrollTimeline();
        break;
      }
      case 'approval_resolved': {
        const card = els.timeline.querySelector(`[data-approval-id="${m.approval_id}"]`);
        if (card) {
          const act = card.querySelector('.approval-actions');
          if (act) {
            act.innerHTML = `<span class="badge badge-blue">Resolved: ${escapeHtml(m.decision.kind)}</span>`;
          }
        }
        break;
      }
      case 'checkpoint_created': {
        if (!state.checkpoints.some((c) => c.checkpoint_id === m.checkpoint_id)) {
          state.checkpoints.push(m);
        }
        if (state.infoTab === 'checkpoints') renderInfoPane();
        break;
      }
      case 'turn_completed': {
        setTurnActive(false);
        const u = m.usage || {};
        const hitPct = u.prompt_tokens > 0 ? Math.round((u.cached_tokens / u.prompt_tokens) * 100) : 0;
        els.usageBadge.textContent = `CTX ${u.estimated_context_pct || 0}% | CACHE ${hitPct}%`;

        // Render SettledMessageCard turn receipt (adapted from settled-message-card.tsx)
        const nodes = ensureTurnNode();
        const settled = document.createElement('section');
        settled.className = 'settled-card';
        const ok = m.status === 'completed';
        settled.innerHTML = `
          <div class="settled-card-head">
            <span style="font-weight:600;font-size:12px;">Turn Receipt</span>
            <span class="settled-status-pill ${ok ? '' : 'warn'}"><span class="settled-dot"></span>${escapeHtml(m.status)}</span>
          </div>
          <div style="font-size:11.5px;color:var(--text-tertiary);" class="mono">
            prompt=${u.prompt_tokens || 0} tok · completion=${u.completion_tokens || 0} tok · kv_cache_hit=${hitPct}%
          </div>
        `;
        nodes.wrap.appendChild(settled);
        state.currentTurnNodes = null;
        scrollTimeline();
        refreshActiveAgentResources();
        break;
      }
      case 'error': {
        const err = document.createElement('div');
        err.className = 'error-banner';
        err.textContent = m.message;
        els.timeline.appendChild(err);
        scrollTimeline();
        break;
      }
    }
  }

  async function submitApprovalDecision(approvalId, kind) {
    if (!state.activeSessionId) return;
    const decision = kind === 'approve_once'
      ? { kind: 'approve_once' }
      : (kind === 'allow_session' || kind === 'allow_for_session')
        ? { kind: 'allow_for_session' }
        : { kind: 'deny', reason: 'Rejected in desktop client' };
    try {
      await apiFetch(`/api/sessions/${encodeURIComponent(state.activeSessionId)}/submit`, {
        method: 'POST',
        body: JSON.stringify({
          id: `apr_${Date.now()}`,
          session_id: state.activeSessionId,
          op: { type: 'approval_decision', approval_id: approvalId, decision },
        }),
      });
    } catch (err) {
      const banner = document.createElement('div');
      banner.className = 'error-banner';
      banner.textContent = err.message;
      els.timeline.appendChild(banner);
    }
  }

  async function sendPrompt() {
    const text = els.promptInput.value.trim();
    if (!text) return;
    els.promptInput.value = '';

    // Auto-create a session for the selected agent if none is active yet!
    if (!state.activeSessionId) {
      const agent = activeAgent();
      const ws = window.eaDesktop ? await window.eaDesktop.getDefaultWorkspace() : '.';
      const created = await apiFetch(
        agent ? `/api/agents/${encodeURIComponent(agent.id)}/sessions` : '/api/sessions',
        {
          method: 'POST',
          body: JSON.stringify({ cwd: ws }),
        },
      );
      state.activeSessionId = created.session_id;
      await refreshRosterAndSessions();
    }

    const op = state.turnActive
      ? { type: 'steer', message: text }
      : { type: 'user_turn', prompt: text };
    const submission = {
      id: `sub_${Date.now()}`,
      session_id: state.activeSessionId,
      op,
    };

    if (state.ws && state.ws.readyState === WebSocket.OPEN) {
      state.ws.send(JSON.stringify(submission));
    } else {
      await apiFetch(`/api/sessions/${encodeURIComponent(state.activeSessionId)}/submit`, {
        method: 'POST',
        body: JSON.stringify(submission),
      });
    }
  }

  // --- Right Collapsible InfoPane (Grok Bot Details + Config Tabs) ---

  function openInfoPaneTab(tab) {
    state.infoOpen = true;
    els.appShell.classList.remove('info-collapsed');
    state.infoTab = tab;
    document.querySelectorAll('.info-tab').forEach((b) => {
      b.classList.toggle('active', b.dataset.tab === tab);
    });
    renderInfoPane();
  }

  function renderInfoPane() {
    const agent = activeAgent();
    if (!agent) {
      els.infoPaneBody.innerHTML = '<div style="color:var(--text-tertiary);">Select an agent to inspect its configuration.</div>';
      return;
    }
    const editable = canManageAgent(agent);
    els.infoPaneTitle.textContent = `${agent.name} (@${agent.handle})`;
    els.infoPaneSub.textContent = agent.kind === 'team_bot'
      ? (editable ? 'Owner/Manager Edit Mode' : 'Collaborator Read-Only View')
      : 'Personal Copilot Configuration';

    const body = els.infoPaneBody;
    body.innerHTML = '';

    if (state.infoTab === 'overview') {
      if (!editable && agent.kind === 'team_bot') {
        const notice = document.createElement('div');
        notice.className = 'readonly-banner';
        notice.textContent = `Read-only for collaborators: Only ${agent.owner_display_name} or listed managers can edit this Team Bot blueprint.`;
        body.appendChild(notice);
      }

      const card = document.createElement('div');
      card.className = 'card-box';
      card.innerHTML = `
        <div class="card-section-title">Agent Blueprint &amp; Isolation</div>
        <div class="field-group">
          <label class="field-label">Description</label>
          <input id="edit-agent-desc" class="input" type="text" value="${escapeHtml(agent.description)}" ${editable ? '' : 'disabled'} />
        </div>
        <div class="field-group">
          <label class="field-label">System Instructions (injected cleanly into Block 1)</label>
          <textarea id="edit-agent-inst" class="input" rows="5" ${editable ? '' : 'disabled'}>${escapeHtml(agent.instructions)}</textarea>
        </div>
        <div class="row-2">
          <div class="field-group">
            <label class="field-label">Default Mode</label>
            <select id="edit-agent-mode" class="input" ${editable ? '' : 'disabled'}>
              <option value="execute" ${agent.default_mode === 'execute' ? 'selected' : ''}>execute</option>
              <option value="plan" ${agent.default_mode === 'plan' ? 'selected' : ''}>plan (read-only)</option>
            </select>
          </div>
          <div class="field-group">
            <label class="field-label">Service Account</label>
            <input id="edit-agent-sa" class="input mono" type="text" value="${escapeHtml(agent.service_account_label || '')}" ${editable ? '' : 'disabled'} />
          </div>
        </div>
        <label class="checkbox-row">
          <input id="edit-agent-wt" type="checkbox" ${agent.isolate_worktree ? 'checked' : ''} ${editable ? '' : 'disabled'} />
          <span>Isolate each task in its own Git worktree</span>
        </label>
        <label class="checkbox-row">
          <input id="edit-agent-pub" type="checkbox" ${agent.published ? 'checked' : ''} ${editable ? '' : 'disabled'} />
          <span>Published to Team Directory</span>
        </label>
        ${editable ? '<button id="btn-save-agent-overview" class="btn-primary-sm">Save Blueprint Changes</button>' : ''}
      `;
      body.appendChild(card);

      if (editable) {
        card.querySelector('#btn-save-agent-overview').addEventListener('click', async () => {
          await apiFetch(`/api/agents/${encodeURIComponent(agent.id)}`, {
            method: 'PUT',
            body: JSON.stringify({
              description: card.querySelector('#edit-agent-desc').value,
              instructions: card.querySelector('#edit-agent-inst').value,
              default_mode: card.querySelector('#edit-agent-mode').value,
              service_account_label: card.querySelector('#edit-agent-sa').value,
              isolate_worktree: card.querySelector('#edit-agent-wt').checked,
              published: card.querySelector('#edit-agent-pub').checked,
            }),
          });
          await refreshRosterAndSessions();
        });
      }
      return;
    }

    if (state.infoTab === 'skills') {
      const listCard = document.createElement('div');
      listCard.className = 'card-box';
      listCard.innerHTML = `<div class="card-section-title">Available SKILL.md Playbooks (${state.skills.length})</div><div id="tab-skills-stack" class="stack-sm"></div>`;
      const stack = listCard.querySelector('#tab-skills-stack');
      for (const sk of state.skills) {
        const bound = (agent.skill_names || []).includes(sk.name);
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `
          <div class="card-row-main">
            <div class="card-row-title mono">${escapeHtml(sk.name)} ${bound ? '<span class="badge badge-blue">Bound</span>' : ''}</div>
            <div class="card-row-desc">${escapeHtml(sk.description)}</div>
          </div>
        `;
        stack.appendChild(row);
      }
      body.appendChild(listCard);

      const addCard = document.createElement('div');
      addCard.className = 'card-box';
      addCard.innerHTML = `
        <div class="card-section-title">Save New Skill Playbook</div>
        <input id="tab-skill-name" class="input mono" type="text" placeholder="skill-slug" />
        <input id="tab-skill-desc" class="input" type="text" placeholder="One-sentence trigger description" />
        <textarea id="tab-skill-inst" class="input" rows="3" placeholder="Step-by-step instructions..."></textarea>
        <button id="btn-tab-save-skill" class="btn-primary-sm">Save SKILL.md</button>
      `;
      addCard.querySelector('#btn-tab-save-skill').addEventListener('click', async () => {
        const name = addCard.querySelector('#tab-skill-name').value.trim();
        const description = addCard.querySelector('#tab-skill-desc').value.trim();
        const instructions = addCard.querySelector('#tab-skill-inst').value.trim();
        if (!name || !instructions) return;
        await apiFetch('/api/skills', { method: 'POST', body: JSON.stringify({ name, description, instructions }) });
        await refreshActiveAgentResources();
      });
      body.appendChild(addCard);
      return;
    }

    if (state.infoTab === 'memories') {
      const card = document.createElement('div');
      card.className = 'card-box';
      card.innerHTML = `<div class="card-section-title">Active Memories (Global, Workspace &amp; Agent)</div><div id="tab-mem-stack" class="stack-sm"></div>`;
      const stack = card.querySelector('#tab-mem-stack');
      const teamBots = state.agents.filter((a) => a.kind === 'team_bot');
      for (const m of state.memories) {
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `
          <div class="card-row-main">
            <div class="card-row-title mono">[${escapeHtml(m.scope)}] ${escapeHtml(m.key)}</div>
            <div class="card-row-desc">${escapeHtml(m.content)}</div>
          </div>
          <div class="stack-sm">
            ${m.scope !== 'agent' && teamBots.length > 0 ? '<button class="btn-outline-sm" data-promote="1">Promote</button>' : ''}
            <button class="btn-danger-sm" data-del="1">Del</button>
          </div>
        `;
        const promBtn = row.querySelector('[data-promote]');
        if (promBtn) {
          promBtn.addEventListener('click', async () => {
            const targetId = agent.kind === 'team_bot' ? agent.id : teamBots[0].id;
            await apiFetch(`/api/memories/${encodeURIComponent(m.id)}/promote`, {
              method: 'POST',
              body: JSON.stringify({ agent_id: targetId }),
            });
            await refreshActiveAgentResources();
          });
        }
        row.querySelector('[data-del]').addEventListener('click', async () => {
          await apiFetch(`/api/memories/${encodeURIComponent(m.id)}`, { method: 'DELETE' });
          await refreshActiveAgentResources();
        });
        stack.appendChild(row);
      }
      body.appendChild(card);

      const addMem = document.createElement('div');
      addMem.className = 'card-box';
      addMem.innerHTML = `
        <div class="card-section-title">Add Memory</div>
        <div class="row-2">
          <input id="tab-mem-key" class="input mono" type="text" placeholder="memory_key" />
          <select id="tab-mem-scope" class="input mono">
            <option value="agent">agent (this bot)</option>
            <option value="workspace">workspace</option>
            <option value="global">global (personal)</option>
          </select>
        </div>
        <textarea id="tab-mem-content" class="input" rows="2" placeholder="Fact or rule..."></textarea>
        <button id="btn-tab-save-mem" class="btn-primary-sm">Save Memory</button>
      `;
      addMem.querySelector('#btn-tab-save-mem').addEventListener('click', async () => {
        const key = addMem.querySelector('#tab-mem-key').value.trim();
        const scope = addMem.querySelector('#tab-mem-scope').value;
        const content = addMem.querySelector('#tab-mem-content').value.trim();
        if (!key || !content) return;
        const sess = activeSession();
        const ws = sess?.cwd || (window.eaDesktop ? await window.eaDesktop.getDefaultWorkspace() : '.');
        await apiFetch('/api/memories', {
          method: 'POST',
          body: JSON.stringify({ scope, workspace_cwd: ws, agent_id: agent.id, key, content, tags: [] }),
        });
        await refreshActiveAgentResources();
      });
      body.appendChild(addMem);
      return;
    }

    if (state.infoTab === 'automations') {
      const card = document.createElement('div');
      card.className = 'card-box';
      card.innerHTML = `<div class="card-section-title">Scheduled Routines &amp; Webhooks (${state.routines.length})</div><div id="tab-rtn-stack" class="stack-sm"></div>`;
      const stack = card.querySelector('#tab-rtn-stack');
      for (const r of state.routines) {
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `
          <div class="card-row-main">
            <div class="card-row-title">${escapeHtml(r.name)} <span class="badge badge-neutral mono">${escapeHtml(r.trigger?.kind)}</span></div>
            <div class="card-row-desc mono">${escapeHtml(r.prompt)}</div>
          </div>
          <div class="stack-sm">
            <button class="btn-primary-sm" data-run="1">Run Now</button>
            <button class="btn-danger-sm" data-del="1">Del</button>
          </div>
        `;
        row.querySelector('[data-run]').addEventListener('click', async () => {
          const trig = await apiFetch(`/api/routines/${encodeURIComponent(r.id)}/run`, { method: 'POST' });
          state.activeSessionId = trig.session_id;
          await refreshRosterAndSessions();
        });
        row.querySelector('[data-del]').addEventListener('click', async () => {
          await apiFetch(`/api/routines/${encodeURIComponent(r.id)}`, { method: 'DELETE' });
          await refreshActiveAgentResources();
        });
        stack.appendChild(row);
      }
      body.appendChild(card);

      const canCreateRtn = agent.kind === 'personal' || agent.allow_collaborator_routines || editable;
      if (canCreateRtn) {
        const addRtn = document.createElement('div');
        addRtn.className = 'card-box';
        addRtn.innerHTML = `
          <div class="card-section-title">Create Routine for @${escapeHtml(agent.handle)}</div>
          <input id="tab-rtn-name" class="input" type="text" placeholder="Daily Dependency CVE Audit" />
          <div class="row-2">
            <select id="tab-rtn-kind" class="input mono">
              <option value="cron">cron</option>
              <option value="interval">interval (sec)</option>
              <option value="webhook">webhook</option>
            </select>
            <input id="tab-rtn-expr" class="input mono" type="text" value="0 9 * * 1-5" />
          </div>
          <textarea id="tab-rtn-prompt" class="input" rows="2" placeholder="Prompt to execute automatically..."></textarea>
          <button id="btn-tab-save-rtn" class="btn-primary-sm">Create Routine</button>
        `;
        addRtn.querySelector('#btn-tab-save-rtn').addEventListener('click', async () => {
          const name = addRtn.querySelector('#tab-rtn-name').value.trim();
          const kind = addRtn.querySelector('#tab-rtn-kind').value;
          const expr = addRtn.querySelector('#tab-rtn-expr').value.trim();
          const prompt = addRtn.querySelector('#tab-rtn-prompt').value.trim();
          if (!name || !prompt) return;
          const trigger = kind === 'cron'
            ? { kind: 'cron', expr }
            : kind === 'interval'
              ? { kind: 'interval', seconds: Number(expr) || 3600 }
              : { kind: 'webhook' };
          const sess = activeSession();
          const cwd = sess?.source_repo_cwd || sess?.cwd || (window.eaDesktop ? await window.eaDesktop.getDefaultWorkspace() : '.');
          await apiFetch('/api/routines', {
            method: 'POST',
            body: JSON.stringify({ name, cwd, prompt, mode: agent.default_mode, trigger, enabled: true, agent_id: agent.id }),
          });
          await refreshActiveAgentResources();
        });
        body.appendChild(addRtn);
      }
      return;
    }

    if (state.infoTab === 'secrets') {
      const card = document.createElement('div');
      card.className = 'card-box';
      card.innerHTML = `
        <div class="card-section-title">Host-Side Service Account Secrets (Egress Proxy Injection)</div>
        <div style="font-size:11.5px;color:var(--text-tertiary);">Raw values never leave the daemon or enter child sandbox env vars. They are injected on-the-fly only for matching HTTPS hosts.</div>
        <div id="tab-sec-stack" class="stack-sm"></div>
      `;
      const stack = card.querySelector('#tab-sec-stack');
      for (const sec of state.secrets) {
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `
          <div class="card-row-main">
            <div class="card-row-title mono">${escapeHtml(sec.name)} · ${escapeHtml(sec.target_host)}</div>
            <div class="card-row-desc mono">${escapeHtml(sec.header_name)}: ${escapeHtml(sec.redacted_preview)}</div>
          </div>
          ${editable ? `<button class="btn-danger-sm" data-del="1">Del</button>` : ''}
        `;
        const del = row.querySelector('[data-del]');
        if (del) {
          del.addEventListener('click', async () => {
            await apiFetch(`/api/agents/${encodeURIComponent(agent.id)}/secrets/${encodeURIComponent(sec.name)}`, { method: 'DELETE' });
            await refreshActiveAgentResources();
          });
        }
        stack.appendChild(row);
      }
      body.appendChild(card);

      if (editable) {
        const addSec = document.createElement('div');
        addSec.className = 'card-box';
        addSec.innerHTML = `
          <div class="card-section-title">Add / Update Bot Secret</div>
          <div class="row-2">
            <input id="sec-name" class="input mono" type="text" placeholder="GITLAB_TOKEN" />
            <input id="sec-host" class="input mono" type="text" placeholder="gitlab.company.internal" />
          </div>
          <div class="row-2">
            <input id="sec-hdr" class="input mono" type="text" value="Authorization" />
            <input id="sec-val" class="input mono" type="password" placeholder="Bearer ..." />
          </div>
          <button id="btn-save-sec" class="btn-primary-sm">Store Secret in Host Vault</button>
        `;
        addSec.querySelector('#btn-save-sec').addEventListener('click', async () => {
          const name = addSec.querySelector('#sec-name').value.trim();
          const target_host = addSec.querySelector('#sec-host').value.trim();
          const header_name = addSec.querySelector('#sec-hdr').value.trim();
          const value = addSec.querySelector('#sec-val').value;
          if (!name || !target_host || !value) return;
          await apiFetch(`/api/agents/${encodeURIComponent(agent.id)}/secrets`, {
            method: 'POST',
            body: JSON.stringify({ name, description: 'Added via Desktop UI', target_host, header_name, value }),
          });
          await refreshActiveAgentResources();
        });
        body.appendChild(addSec);
      }
      return;
    }

    if (state.infoTab === 'access') {
      const card = document.createElement('div');
      card.className = 'card-box';
      card.innerHTML = `
        <div class="card-section-title">Governance, Managers &amp; Approvers</div>
        <div class="card-row-item"><div class="card-row-main"><div class="card-row-title">Owner</div><div class="card-row-desc mono">${escapeHtml(agent.owner_display_name)} (${escapeHtml(agent.owner_id)})</div></div></div>
        <div class="card-row-item"><div class="card-row-main"><div class="card-row-title">Managers</div><div class="card-row-desc mono">${escapeHtml((agent.managers || []).join(', ') || 'Owner only')}</div></div></div>
        <div class="card-row-item"><div class="card-row-main"><div class="card-row-title">Approval Escalation Targets</div><div class="card-row-desc mono">${escapeHtml((agent.approver_ids || []).join(', ') || 'Owner/Managers')}</div></div></div>
      `;
      body.appendChild(card);

      const auditCard = document.createElement('div');
      auditCard.className = 'card-box';
      auditCard.innerHTML = `<div class="card-section-title">Recent Sentinel Audit Log (${state.auditLogs.length})</div><div id="tab-audit-stack" class="stack-sm"></div>`;
      const stack = auditCard.querySelector('#tab-audit-stack');
      for (const a of state.auditLogs.slice(0, 10)) {
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `<div class="card-row-main"><div class="card-row-title mono">[${escapeHtml(a.decision)}] ${escapeHtml(a.category)}</div><div class="card-row-desc mono">${escapeHtml(a.target)}</div></div>`;
        stack.appendChild(row);
      }
      body.appendChild(auditCard);
      return;
    }

    if (state.infoTab === 'checkpoints') {
      const wtCard = document.createElement('div');
      wtCard.className = 'card-box';
      wtCard.innerHTML = `
        <div class="card-section-title">Isolated Worktree Diff</div>
        <pre class="tool-card-out" style="max-height:260px;">${escapeHtml(state.worktreeDiff?.diff || 'No active session or worktree diff available.')}</pre>
      `;
      body.appendChild(wtCard);

      const cpCard = document.createElement('div');
      cpCard.className = 'card-box';
      cpCard.innerHTML = `<div class="card-section-title">Shadow Git Checkpoints (${state.checkpoints.length})</div><div id="tab-cp-stack" class="stack-sm"></div>`;
      const stack = cpCard.querySelector('#tab-cp-stack');
      for (const cp of state.checkpoints) {
        const row = document.createElement('div');
        row.className = 'card-row-item';
        row.innerHTML = `
          <div class="card-row-main">
            <div class="card-row-title">${escapeHtml(cp.label)}</div>
            <div class="card-row-desc mono">${escapeHtml((cp.files_changed || []).join(', ') || 'baseline')}</div>
          </div>
          <button class="btn-outline-sm">Undo</button>
        `;
        row.querySelector('button').addEventListener('click', () => {
          if (state.ws && state.ws.readyState === WebSocket.OPEN) {
            state.ws.send(JSON.stringify({
              id: `undo_${Date.now()}`,
              session_id: state.activeSessionId,
              op: { type: 'undo_to_checkpoint', checkpoint_id: cp.checkpoint_id },
            }));
          }
        });
        stack.appendChild(row);
      }
      body.appendChild(cpCard);
    }
  }

  // --- Wire Event Handlers & Modals ---

  function openModal(id) {
    document.getElementById(id).classList.remove('hidden');
  }
  function closeModal(id) {
    document.getElementById(id).classList.add('hidden');
  }

  document.querySelectorAll('.modal-close').forEach((btn) => {
    btn.addEventListener('click', () => closeModal(btn.dataset.close));
  });

  document.getElementById('btn-theme-toggle').addEventListener('click', () => {
    applyTheme(state.theme === 'dark' ? 'light' : 'dark');
  });

  els.principalSelect.addEventListener('change', async () => {
    state.principalId = els.principalSelect.value;
    localStorage.setItem('ea_principal_id', state.principalId);
    await refreshRosterAndSessions();
  });

  document.getElementById('btn-toggle-infopane').addEventListener('click', () => {
    state.infoOpen = !state.infoOpen;
    els.appShell.classList.toggle('info-collapsed', !state.infoOpen);
    document.getElementById('btn-toggle-infopane').classList.toggle('active', state.infoOpen);
  });

  document.getElementById('btn-close-infopane').addEventListener('click', () => {
    state.infoOpen = false;
    els.appShell.classList.add('info-collapsed');
    document.getElementById('btn-toggle-infopane').classList.remove('active');
  });

  els.btnWorktreePill.addEventListener('click', () => openInfoPaneTab('checkpoints'));

  document.querySelectorAll('.info-tab').forEach((b) => {
    b.addEventListener('click', () => openInfoPaneTab(b.dataset.tab));
  });

  document.querySelectorAll('#mode-switch .seg-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const mode = btn.dataset.mode;
      updateModeButtons(mode);
      if (state.ws && state.ws.readyState === WebSocket.OPEN && state.activeSessionId) {
        state.ws.send(JSON.stringify({
          id: `cfg_${Date.now()}`,
          session_id: state.activeSessionId,
          op: { type: 'configure_session', mode, security: null, provider: null },
        }));
      }
    });
  });

  els.btnSend.addEventListener('click', sendPrompt);
  els.promptInput.addEventListener('keydown', (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
      e.preventDefault();
      sendPrompt();
    }
  });

  els.btnCompact.addEventListener('click', () => {
    if (state.ws && state.ws.readyState === WebSocket.OPEN && state.activeSessionId) {
      state.ws.send(JSON.stringify({ id: `cmp_${Date.now()}`, session_id: state.activeSessionId, op: { type: 'compact_now' } }));
    }
  });

  els.btnStop.addEventListener('click', () => {
    if (state.ws && state.ws.readyState === WebSocket.OPEN && state.activeSessionId) {
      state.ws.send(JSON.stringify({ id: `int_${Date.now()}`, session_id: state.activeSessionId, op: { type: 'interrupt' } }));
    }
  });

  document.getElementById('btn-new-personal-bot').addEventListener('click', () => {
    document.getElementById('new-agent-kind').value = 'personal';
    document.getElementById('new-agent-worktree').checked = false;
    openModal('create-agent-modal');
  });

  document.getElementById('btn-new-team-bot').addEventListener('click', () => {
    document.getElementById('new-agent-kind').value = 'team_bot';
    document.getElementById('new-agent-worktree').checked = true;
    openModal('create-agent-modal');
  });

  document.getElementById('btn-submit-create-agent').addEventListener('click', async () => {
    const name = document.getElementById('new-agent-name').value.trim();
    if (!name) return;
    const created = await apiFetch('/api/agents', {
      method: 'POST',
      body: JSON.stringify({
        kind: document.getElementById('new-agent-kind').value,
        name,
        handle: document.getElementById('new-agent-handle').value.trim() || null,
        description: document.getElementById('new-agent-desc').value.trim(),
        instructions: document.getElementById('new-agent-inst').value.trim(),
        service_account_label: document.getElementById('new-agent-sa').value.trim() || null,
        default_mode: document.getElementById('new-agent-mode').value,
        isolate_worktree: document.getElementById('new-agent-worktree').checked,
      }),
    });
    state.activeAgentId = created.id;
    state.activeSessionId = null;
    closeModal('create-agent-modal');
    await refreshRosterAndSessions();
  });

  document.getElementById('btn-new-thread').addEventListener('click', async () => {
    const agent = activeAgent();
    const defWs = window.eaDesktop ? await window.eaDesktop.getDefaultWorkspace() : '';
    document.getElementById('sess-cwd').value = defWs;
    document.getElementById('sess-mode').value = agent?.default_mode || 'execute';
    document.getElementById('sess-worktree').checked = Boolean(agent?.isolate_worktree);
    openModal('new-session-modal');
  });

  document.getElementById('btn-sess-pick').addEventListener('click', async () => {
    if (window.eaDesktop?.pickDirectory) {
      const d = await window.eaDesktop.pickDirectory();
      if (d) document.getElementById('sess-cwd').value = d;
    }
  });

  document.getElementById('btn-submit-new-session').addEventListener('click', async () => {
    const agent = activeAgent();
    const cwd = document.getElementById('sess-cwd').value.trim();
    if (!cwd) return;
    const created = await apiFetch(
      agent ? `/api/agents/${encodeURIComponent(agent.id)}/sessions` : '/api/sessions',
      {
        method: 'POST',
        body: JSON.stringify({
          title: document.getElementById('sess-title').value.trim() || null,
          cwd,
          mode: document.getElementById('sess-mode').value,
          use_worktree: document.getElementById('sess-worktree').checked,
        }),
      },
    );
    state.activeSessionId = created.session_id;
    closeModal('new-session-modal');
    await refreshRosterAndSessions();
  });

  async function openSettingsModal() {
    document.getElementById('cfg-daemon-url').value = state.daemonUrl;
    document.getElementById('cfg-daemon-token').value = state.authToken;
    if (state.config) {
      const p = state.config.provider || {};
      document.getElementById('cfg-provider-kind').value = p.kind || 'deep_seek';
      document.getElementById('cfg-base-url').value = p.base_url || '';
      document.getElementById('cfg-model').value = p.model || '';
      document.getElementById('cfg-api-key').value = p.api_key || '';
      document.getElementById('cfg-context-window').value = p.context_window || 128000;
      document.getElementById('cfg-security').value = state.config.security || 'auto_safe';
      document.getElementById('cfg-egress-hosts').value = (state.config.allowed_egress_hosts || []).join(', ');
      document.getElementById('cfg-notify-url').value = state.config.notification_webhook_url || '';
      document.getElementById('cfg-private-ips').checked = Boolean(state.config.allow_private_egress_ips);
    }
    openModal('settings-modal');
  }

  document.getElementById('btn-open-settings').addEventListener('click', openSettingsModal);
  document.getElementById('btn-daemon-target').addEventListener('click', openSettingsModal);

  document.getElementById('preset-deepseek').addEventListener('click', () => {
    document.getElementById('cfg-provider-kind').value = 'deep_seek';
    document.getElementById('cfg-base-url').value = 'https://api.deepseek.com/v1';
    document.getElementById('cfg-model').value = 'deepseek-reasoner';
    document.getElementById('cfg-context-window').value = 128000;
  });

  document.getElementById('preset-macstudio').addEventListener('click', () => {
    document.getElementById('cfg-provider-kind').value = 'open_ai_compat';
    document.getElementById('cfg-base-url').value = 'http://mac-studio.local:8000/v1';
    document.getElementById('cfg-model').value = 'qwen3.8-next';
    document.getElementById('cfg-context-window').value = 262144;
    document.getElementById('cfg-private-ips').checked = true;
  });

  document.getElementById('preset-mock').addEventListener('click', () => {
    document.getElementById('cfg-provider-kind').value = 'mock';
    document.getElementById('cfg-base-url').value = 'mock://local';
    document.getElementById('cfg-model').value = 'ea-mock-coder';
    document.getElementById('cfg-context-window').value = 128000;
  });

  document.getElementById('btn-save-settings').addEventListener('click', async () => {
    state.daemonUrl = document.getElementById('cfg-daemon-url').value.trim() || 'http://127.0.0.1:9800';
    state.authToken = document.getElementById('cfg-daemon-token').value.trim();
    localStorage.setItem('ea_daemon_url', state.daemonUrl);
    localStorage.setItem('ea_auth_token', state.authToken);

    const payload = {
      provider: {
        kind: document.getElementById('cfg-provider-kind').value,
        base_url: document.getElementById('cfg-base-url').value.trim(),
        api_key: document.getElementById('cfg-api-key').value.trim() || null,
        model: document.getElementById('cfg-model').value.trim(),
        context_window: Number(document.getElementById('cfg-context-window').value) || 128000,
        max_output_tokens: 8192,
        temperature: 0.2,
      },
      security: document.getElementById('cfg-security').value,
      allowed_egress_hosts: document.getElementById('cfg-egress-hosts').value.split(',').map((s) => s.trim()).filter(Boolean),
      allow_private_egress_ips: document.getElementById('cfg-private-ips').checked,
      notification_webhook_url: document.getElementById('cfg-notify-url').value.trim() || null,
    };
    state.config = await apiFetch('/api/config', { method: 'PUT', body: JSON.stringify(payload) });
    closeModal('settings-modal');
    await refreshHealthAndPrincipals();
    renderHeader();
  });

  async function refreshInfraModal() {
    const [mcps, hooks] = await Promise.all([
      apiFetch('/api/mcp/servers').catch(() => []),
      apiFetch('/api/hooks').catch(() => []),
    ]);
    const mcpEl = document.getElementById('infra-mcp-list');
    mcpEl.innerHTML = '';
    for (const st of mcps) {
      const row = document.createElement('div');
      row.className = 'card-row-item';
      row.innerHTML = `
        <div class="card-row-main">
          <div class="card-row-title mono">${escapeHtml(st.server.name)} · ${st.connected ? 'connected' : 'disconnected'} (${st.tools?.length || 0} tools)</div>
          <div class="card-row-desc mono">${escapeHtml(JSON.stringify(st.server.spec))}</div>
        </div>
        <button class="btn-danger-sm">Remove</button>
      `;
      row.querySelector('button').addEventListener('click', async () => {
        await apiFetch(`/api/mcp/servers/${encodeURIComponent(st.server.id)}`, { method: 'DELETE' });
        await refreshInfraModal();
      });
      mcpEl.appendChild(row);
    }

    const hookEl = document.getElementById('infra-hooks-list');
    hookEl.innerHTML = '';
    for (const h of hooks) {
      const row = document.createElement('div');
      row.className = 'card-row-item';
      row.innerHTML = `
        <div class="card-row-main">
          <div class="card-row-title">${escapeHtml(h.name)} <span class="badge badge-neutral mono">${escapeHtml(h.event)}</span></div>
          <div class="card-row-desc mono">${escapeHtml(h.command || h.webhook_url || '')}</div>
        </div>
        <button class="btn-danger-sm">Delete</button>
      `;
      row.querySelector('button').addEventListener('click', async () => {
        await apiFetch(`/api/hooks/${encodeURIComponent(h.id)}`, { method: 'DELETE' });
        await refreshInfraModal();
      });
      hookEl.appendChild(row);
    }
  }

  document.getElementById('btn-open-global-infra').addEventListener('click', async () => {
    await refreshInfraModal();
    openModal('infra-modal');
  });

  document.getElementById('btn-create-mcp').addEventListener('click', async () => {
    const name = document.getElementById('mcp-name').value.trim();
    const transport = document.getElementById('mcp-transport').value;
    const target = document.getElementById('mcp-target').value.trim();
    const extra = document.getElementById('mcp-extra').value.trim();
    if (!name || !target) return;
    const spec = transport === 'stdio'
      ? { transport: 'stdio', command: target, args: extra ? extra.split(/\s+/) : [], env: {} }
      : { transport: 'http', url: target, headers: extra ? JSON.parse(extra) : {} };
    await apiFetch('/api/mcp/servers', { method: 'POST', body: JSON.stringify({ name, enabled: true, spec }) });
    await refreshInfraModal();
  });

  document.getElementById('btn-save-hook').addEventListener('click', async () => {
    const name = document.getElementById('hook-name').value.trim();
    const event = document.getElementById('hook-event').value;
    const tool_matcher = document.getElementById('hook-matcher').value.trim() || null;
    const command = document.getElementById('hook-command').value.trim() || null;
    if (!name || !command) return;
    await apiFetch('/api/hooks', { method: 'POST', body: JSON.stringify({ name, event, tool_matcher, command, webhook_url: null, enabled: true }) });
    await refreshInfraModal();
  });

  // --- Boot & Electron Smoke Verification ---

  async function boot() {
    applyTheme(state.theme);
    const ok = await refreshHealthAndPrincipals();

    if (window.eaDesktop?.isSmokeTest) {
      try {
        if (!ok) throw new Error('daemon health check failed');
        await refreshRosterAndSessions();

        const hasPersonal = state.agents.some((a) => a.kind === 'personal');
        const hasTeam = state.agents.some((a) => a.kind === 'team_bot');
        if (!hasPersonal || !hasTeam) {
          throw new Error('missing seeded personal or team_bot agent');
        }
        if (
          els.personalBotsList.children.length === 0 ||
          els.teamBotsList.children.length === 0
        ) {
          throw new Error('sidebar dual archetypes failed to render');
        }

        const ws = await window.eaDesktop.getDefaultWorkspace();
        const created = await apiFetch('/api/agents/agt_team_sec_fixer/sessions', {
          method: 'POST',
          body: JSON.stringify({
            title: 'Smoke SecFixer',
            cwd: ws,
            mode: 'execute',
            use_worktree: false,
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
          const wsUrl = `${state.daemonUrl.replace(/^http/, 'ws')}/ws?session_id=${encodeURIComponent(created.session_id)}&after_seq=0&principal_id=usr_alice`;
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

    if (ok) {
      await refreshRosterAndSessions();
    }
  }

  boot();
})();
