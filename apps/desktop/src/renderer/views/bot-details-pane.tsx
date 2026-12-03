/**
 * Right-hand Info Pane (`sand-info-pane`) modeled directly on `grok-bot-client-source/src/renderer/chat-info-pane/`:
 * - Clean identity header (compact Boro 3D / Team Bot badge / `<GroupAvatar />` without noisy 8-mood toolbar)
 * - Group Members management (`sand-group-members-section`: lead switch, add/remove member, click to DM)
 * - Shared Files (`共享文件` modeled on `qlnp99`, listing session attachments with click-to-preview & download)
 * - Clean RBAC-gated capabilities, Checkpoints, and Conversation Reset / Group Delete
 */
import React, { useState } from 'react';
import type { AttachmentPreviewPayload, AttachmentRef } from '../../shared/ea-types.js';
import { BoroCompanion3D, resolveBoroMoodFromActivity } from '../boro-3d/index.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../bot-config-navigation/index.js';
import {
  formatAttachmentBytes,
  formatAttachmentExtension,
} from '../chat-composer-draft-flow/attachments.js';
import {
  CardItem,
  CardItems,
  FileStageModal,
  GroupAvatar,
  Icon,
  IconButton,
  MediaLightboxModal,
  WorktreeApplyCard,
} from '../components/index.js';

export const BotDetailsPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [confirmReset, setConfirmReset] = useState(false);
  const [lightboxAtt, setLightboxAtt] = useState<{
    sessionId: string;
    activeId: string;
    initialPreview: AttachmentPreviewPayload | null;
  } | null>(null);
  const [fileStageAtt, setFileStageAtt] = useState<{
    sessionId: string;
    attachment: AttachmentRef;
  } | null>(null);

  if (!sidebar.infoPaneOpen || state.composingNewChat) {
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

  const sessionFiles = activeSession
    ? state.sessionAttachments[activeSession.session_id] ?? []
    : [];
  const sessionImages = sessionFiles.filter((f) => f.kind === 'image');

  const isRunning = Boolean(transcript?.turnActive);
  const lastItem = transcript?.items.at(-1);
  const hasStreamingText = Boolean(
    isRunning && lastItem?.kind === 'assistant-turn' && lastItem.text.trim().length > 0,
  );
  const boroMood = resolveBoroMoodFromActivity({
    turnActive: isRunning,
    hasStreamingText,
    overrideMood: null,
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

  const openSharedFile = (file: AttachmentRef) => {
    if (!activeSession) return;
    if (file.kind === 'image') {
      setLightboxAtt({
        sessionId: activeSession.session_id,
        activeId: file.attachment_id,
        initialPreview: null,
      });
    } else {
      setFileStageAtt({ sessionId: activeSession.session_id, attachment: file });
    }
  };

  const renderSharedFilesSection = () => (
    <CardItems title={`共享文件 (${sessionFiles.length})`}>
      {sessionFiles.length === 0 ? (
        <div className="sand-info-empty">当前对话暂无上传文件，可将文件拖入或通过 + 添加</div>
      ) : (
        sessionFiles.map((file) => {
          const ext = formatAttachmentExtension(file.filename);
          const sizeLabel = formatAttachmentBytes(file.byte_size);
          return (
            <CardItem
              key={file.attachment_id}
              title={file.filename}
              description={`${ext} · ${sizeLabel}`}
              leading={<Icon name={file.kind === 'image' ? 'image' : 'file-text'} size="md" />}
              onClick={() => openSharedFile(file)}
              trailing={
                <IconButton
                  icon="download"
                  label={`下载 ${file.filename}`}
                  size="sm"
                  onClick={(e) => {
                    e.stopPropagation();
                    if (activeSession) {
                      void runtime.downloadAttachment(
                        activeSession.session_id,
                        file.attachment_id,
                        file.filename,
                      );
                    }
                  }}
                />
              }
            />
          );
        })
      )}
    </CardItems>
  );

  return (
    <aside className="sand-info-pane" data-details-pane="true">
      <div className="sand-info-header">
        <span style={{ fontSize: '13px', fontWeight: 500, color: 'var(--sand-text-secondary)' }}>
          {isGroupRoom ? '群聊详情' : isTeamBot ? '数字员工详情' : '对话详情'}
        </span>
        <IconButton
          icon="close"
          label="关闭详情"
          shape="circle"
          size="sm"
          onClick={() => runtime.toggleInfoPane()}
        />
      </div>

      {isGroupRoom && activeAgent ? (
        <div className="sand-info-scroll">
          <div className="sand-info-hero" style={{ textAlign: 'center', paddingTop: 4 }}>
            <GroupAvatar members={groupMembers} theme={state.theme} size="lg" />
            <span style={{ fontSize: '16px', fontWeight: 600 }}>{activeAgent.name}</span>
            {activeAgent.description && (
              <p
                style={{
                  margin: 0,
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {activeAgent.description}
              </p>
            )}
          </div>

          <CardItems title={`群成员 (${groupMembers.length})`}>
            {groupMembers.map((member) => {
              const isLead = activeAgent.primary_agent_id === member.id;
              return (
                <CardItem
                  key={member.id}
                  title={member.name}
                  description={`@${member.handle}${isLead ? ' · 主控 Lead' : ''}`}
                  onClick={() => void runtime.selectAgent(member.id)}
                  leading={
                    <span
                      className="sand-speaker-dot"
                      style={{ background: member.avatar_color || '#6366f1' }}
                    >
                      {member.name.slice(0, 1).toUpperCase()}
                    </span>
                  }
                  trailing={
                    <div
                      style={{ display: 'flex', gap: '4px', alignItems: 'center' }}
                      onClick={(e) => e.stopPropagation()}
                    >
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
            <CardItems title="添加成员到群聊">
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
                      添加
                    </button>
                  }
                />
              ))}
            </CardItems>
          )}

          {renderSharedFilesSection()}

          {groupCheckpoints.length > 0 && (
            <CardItems title={`共享工作区检查点 (${groupCheckpoints.length})`}>
              {groupCheckpoints.slice(0, 5).map((cp) => (
                <CardItem
                  key={cp.checkpoint_id}
                  title={cp.label}
                  description={`${cp.files_changed.length} 个文件变更`}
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

          {renderSharedFilesSection()}

          {activeSession && state.worktreeDiff?.isolated && (
            <CardItems title="隔离工作区合入 (Worktree Apply)">
              <WorktreeApplyCard
                sessionId={activeSession.session_id}
                isolated
                turnActive={isRunning}
                applyResult={state.worktreeApplyResult}
                onApply={(dryRun) => runtime.applySessionWorktree(activeSession.session_id, dryRun)}
                onAskBotRegenerate={async (files) => {
                  await runtime.sendOrCreateAndSend(
                    `原仓库中以下文件已发生变更导致合入冲突：${files.join(', ')}。请对比原仓库最新状态重新读取并重新生成无冲突的补丁。`,
                  );
                }}
              />
            </CardItems>
          )}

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
            正在加载助手详情…
          </span>
        </div>
      ) : (
        <div className="sand-info-scroll">
          <div className="sand-info-hero">
            <BoroCompanion3D size={132} mood={boroMood} theme={state.theme} interactiveOrbit />
            <div style={{ display: 'flex', flexDirection: 'column', gap: '2px', alignItems: 'center' }}>
              <strong style={{ fontSize: '15px', fontWeight: 600 }}>{boro.name}</strong>
              <span style={{ fontSize: '12px', color: 'var(--sand-text-tertiary)' }}>
                {isRunning ? '正在处理中…' : '在线'}
              </span>
            </div>
            {boro.description && (
              <p
                style={{
                  margin: '2px 0 0',
                  fontSize: '12px',
                  lineHeight: '17px',
                  color: 'var(--sand-text-secondary)',
                }}
              >
                {boro.description}
              </p>
            )}
          </div>

          {renderSharedFilesSection()}

          <CardItems title="助手设置">
            <CardItem
              title="人设与指令"
              description="编辑 Boro 的名称、简介与系统指令"
              leading={<Icon name="sparkles" size="md" />}
              onClick={() => openTab('overview')}
            />
            <CardItem
              title="定时任务"
              description={`${agentRoutines.length} 个已安排任务`}
              leading={<Icon name="clock" size="md" />}
              onClick={() => openTab('automations')}
            />
            <CardItem
              title="长期记忆"
              description={`${agentMemories.length} 条长期记住的事实`}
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
              title={isSysAdmin ? '模型与 MCP 连接' : '员工通行证与外观'}
              description={isSysAdmin ? activeModelLabel : '查看员工档案、权限边界与主题'}
              leading={<Icon name="sliders" size="md" />}
              onClick={() =>
                runtime.openModal({
                  kind: 'settings',
                  section: isSysAdmin ? 'models' : 'account',
                })
              }
            />
          </CardItems>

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
                清空对话历史
              </button>
            )}
          </div>
        </div>
      )}

      {lightboxAtt && sessionImages.length > 0 && (
        <MediaLightboxModal
          sessionId={lightboxAtt.sessionId}
          images={sessionImages}
          activeId={lightboxAtt.activeId}
          initialPreview={lightboxAtt.initialPreview}
          loadPreview={(sid, aid) => runtime.getAttachmentPreview(sid, aid)}
          onDownload={(att) =>
            void runtime.downloadAttachment(lightboxAtt.sessionId, att.attachment_id, att.filename)
          }
          onClose={() => setLightboxAtt(null)}
        />
      )}

      {fileStageAtt && (
        <FileStageModal
          sessionId={fileStageAtt.sessionId}
          attachment={fileStageAtt.attachment}
          loadPreview={(sid, aid) => runtime.getAttachmentPreview(sid, aid)}
          onDownload={(att) =>
            void runtime.downloadAttachment(fileStageAtt.sessionId, att.attachment_id, att.filename)
          }
          onClose={() => setFileStageAtt(null)}
        />
      )}
    </aside>
  );
};
