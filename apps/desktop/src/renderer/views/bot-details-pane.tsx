/**
 * Right-hand Companion Drawer (`BotDetailsPane`) dedicated to Boro (`波拉桑`) 3D Mascot.
 * Houses the live interactive 3D Boro viewport, 8 expression mood switcher, assistant capabilities
 * (Persona, Routines, Memories, Skills, Custom Model & MCP), and one-click conversation reset.
 */
import React, { useState } from 'react';
import {
  BoroCompanion3D,
  MOOD_OPTIONS,
  resolveBoroMoodFromActivity,
  type MascotMoodId,
} from '../boro-3d/index.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../bot-config-navigation/index.js';
import { CardItem, CardItems, Icon, IconButton } from '../components/index.js';

export const BotDetailsPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [overrideMood, setOverrideMood] = useState<MascotMoodId | null>(null);
  const [confirmReset, setConfirmReset] = useState(false);

  if (!sidebar.infoPaneOpen) {
    return null;
  }

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const boro = resolvePrimaryBoroAgent(state.agents);
  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? boro;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const isGroupRoom = activeAgent?.kind === 'group';
  const isTeamBot = activeAgent?.kind === 'team_bot';
  const canTuneTeamBot = canManageTeamBot(activeAgent, currentPrincipal);
  const groupMemberIds = activeAgent?.member_agent_ids ?? [];
  const groupMembers = groupMemberIds
    .map((id) => state.agents.find((a) => a.id === id))
    .filter((a): a is NonNullable<typeof a> => Boolean(a));
  const candidateToAdd = state.agents.filter(
    (a) => a.kind !== 'group' && !groupMemberIds.includes(a.id),
  );
  const groupCheckpoints = transcript?.checkpoints ?? [];

  const isRunning = Boolean(transcript?.turnActive);
  const lastItem = transcript?.items.at(-1);
  const hasStreamingText = Boolean(
    isRunning && lastItem?.kind === 'assistant-turn' && lastItem.text.trim().length > 0,
  );
  const boroMood = resolveBoroMoodFromActivity({
    turnActive: isRunning,
    hasStreamingText,
    overrideMood,
  });

  const openTab = (tab: 'overview' | 'skills' | 'memories' | 'automations') => {
    if (!boro) return;
    runtime.openModal({ kind: 'bot-config', agentId: boro.id, initialTab: tab });
  };

  const agentRoutines = boro
    ? state.routines.filter((r) => !r.agent_id || r.agent_id === boro.id)
    : [];
  const agentMemories = boro
    ? state.memories.filter((m) => !m.agent_id || m.agent_id === boro.id)
    : [];
  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? 'Configure Model';

  return (
    <aside className="sand-info-pane" data-details-pane="true">
      <div className="sand-info-header">
        <span style={{ fontSize: '13px', fontWeight: 500, color: 'var(--sand-text-secondary)' }}>
          {isGroupRoom
            ? '群聊花名册与工作区'
            : isTeamBot
              ? '团队数字员工 · 运行与配置'
              : 'Boro 助手空间'}
        </span>
        <IconButton
          icon="close"
          label="关闭助手详情"
          shape="circle"
          size="sm"
          onClick={() => runtime.toggleInfoPane()}
        />
      </div>

      {isGroupRoom && activeAgent ? (
        <div className="sand-info-scroll">
          <div>
            <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
              <Icon name="users" size="md" />
              <span style={{ fontSize: '15px', fontWeight: 600 }}>{activeAgent.name}</span>
            </div>
            {activeAgent.description && (
              <p
                style={{
                  margin: '4px 0 0',
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {activeAgent.description}
              </p>
            )}
          </div>

          <CardItems title={`群成员 Bot (${groupMembers.length})`}>
            {groupMembers.map((member) => {
              const isLead = activeAgent.primary_agent_id === member.id;
              return (
                <CardItem
                  key={member.id}
                  title={`${member.name} (@${member.handle})`}
                  description={isLead ? '主控 Lead · 负责默认接话与统筹委派' : '群协作专家'}
                  leading={
                    <span
                      className="sand-speaker-dot"
                      style={{ background: member.avatar_color || '#6366f1' }}
                    >
                      {member.name.slice(0, 1).toUpperCase()}
                    </span>
                  }
                  trailing={
                    <div style={{ display: 'flex', gap: '4px', alignItems: 'center' }}>
                      {isLead ? (
                        <span className="sand-lead-pill">Lead</span>
                      ) : (
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          onClick={() =>
                            void runtime.setGroupMembers(activeAgent.id, {
                              member_agent_ids: groupMemberIds,
                              primary_agent_id: member.id,
                              human_member_ids: activeAgent.human_member_ids,
                            })
                          }
                        >
                          设为主控
                        </button>
                      )}
                      {groupMembers.length > 2 && (
                        <IconButton
                          icon="close"
                          label={`移出 ${member.name}`}
                          size="sm"
                          onClick={() => {
                            const nextMembers = groupMemberIds.filter(
                              (id) => id !== member.id,
                            );
                            const nextLead = isLead
                              ? (nextMembers[0] ?? null)
                              : activeAgent.primary_agent_id;
                            void runtime.setGroupMembers(activeAgent.id, {
                              member_agent_ids: nextMembers,
                              primary_agent_id: nextLead,
                              human_member_ids: activeAgent.human_member_ids,
                            });
                          }}
                        />
                      )}
                    </div>
                  }
                />
              );
            })}
          </CardItems>

          {candidateToAdd.length > 0 && (
            <CardItems title="邀请更多 Bot 加入">
              {candidateToAdd.map((bot) => (
                <CardItem
                  key={bot.id}
                  title={`${bot.name} (@${bot.handle})`}
                  description={bot.description || '点击添加到当前群聊'}
                  trailing={
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() =>
                        void runtime.setGroupMembers(activeAgent.id, {
                          member_agent_ids: [...groupMemberIds, bot.id],
                          primary_agent_id: activeAgent.primary_agent_id,
                          human_member_ids: activeAgent.human_member_ids,
                        })
                      }
                    >
                      加入
                    </button>
                  }
                />
              ))}
            </CardItems>
          )}

          {groupCheckpoints.length > 0 && (
            <CardItems title={`共享工作区检查点 (${groupCheckpoints.length})`}>
              {groupCheckpoints.slice(0, 5).map((cp) => (
                <CardItem
                  key={cp.checkpoint_id}
                  title={cp.label}
                  description={`${cp.files_changed} 个文件变更`}
                  trailing={
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => void runtime.rollbackToCheckpoint(cp.checkpoint_id)}
                    >
                      回滚
                    </button>
                  }
                />
              ))}
            </CardItems>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: '8px', paddingTop: '4px' }}>
            {confirmReset ? (
              <div style={{ display: 'flex', gap: '8px' }}>
                <button
                  type="button"
                  className="sand-btn"
                  data-variant="danger"
                  style={{ flex: 1 }}
                  onClick={() => {
                    setConfirmReset(false);
                    void runtime.deleteAgent(activeAgent.id);
                  }}
                >
                  确认删除群聊
                </button>
                <button type="button" className="sand-btn" onClick={() => setConfirmReset(false)}>
                  取消
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="sand-btn"
                data-variant="danger"
                onClick={() => setConfirmReset(true)}
              >
                删除当前群聊
              </button>
            )}
          </div>
        </div>
      ) : isTeamBot && activeAgent ? (
        <div className="sand-info-scroll">
          <div>
            <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
              <span
                className="sand-speaker-dot"
                style={{ background: activeAgent.avatar_color || '#6366f1' }}
              >
                {activeAgent.name.slice(0, 1).toUpperCase()}
              </span>
              <div style={{ display: 'flex', flexDirection: 'column' }}>
                <span style={{ fontSize: '15px', fontWeight: 600 }}>{activeAgent.name}</span>
                <span style={{ fontSize: '11px', color: 'var(--sand-text-tertiary)' }}>
                  @{activeAgent.handle} · {activeAgent.default_mode.toUpperCase()} ·{' '}
                  {activeAgent.default_security}
                </span>
              </div>
            </div>
            {activeAgent.description && (
              <p
                style={{
                  margin: '8px 0 0',
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {activeAgent.description}
              </p>
            )}
          </div>

          <CardItems title="Team Bot 管理与能力">
            <CardItem
              title="技能清单 (Skills)"
              description={
                activeAgent.skill_names.length > 0
                  ? activeAgent.skill_names.join(', ')
                  : '未绑定专属 Skill'
              }
              leading={<Icon name="lightbulb" size="md" />}
              onClick={
                canTuneTeamBot
                  ? () =>
                      runtime.openModal({
                        kind: 'bot-config',
                        agentId: activeAgent.id,
                        initialTab: 'skills',
                      })
                  : undefined
              }
            />
            {canTuneTeamBot ? (
              <CardItem
                title="参数微调 & MCP 策略"
                description="编辑 Prompt SOP、安全预设、Worktree 隔离与 MCP 继承"
                leading={<Icon name="sliders" size="md" />}
                onClick={() =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: activeAgent.id,
                    initialTab: 'overview',
                  })
                }
              />
            ) : (
              <CardItem
                title="只读协作权限"
                description="仅 Team Bot 管理员与系统管理员可微调参数或更改 Skill"
                leading={<Icon name="shield" size="md" />}
              />
            )}
          </CardItems>
        </div>
      ) : !boro ? (
        <div className="sand-info-scroll">
          <span style={{ fontSize: '13px', color: 'var(--sand-text-tertiary)' }}>
            正在加载 Boro 助手信息…
          </span>
        </div>
      ) : (
        <div className="sand-info-scroll">
          <div className="sand-info-hero">
            <BoroCompanion3D size={148} mood={boroMood} theme={state.theme} interactiveOrbit />

            <div
              style={{ display: 'flex', flexDirection: 'column', gap: '3px', alignItems: 'center' }}
            >
              <strong style={{ fontSize: '16px', fontWeight: 600 }}>{boro.name}</strong>
              <span style={{ fontSize: '12px', color: 'var(--sand-text-tertiary)' }}>
                {isRunning ? '正在认真思考并处理中…' : '在线 · 可拖拽旋转或点击摸头'}
              </span>
            </div>

            <div className="sand-mood-strip" role="group" aria-label="Boro 3D 表情">
              {MOOD_OPTIONS.map((option) => (
                <button
                  key={option.id}
                  type="button"
                  className="sand-mood-chip"
                  data-active={boroMood === option.id}
                  title={option.description}
                  onClick={() =>
                    setOverrideMood(
                      boroMood === option.id && option.id !== 'smile' ? null : option.id,
                    )
                  }
                >
                  {option.shortLabel}
                </button>
              ))}
            </div>

            {boro.description && (
              <p
                style={{
                  margin: '4px 0 0',
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {boro.description}
              </p>
            )}
          </div>

          <CardItems title="助手能力">
            <CardItem
              title="性格与设定"
              description="编辑 Boro 的昵称、性格说明与系统提示"
              leading={<Icon name="sparkles" size="md" />}
              onClick={() => openTab('overview')}
            />
            <CardItem
              title="定时任务 & Webhook"
              description={`${agentRoutines.length} 个已安排任务`}
              leading={<Icon name="clock" size="md" />}
              onClick={() => openTab('automations')}
            />
            <CardItem
              title="长期记忆"
              description={`${agentMemories.length} 条长期记住的偏好与事实`}
              leading={<Icon name="brain" size="md" />}
              onClick={() => openTab('memories')}
            />
            <CardItem
              title="技能手册"
              description={`${boro.skill_names.length} 项已启用技能`}
              leading={<Icon name="lightbulb" size="md" />}
              onClick={() => openTab('skills')}
            />
            <CardItem
              title={isSysAdmin ? '自定义模型 & MCP' : '员工通行证与外观'}
              description={isSysAdmin ? activeModelLabel : '查看工号档案、权限边界与主题切换'}
              leading={<Icon name="sliders" size="md" />}
              onClick={() =>
                runtime.openModal({
                  kind: 'settings',
                  section: isSysAdmin ? 'models' : 'account',
                })
              }
            />
          </CardItems>

          {agentRoutines.length > 0 && (
            <CardItems title="快捷执行定时任务">
              {agentRoutines.slice(0, 3).map((r) => (
                <CardItem
                  key={r.id}
                  title={r.name}
                  description={r.enabled ? '已启用' : '已暂停'}
                  trailing={
                    <IconButton
                      icon="play"
                      label={`立即运行 ${r.name}`}
                      size="sm"
                      onClick={() => void runtime.runRoutineNow(r)}
                    />
                  }
                />
              ))}
            </CardItems>
          )}

          <div style={{ display: 'flex', flexDirection: 'column', gap: '8px', paddingTop: '4px' }}>
            {confirmReset ? (
              <div style={{ display: 'flex', gap: '8px' }}>
                <button
                  type="button"
                  className="sand-btn"
                  data-variant="danger"
                  style={{ flex: 1 }}
                  onClick={() => {
                    setConfirmReset(false);
                    void runtime.clearConversationHistory();
                  }}
                >
                  确认清空对话
                </button>
                <button type="button" className="sand-btn" onClick={() => setConfirmReset(false)}>
                  取消
                </button>
              </div>
            ) : (
              <button type="button" className="sand-btn" onClick={() => setConfirmReset(true)}>
                清空对话上下文
              </button>
            )}
          </div>
        </div>
      )}
    </aside>
  );
};
