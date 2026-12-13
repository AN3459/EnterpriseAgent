/**
 * Authentic Grok Bot Conversation Sidebar (`sand-agents-sidebar`) modeled directly on
 * `grok-bot-client-source/src/renderer/chat-sidebar-*`.
 * Organizes Personal Companion Boro, Group Chats (with stacked `<GroupAvatar />`),
 * Enterprise Team Bots, conversation previews/timestamps, Compose (`pencil-square`),
 * collapsed icon rail, and clean Employee Pass footer.
 */
import React, { useMemo, useState } from 'react';
import type { AgentProfile, SessionMeta } from '../../shared/ea-types.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import {
  canConfigureSystem,
  canCreateTeamBot,
  canManageTeamBot,
  getSystemRoleLabel,
} from '../bot-config-navigation/index.js';
import { AgentAvatar, GroupAvatar, Icon, IconButton, SearchField } from '../components/index.js';
import { NotificationBell } from '../components/notification-center.js';
import { useI18n } from '../i18n/index.js';
import type { Locale } from '../i18n/index.js';
import { translate } from '../../shared/i18n/index.js';
import { getConversationPreview } from '../transcript-store/index.js';

function formatShortTime(tsMs: number | null | undefined, locale: Locale): string {
  if (!tsMs) return '';
  const diff = Date.now() - tsMs;
  if (diff < 60_000) return translate(locale, 'time.justNow');
  const d = new Date(tsMs);
  const now = new Date();
  if (
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate()
  ) {
    return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  }
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (
    d.getFullYear() === yesterday.getFullYear() &&
    d.getMonth() === yesterday.getMonth() &&
    d.getDate() === yesterday.getDate()
  ) {
    return translate(locale, 'time.yesterday');
  }
  return new Intl.DateTimeFormat(locale, {
    month: 'short',
    day: 'numeric',
  }).format(d);
}

export const SidebarPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);
  const { t, locale } = useI18n();

  const [filterOpen, setFilterOpen] = useState(false);
  const [filterQuery, setFilterQuery] = useState('');

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const isBotAdminOrAbove = canCreateTeamBot(currentPrincipal);
  const leaderAgentIds = useMemo(() => {
    const ids = new Set<string>();
    const primaryLeader = state.authSession?.server?.primary_leader_agent_id;
    if (primaryLeader) ids.add(primaryLeader);
    for (const dept of state.departments ?? []) {
      if (dept.leader_agent_id) ids.add(dept.leader_agent_id);
    }
    return ids;
  }, [state.authSession?.server?.primary_leader_agent_id, state.departments]);
  const isDeptAdmin = useMemo(
    () =>
      Boolean(
        currentPrincipal &&
          (state.departments ?? []).some(
            (d) =>
              d.status === 'active' &&
              (d.can_manage ||
                d.owner_principal_id === currentPrincipal.id ||
                d.members.some(
                  (m) => m.principal_id === currentPrincipal.id && m.role === 'admin',
                )),
          ),
      ),
    [currentPrincipal, state.departments],
  );

  const boro = resolvePrimaryBoroAgent(state.agents);
  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? boro;

  const q = filterQuery.trim().toLowerCase();
  const teamBots = useMemo(
    () =>
      state.agents.filter(
        (a) =>
          a.kind === 'team_bot' &&
          (!q ||
            a.name.toLowerCase().includes(q) ||
            a.handle.toLowerCase().includes(q) ||
            a.description.toLowerCase().includes(q)),
      ),
    [state.agents, q],
  );
  const groupRooms = useMemo(
    () =>
      state.agents.filter(
        (a) =>
          a.kind === 'group' &&
          (!q || a.name.toLowerCase().includes(q) || a.description.toLowerCase().includes(q)),
      ),
    [state.agents, q],
  );
  const getAgentPreview = (
    agent: AgentProfile,
  ): { preview: string; time: string; active: boolean } => {
    const matchingSessions = state.sessions
      .filter((s) => s.agent_id === agent.id && !s.title.startsWith('[Routine]') && !s.session_id.startsWith('rtw_'))
      .sort((a, b) => b.updated_at_ms - a.updated_at_ms);
    const topSession = matchingSessions[0] ?? null;
    if (topSession) {
      const snap = runtime.transcripts.getOrCreate(topSession.session_id).get();
      const { preview, timestampMs } = getConversationPreview(snap);
      if (preview) {
        return {
          preview,
          time: formatShortTime(timestampMs ?? topSession.updated_at_ms, locale),
          active: snap.turnActive,
        };
      }
      if (topSession.updated_at_ms) {
        return {
          preview:
            agent.kind === 'group'
              ? t('sidebar.groupMembers', {
                  count: (agent.member_agent_ids ?? []).length,
                })
              : agent.description || `@${agent.handle}`,
          time: formatShortTime(topSession.updated_at_ms, locale),
          active: false,
        };
      }
    }
    return {
      preview:
        agent.kind === 'group'
          ? t('sidebar.groupMembersShort', {
              count: (agent.member_agent_ids ?? []).length,
            })
          : agent.description || `@${agent.handle}`,
      time: '',
      active: false,
    };
  };

  const activeModelLabel = state.daemonConfig?.provider.model ?? t('chat.configureModel');
  const collapsed = sidebar.isCollapsed;
  const isRunning = Boolean(transcript?.turnActive);

  if (collapsed) {
    return (
      <aside className="sand-sidebar sand-agents-sidebar" data-collapsed="true">
        <div className="sand-sidebar-titlebar">
          <IconButton
            icon="sidebar-left"
            label={t('sidebar.expand')}
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
        </div>

        <div className="sand-sidebar-rail">
          <IconButton
            icon="pencil-square"
            label={t('sidebar.newChat')}
            shape="circle"
            variant="secondary"
            onClick={() => runtime.startNewConversation()}
          />

          {boro && (
            <button
              type="button"
              className="sand-rail-btn"
              data-active={!state.composingNewChat && activeAgent?.id === boro.id}
              title={boro.name}
              onClick={() => void runtime.openPrimaryChat()}
            >
              <AgentAvatar
                size="md"
                name={boro.name}
                theme={state.theme}
                isWorking={isRunning && activeAgent?.id === boro.id}
              />
            </button>
          )}

          {groupRooms.map((group) => {
            const members = (group.member_agent_ids ?? [])
              .map((id) => state.agents.find((a) => a.id === id))
              .filter((a): a is AgentProfile => Boolean(a));
            return (
              <button
                key={group.id}
                type="button"
                className="sand-rail-btn"
                data-active={!state.composingNewChat && activeAgent?.id === group.id}
                title={group.name}
                onClick={() => void runtime.selectAgent(group.id)}
              >
                <GroupAvatar members={members} theme={state.theme} size="sm" />
              </button>
            );
          })}

          {teamBots.map((bot) => (
            <button
              key={bot.id}
              type="button"
              className="sand-rail-btn"
              data-active={!state.composingNewChat && activeAgent?.id === bot.id}
              title={`${bot.name} (@${bot.handle})`}
              onClick={() => void runtime.selectAgent(bot.id)}
            >
              <span
                className="sand-speaker-dot"
                style={{
                  width: 30,
                  height: 30,
                  fontSize: 12,
                  background: bot.avatar_color || '#6366f1',
                }}
              >
                {bot.name.slice(0, 1).toUpperCase()}
              </span>
            </button>
          ))}
        </div>

        <div className="sand-sidebar-footer">
          {(isSysAdmin || isDeptAdmin) && (
            <span data-testid="open-admin-console-btn">
              <IconButton
                icon="shield"
                label={t('sidebar.adminConsole')}
                onClick={() => runtime.openModal({ kind: 'settings', section: 'principals' })}
              />
            </span>
          )}
          <NotificationBell />
          <IconButton
            icon="settings-gear"
            label={isSysAdmin ? t('sidebar.settingsAdmin') : t('sidebar.settingsUser')}
            onClick={() =>
              runtime.openModal({
                kind: 'settings',
                section: isSysAdmin ? 'models' : 'account',
              })
            }
          />
        </div>
      </aside>
    );
  }

  return (
    <aside className="sand-sidebar sand-agents-sidebar" data-collapsed="false">
      <div className="sand-sidebar-titlebar sand-agents-sidebar__header">
        <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
          <IconButton
            icon="sidebar-left"
            label={t('sidebar.collapse')}
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
          <IconButton
            icon="magnifying-glass"
            label={t('sidebar.search')}
            className="sand-no-drag"
            onClick={() => setFilterOpen((v) => !v)}
          />
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
          <IconButton
            icon="pencil-square"
            label={t('sidebar.newChat')}
            className="sand-no-drag"
            onClick={() => runtime.startNewConversation()}
          />
        </div>
      </div>

      {filterOpen && (
        <div className="sand-sidebar-search-bar">
          <SearchField
            label={t('sidebar.filterPlaceholder')}
            value={filterQuery}
            onChange={setFilterQuery}
            clearLabel={t('sidebar.clearFilter')}
          />
        </div>
      )}

      <div className="sand-sidebar-scroll sand-agents-list">
        {/* Pinned Personal Companion: Boro */}
        {boro &&
          (!q || boro.name.toLowerCase().includes(q) || 'boro'.includes(q)) &&
          (() => {
            const info = getAgentPreview(boro);
            const selected = !state.composingNewChat && activeAgent?.id === boro.id;
            return (
              <div className="sand-agents-section">
                <div
                  className="sand-agent-item"
                  data-active={selected}
                  role="button"
                  tabIndex={0}
                  onClick={() => void runtime.openPrimaryChat()}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') void runtime.openPrimaryChat();
                  }}
                >
                  <div className="sand-agent-item__avatar">
                    <AgentAvatar
                      size="md"
                      name={boro.name}
                      theme={state.theme}
                      isWorking={info.active || (selected && isRunning)}
                    />
                  </div>
                  <div className="sand-agent-item__body">
                    <div className="sand-agent-item__title">
                      <span className="sand-agent-item__name">{boro.name}</span>
                      {info.time && <span className="sand-agent-item__time">{info.time}</span>}
                    </div>
                    <div className="sand-agent-item__preview-row">
                      <span className="sand-agent-item__preview">
                        {info.active
                          ? t('sidebar.replying')
                          : info.preview || t('sidebar.standingBy')}
                      </span>
                      <Icon name="pin-filled" size="xs" className="sand-agent-item__pin-mark" />
                    </div>
                  </div>
                </div>
              </div>
            );
          })()}

        {/* Group Chats Section */}
        <div className="sand-agents-section">
          <div className="sand-section-head">
            <span className="sand-section-label">
              <span>{t('sidebar.groups')}</span>
              {groupRooms.length > 0 && (
                <span className="sand-section-count">{groupRooms.length}</span>
              )}
            </span>
            <IconButton
              icon="plus"
              label={t('sidebar.newGroupAria')}
              size="sm"
              onClick={() => runtime.startNewConversation({ groupMode: true })}
            />
          </div>

          {groupRooms.length === 0 ? (
            <button
              type="button"
              className="sand-agent-item sand-agent-item--empty-cta"
              onClick={() => runtime.startNewConversation({ groupMode: true })}
            >
              <span className="sand-group-header-icon">
                <Icon name="users" size="sm" />
              </span>
              <span className="sand-agent-item__body">
                <span className="sand-agent-item__name">{t('sidebar.newGroupTitle')}</span>
                <span className="sand-agent-item__preview">{t('sidebar.newGroupDesc')}</span>
              </span>
            </button>
          ) : (
            groupRooms.map((group) => {
              const selected = !state.composingNewChat && activeAgent?.id === group.id;
              const members = (group.member_agent_ids ?? [])
                .map((id) => state.agents.find((a) => a.id === id))
                .filter((a): a is AgentProfile => Boolean(a));
              const info = getAgentPreview(group);
              return (
                <button
                  key={group.id}
                  type="button"
                  className="sand-agent-item"
                  data-active={selected}
                  onClick={() => void runtime.selectAgent(group.id)}
                >
                  <div className="sand-agent-item__avatar">
                    <GroupAvatar members={members} theme={state.theme} size="md" />
                  </div>
                  <div className="sand-agent-item__body">
                    <div className="sand-agent-item__title">
                      <span className="sand-agent-item__name">{group.name}</span>
                      {info.time && <span className="sand-agent-item__time">{info.time}</span>}
                    </div>
                    <div className="sand-agent-item__preview-row">
                      <span className="sand-agent-item__preview">{info.preview}</span>
                      <span className="sand-agent-item__count-pill">{members.length}</span>
                    </div>
                  </div>
                </button>
              );
            })
          )}
        </div>

        {/* Enterprise Team Bots */}
        {(teamBots.length > 0 || isBotAdminOrAbove) && (
          <div className="sand-agents-section">
            <div className="sand-section-head">
              <span className="sand-section-label">
                <span>{t('sidebar.teamBots')}</span>
                <span className="sand-section-count">{teamBots.length}</span>
              </span>
              {isBotAdminOrAbove && (
                <IconButton
                  icon="plus"
                  label={t('sidebar.newTeamBotAria')}
                  size="sm"
                  data-testid="sidebar-create-team-bot"
                  onClick={() => runtime.openModal({ kind: 'create-team-bot' })}
                />
              )}
            </div>

            {teamBots.length === 0 && isBotAdminOrAbove && (
              <button
                type="button"
                className="sand-agent-item sand-agent-item--empty-cta"
                onClick={() => runtime.openModal({ kind: 'create-team-bot' })}
              >
                <span className="sand-group-header-icon"><Icon name="plus" size="sm" /></span>
                <span className="sand-agent-item__body">
                  <span className="sand-agent-item__name">{t('teamBotCreation.first')}</span>
                </span>
              </button>
            )}

            {teamBots.map((bot) => {
              const selected = !state.composingNewChat && activeAgent?.id === bot.id;
              const canManage = canManageTeamBot(bot, currentPrincipal);
              const info = getAgentPreview(bot);
              return (
                <div key={bot.id} className="sand-team-bot-row" data-active={selected}>
                  <button
                    type="button"
                    className="sand-agent-item"
                    data-active={selected}
                    onClick={() => void runtime.selectAgent(bot.id)}
                  >
                    <div className="sand-agent-item__avatar">
                      <span
                        className="sand-speaker-dot"
                        style={{
                          width: 34,
                          height: 34,
                          fontSize: 13,
                          background: bot.avatar_color || '#6366f1',
                        }}
                      >
                        {bot.name.slice(0, 1).toUpperCase()}
                      </span>
                    </div>
                    <div className="sand-agent-item__body">
                      <div className="sand-agent-item__title">
                        <span className="sand-agent-item__name">{bot.name}</span>
                        {leaderAgentIds.has(bot.id) && (
                          <span className="sand-lead-pill" data-testid={`leader-badge-${bot.id}`}>
                            {t('adminConsole.leaderBadge')}
                          </span>
                        )}
                        {info.time && <span className="sand-agent-item__time">{info.time}</span>}
                      </div>
                      <div className="sand-agent-item__preview-row">
                        <span className="sand-agent-item__preview">
                          {info.active ? t('sidebar.processing') : info.preview}
                        </span>
                      </div>
                    </div>
                  </button>
                  {canManage && (
                    <IconButton
                      className="sand-team-bot-row__configure"
                      icon="sliders"
                      label={t('sidebar.configureBot', { name: bot.name })}
                      size="sm"
                      onClick={() =>
                        runtime.openModal({
                          kind: 'bot-config',
                          agentId: bot.id,
                          initialTab: 'overview',
                        })
                      }
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}

      </div>

      {/* Bottom Footer: Employee Identity, Role Tier & Settings */}
      <div className="sand-sidebar-footer sand-agents-sidebar__footer">
        <button
          type="button"
          className="sand-account-trigger"
          title={t('sidebar.accountTitle')}
          onClick={() =>
            runtime.openModal({
              kind: 'settings',
              section: isSysAdmin ? 'models' : 'account',
            })
          }
        >
          <span
            className="sand-speaker-dot"
            style={{
              background: isSysAdmin ? '#0d2ea0' : isBotAdminOrAbove ? '#7c3aed' : '#475569',
            }}
          >
            {(currentPrincipal?.display_name ?? 'U').slice(0, 1).toUpperCase()}
          </span>
          <span style={{ minWidth: 0, flex: 1, display: 'flex', flexDirection: 'column' }}>
            <span className="sand-agents-sidebar__account-name">
              {currentPrincipal?.display_name ?? t('sidebar.signedOut')}{' '}
              {currentPrincipal?.employee_id ? `(${currentPrincipal.employee_id})` : ''}
            </span>
            <span className="sand-account-meta-line">
              <span
                className="sand-status-dot"
                data-tone={
                  state.transportState === 'connected' && state.daemonStatus?.reachable
                    ? 'success'
                    : 'warn'
                }
              />
              <span className="sand-account-meta-text">
                {getSystemRoleLabel(currentPrincipal)}
                {isSysAdmin ? ` · ${activeModelLabel}` : ''}
              </span>
            </span>
          </span>
        </button>

        <NotificationBell />
        <IconButton
          icon="settings-gear"
          label={isSysAdmin ? t('sidebar.settingsAdmin') : t('sidebar.settingsUser')}
          onClick={() =>
            runtime.openModal({
              kind: 'settings',
              section: isSysAdmin ? 'models' : 'account',
            })
          }
        />
        <IconButton
          icon="external-link"
          label={t('sidebar.logout')}
          onClick={() => void runtime.logout()}
        />
      </div>
    </aside>
  );
};
