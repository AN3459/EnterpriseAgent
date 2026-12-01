/**
 * Center Grok Bot Rounded Chat Stage (`sand-chat-frame`) with floating Header Island,
 * centered 740px Transcript column, Teammate Intro empty state, and `24px`-radius Prompt Shell
 * featuring live custom Model selector chip.
 */
import React, { useEffect, useRef, useState } from 'react';
import type { SecurityPreset } from '../../shared/ea-types.js';
import {
  useAppRuntime,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { canApproveAgentAction } from '../bot-config-navigation/index.js';
import {
  AgentAvatar,
  FileDiffCard,
  Icon,
  IconButton,
  MarkdownContent,
  SegmentedControl,
  SettledMessageCard,
  TeamBotTeammateIntro,
  ToolStreamCard,
} from '../components/index.js';

const SECURITY_ORDER: SecurityPreset[] = ['auto_safe', 'strict_ask', 'full_auto'];
const SECURITY_LABELS: Record<SecurityPreset, string> = {
  auto_safe: 'Auto Safe',
  strict_ask: 'Strict Ask',
  full_auto: 'Full Auto',
};

export const TranscriptStage: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [draft, setDraft] = useState('');
  const [steerDraft, setSteerDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? null;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  useEffect(() => {
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [transcript?.items.length, transcript?.maxSeq]);

  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = 'auto';
    ta.style.height = `${Math.min(160, Math.max(24, ta.scrollHeight))}px`;
  }, [draft]);

  const handleSend = async (promptText?: string) => {
    const text = (promptText ?? draft).trim();
    if (!text || busy) return;
    setBusy(true);
    try {
      if (!promptText) setDraft('');
      await runtime.sendOrCreateAndSend(text);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSteer = async () => {
    const msg = steerDraft.trim();
    if (!msg) return;
    setSteerDraft('');
    try {
      await runtime.steerActiveRun(msg);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const cycleSecurityPreset = () => {
    if (!activeSession) {
      runtime.openModal({ kind: 'settings', section: 'security' });
      return;
    }
    const idx = SECURITY_ORDER.indexOf(activeSession.security);
    const next = SECURITY_ORDER[(idx + 1) % SECURITY_ORDER.length];
    void runtime.configureActiveSession({ security: next });
  };

  const isRunning = Boolean(transcript?.turnActive);
  const currentMode = activeSession?.mode ?? activeAgent?.default_mode ?? 'plan';
  const currentSecurity = activeSession?.security ?? activeAgent?.default_security ?? 'auto_safe';
  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? 'Configure Model';
  const canApprove = canApproveAgentAction(activeAgent, state.activePrincipalId);

  const agentMemoryCount = state.memories.filter(
    (m) => !activeAgent || !m.agent_id || m.agent_id === activeAgent.id,
  ).length;
  const agentRoutineCount = state.routines.filter(
    (r) => !activeAgent || !r.agent_id || r.agent_id === activeAgent.id,
  ).length;
  const agentSkillCount = activeAgent ? activeAgent.skill_names.length : state.skills.length;

  const cwdPath = activeSession?.cwd ?? state.defaultWorkspace;
  const cwdShort = cwdPath ? (cwdPath.split('/').filter(Boolean).pop() ?? cwdPath) : 'Workspace';

  return (
    <main className="sand-chat-frame">
      <header className="sand-chat-header">
        {activeAgent ? (
          <button
            type="button"
            className="sand-title-island"
            title="Configure agent"
            onClick={() =>
              runtime.openModal({
                kind: 'bot-config',
                agentId: activeAgent.id,
                initialTab: 'overview',
              })
            }
          >
            <AgentAvatar
              shape={activeAgent.avatar_shape}
              color={activeAgent.avatar_color}
              seed={activeAgent.id}
              size="sm"
              name={activeAgent.name}
              isWorking={isRunning}
            />
            <span className="sand-title-text">
              <span className="sand-title-name">{activeAgent.name}</span>
              <span className="sand-title-sub">
                {activeSession ? activeSession.title : `@${activeAgent.handle}`}
              </span>
            </span>
            {activeSession?.source_repo_cwd && (
              <span
                title="Isolated Git Worktree"
                style={{ color: 'var(--sand-accent-bright)', display: 'inline-flex' }}
              >
                <Icon name="git-branch" size="xs" />
              </span>
            )}
          </button>
        ) : (
          <span className="sand-title-name" style={{ paddingLeft: '8px' }}>
            Grok Bot
          </span>
        )}

        <div className="sand-toolbar-actions">
          {activeSession && (
            <>
              <SegmentedControl
                ariaLabel="Execution Mode"
                value={currentMode}
                options={[
                  { value: 'plan', label: 'Plan' },
                  { value: 'execute', label: 'Execute' },
                ]}
                onChange={(mode) => void runtime.configureActiveSession({ mode })}
              />
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                title="Compact conversation context"
                onClick={() => void runtime.compactActiveSession()}
              >
                Compact
              </button>
            </>
          )}

          {activeAgent && (
            <IconButton
              icon="pencil-square"
              label="New Thread"
              onClick={() => runtime.openModal({ kind: 'new-session', agentId: activeAgent.id })}
            />
          )}

          <IconButton
            icon="sidebar-right"
            label={sidebar.infoPaneOpen ? 'Hide details' : 'Show details'}
            onClick={() => runtime.toggleInfoPane()}
          />
        </div>
      </header>

      {state.errorBanner && (
        <div className="sand-error-strip">
          <span>{state.errorBanner}</span>
          <IconButton
            icon="close"
            label="Dismiss"
            size="sm"
            onClick={() => runtime.setError(null)}
          />
        </div>
      )}

      <div className="sand-transcript-scroll" ref={scrollRef}>
        <div className="sand-transcript-column">
          {!transcript || transcript.items.length === 0 ? (
            activeAgent ? (
              <TeamBotTeammateIntro
                agent={activeAgent}
                skillCount={agentSkillCount}
                memoryCount={agentMemoryCount}
                routineCount={agentRoutineCount}
                secretCount={state.secrets.length}
                onConfigureTab={(tab) =>
                  runtime.openModal({
                    kind: 'bot-config',
                    agentId: activeAgent.id,
                    initialTab: tab,
                  })
                }
                onPickPrompt={(prompt) => void handleSend(prompt)}
              />
            ) : (
              <div className="sand-teammate-intro">
                <h2 className="sand-teammate-title">Welcome to EnterpriseAgent</h2>
                <p className="sand-teammate-desc">
                  Create a Personal Assistant or a Team Bot from the sidebar to begin.
                </p>
              </div>
            )
          ) : (
            transcript.items.map((item) => {
              switch (item.kind) {
                case 'user':
                  return (
                    <div key={item.id} className="sand-user-row">
                      <div className="sand-user-bubble">{item.prompt}</div>
                    </div>
                  );

                case 'assistant-turn':
                  return (
                    <div key={item.id} className="sand-assistant-row">
                      {activeAgent && (
                        <div className="sand-sender-header">
                          <AgentAvatar
                            shape={activeAgent.avatar_shape}
                            color={activeAgent.avatar_color}
                            seed={activeAgent.id}
                            size="xs"
                            name={activeAgent.name}
                            isWorking={item.status === 'running'}
                          />
                          <span>{activeAgent.name}</span>
                        </div>
                      )}

                      {item.reasoning && (
                        <details className="sand-thought-box" open={item.status === 'running'}>
                          <summary>
                            <Icon name="chevron-right" size="xs" />
                            <span>Thought process</span>
                          </summary>
                          <div className="sand-thought-content">{item.reasoning}</div>
                        </details>
                      )}

                      {item.text && <MarkdownContent content={item.text} />}
                      {item.tools.map((tool) => (
                        <ToolStreamCard key={tool.callId} tool={tool} />
                      ))}
                      {item.diffs.map((diff, idx) => (
                        <FileDiffCard key={`${diff.callId}-${idx}`} diff={diff} />
                      ))}
                      {item.error && <div className="sand-error-strip">{item.error}</div>}
                      <SettledMessageCard
                        status={item.status}
                        usage={item.usage}
                        toolCount={item.tools.length}
                        diffCount={item.diffs.length}
                      />
                    </div>
                  );

                case 'approval': {
                  const ap = item.approval;
                  return (
                    <div key={item.id} className="sand-approval-card">
                      <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                        <Icon name="shield" size="sm" />
                        <strong style={{ fontSize: '13px' }}>{ap.title}</strong>
                        <span
                          style={{
                            fontSize: '11px',
                            color: 'var(--sand-text-secondary)',
                            marginLeft: 'auto',
                          }}
                        >
                          {ap.category}
                        </span>
                      </div>
                      <pre className="sand-mono-box">{ap.commandOrOrigin}</pre>
                      {ap.detail && (
                        <div style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
                          {ap.detail}
                        </div>
                      )}
                      {ap.resolvedDecision ? (
                        <span style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
                          Decision: {ap.resolvedDecision.kind}
                        </span>
                      ) : !canApprove ? (
                        <div style={{ fontSize: '12px' }}>
                          Escalated: only owner, managers, or designated approvers can approve this
                          action.
                        </div>
                      ) : (
                        <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
                          <button
                            type="button"
                            className="sand-btn"
                            data-variant="primary"
                            data-size="sm"
                            onClick={() =>
                              activeSession &&
                              void runtime.resolveApproval(
                                activeSession.session_id,
                                ap.approvalId,
                                {
                                  kind: 'approve_once',
                                },
                              )
                            }
                          >
                            Approve Once
                          </button>
                          <button
                            type="button"
                            className="sand-btn"
                            data-size="sm"
                            onClick={() =>
                              activeSession &&
                              void runtime.resolveApproval(
                                activeSession.session_id,
                                ap.approvalId,
                                {
                                  kind: 'allow_for_session',
                                },
                              )
                            }
                          >
                            Allow Session
                          </button>
                          <button
                            type="button"
                            className="sand-btn"
                            data-variant="danger"
                            data-size="sm"
                            onClick={() =>
                              activeSession &&
                              void runtime.resolveApproval(
                                activeSession.session_id,
                                ap.approvalId,
                                {
                                  kind: 'deny',
                                  reason: 'Denied by operator',
                                },
                              )
                            }
                          >
                            Deny
                          </button>
                        </div>
                      )}
                    </div>
                  );
                }

                case 'steer':
                  return (
                    <div key={item.id} className="sand-steer-pill">
                      Steer: {item.message}
                    </div>
                  );

                case 'compacted':
                  return (
                    <div key={item.id} className="sand-settled-card">
                      <span>
                        Compacted {item.beforeTokens.toLocaleString()} →{' '}
                        {item.afterTokens.toLocaleString()} tokens
                      </span>
                    </div>
                  );

                case 'error':
                  return (
                    <div key={item.id} className="sand-error-strip">
                      {item.message}
                    </div>
                  );
              }
            })
          )}
        </div>
      </div>

      <div className="sand-composer-dock">
        <div className="sand-composer-inner">
          {isRunning && (
            <div style={{ display: 'flex', gap: '8px', alignItems: 'center' }}>
              <div className="sand-field-control" style={{ flex: 1, borderRadius: '9999px' }}>
                <input
                  placeholder="Steer active run mid-flight…"
                  value={steerDraft}
                  onChange={(e) => setSteerDraft(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      void handleSteer();
                    }
                  }}
                />
              </div>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => void handleSteer()}
              >
                Steer
              </button>
            </div>
          )}

          <div className="sand-prompt-shell">
            <textarea
              ref={textareaRef}
              rows={1}
              className="sand-prompt-textarea"
              placeholder={
                activeAgent ? `Ask ${activeAgent.name} anything…` : 'Select an agent to start…'
              }
              value={draft}
              disabled={!activeAgent || busy}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  void handleSend();
                }
              }}
            />

            <div className="sand-composer-footer">
              <div className="sand-composer-chips">
                {activeAgent && (
                  <button
                    type="button"
                    className="sand-composer-chip"
                    title={cwdPath}
                    onClick={() =>
                      runtime.openModal({ kind: 'new-session', agentId: activeAgent.id })
                    }
                  >
                    <Icon
                      name={activeSession?.source_repo_cwd ? 'git-branch' : 'folder'}
                      size="xs"
                    />
                    <span className="sand-composer-chip-text">{cwdShort}</span>
                  </button>
                )}

                <button
                  type="button"
                  className="sand-composer-chip"
                  title="Configure Model & Provider"
                  onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
                >
                  <Icon name="sparkles" size="xs" />
                  <span className="sand-composer-chip-text">{activeModelLabel}</span>
                </button>

                <button
                  type="button"
                  className="sand-composer-chip"
                  title="Cycle security preset"
                  onClick={cycleSecurityPreset}
                >
                  <Icon name="shield" size="xs" />
                  <span className="sand-composer-chip-text">
                    {SECURITY_LABELS[currentSecurity]}
                  </span>
                </button>
              </div>

              {isRunning ? (
                <button
                  type="button"
                  className="sand-send-cta"
                  aria-label="Stop run"
                  title="Interrupt active run"
                  onClick={() => void runtime.interruptActiveRun()}
                >
                  <Icon name="stop" size="sm" />
                </button>
              ) : (
                <button
                  type="button"
                  className="sand-send-cta"
                  aria-label="Send message"
                  disabled={!activeAgent || !draft.trim() || busy}
                  onClick={() => void handleSend()}
                >
                  <Icon name="arrow-up" size="md" />
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </main>
  );
};
