/**
 * Right-hand Grok Bot Overview Drawer (`TeamBotOverviewPanel`).
 * Shows centered mascot identity, status badge, grouped `CardItems` capability summary
 * that open `BotConfigureDialog` at the chosen tab, quick routines, and lifecycle footer.
 */
import React from 'react';
import {
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { canManageAgentProfile } from '../bot-config-navigation/index.js';
import { AgentAvatar, CardItem, CardItems, Icon, IconButton } from '../components/index.js';

export const BotDetailsPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  if (!sidebar.infoPaneOpen) {
    return null;
  }

  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? null;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const openTab = (
    tab: 'overview' | 'skills' | 'memories' | 'automations' | 'secrets' | 'access' | 'checkpoints',
  ) => {
    if (!activeAgent) return;
    runtime.openModal({ kind: 'bot-config', agentId: activeAgent.id, initialTab: tab });
  };

  const agentRoutines = activeAgent
    ? state.routines.filter((r) => r.agent_id === activeAgent.id)
    : [];
  const agentMemories = activeAgent
    ? state.memories.filter((m) => !m.agent_id || m.agent_id === activeAgent.id)
    : [];
  const checkpoints = transcript?.checkpoints ?? [];
  const editable = canManageAgentProfile(activeAgent, state.activePrincipalId);

  return (
    <aside className="sand-info-pane" data-details-pane="true">
      <div className="sand-info-header">
        <span style={{ fontSize: '13px', fontWeight: 500, color: 'var(--sand-text-secondary)' }}>
          Details
        </span>
        <IconButton
          icon="close"
          label="Close details pane"
          shape="circle"
          size="sm"
          onClick={() => runtime.toggleInfoPane()}
        />
      </div>

      {!activeAgent ? (
        <div className="sand-info-scroll">
          <span style={{ fontSize: '13px', color: 'var(--sand-text-tertiary)' }}>
            Select an agent from the sidebar to view details.
          </span>
        </div>
      ) : (
        <div className="sand-info-scroll">
          <div className="sand-info-hero">
            <AgentAvatar
              shape={activeAgent.avatar_shape}
              color={activeAgent.avatar_color}
              seed={activeAgent.id}
              size={56}
              name={activeAgent.name}
              followPointer
            />
            <div
              style={{ display: 'flex', flexDirection: 'column', gap: '3px', alignItems: 'center' }}
            >
              <strong style={{ fontSize: '16px', fontWeight: 600 }}>{activeAgent.name}</strong>
              <span style={{ fontSize: '12px', color: 'var(--sand-text-tertiary)' }}>
                @{activeAgent.handle} ·{' '}
                {activeAgent.kind === 'team_bot' ? 'Team Bot' : 'Personal Assistant'}
              </span>
            </div>

            <span
              className="sand-status-pill"
              data-tone={
                activeAgent.kind === 'team_bot' && activeAgent.published ? 'published' : undefined
              }
            >
              <span
                className="sand-status-dot"
                data-tone={
                  activeAgent.kind === 'team_bot'
                    ? activeAgent.published
                      ? 'success'
                      : 'warn'
                    : 'neutral'
                }
              />
              <span>
                {activeAgent.kind === 'team_bot'
                  ? activeAgent.published
                    ? 'Published'
                    : 'Draft'
                  : 'Private'}
              </span>
            </span>

            {activeAgent.description && (
              <p
                style={{
                  margin: '2px 0 0',
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {activeAgent.description}
              </p>
            )}

            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              style={{ marginTop: '4px' }}
              onClick={() => openTab('overview')}
            >
              <Icon name="sliders" size="xs" />
              <span>Configure</span>
            </button>
          </div>

          <CardItems title="Configuration">
            <CardItem
              title="Profile & Runtime"
              description={`${activeAgent.default_mode} · ${activeAgent.isolate_worktree ? 'Worktree' : 'Direct'}`}
              leading={<Icon name="cpu" size="md" />}
              onClick={() => openTab('overview')}
            />
            <CardItem
              title="Skills"
              description={`${activeAgent.skill_names.length} playbook${activeAgent.skill_names.length === 1 ? '' : 's'} enabled`}
              leading={<Icon name="lightbulb" size="md" />}
              onClick={() => openTab('skills')}
            />
            <CardItem
              title="Memories"
              description={`${agentMemories.length} active fact${agentMemories.length === 1 ? '' : 's'}`}
              leading={<Icon name="brain" size="md" />}
              onClick={() => openTab('memories')}
            />
            <CardItem
              title="Routines & Webhooks"
              description={`${agentRoutines.length} scheduled`}
              leading={<Icon name="clock" size="md" />}
              onClick={() => openTab('automations')}
            />
            {activeAgent.kind === 'team_bot' && (
              <CardItem
                title="Secrets"
                description={`${state.secrets.length} host-vault credential${state.secrets.length === 1 ? '' : 's'}`}
                leading={<Icon name="key" size="md" />}
                onClick={() => openTab('secrets')}
              />
            )}
            <CardItem
              title="Access & RBAC"
              description={`Owner: ${activeAgent.owner_display_name}`}
              leading={<Icon name="users" size="md" />}
              onClick={() => openTab('access')}
            />
          </CardItems>

          {activeSession && (
            <CardItems title="Active Thread">
              <CardItem
                title="Git Checkpoints & Diff"
                description={`${checkpoints.length} snapshot${checkpoints.length === 1 ? '' : 's'}`}
                leading={<Icon name="git-branch" size="md" />}
                onClick={() => openTab('checkpoints')}
              />
            </CardItems>
          )}

          {agentRoutines.length > 0 && (
            <CardItems title="Quick Routines">
              {agentRoutines.slice(0, 3).map((r) => (
                <CardItem
                  key={r.id}
                  title={r.name}
                  description={r.enabled ? 'Enabled' : 'Paused'}
                  trailing={
                    <IconButton
                      icon="play"
                      label={`Run ${r.name}`}
                      size="sm"
                      onClick={() => void runtime.runRoutineNow(r)}
                    />
                  }
                />
              ))}
            </CardItems>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: '8px', paddingTop: '4px' }}>
            {activeAgent.kind === 'team_bot' && editable && (
              <button
                type="button"
                className="sand-btn"
                onClick={() => void runtime.togglePublished(activeAgent)}
              >
                {activeAgent.published ? 'Unpublish Bot' : 'Publish to Workspace'}
              </button>
            )}
            {activeAgent.kind === 'personal' && (
              <button
                type="button"
                className="sand-btn"
                onClick={() => void runtime.clonePersonalToTeam(activeAgent.id)}
              >
                Promote to Team Bot
              </button>
            )}
          </div>
        </div>
      )}
    </aside>
  );
};
