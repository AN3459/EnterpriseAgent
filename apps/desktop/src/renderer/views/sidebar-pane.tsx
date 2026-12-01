import React, { useState } from 'react';
import type { AgentProfile, SessionMeta } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState, useSidebarState } from '../app-runtime/index.js';
import { AgentAvatar } from '../components/index.js';

export const SidebarPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();

  const [renamingSessionId, setRenamingSessionId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');

  if (sidebar.isCollapsed) {
    return null;
  }

  const personalAgents = state.agents.filter((a) => a.kind === 'personal');
  const teamBots = state.agents.filter((a) => a.kind === 'team_bot');
  const pinnedAgents = state.agents.filter((a) => sidebar.pinnedAgentIds.includes(a.id));

  const sessionsForAgent = (agentId: string): SessionMeta[] =>
    state.sessions.filter((s) => s.agent_id === agentId);

  const commitRename = async (sessionId: string) => {
    const draft = renameDraft.trim();
    setRenamingSessionId(null);
    if (!draft) return;
    await runtime.renameSession(sessionId, draft);
  };

  const renderAgentItem = (agent: AgentProfile, keyPrefix: string) => {
    const isAgentActive = state.selectedAgentId === agent.id;
    const isPinned = sidebar.pinnedAgentIds.includes(agent.id);
    const agentSessions = sessionsForAgent(agent.id);

    return (
      <div key={`${keyPrefix}-${agent.id}`} className="agent-roster">
        <div
          className={`agent-row ${isAgentActive ? 'active' : ''}`}
          onClick={() => void runtime.selectAgent(agent.id)}
          role="button"
          tabIndex={0}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              void runtime.selectAgent(agent.id);
            }
          }}
        >
          <AgentAvatar
            shape={agent.avatar_shape}
            color={agent.avatar_color}
            size="sm"
            name={agent.name}
          />
          <div style={{ minWidth: 0, flex: 1 }}>
            <div
              style={{ fontSize: '13px', fontWeight: 600, truncate: 'clip' } as React.CSSProperties}
            >
              {agent.name}
            </div>
            <div style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
              @{agent.handle}
              {agent.kind === 'team_bot' && !agent.published ? ' · draft' : ''}
            </div>
          </div>
          <button
            type="button"
            className="btn-ghost"
            style={{ padding: '2px 5px', fontSize: '12px' }}
            title={isPinned ? 'Unpin agent' : 'Pin agent'}
            onClick={(e) => {
              e.stopPropagation();
              void runtime.togglePinnedAgent(agent.id);
            }}
          >
            {isPinned ? '★' : '☆'}
          </button>
          <button
            type="button"
            className="btn-ghost"
            style={{ padding: '2px 6px', fontSize: '13px' }}
            title={`New conversation with ${agent.name}`}
            onClick={(e) => {
              e.stopPropagation();
              runtime.openModal({ kind: 'new-session', agentId: agent.id });
            }}
          >
            +
          </button>
        </div>

        {(isAgentActive || agentSessions.some((s) => s.session_id === state.selectedSessionId)) &&
          agentSessions.length > 0 && (
            <div className="thread-sublist">
              {agentSessions.map((session) => {
                const isSelected = session.session_id === state.selectedSessionId;
                const isRenaming = renamingSessionId === session.session_id;
                return (
                  <div
                    key={session.session_id}
                    className={`thread-item ${isSelected ? 'active' : ''}`}
                    onClick={() => {
                      if (!isRenaming) {
                        void runtime.selectSession(session.session_id);
                      }
                    }}
                  >
                    <div className="thread-row">
                      {isRenaming ? (
                        <input
                          className="input"
                          style={{ padding: '3px 6px', fontSize: '12px' }}
                          value={renameDraft}
                          autoFocus
                          onChange={(e) => setRenameDraft(e.target.value)}
                          onClick={(e) => e.stopPropagation()}
                          onBlur={() => void commitRename(session.session_id)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter') {
                              e.preventDefault();
                              void commitRename(session.session_id);
                            } else if (e.key === 'Escape') {
                              setRenamingSessionId(null);
                            }
                          }}
                        />
                      ) : (
                        <>
                          <span
                            style={{
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                              whiteSpace: 'nowrap',
                              flex: 1,
                              minWidth: 0,
                            }}
                          >
                            {session.title}
                          </span>
                          <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
                            {session.source_repo_cwd && <span className="wt-mini">WT</span>}
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ padding: '1px 4px', fontSize: '11px' }}
                              title="Rename thread"
                              onClick={(e) => {
                                e.stopPropagation();
                                setRenamingSessionId(session.session_id);
                                setRenameDraft(session.title);
                              }}
                            >
                              ✎
                            </button>
                            <button
                              type="button"
                              className="btn-ghost"
                              style={{ padding: '1px 4px', fontSize: '11px' }}
                              title="Delete thread"
                              onClick={(e) => {
                                e.stopPropagation();
                                void runtime.deleteSession(session.session_id);
                              }}
                            >
                              ×
                            </button>
                          </div>
                        </>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
      </div>
    );
  };

  return (
    <aside className="sidebar">
      <div className="sidebar-top">
        <div className="brand-row">
          <div className="brand-mark">
            <span
              style={{
                width: '10px',
                height: '10px',
                borderRadius: '3px',
                background: 'var(--accent)',
                display: 'inline-block',
              }}
            />
            <span>EnterpriseAgent</span>
          </div>
          <div style={{ display: 'flex', gap: '4px' }}>
            <button
              type="button"
              className="btn-ghost"
              title="Toggle Dark / Light theme"
              onClick={() => void runtime.toggleTheme()}
            >
              {state.theme === 'dark' ? '☀' : '☾'}
            </button>
            <button
              type="button"
              className="btn-ghost"
              title="Collapse sidebar"
              onClick={() => void runtime.toggleSidebarCollapsed()}
            >
              ◧
            </button>
          </div>
        </div>

        <div className="principal-box">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <label htmlFor="principal-select">Active Principal</label>
            <button
              type="button"
              className="btn-ghost"
              style={{ padding: '1px 5px', fontSize: '11px' }}
              onClick={() => runtime.openModal({ kind: 'infra', section: 'principals' })}
            >
              Manage
            </button>
          </div>
          <select
            id="principal-select"
            value={state.activePrincipalId}
            onChange={(e) => void runtime.switchPrincipal(e.target.value)}
          >
            {state.principals.map((p) => (
              <option key={p.id} value={p.id}>
                {p.display_name} ({p.role_title})
              </option>
            ))}
          </select>
        </div>

        <button
          type="button"
          className="endpoint-pill"
          style={{ textAlign: 'left', cursor: 'pointer', width: '100%' }}
          onClick={() => runtime.openModal({ kind: 'settings' })}
        >
          <span style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
            <span
              style={{
                width: '7px',
                height: '7px',
                borderRadius: '50%',
                background:
                  state.transportState === 'connected' && state.daemonStatus?.reachable
                    ? 'var(--success)'
                    : 'var(--warning)',
              }}
            />
            <span>
              {state.transportState === 'connected' ? 'Coordinator Ready' : 'Reconnecting…'}
            </span>
          </span>
          <span style={{ color: 'var(--text-faint)' }}>
            {state.daemonConfig?.provider.model ?? state.endpointSettings?.daemonUrl ?? ''}
          </span>
        </button>
      </div>

      <div className="sidebar-scroll">
        {pinnedAgents.length > 0 && (
          <div className="agent-group">
            <div className="section-header">
              <span>Pinned</span>
            </div>
            {pinnedAgents.map((agent) => renderAgentItem(agent, 'pin'))}
          </div>
        )}

        <div className="agent-group">
          <div className="section-header">
            <span>Personal Assistants</span>
            <button
              type="button"
              className="icon-btn"
              title="Create Personal Assistant"
              onClick={() => runtime.openModal({ kind: 'create-agent', defaultKind: 'personal' })}
            >
              +
            </button>
          </div>
          {personalAgents.map((agent) => renderAgentItem(agent, 'personal'))}
        </div>

        <div className="agent-group">
          <div className="section-header">
            <span>Team Bots</span>
            <button
              type="button"
              className="icon-btn"
              title="Create Team Bot"
              onClick={() => runtime.openModal({ kind: 'create-agent', defaultKind: 'team_bot' })}
            >
              +
            </button>
          </div>
          {teamBots.map((agent) => renderAgentItem(agent, 'team'))}
        </div>
      </div>

      <div className="sidebar-footer">
        <div style={{ display: 'flex', gap: '6px' }}>
          <button
            type="button"
            className="btn-outline-sm"
            style={{ flex: 1 }}
            onClick={() => runtime.openModal({ kind: 'infra', section: 'mcp' })}
          >
            MCP & Hooks
          </button>
          <button
            type="button"
            className="btn-outline-sm"
            style={{ flex: 1 }}
            onClick={() => runtime.openModal({ kind: 'settings' })}
          >
            Settings
          </button>
        </div>
      </div>
    </aside>
  );
};
