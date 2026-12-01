/**
 * Authentic Grok Bot Sidebar & Collapsed Icon Rail (`sand-agents-sidebar`).
 */
import React, { useState } from 'react';
import type { AgentProfile, SessionMeta } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState, useSidebarState } from '../app-runtime/index.js';
import { AgentAvatar, Icon, IconButton } from '../components/index.js';

export const SidebarPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();

  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [quickMenuOpen, setQuickMenuOpen] = useState(false);
  const [principalMenuOpen, setPrincipalMenuOpen] = useState(false);
  const [personalOpen, setPersonalOpen] = useState(true);
  const [teamOpen, setTeamOpen] = useState(true);
  const [renamingSessionId, setRenamingSessionId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');

  const collapsed = sidebar.isCollapsed;
  const query = searchQuery.trim().toLowerCase();

  const filterAgent = (agent: AgentProfile) => {
    if (!query) return true;
    return (
      agent.name.toLowerCase().includes(query) ||
      agent.handle.toLowerCase().includes(query) ||
      agent.description.toLowerCase().includes(query)
    );
  };

  const personalAgents = state.agents.filter((a) => a.kind === 'personal').filter(filterAgent);
  const teamBots = state.agents.filter((a) => a.kind === 'team_bot').filter(filterAgent);
  const pinnedAgents = state.agents.filter((a) => sidebar.pinnedAgentIds.includes(a.id));

  const activePrincipal =
    state.principals.find((p) => p.id === state.activePrincipalId) ?? state.principals[0] ?? null;

  const sessionsForAgent = (agentId: string): SessionMeta[] =>
    state.sessions.filter((s) => s.agent_id === agentId);

  const commitRename = async (sessionId: string) => {
    const draft = renameDraft.trim();
    setRenamingSessionId(null);
    if (!draft) return;
    await runtime.renameSession(sessionId, draft);
  };

  if (collapsed) {
    return (
      <aside className="sand-sidebar" data-collapsed="true">
        <div className="sand-sidebar-titlebar">
          <IconButton
            icon="sidebar-left"
            label="Expand sidebar"
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
        </div>

        <div className="sand-sidebar-rail">
          {state.agents.map((agent) => {
            const active = state.selectedAgentId === agent.id;
            return (
              <button
                key={agent.id}
                type="button"
                className="sand-rail-btn"
                data-active={active}
                title={`${agent.name} (@${agent.handle})`}
                onClick={() => void runtime.selectAgent(agent.id)}
              >
                <AgentAvatar
                  shape={agent.avatar_shape}
                  color={agent.avatar_color}
                  seed={agent.id}
                  size="md"
                  name={agent.name}
                />
              </button>
            );
          })}
          <IconButton
            icon="plus"
            label="Create assistant or team bot"
            shape="circle"
            variant="secondary"
            onClick={() => runtime.openModal({ kind: 'create-agent', defaultKind: 'team_bot' })}
          />
        </div>

        <div className="sand-sidebar-footer" style={{ justifyContent: 'center' }}>
          <IconButton
            icon="settings-gear"
            label="Settings"
            onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
          />
        </div>
      </aside>
    );
  }

  const renderAgentRow = (agent: AgentProfile) => {
    const isAgentActive = state.selectedAgentId === agent.id;
    const isPinned = sidebar.pinnedAgentIds.includes(agent.id);
    const agentSessions = sessionsForAgent(agent.id);
    const showThreads =
      (isAgentActive || agentSessions.some((s) => s.session_id === state.selectedSessionId)) &&
      agentSessions.length > 0;

    return (
      <div key={agent.id} className="sand-agent-wrap">
        <div
          className="sand-agent-row"
          data-active={isAgentActive}
          role="button"
          tabIndex={0}
          onClick={() => void runtime.selectAgent(agent.id)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              void runtime.selectAgent(agent.id);
            }
          }}
        >
          <AgentAvatar
            shape={agent.avatar_shape}
            color={agent.avatar_color}
            seed={agent.id}
            size="md"
            name={agent.name}
          />
          <div className="sand-agent-meta">
            <div className="sand-agent-title-line">
              <span className="sand-agent-name">{agent.name}</span>
            </div>
            <span className="sand-agent-subtitle">
              @{agent.handle}
              {agent.kind === 'team_bot' && !agent.published ? ' · Draft' : ''}
            </span>
          </div>

          <div className="sand-agent-hover-actions" onClick={(e) => e.stopPropagation()}>
            <IconButton
              icon={isPinned ? 'pin-filled' : 'pin'}
              label={isPinned ? 'Unpin' : 'Pin'}
              size="sm"
              onClick={() => void runtime.togglePinnedAgent(agent.id)}
            />
            <IconButton
              icon="plus"
              label={`New thread with ${agent.name}`}
              size="sm"
              onClick={() => runtime.openModal({ kind: 'new-session', agentId: agent.id })}
            />
          </div>
        </div>

        {showThreads && (
          <div className="sand-thread-tree">
            {agentSessions.map((session) => {
              const isSelected = session.session_id === state.selectedSessionId;
              const isRenaming = renamingSessionId === session.session_id;
              return (
                <div
                  key={session.session_id}
                  className="sand-thread-row"
                  data-active={isSelected}
                  onClick={() => {
                    if (!isRenaming) {
                      void runtime.selectSession(session.session_id);
                    }
                  }}
                >
                  {isRenaming ? (
                    <input
                      value={renameDraft}
                      autoFocus
                      style={{
                        flex: 1,
                        minWidth: 0,
                        background: 'var(--sand-bg-elevated)',
                        border: '0.5px solid var(--sand-border-focus-primary)',
                        borderRadius: '6px',
                        padding: '2px 6px',
                        fontSize: '12px',
                        outline: 'none',
                      }}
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
                      {session.source_repo_cwd && (
                        <span
                          title="Isolated Git Worktree"
                          style={{ color: 'var(--sand-accent-bright)', display: 'inline-flex' }}
                        >
                          <Icon name="git-branch" size="xs" />
                        </span>
                      )}
                      <span className="sand-thread-title">{session.title}</span>
                      <div className="sand-thread-actions" onClick={(e) => e.stopPropagation()}>
                        <IconButton
                          icon="pencil-square"
                          label="Rename thread"
                          size="sm"
                          onClick={() => {
                            setRenamingSessionId(session.session_id);
                            setRenameDraft(session.title);
                          }}
                        />
                        <IconButton
                          icon="trash"
                          label="Delete thread"
                          size="sm"
                          onClick={() => void runtime.deleteSession(session.session_id)}
                        />
                      </div>
                    </>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  };

  return (
    <aside className="sand-sidebar" data-collapsed="false">
      <div className="sand-sidebar-titlebar">
        <IconButton
          icon="magnifying-glass"
          label="Search agents"
          className="sand-no-drag"
          onClick={() => {
            setSearchOpen((prev) => !prev);
            if (searchOpen) setSearchQuery('');
          }}
        />
        <div style={{ position: 'relative' }} className="sand-no-drag">
          <IconButton
            icon="pencil-square"
            label="New chat or agent"
            onClick={() => setQuickMenuOpen((prev) => !prev)}
          />
          {quickMenuOpen && (
            <div className="sand-popover-menu" style={{ top: '34px', right: 0 }}>
              {state.selectedAgentId && (
                <button
                  type="button"
                  className="sand-menu-row"
                  onClick={() => {
                    setQuickMenuOpen(false);
                    runtime.openModal({ kind: 'new-session', agentId: state.selectedAgentId! });
                  }}
                >
                  <Icon name="plus" size="sm" />
                  <span>New Thread</span>
                </button>
              )}
              <button
                type="button"
                className="sand-menu-row"
                onClick={() => {
                  setQuickMenuOpen(false);
                  runtime.openModal({ kind: 'create-agent', defaultKind: 'personal' });
                }}
              >
                <Icon name="sparkles" size="sm" />
                <span>New Personal Assistant</span>
              </button>
              <button
                type="button"
                className="sand-menu-row"
                onClick={() => {
                  setQuickMenuOpen(false);
                  runtime.openModal({ kind: 'create-agent', defaultKind: 'team_bot' });
                }}
              >
                <Icon name="users" size="sm" />
                <span>New Team Bot</span>
              </button>
            </div>
          )}
        </div>
        <IconButton
          icon="sidebar-left"
          label="Collapse sidebar"
          className="sand-no-drag"
          onClick={() => void runtime.toggleSidebarCollapsed()}
        />
      </div>

      {searchOpen && (
        <div className="sand-sidebar-search-bar">
          <div className="sand-search-field">
            <Icon name="magnifying-glass" size="sm" />
            <input
              autoFocus
              placeholder="Filter bots & assistants…"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
            {searchQuery && (
              <IconButton
                icon="close"
                label="Clear search"
                size="sm"
                onClick={() => setSearchQuery('')}
              />
            )}
          </div>
        </div>
      )}

      <div className="sand-sidebar-scroll">
        {pinnedAgents.length > 0 && !query && (
          <div className="sand-pin-grid">
            {pinnedAgents.slice(0, 8).map((agent) => {
              const active = state.selectedAgentId === agent.id;
              return (
                <button
                  key={`pin-${agent.id}`}
                  type="button"
                  className="sand-pin-tile"
                  data-active={active}
                  title={agent.name}
                  onClick={() => void runtime.selectAgent(agent.id)}
                >
                  <AgentAvatar
                    shape={agent.avatar_shape}
                    color={agent.avatar_color}
                    seed={agent.id}
                    size="md"
                    name={agent.name}
                  />
                  {agent.kind === 'team_bot' && agent.published && (
                    <span className="sand-pin-tile-dot" aria-hidden="true" />
                  )}
                </button>
              );
            })}
          </div>
        )}

        <div className="sand-section-group">
          <div className="sand-section-head">
            <button
              type="button"
              className="sand-section-label"
              onClick={() => setPersonalOpen((p) => !p)}
            >
              <Icon name={personalOpen ? 'chevron-down' : 'chevron-right'} size="xs" />
              <span>Assistants</span>
              <span className="sand-section-count">{personalAgents.length}</span>
            </button>
            <IconButton
              icon="plus"
              label="New personal assistant"
              size="sm"
              onClick={() => runtime.openModal({ kind: 'create-agent', defaultKind: 'personal' })}
            />
          </div>
          {personalOpen && personalAgents.map(renderAgentRow)}
        </div>

        <div className="sand-section-group">
          <div className="sand-section-head">
            <button
              type="button"
              className="sand-section-label"
              onClick={() => setTeamOpen((p) => !p)}
            >
              <Icon name={teamOpen ? 'chevron-down' : 'chevron-right'} size="xs" />
              <span>Team Bots</span>
              <span className="sand-section-count">{teamBots.length}</span>
            </button>
            <IconButton
              icon="plus"
              label="New team bot"
              size="sm"
              onClick={() => runtime.openModal({ kind: 'create-agent', defaultKind: 'team_bot' })}
            />
          </div>
          {teamOpen && teamBots.map(renderAgentRow)}
        </div>
      </div>

      <div className="sand-sidebar-footer">
        <button
          type="button"
          className="sand-account-trigger"
          onClick={() => setPrincipalMenuOpen((prev) => !prev)}
        >
          <span className="sand-principal-avatar">
            {(activePrincipal?.display_name ?? 'U').slice(0, 1).toUpperCase()}
          </span>
          <span style={{ minWidth: 0, flex: 1, display: 'flex', flexDirection: 'column' }}>
            <span
              style={{
                fontSize: '13px',
                fontWeight: 500,
                color: 'var(--sand-text-primary)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {activePrincipal?.display_name ?? state.activePrincipalId}
            </span>
            <span
              style={{
                fontSize: '11px',
                color: 'var(--sand-text-tertiary)',
                display: 'inline-flex',
                alignItems: 'center',
                gap: '5px',
              }}
            >
              <span
                className="sand-status-dot"
                data-tone={
                  state.transportState === 'connected' && state.daemonStatus?.reachable
                    ? 'success'
                    : 'warn'
                }
              />
              <span>{state.daemonConfig?.provider.model ?? 'Offline'}</span>
            </span>
          </span>
        </button>

        {principalMenuOpen && (
          <div
            className="sand-popover-menu"
            style={{ bottom: '54px', left: '10px', width: '240px' }}
          >
            {state.principals.map((p) => (
              <button
                key={p.id}
                type="button"
                className="sand-menu-row"
                onClick={() => {
                  setPrincipalMenuOpen(false);
                  void runtime.switchPrincipal(p.id);
                }}
              >
                <Icon name={p.id === state.activePrincipalId ? 'check' : 'users'} size="sm" />
                <span
                  style={{ flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}
                >
                  {p.display_name}
                </span>
                <span style={{ fontSize: '11px', color: 'var(--sand-text-tertiary)' }}>
                  {p.role_title}
                </span>
              </button>
            ))}
            <div className="sand-menu-divider" />
            <button
              type="button"
              className="sand-menu-row"
              onClick={() => {
                setPrincipalMenuOpen(false);
                runtime.openModal({ kind: 'settings', section: 'principals' });
              }}
            >
              <Icon name="sliders" size="sm" />
              <span>Manage Directory…</span>
            </button>
          </div>
        )}

        <IconButton
          icon="settings-gear"
          label="Preferences & Models"
          onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
        />
      </div>
    </aside>
  );
};
