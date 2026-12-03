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
  canManageTeamBot,
  getSystemRoleLabel,
} from '../bot-config-navigation/index.js';
import { AgentAvatar, GroupAvatar, Icon, IconButton } from '../components/index.js';
import { getConversationPreview } from '../transcript-store/index.js';

function formatShortTime(tsMs: number | null | undefined): string {
  if (!tsMs) return '';
  const diff = Date.now() - tsMs;
  if (diff < 60_000) return '刚刚';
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
    return '昨天';
  }
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

export const SidebarPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [filterOpen, setFilterOpen] = useState(false);
  const [filterQuery, setFilterQuery] = useState('');

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const isBotAdminOrAbove =
    isSysAdmin || currentPrincipal?.system_role === 'team_bot_admin';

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
          (!q ||
            a.name.toLowerCase().includes(q) ||
            a.description.toLowerCase().includes(q)),
      ),
    [state.agents, q],
  );
  const routineSessions: SessionMeta[] = useMemo(
    () =>
      state.sessions
        .filter((s) => (!boro || s.agent_id === boro.id) && s.title.startsWith('[Routine]'))
        .slice(0, 5),
    [state.sessions, boro],
  );

  const getAgentPreview = (agent: AgentProfile): { preview: string; time: string; active: boolean } => {
    const matchingSessions = state.sessions
      .filter((s) => s.agent_id === agent.id && !s.title.startsWith('[Routine]'))
      .sort((a, b) => b.updated_at_ms - a.updated_at_ms);
    const topSession = matchingSessions[0] ?? null;
    if (topSession) {
      const snap = runtime.transcripts.getOrCreate(topSession.session_id).get();
      const { preview, timestampMs } = getConversationPreview(snap);
      if (preview) {
        return {
          preview,
          time: formatShortTime(timestampMs ?? topSession.updated_at_ms),
          active: snap.turnActive,
        };
      }
      if (topSession.updated_at_ms) {
        return {
          preview:
            agent.kind === 'group'
              ? `${(agent.member_agent_ids ?? []).length} 位成员协作`
              : agent.description || `@${agent.handle}`,
          time: formatShortTime(topSession.updated_at_ms),
          active: false,
        };
      }
    }
    return {
      preview:
        agent.kind === 'group'
          ? `${(agent.member_agent_ids ?? []).length} 位成员`
          : agent.description || `@${agent.handle}`,
      time: '',
      active: false,
    };
  };

  const activeModelLabel =
    state.daemonConfig?.provider.model ?? 'Configure Model';
  const collapsed = sidebar.isCollapsed;
  const isRunning = Boolean(transcript?.turnActive);

  if (collapsed) {
    return (
      <aside className="sand-sidebar sand-agents-sidebar" data-collapsed="true">
        <div className="sand-sidebar-titlebar">
          <IconButton
            icon="sidebar-left"
            label="展开侧边栏"
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
        </div>

        <div className="sand-sidebar-rail">
          <IconButton
            icon="pencil-square"
            label="发起新对话 / 新建群聊"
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

        <div className="sand-sidebar-footer" style={{ justifyContent: 'center' }}>
          <IconButton
            icon="settings-gear"
            label={isSysAdmin ? '设置与模型配置' : '通行证与外观设置'}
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
            label="收起侧边栏"
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
          <IconButton
            icon="magnifying-glass"
            label="筛选对话或打开快捷面板 (⌘K)"
            className="sand-no-drag"
            onClick={() => setFilterOpen((v) => !v)}
          />
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
          <IconButton
            icon="pencil-square"
            label="发起新对话 / 新建群聊"
            className="sand-no-drag"
            onClick={() => runtime.startNewConversation()}
          />
        </div>
      </div>

      {filterOpen && (
        <div className="sand-sidebar-search-bar">
          <div className="sand-search-field">
            <Icon name="magnifying-glass" size="xs" />
            <input
              type="text"
              placeholder="筛选对话与群聊…"
              value={filterQuery}
              onChange={(e) => setFilterQuery(e.target.value)}
            />
            {filterQuery && (
              <IconButton
                icon="close"
                label="清除筛选"
                size="sm"
                onClick={() => setFilterQuery('')}
              />
            )}
          </div>
        </div>
      )}

      <div className="sand-sidebar-scroll sand-agents-list">
        {/* Pinned Personal Companion: Boro */}
        {boro && (!q || boro.name.toLowerCase().includes(q) || 'boro'.includes(q)) && (() => {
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
                      {info.active ? '正在回复…' : info.preview || '随时待命'}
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
              <span>群聊</span>
              {groupRooms.length > 0 && (
                <span className="sand-section-count">{groupRooms.length}</span>
              )}
            </span>
            <IconButton
              icon="plus"
              label="新建群聊"
              size="sm"
              onClick={() => runtime.startNewConversation()}
            />
          </div>

          {groupRooms.length === 0 ? (
            <button
              type="button"
              className="sand-agent-item sand-agent-item--empty-cta"
              onClick={() => runtime.startNewConversation()}
            >
              <span className="sand-group-header-icon">
                <Icon name="users" size="sm" />
              </span>
              <span className="sand-agent-item__body">
                <span className="sand-agent-item__name">新建跨 Bot 协作群聊</span>
                <span className="sand-agent-item__preview">点击挑选多位数字员工联合处理任务</span>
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
        {teamBots.length > 0 && (
          <div className="sand-agents-section">
            <div className="sand-section-head">
              <span className="sand-section-label">
                <span>团队数字员工</span>
                <span className="sand-section-count">{teamBots.length}</span>
              </span>
            </div>

            {teamBots.map((bot) => {
              const selected = !state.composingNewChat && activeAgent?.id === bot.id;
              const canManage = canManageTeamBot(bot, currentPrincipal);
              const info = getAgentPreview(bot);
              return (
                <div key={bot.id} className="sand-agent-wrap" data-active={selected}>
                  <button
                    type="button"
                    className="sand-agent-item"
                    data-active={selected}
                    style={{ width: '100%' }}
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
                        {info.time && <span className="sand-agent-item__time">{info.time}</span>}
                      </div>
                      <div className="sand-agent-item__preview-row">
                        <span className="sand-agent-item__preview">
                          {info.active ? '正在处理…' : info.preview}
                        </span>
                      </div>
                    </div>
                  </button>
                  {canManage && (
                    <div className="sand-agent-hover-actions">
                      <IconButton
                        icon="sliders"
                        label={`配置 ${bot.name} 参数与 Skill`}
                        size="sm"
                        onClick={() =>
                          runtime.openModal({
                            kind: 'bot-config',
                            agentId: bot.id,
                            initialTab: 'overview',
                          })
                        }
                      />
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {/* Background Routine Runs (subtle log access when routines have executed) */}
        {routineSessions.length > 0 && (
          <div className="sand-agents-section">
            <div className="sand-section-head">
              <span className="sand-section-label">
                <span>后台定时记录</span>
                <span className="sand-section-count">{routineSessions.length}</span>
              </span>
            </div>
            {routineSessions.map((session) => {
              const isSelected = session.session_id === state.selectedSessionId;
              const cleanTitle = session.title.replace(/^\[Routine\]\s*/i, '') || session.title;
              return (
                <button
                  key={session.session_id}
                  type="button"
                  className="sand-thread-row"
                  data-active={isSelected}
                  onClick={() => void runtime.selectSession(session.session_id)}
                >
                  <Icon name="clock" size="xs" />
                  <span className="sand-thread-title">{cleanTitle}</span>
                </button>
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
          title="查看员工通行证与权限"
          onClick={() =>
            runtime.openModal({
              kind: 'settings',
              section: isSysAdmin ? 'models' : 'account',
            })
          }
        >
          <span
            className="sand-speaker-dot"
            style={{ background: isSysAdmin ? '#0d2ea0' : isBotAdminOrAbove ? '#7c3aed' : '#475569' }}
          >
            {(currentPrincipal?.display_name ?? 'U').slice(0, 1).toUpperCase()}
          </span>
          <span style={{ minWidth: 0, flex: 1, display: 'flex', flexDirection: 'column' }}>
            <span className="sand-agents-sidebar__account-name">
              {currentPrincipal?.display_name ?? '未登录'}{' '}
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

        <IconButton
          icon="settings-gear"
          label={isSysAdmin ? '设置与模型配置' : '通行证与外观设置'}
          onClick={() =>
            runtime.openModal({
              kind: 'settings',
              section: isSysAdmin ? 'models' : 'account',
            })
          }
        />
        <IconButton
          icon="external-link"
          label="退出当前员工登录"
          onClick={() => void runtime.logout()}
        />
      </div>
    </aside>
  );
};
