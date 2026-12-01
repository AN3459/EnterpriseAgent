import React, { useEffect, useRef, useState } from 'react';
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
  MarkdownContent,
  SettledMessageCard,
  TeamBotTeammateIntro,
  ToolStreamCard,
} from '../components/index.js';

export const TranscriptStage: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [draft, setDraft] = useState('');
  const [steerDraft, setSteerDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? null;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  useEffect(() => {
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [transcript?.items.length, transcript?.maxSeq]);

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

  const isRunning = Boolean(transcript?.turnActive);
  const currentMode = activeSession?.mode ?? activeAgent?.default_mode ?? 'plan';
  const canApprove = canApproveAgentAction(activeAgent, state.activePrincipalId);

  const agentMemoryCount = state.memories.filter(
    (m) => !activeAgent || !m.agent_id || m.agent_id === activeAgent.id,
  ).length;
  const agentRoutineCount = state.routines.filter(
    (r) => !activeAgent || !r.agent_id || r.agent_id === activeAgent.id,
  ).length;
  const agentSkillCount = activeAgent ? activeAgent.skill_names.length : state.skills.length;

  return (
    <main className="center-pane">
      <header className="topbar">
        <div style={{ display: 'flex', alignItems: 'center', gap: '10px', minWidth: 0 }}>
          {sidebar.isCollapsed && (
            <button
              type="button"
              className="btn-ghost"
              title="Expand sidebar"
              onClick={() => void runtime.toggleSidebarCollapsed()}
            >
              ◧
            </button>
          )}

          {activeAgent ? (
            <>
              <AgentAvatar
                shape={activeAgent.avatar_shape}
                color={activeAgent.avatar_color}
                size="sm"
                name={activeAgent.name}
              />
              <div style={{ minWidth: 0 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                  <strong style={{ fontSize: '14px' }}>{activeAgent.name}</strong>
                  <span
                    className={`kind-pill ${activeAgent.kind === 'team_bot' ? 'kind-team' : 'kind-personal'}`}
                  >
                    {activeAgent.kind === 'team_bot' ? 'TEAM BOT' : 'PERSONAL'}
                  </span>
                  {activeSession?.source_repo_cwd && (
                    <span className="worktree-pill">Isolated Git Worktree</span>
                  )}
                </div>
                {activeSession && (
                  <div
                    style={{
                      fontSize: '11px',
                      color: 'var(--text-faint)',
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {activeSession.title} · {activeSession.cwd}
                  </div>
                )}
              </div>
            </>
          ) : (
            <strong>Select or create an Agent</strong>
          )}
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
          {activeSession && (
            <>
              <div className="segmented" aria-label="Execution Mode">
                <button
                  type="button"
                  className={`seg-btn ${currentMode === 'plan' ? 'active' : ''}`}
                  onClick={() => void runtime.configureActiveSession({ mode: 'plan' })}
                >
                  Plan
                </button>
                <button
                  type="button"
                  className={`seg-btn ${currentMode === 'execute' ? 'active' : ''}`}
                  onClick={() => void runtime.configureActiveSession({ mode: 'execute' })}
                >
                  Execute
                </button>
              </div>
              <button
                type="button"
                className="btn-outline-sm"
                title="Compact conversation context"
                onClick={() => void runtime.compactActiveSession()}
              >
                Compact
              </button>
            </>
          )}

          {activeAgent && (
            <button
              type="button"
              className="btn-outline-sm"
              onClick={() => runtime.openModal({ kind: 'new-session', agentId: activeAgent.id })}
            >
              + Thread
            </button>
          )}

          <button type="button" className="btn-outline-sm" onClick={() => runtime.toggleInfoPane()}>
            {sidebar.infoPaneOpen ? 'Hide Inspector' : 'Inspector'}
          </button>
        </div>
      </header>

      {state.errorBanner && (
        <div
          className="error-banner"
          style={{
            margin: '10px 24px 0',
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
          }}
        >
          <span>{state.errorBanner}</span>
          <button type="button" className="btn-ghost" onClick={() => runtime.setError(null)}>
            Dismiss
          </button>
        </div>
      )}

      <div className="scroll-pane" ref={scrollRef}>
        <div className="timeline">
          {!transcript || transcript.items.length === 0 ? (
            activeAgent ? (
              <TeamBotTeammateIntro
                agent={activeAgent}
                skillCount={agentSkillCount}
                memoryCount={agentMemoryCount}
                routineCount={agentRoutineCount}
                secretCount={state.secrets.length}
                onJumpToTab={(tab) => runtime.setInfoTab(tab)}
                onPickPrompt={(prompt) => void handleSend(prompt)}
              />
            ) : (
              <div className="teammate-intro">
                <h2>Welcome to EnterpriseAgent</h2>
                <p>Create a Personal Assistant or a Team Bot from the sidebar to begin.</p>
              </div>
            )
          ) : (
            transcript.items.map((item) => {
              switch (item.kind) {
                case 'user':
                  return (
                    <div key={item.id} className="msg-user">
                      {item.prompt}
                    </div>
                  );

                case 'assistant-turn':
                  return (
                    <div key={item.id} className="turn-assistant">
                      {item.reasoning && (
                        <details className="reasoning-box" open={item.status === 'running'}>
                          <summary>Reasoning Trace</summary>
                          <div className="reasoning-text">{item.reasoning}</div>
                        </details>
                      )}
                      {item.text && <MarkdownContent content={item.text} />}
                      {item.tools.map((tool) => (
                        <ToolStreamCard key={tool.callId} tool={tool} />
                      ))}
                      {item.diffs.map((diff, idx) => (
                        <FileDiffCard key={`${diff.callId}-${idx}`} diff={diff} />
                      ))}
                      {item.error && <div className="error-banner">{item.error}</div>}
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
                    <div key={item.id} className="approval-card">
                      <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                        <span className="badge badge-amber">Approval Required</span>
                        <span className="badge badge-neutral">{ap.category}</span>
                        <strong>{ap.title}</strong>
                      </div>
                      <pre
                        style={{
                          margin: '8px 0',
                          fontSize: '12px',
                          fontFamily: 'var(--font-mono)',
                          whiteSpace: 'pre-wrap',
                          wordBreak: 'break-word',
                        }}
                      >
                        {ap.commandOrOrigin}
                      </pre>
                      {ap.detail && (
                        <div
                          style={{
                            fontSize: '12px',
                            color: 'var(--text-dim)',
                            marginBottom: '8px',
                          }}
                        >
                          {ap.detail}
                        </div>
                      )}
                      {ap.resolvedDecision ? (
                        <span className="badge badge-neutral">
                          Resolved: {ap.resolvedDecision.kind}
                        </span>
                      ) : !canApprove ? (
                        <div style={{ fontSize: '12px', color: 'var(--warning)' }}>
                          Only owner, managers, or designated approvers can approve this action.
                        </div>
                      ) : (
                        <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
                          <button
                            type="button"
                            className="btn-primary-sm"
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
                            className="btn-outline-sm"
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
                            Allow for Session
                          </button>
                          <button
                            type="button"
                            className="btn-danger-sm"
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
                    <div key={item.id} className="steer-note">
                      Steer injected: {item.message}
                    </div>
                  );

                case 'compacted':
                  return (
                    <div key={item.id} className="settled-card">
                      <span>
                        Compacted context: {item.beforeTokens} → {item.afterTokens} tokens
                      </span>
                      <span>{item.summary}</span>
                    </div>
                  );

                case 'error':
                  return (
                    <div key={item.id} className="error-banner">
                      {item.message}
                    </div>
                  );
              }
            })
          )}
        </div>
      </div>

      <div className="composer-wrap">
        {isRunning && (
          <div style={{ display: 'flex', gap: '8px', marginBottom: '8px' }}>
            <input
              className="input"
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
            <button type="button" className="btn-outline-sm" onClick={() => void handleSteer()}>
              Steer
            </button>
            <button
              type="button"
              className="btn-danger-sm"
              onClick={() => void runtime.interruptActiveRun()}
            >
              Stop
            </button>
          </div>
        )}

        <div className="composer-box">
          <textarea
            placeholder={
              activeAgent
                ? `Message @${activeAgent.handle} (${currentMode} mode)… Enter to send, Shift+Enter for newline`
                : 'Select an agent…'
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
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              marginTop: '6px',
            }}
          >
            <span style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
              {activeSession
                ? `Security: ${activeSession.security} · CWD: ${activeSession.cwd}`
                : activeAgent
                  ? `Starts a new thread in ${state.defaultWorkspace}`
                  : ''}
            </span>
            <button
              type="button"
              className="btn-primary-sm"
              disabled={!activeAgent || !draft.trim() || busy || isRunning}
              onClick={() => void handleSend()}
            >
              {isRunning ? 'Running…' : 'Send'}
            </button>
          </div>
        </div>
      </div>
    </main>
  );
};
