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

  const boro =
    state.agents.find((a) => a.id === state.selectedAgentId) ??
    resolvePrimaryBoroAgent(state.agents);
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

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
          Boro 助手空间
        </span>
        <IconButton
          icon="close"
          label="关闭助手详情"
          shape="circle"
          size="sm"
          onClick={() => runtime.toggleInfoPane()}
        />
      </div>

      {!boro ? (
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
              title="自定义模型 & MCP"
              description={activeModelLabel}
              leading={<Icon name="sliders" size="md" />}
              onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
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
