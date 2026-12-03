/**
 * Center Human-Like Continuous Assistant Stage (`sand-chat-frame`) modeled on Grok Bot / Muse:
 * - Zero inline tool calls, diffs, `<details>` reasoning dumps, token receipts, or compaction alerts.
 * - Ephemeral soft status shimmer (`正在思考…`, `正在查阅资料…`) only while active.
 * - Live Boro 3D mascot stage/corner orb reacting automatically (`think` / `listen` / `happy` / `smile`).
 * - Global type-anywhere composer, auto-expanding input, hover Reply & Copy actions, `⌘F` find bar,
 *   natural mid-turn follow-up, and preserved Custom Model selector chip.
 */
import React, { useEffect, useMemo, useRef, useState } from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import {
  BoroCompanion3D,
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
import {
  buildPromptWithReplyQuote,
  composerContentHeight,
  shouldCapturePrintableKeyForComposer,
  type ReplyTarget,
} from '../chat-composer-input/index.js';
import {
  AgentAvatar,
  Icon,
  IconButton,
  MarkdownContent,
  TeamBotTeammateIntro,
} from '../components/index.js';
import {
  findMatchingTranscriptIds,
  resolveAssistantActivityLabel,
} from '../transcript-row-actions/index.js';

export const TranscriptStage: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);
  const [replyTarget, setReplyTarget] = useState<ReplyTarget | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [overrideMood, setOverrideMood] = useState<MascotMoodId | null>(null);
  const [justCompleted, setJustCompleted] = useState(false);
  const [showCornerMascot, setShowCornerMascot] = useState(true);

  // `⌘F` inline transcript search state
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findMatchIdx, setFindMatchIdx] = useState(0);

  // `@` mention autocomplete state inside Group Rooms
  const [mentionMatch, setMentionMatch] = useState<{
    startIndex: number;
    endIndex: number;
    query: string;
  } | null>(null);
  const [mentionCursor, setMentionCursor] = useState(0);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const rowRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const prevTurnActiveRef = useRef(false);

  const activeAgent =
    state.agents.find((a) => a.id === state.selectedAgentId) ??
    resolvePrimaryBoroAgent(state.agents);
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const isTeamBot = activeAgent?.kind === 'team_bot';
  const canTuneActiveBot = canManageTeamBot(activeAgent, currentPrincipal);

  const isGroupRoom = activeAgent?.kind === 'group';
  const groupMembers = useMemo<AgentProfile[]>(() => {
    if (!isGroupRoom || !activeAgent) return [];
    return (activeAgent.member_agent_ids ?? [])
      .map((id) => state.agents.find((a) => a.id === id))
      .filter((a): a is AgentProfile => Boolean(a));
  }, [isGroupRoom, activeAgent, state.agents]);
  const primaryLead = useMemo<AgentProfile | null>(() => {
    if (!isGroupRoom || !activeAgent) return null;
    return (
      groupMembers.find((m) => m.id === activeAgent.primary_agent_id) ??
      groupMembers[0] ??
      null
    );
  }, [isGroupRoom, activeAgent, groupMembers]);

  const mentionSuggestions = useMemo(() => {
    if (!isGroupRoom || !mentionMatch) return [];
    const q = mentionMatch.query.toLowerCase();
    return groupMembers.filter(
      (m) => m.handle.toLowerCase().includes(q) || m.name.toLowerCase().includes(q),
    );
  }, [isGroupRoom, mentionMatch, groupMembers]);

  const isRunning = Boolean(transcript?.turnActive);
  const lastItem = transcript?.items.at(-1);
  const hasStreamingText = Boolean(
    isRunning && lastItem?.kind === 'assistant-turn' && lastItem.text.trim().length > 0,
  );

  // Trigger brief 'happy' celebration expression when Boro finishes replying
  useEffect(() => {
    const wasRunning = prevTurnActiveRef.current;
    prevTurnActiveRef.current = isRunning;
    if (wasRunning && !isRunning) {
      setJustCompleted(true);
      const timer = window.setTimeout(() => setJustCompleted(false), 2600);
      return () => window.clearTimeout(timer);
    }
    return undefined;
  }, [isRunning]);

  const boroMood = resolveBoroMoodFromActivity({
    turnActive: isRunning,
    hasStreamingText,
    justCompleted,
    overrideMood,
  });

  // Scroll transcript to bottom on new messages / deltas
  useEffect(() => {
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [transcript?.items.length, transcript?.maxSeq]);

  // Auto-resize composer textarea smoothly
  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = 'auto';
    ta.style.height = `${composerContentHeight({ textScrollHeightPx: ta.scrollHeight })}px`;
  }, [draft]);

  // Global `⌘F` find shortcut & Grok Bot type-anywhere composer capture
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        setFindOpen(true);
        window.setTimeout(() => findInputRef.current?.focus(), 0);
        return;
      }
      if (event.key === 'Escape' && findOpen) {
        setFindOpen(false);
        setFindQuery('');
        return;
      }

      const activeEl = document.activeElement as HTMLElement | null;
      if (
        shouldCapturePrintableKeyForComposer({
          key: event.key,
          metaKey: event.metaKey,
          ctrlKey: event.ctrlKey,
          altKey: event.altKey,
          defaultPrevented: event.defaultPrevented,
          isComposing: event.isComposing,
          activeTagName: activeEl?.tagName,
          isContentEditable: activeEl?.isContentEditable,
          modalOpen: state.modal !== null,
        })
      ) {
        const ta = textareaRef.current;
        if (ta && !ta.disabled) {
          ta.focus();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [findOpen, state.modal]);

  const visibleItems = useMemo(() => {
    const raw = transcript?.items ?? [];
    return raw.filter((item) => item.kind !== 'compacted' && item.kind !== 'steer');
  }, [transcript?.items]);

  const matchingIds = useMemo(
    () => (findOpen ? findMatchingTranscriptIds(visibleItems, findQuery) : []),
    [findOpen, findQuery, visibleItems],
  );
  const highlightedId =
    matchingIds.length > 0 ? matchingIds[findMatchIdx % matchingIds.length] : null;

  useEffect(() => {
    setFindMatchIdx(0);
  }, [findQuery]);

  const scrollToRow = (id: string) => {
    const el = rowRefs.current.get(id);
    el?.scrollIntoView({ behavior: 'smooth', block: 'center' });
  };

  useEffect(() => {
    if (highlightedId) {
      scrollToRow(highlightedId);
    }
  }, [highlightedId]);

  const updateMentionDetector = (value: string, cursorPos: number | null) => {
    if (!isGroupRoom || cursorPos == null) {
      setMentionMatch(null);
      return;
    }
    const before = value.slice(0, cursorPos);
    const m = /(?:^|\s)@([a-zA-Z0-9_-]*)$/.exec(before);
    if (!m) {
      setMentionMatch(null);
      return;
    }
    const atIndex = cursorPos - m[1].length - 1;
    setMentionMatch({ startIndex: atIndex, endIndex: cursorPos, query: m[1] });
    setMentionCursor(0);
  };

  const applyMentionSuggestion = (member: AgentProfile) => {
    if (!mentionMatch) return;
    const prefix = draft.slice(0, mentionMatch.startIndex);
    const suffix = draft.slice(mentionMatch.endIndex);
    const inserted = `@${member.handle} `;
    const nextDraft = `${prefix}${inserted}${suffix}`;
    setDraft(nextDraft);
    setMentionMatch(null);
    window.requestAnimationFrame(() => {
      const el = textareaRef.current;
      if (el) {
        const pos = prefix.length + inserted.length;
        el.focus();
        el.setSelectionRange(pos, pos);
      }
    });
  };

  const handleSend = async (promptText?: string) => {
    const raw = (promptText ?? draft).trim();
    if (!raw || busy) return;
    const packaged = promptText ? raw : buildPromptWithReplyQuote(raw, replyTarget);
    const mentionedAgentIds: string[] = [];
    if (isGroupRoom) {
      for (const m of groupMembers) {
        const tokenRe = new RegExp(`(?:^|\\s)@${m.handle}(?:\\b|\\s|$)`, 'i');
        if (tokenRe.test(packaged) && !mentionedAgentIds.includes(m.id)) {
          mentionedAgentIds.push(m.id);
        }
      }
    }
    setBusy(true);
    try {
      if (!promptText) {
        setDraft('');
        setReplyTarget(null);
        setMentionMatch(null);
      }
      await runtime.sendOrCreateAndSend(packaged, {
        mentionedAgentIds: mentionedAgentIds.length > 0 ? mentionedAgentIds : undefined,
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCopy = (id: string, text: string) => {
    if (!text) return;
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1500);
  };

  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? 'Configure Model';
  const isEmptyChat = visibleItems.length === 0;
  const isRoutineView = Boolean(activeSession?.title.startsWith('[Routine]'));
  const mountStageLive3D = !sidebar.infoPaneOpen;

  const agentMemoryCount = state.memories.filter(
    (m) => !activeAgent || !m.agent_id || m.agent_id === activeAgent.id,
  ).length;
  const agentRoutineCount = state.routines.filter(
    (r) => !activeAgent || !r.agent_id || r.agent_id === activeAgent.id,
  ).length;
  const agentSkillCount = activeAgent ? activeAgent.skill_names.length : state.skills.length;

  return (
    <main className="sand-chat-frame">
      <header className="sand-chat-header">
        {activeAgent ? (
          isGroupRoom ? (
            <button
              type="button"
              className="sand-title-island"
              title="管理群聊成员与共享工作区"
              onClick={() => {
                if (!sidebar.infoPaneOpen) runtime.toggleInfoPane();
              }}
            >
              <span className="sand-group-header-icon">
                <Icon name="users" size="sm" />
              </span>
              <span className="sand-title-text">
                <span className="sand-title-name">{activeAgent.name}</span>
                <span className="sand-title-sub">
                  {groupMembers.length} 位 Bot 成员 · 主控 Lead: @
                  {primaryLead?.handle ?? 'boro'}
                </span>
              </span>
            </button>
          ) : isTeamBot ? (
            <button
              type="button"
              className="sand-title-island"
              title={canTuneActiveBot ? '微调 Team Bot 参数与 Skill' : '查看 Team Bot 档案与运行状态'}
              onClick={() =>
                canTuneActiveBot
                  ? runtime.openModal({
                      kind: 'bot-config',
                      agentId: activeAgent.id,
                      initialTab: 'overview',
                    })
                  : runtime.toggleInfoPane()
              }
            >
              <span
                className="sand-speaker-dot"
                style={{ background: activeAgent.avatar_color || '#6366f1' }}
              >
                {activeAgent.name.slice(0, 1).toUpperCase()}
              </span>
              <span className="sand-title-text">
                <span className="sand-title-name">{activeAgent.name}</span>
                <span className="sand-title-sub">
                  @{activeAgent.handle} · 团队数字员工
                  {canTuneActiveBot ? ' · 可调优' : ' · 只读使用'}
                </span>
              </span>
            </button>
          ) : (
            <button
              type="button"
              className="sand-title-island"
              title="查看或设置 Boro 助手"
              onClick={() =>
                runtime.openModal({
                  kind: 'bot-config',
                  agentId: activeAgent.id,
                  initialTab: 'overview',
                })
              }
            >
              <AgentAvatar
                size="sm"
                name={activeAgent.name}
                theme={state.theme}
                mood={boroMood}
                isWorking={isRunning}
              />
              <span className="sand-title-text">
                <span className="sand-title-name">{activeAgent.name}</span>
                <span className="sand-title-sub">
                  {isRoutineView && activeSession
                    ? activeSession.title.replace(/^\[Routine\]\s*/i, '')
                    : isRunning
                      ? '正在回复…'
                      : '在线 · 私人助手'}
                </span>
              </span>
            </button>
          )
        ) : (
          <span className="sand-title-name" style={{ paddingLeft: '8px' }}>
            Boro · 波拉桑
          </span>
        )}

        <div className="sand-toolbar-actions">
          {isRoutineView && (
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              onClick={() => void runtime.openPrimaryChat()}
            >
              返回连续对话
            </button>
          )}

          {!isEmptyChat && !sidebar.infoPaneOpen && (
            <IconButton
              icon={showCornerMascot ? 'eye' : 'eye-slash'}
              label={showCornerMascot ? '隐藏桌面悬浮 3D 形象' : '显示桌面悬浮 3D 形象'}
              onClick={() => setShowCornerMascot((v) => !v)}
            />
          )}

          <IconButton
            icon="magnifying-glass"
            label="在对话中查找 (⌘F)"
            onClick={() => {
              setFindOpen((prev) => !prev);
              if (!findOpen) {
                window.setTimeout(() => findInputRef.current?.focus(), 0);
              } else {
                setFindQuery('');
              }
            }}
          />

          <IconButton
            icon="sidebar-right"
            label={sidebar.infoPaneOpen ? '收起助手详情' : '打开助手详情'}
            onClick={() => runtime.toggleInfoPane()}
          />
        </div>
      </header>

      {findOpen && (
        <div className="sand-find-bar">
          <Icon name="magnifying-glass" size="xs" />
          <input
            ref={findInputRef}
            placeholder="搜索历史对话内容…"
            value={findQuery}
            onChange={(e) => setFindQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && matchingIds.length > 0) {
                e.preventDefault();
                setFindMatchIdx((i) => eventStep(i, e.shiftKey ? -1 : 1, matchingIds.length));
              }
            }}
          />
          {findQuery && (
            <span className="sand-find-count">
              {matchingIds.length === 0
                ? '0 处匹配'
                : `${(findMatchIdx % matchingIds.length) + 1} / ${matchingIds.length}`}
            </span>
          )}
          <IconButton
            icon="close"
            label="关闭搜索"
            size="sm"
            onClick={() => {
              setFindOpen(false);
              setFindQuery('');
            }}
          />
        </div>
      )}

      {state.errorBanner && (
        <div className="sand-error-strip">
          <span>{state.errorBanner}</span>
          <IconButton
            icon="close"
            label="关闭提示"
            size="sm"
            onClick={() => runtime.setError(null)}
          />
        </div>
      )}

      {/* Floating interactive 3D Boro companion badge when chatting (personal mode only) */}
      {!isEmptyChat && !isGroupRoom && !isTeamBot && mountStageLive3D && showCornerMascot && (
        <div className="sand-boro-floating-orb" title="Boro · 3D 实时伴侣形象">
          <BoroCompanion3D size={86} mood={boroMood} theme={state.theme} />
        </div>
      )}

      <div className="sand-transcript-scroll" ref={scrollRef}>
        <div className="sand-transcript-column">
          {isEmptyChat ? (
            activeAgent ? (
              isTeamBot ? (
                <div className="sand-group-welcome">
                  <div
                    className="sand-group-welcome-badge"
                    style={{
                      background: activeAgent.avatar_color || '#6366f1',
                      color: '#ffffff',
                      fontWeight: 700,
                      fontSize: '18px',
                    }}
                  >
                    {activeAgent.name.slice(0, 1).toUpperCase()}
                  </div>
                  <h2 className="sand-teammate-title">{activeAgent.name}</h2>
                  <p className="sand-teammate-desc">
                    {activeAgent.description || `团队数字员工 @${activeAgent.handle}`}
                  </p>
                  <div className="sand-group-roster-strip">
                    <span className="sand-group-member-chip">
                      <span>@{activeAgent.handle}</span>
                      <small>{activeAgent.default_mode.toUpperCase()}</small>
                    </span>
                    {activeAgent.skill_names.map((sk) => (
                      <span key={sk} className="sand-group-member-chip">
                        <span>Skill: {sk}</span>
                      </span>
                    ))}
                    {canTuneActiveBot && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() =>
                          runtime.openModal({
                            kind: 'bot-config',
                            agentId: activeAgent.id,
                            initialTab: 'overview',
                          })
                        }
                      >
                        参数微调 &amp; Skill 配置
                      </button>
                    )}
                  </div>
                  {activeAgent.suggested_prompts.length > 0 && (
                    <div className="sand-group-starters">
                      {activeAgent.suggested_prompts.map((starter) => (
                        <button
                          key={starter}
                          type="button"
                          className="sand-starter-pill"
                          onClick={() => void handleSend(starter)}
                        >
                          {starter}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              ) : isGroupRoom ? (
                <div className="sand-group-welcome">
                  <div className="sand-group-welcome-badge">
                    <Icon name="users" size="lg" />
                  </div>
                  <h2 className="sand-teammate-title">{activeAgent.name}</h2>
                  <p className="sand-teammate-desc">
                    {activeAgent.description ||
                      `共 ${groupMembers.length} 位成员协作。不加 @ 时默认由主控 Lead @${primaryLead?.handle ?? 'boro'} 接话统筹并按需委派专家。`}
                  </p>
                  <div className="sand-group-roster-strip">
                    {groupMembers.map((m) => (
                      <span
                        key={m.id}
                        className="sand-group-member-chip"
                        data-lead={m.id === primaryLead?.id ? 'true' : 'false'}
                      >
                        <span>{m.name}</span>
                        <small>@{m.handle}</small>
                        {m.id === primaryLead?.id && (
                          <span className="sand-lead-pill">Lead</span>
                        )}
                      </span>
                    ))}
                  </div>
                  <div className="sand-group-starters">
                    {[
                      '请各位成员同步当前工作区状态并明确协作分工',
                      `@${primaryLead?.handle ?? 'boro'} 请牵头评估本仓库近期的安全性与潜在漏洞`,
                    ].map((starter) => (
                      <button
                        key={starter}
                        type="button"
                        className="sand-starter-pill"
                        onClick={() => void handleSend(starter)}
                      >
                        {starter}
                      </button>
                    ))}
                  </div>
                </div>
              ) : (
                <TeamBotTeammateIntro
                  agent={activeAgent}
                  theme={state.theme}
                  mood={boroMood}
                  mountLive3D={mountStageLive3D}
                  onSelectMood={setOverrideMood}
                  skillCount={agentSkillCount}
                  memoryCount={agentMemoryCount}
                  routineCount={agentRoutineCount}
                  onConfigureTab={(tab) =>
                    runtime.openModal({
                      kind: 'bot-config',
                      agentId: activeAgent.id,
                      initialTab: tab,
                    })
                  }
                  onPickPrompt={(prompt) => void handleSend(prompt)}
                />
              )
            ) : (
              <div className="sand-teammate-intro">
                <h2 className="sand-teammate-title">Boro · 波拉桑</h2>
                <p className="sand-teammate-desc">正在连接助手服务…</p>
              </div>
            )
          ) : (
            visibleItems.map((item) => {
              const isHighlighted = highlightedId === item.id;
              switch (item.kind) {
                case 'user':
                  return (
                    <div
                      key={item.id}
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                      className="sand-user-row sand-message-row"
                      data-highlighted={isHighlighted}
                    >
                      <div className="sand-row-hover-actions" data-align="right">
                        <IconButton
                          icon="reply"
                          label="引用回复"
                          size="sm"
                          onClick={() => {
                            setReplyTarget({ id: item.id, author: 'user', quote: item.prompt });
                            textareaRef.current?.focus();
                          }}
                        />
                        <IconButton
                          icon={copiedId === item.id ? 'check' : 'copy'}
                          label="复制"
                          size="sm"
                          onClick={() => handleCopy(item.id, item.prompt)}
                        />
                      </div>
                      <div className="sand-user-bubble">{item.prompt}</div>
                    </div>
                  );

                case 'assistant-turn': {
                  const liveStatus = resolveAssistantActivityLabel(item);
                  const agentSpeaker =
                    item.speaker?.kind === 'agent' ? item.speaker : null;
                  const speakerAgent = agentSpeaker
                    ? state.agents.find((a) => a.id === agentSpeaker.agent_id)
                    : activeAgent;
                  const speakerName = agentSpeaker
                    ? (speakerAgent?.name ?? agentSpeaker.name)
                    : (activeAgent?.name ?? 'Boro');
                  const speakerHandle = agentSpeaker
                    ? agentSpeaker.handle
                    : speakerAgent?.handle;
                  const isBoroSpeaker =
                    !speakerAgent ||
                    speakerAgent.kind === 'personal' ||
                    speakerAgent.handle === 'boro';
                  const isLeadSpeaker = Boolean(
                    isGroupRoom &&
                      primaryLead &&
                      agentSpeaker &&
                      agentSpeaker.agent_id === primaryLead.id,
                  );
                  const isSpecialistSpeaker = Boolean(
                    isGroupRoom && agentSpeaker && !isLeadSpeaker,
                  );

                  return (
                    <div
                      key={item.id}
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                      className="sand-assistant-row sand-message-row"
                      data-highlighted={isHighlighted}
                    >
                      <div className="sand-sender-header">
                        {isBoroSpeaker ? (
                          <AgentAvatar
                            size="xs"
                            name={speakerName}
                            theme={state.theme}
                            mood={
                              item.status === 'running'
                                ? item.text.trim().length > 0
                                  ? 'listen'
                                  : 'think'
                                : 'smile'
                            }
                            isWorking={item.status === 'running'}
                          />
                        ) : (
                          <span
                            className="sand-speaker-dot"
                            style={{ background: speakerAgent?.avatar_color || '#6366f1' }}
                          >
                            {speakerName.slice(0, 1).toUpperCase()}
                          </span>
                        )}
                        <span className="sand-sender-name">{speakerName}</span>
                        {isGroupRoom && speakerHandle && (
                          <span className="sand-sender-handle">@{speakerHandle}</span>
                        )}
                        {isLeadSpeaker && <span className="sand-lead-pill">Lead</span>}
                        {isSpecialistSpeaker && (
                          <span className="sand-collab-pill">协作委派</span>
                        )}
                        {item.status !== 'running' && item.text.trim().length > 0 && (
                          <div className="sand-row-hover-actions" data-align="left">
                            <IconButton
                              icon="reply"
                              label="引用回复"
                              size="sm"
                              onClick={() => {
                                setReplyTarget({
                                  id: item.id,
                                  author: isBoroSpeaker ? 'boro' : 'user',
                                  quote: item.text,
                                });
                                textareaRef.current?.focus();
                              }}
                            />
                            <IconButton
                              icon={copiedId === item.id ? 'check' : 'copy'}
                              label="复制回复"
                              size="sm"
                              onClick={() => handleCopy(item.id, item.text)}
                            />
                          </div>
                        )}
                      </div>

                      {liveStatus && (
                        <div className="sand-ephemeral-status" aria-live="polite">
                          <span className="sand-ephemeral-dot" />
                          <span>{liveStatus}</span>
                        </div>
                      )}

                      {item.text && <MarkdownContent content={item.text} />}
                      {item.error && <div className="sand-error-strip">{item.error}</div>}
                    </div>
                  );
                }

                case 'approval': {
                  const ap = item.approval;
                  const standingDisabled =
                    ap.standingGrantDisabledReason === 'group-chat' || isGroupRoom;
                  return (
                    <div key={item.id} className="sand-approval-card">
                      <div
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          justifyContent: 'space-between',
                          gap: '8px',
                          flexWrap: 'wrap',
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                          <Icon name="shield" size="sm" />
                          <strong style={{ fontSize: '13px' }}>
                            需要你的确认 · {ap.title}
                          </strong>
                        </div>
                        {ap.speaker?.kind === 'agent' && (
                          <span className="sand-sender-handle">
                            发起方：@{ap.speaker.handle}
                          </span>
                        )}
                      </div>
                      {standingDisabled && (
                        <div className="sand-standing-lock-badge">
                          群聊安全策略：禁止持久化会话授权，仅限单次人工审批
                        </div>
                      )}
                      {ap.detail && (
                        <div style={{ fontSize: '13px', color: 'var(--sand-text-secondary)' }}>
                          {ap.detail}
                        </div>
                      )}
                      {ap.resolvedDecision ? (
                        <span style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
                          已处理：{ap.resolvedDecision.kind === 'deny' ? '已拒绝' : '已允许'}
                        </span>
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
                                { kind: 'approve_once' },
                              )
                            }
                          >
                            允许本次
                          </button>
                          {!standingDisabled && (
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              onClick={() =>
                                activeSession &&
                                void runtime.resolveApproval(
                                  activeSession.session_id,
                                  ap.approvalId,
                                  { kind: 'allow_for_session' },
                                )
                              }
                            >
                              本对话始终允许
                            </button>
                          )}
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
                                { kind: 'deny', reason: 'User declined' },
                              )
                            }
                          >
                            暂不允许
                          </button>
                        </div>
                      )}
                    </div>
                  );
                }

                case 'error':
                  return (
                    <div key={item.id} className="sand-error-strip">
                      {item.message}
                    </div>
                  );

                default:
                  return null;
              }
            })
          )}
        </div>
      </div>

      <div className="sand-composer-dock">
        <div className="sand-composer-inner">
          {isGroupRoom && (transcript?.groupActiveMembers.length ?? 0) > 0 && (
            <div className="sand-group-activity-bar" aria-live="polite">
              <span className="sand-ephemeral-dot" />
              <div className="sand-group-activity-list">
                {transcript?.groupActiveMembers.map((act) => (
                  <span key={act.agent_id} className="sand-group-activity-chip">
                    @{act.handle} · {act.detail || act.status}
                  </span>
                ))}
              </div>
            </div>
          )}

          <div className="sand-prompt-shell" style={{ position: 'relative' }}>
            {isGroupRoom && mentionSuggestions.length > 0 && (
              <div className="sand-mention-popover" role="listbox" aria-label="指派群成员">
                {mentionSuggestions.map((member, idx) => (
                  <button
                    key={member.id}
                    type="button"
                    role="option"
                    aria-selected={idx === mentionCursor % mentionSuggestions.length}
                    className="sand-mention-option"
                    data-active={idx === mentionCursor % mentionSuggestions.length}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      applyMentionSuggestion(member);
                    }}
                  >
                    <span
                      className="sand-speaker-dot"
                      style={{ background: member.avatar_color || '#6366f1' }}
                    >
                      {member.name.slice(0, 1).toUpperCase()}
                    </span>
                    <span className="sand-mention-option-meta">
                      <strong>{member.name}</strong>
                      <small>@{member.handle}</small>
                    </span>
                    {member.id === primaryLead?.id && (
                      <span className="sand-lead-pill">Lead</span>
                    )}
                  </button>
                ))}
              </div>
            )}

            {replyTarget && (
              <div className="sand-reply-preview">
                <button
                  type="button"
                  className="sand-reply-preview-jump"
                  onClick={() => scrollToRow(replyTarget.id)}
                >
                  <Icon name="reply" size="xs" />
                  <span>
                    回复 {replyTarget.author === 'boro' ? 'Boro' : '自己'}：
                    {replyTarget.quote.replace(/\s+/g, ' ').slice(0, 72)}
                  </span>
                </button>
                <IconButton
                  icon="close"
                  label="取消引用"
                  size="sm"
                  onClick={() => setReplyTarget(null)}
                />
              </div>
            )}

            <textarea
              ref={textareaRef}
              rows={1}
              className="sand-prompt-textarea"
              placeholder={
                isGroupRoom
                  ? `在群聊中发言（输入 @ 指定专家，默认由 @${primaryLead?.handle ?? 'boro'} 统筹）…`
                  : isRunning
                    ? '补充一句或调整方向，随时告诉 Boro…'
                    : '像聊天一样告诉 Boro 你想做什么…'
              }
              value={draft}
              disabled={!activeAgent || busy}
              onChange={(e) => {
                setDraft(e.target.value);
                updateMentionDetector(e.target.value, e.target.selectionStart);
              }}
              onClick={(e) =>
                updateMentionDetector(e.currentTarget.value, e.currentTarget.selectionStart)
              }
              onKeyDown={(e) => {
                if (isGroupRoom && mentionSuggestions.length > 0) {
                  if (e.key === 'ArrowDown') {
                    e.preventDefault();
                    setMentionCursor((c) => (c + 1) % mentionSuggestions.length);
                    return;
                  }
                  if (e.key === 'ArrowUp') {
                    e.preventDefault();
                    setMentionCursor(
                      (c) => (c - 1 + mentionSuggestions.length) % mentionSuggestions.length,
                    );
                    return;
                  }
                  if (e.key === 'Enter' || e.key === 'Tab') {
                    e.preventDefault();
                    const picked =
                      mentionSuggestions[mentionCursor % mentionSuggestions.length];
                    if (picked) applyMentionSuggestion(picked);
                    return;
                  }
                  if (e.key === 'Escape') {
                    e.preventDefault();
                    setMentionMatch(null);
                    return;
                  }
                }
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault();
                  void handleSend();
                }
              }}
            />

            <div className="sand-composer-footer">
              <div className="sand-composer-chips">
                {isSysAdmin ? (
                  <button
                    type="button"
                    className="sand-composer-chip"
                    title="自定义或切换大模型接口"
                    onClick={() => runtime.openModal({ kind: 'settings', section: 'models' })}
                  >
                    <Icon name="sparkles" size="xs" />
                    <span className="sand-composer-chip-text">{activeModelLabel}</span>
                  </button>
                ) : (
                  <span
                    className="sand-composer-chip"
                    style={{ cursor: 'default', opacity: 0.78 }}
                    title="模型端口由系统管理员统一配置"
                  >
                    <Icon name="sparkles" size="xs" />
                    <span className="sand-composer-chip-text">{activeModelLabel}</span>
                  </span>
                )}

                {!isGroupRoom && activeAgent && (
                  <button
                    type="button"
                    className="sand-composer-chip"
                    title="管理定时任务、长期记忆与技能"
                    onClick={() =>
                      runtime.openModal({
                        kind: 'bot-config',
                        agentId: activeAgent.id,
                        initialTab: 'automations',
                      })
                    }
                  >
                    <Icon name="clock" size="xs" />
                    <span className="sand-composer-chip-text">
                      {agentRoutineCount > 0 ? `${agentRoutineCount} 个定时任务` : '定时任务'}
                    </span>
                  </button>
                )}

                {isGroupRoom && (
                  <span className="sand-group-footer-hint">
                    默认将由主控 @{primaryLead?.handle ?? 'boro'} 接话统筹 · 输入 @ 可直接指派专家
                  </span>
                )}
              </div>

              {isRunning && !draft.trim() ? (
                <button
                  type="button"
                  className="sand-send-cta"
                  aria-label="停止生成"
                  title="暂停 Boro 当前处理"
                  onClick={() => void runtime.interruptActiveRun()}
                >
                  <Icon name="stop" size="sm" />
                </button>
              ) : (
                <button
                  type="button"
                  className="sand-send-cta"
                  aria-label={isRunning ? '发送补充说明' : '发送消息'}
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

function eventStep(current: number, delta: number, length: number): number {
  if (length <= 0) return 0;
  return (current + delta + length) % length;
}
