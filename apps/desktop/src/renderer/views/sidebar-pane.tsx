/**
 * Clean Grok Bot Personal Assistant Sidebar (`sand-sidebar`) streamlined around Boro (`波拉桑`).
 * Removes all multi-bot creation builders, Team Bot rosters, and manual thread creation clutter.
 */
import React from 'react';
import type { SessionMeta } from '../../shared/ea-types.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { AgentAvatar, Icon, IconButton } from '../components/index.js';

export const SidebarPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const boro = resolvePrimaryBoroAgent(state.agents);
  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? boro;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const groupRooms = state.agents.filter((a) => a.kind === 'group');
  const isGroupSelected = activeAgent?.kind === 'group';
  const isRunning = Boolean(transcript?.turnActive);
  const routineSessions: SessionMeta[] = state.sessions
    .filter((s) => (!boro || s.agent_id === boro.id) && s.title.startsWith('[Routine]'))
    .slice(0, 6);
  const viewingMainChat =
    !isGroupSelected && (!activeSession || !activeSession.title.startsWith('[Routine]'));

  const memoryCount = state.memories.filter(
    (m) => !boro || !m.agent_id || m.agent_id === boro.id,
  ).length;
  const routineCount = state.routines.filter(
    (r) => !boro || !r.agent_id || r.agent_id === boro.id,
  ).length;
  const skillCount = boro ? boro.skill_names.length : state.skills.length;
  const mcpCount = state.mcpServers.length;

  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? 'Configure Model';
  const collapsed = sidebar.isCollapsed;

  if (collapsed) {
    return (
      <aside className="sand-sidebar" data-collapsed="true">
        <div className="sand-sidebar-titlebar">
          <IconButton
            icon="sidebar-left"
            label="展开侧边栏"
            className="sand-no-drag"
            onClick={() => void runtime.toggleSidebarCollapsed()}
          />
        </div>

        <div className="sand-sidebar-rail">
          <button
            type="button"
            className="sand-rail-btn"
            data-active={viewingMainChat}
            title="Boro · 连续对话"
            onClick={() => void runtime.openPrimaryChat()}
          >
            <AgentAvatar
              size="md"
              name={boro?.name ?? 'Boro'}
              theme={state.theme}
              isWorking={isRunning}
            />
          </button>

          {boro && (
            <>
              <IconButton
                icon="clock"
                label="定时任务"
                shape="circle"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'automations',
                  })
                }
              />
              <IconButton
                icon="brain"
                label="长期记忆"
                shape="circle"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'memories',
                  })
                }
              />
              <IconButton
                icon="lightbulb"
                label="技能手册"
                shape="circle"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'skills',
                  })
                }
              />
            </>
          )}
        </div>

        <div className="sand-sidebar-footer" style={{ justifyContent: 'center' }}>
          <IconButton
            icon="settings-gear"
            label="设置与模型配置"
            onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
          />
        </div>
      </aside>
    );
  }

  return (
    <aside className="sand-sidebar" data-collapsed="false">
      <div className="sand-sidebar-titlebar">
        <IconButton
          icon="magnifying-glass"
          label="快捷命令面板 (⌘K)"
          className="sand-no-drag"
          onClick={() => runtime.openModal({ kind: 'command-palette' })}
        />
        <IconButton
          icon="sidebar-left"
          label="收起侧边栏"
          className="sand-no-drag"
          onClick={() => void runtime.toggleSidebarCollapsed()}
        />
      </div>

      <div className="sand-sidebar-scroll">
        {/* Boro Primary Companion Card */}
        <div
          className="sand-agent-row"
          data-active={viewingMainChat}
          role="button"
          tabIndex={0}
          onClick={() => void runtime.openPrimaryChat()}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void runtime.openPrimaryChat();
          }}
        >
          <AgentAvatar
            size="md"
            name={boro?.name ?? 'Boro · 波拉桑'}
            theme={state.theme}
            isWorking={isRunning}
          />
          <div className="sand-agent-meta">
            <div className="sand-agent-title-line">
              <span className="sand-agent-name">{boro?.name ?? 'Boro · 波拉桑'}</span>
            </div>
            <span className="sand-agent-subtitle">
              {isRunning ? '正在处理你的请求…' : '随时待命 · 连续对话'}
            </span>
          </div>
        </div>

        {/* Assistant Capabilities */}
        <div className="sand-section-group">
          <div className="sand-section-head">
            <span className="sand-section-label" style={{ cursor: 'default' }}>
              <span>助手空间</span>
            </span>
          </div>

          <button
            type="button"
            className="sand-nav-item"
            data-active={viewingMainChat}
            onClick={() => void runtime.openPrimaryChat()}
          >
            <Icon name="chat-bubble" size="sm" />
            <span className="sand-nav-item-label">连续对话</span>
          </button>

          {boro && (
            <>
              <button
                type="button"
                className="sand-nav-item"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'automations',
                  })
                }
              >
                <Icon name="clock" size="sm" />
                <span className="sand-nav-item-label">定时任务</span>
                {routineCount > 0 && <span className="sand-nav-badge">{routineCount}</span>}
              </button>

              <button
                type="button"
                className="sand-nav-item"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'memories',
                  })
                }
              >
                <Icon name="brain" size="sm" />
                <span className="sand-nav-item-label">长期记忆</span>
                {memoryCount > 0 && <span className="sand-nav-badge">{memoryCount}</span>}
              </button>

              <button
                type="button"
                className="sand-nav-item"
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: boro.id,
                    initialTab: 'skills',
                  })
                }
              >
                <Icon name="lightbulb" size="sm" />
                <span className="sand-nav-item-label">技能手册</span>
                {skillCount > 0 && <span className="sand-nav-badge">{skillCount}</span>}
              </button>
            </>
          )}

          <button
            type="button"
            className="sand-nav-item"
            onClick={() => runtime.openModal({ kind: 'settings', section: 'mcp' })}
          >
            <Icon name="sliders" size="sm" />
            <span className="sand-nav-item-label">MCP 连接器</span>
            {mcpCount > 0 && <span className="sand-nav-badge">{mcpCount}</span>}
          </button>
        </div>

        {/* Multi-Bot Collaborative Group Rooms */}
        <div className="sand-section-group">
          <div className="sand-section-head">
            <span className="sand-section-label" style={{ cursor: 'default' }}>
              <span>群聊协作空间</span>
              {groupRooms.length > 0 && (
                <span className="sand-section-count">{groupRooms.length}</span>
              )}
            </span>
            <IconButton
              icon="plus"
              label="新建群聊"
              size="sm"
              onClick={() => runtime.openModal({ kind: 'create-group' })}
            />
          </div>

          {groupRooms.length === 0 ? (
            <button
              type="button"
              className="sand-nav-item sand-nav-item-subtle"
              onClick={() => runtime.openModal({ kind: 'create-group' })}
            >
              <Icon name="users" size="sm" />
              <span className="sand-nav-item-label">+ 新建跨 Bot 群聊</span>
            </button>
          ) : (
            groupRooms.map((group) => {
              const selected = activeAgent?.id === group.id;
              return (
                <button
                  key={group.id}
                  type="button"
                  className="sand-nav-item"
                  data-active={selected}
                  onClick={() => void runtime.selectAgent(group.id)}
                >
                  <Icon name="users" size="sm" />
                  <span className="sand-nav-item-label">{group.name}</span>
                  <span className="sand-nav-badge">{(group.member_agent_ids ?? []).length}</span>
                </button>
              );
            })
          )}
        </div>

        {/* Scheduled Routine Runs (collapsed away unless background automations exist) */}
        {routineSessions.length > 0 && (
          <div className="sand-section-group">
            <div className="sand-section-head">
              <span className="sand-section-label" style={{ cursor: 'default' }}>
                <span>定时执行记录</span>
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
                  style={{
                    border: 'none',
                    background: isSelected ? 'var(--sand-bg-active)' : 'transparent',
                    textAlign: 'left',
                    width: '100%',
                  }}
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

      {/* Bottom Footer: Live Custom Model Status + Preferences */}
      <div className="sand-sidebar-footer">
        <button
          type="button"
          className="sand-account-trigger"
          title="切换或自定义大模型接口"
          onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
        >
          <AgentAvatar
            size="xs"
            name={boro?.name ?? 'Boro'}
            theme={state.theme}
            isWorking={isRunning}
          />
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
              模型配置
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
              <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                {activeModelLabel}
              </span>
            </span>
          </span>
        </button>

        <IconButton
          icon="settings-gear"
          label="设置与模型配置"
          onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
        />
      </div>
    </aside>
  );
};
