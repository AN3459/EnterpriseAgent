/**
 * Authentic Grok Bot Chat & Group Chat Stage (`sand-chat-main`),
 * modeled faithfully on `grok-bot-client-source`:
 * - Whole-stage file drag & drop overlay (`sand-chat-drop-overlay`)
 * - Clean `sand-chat-header` with `<GroupAvatar />` / Bot avatar, Find (`⌘F`), Info Pane toggle
 * - Time separators (`sand-transcript-time-separator`), `sand-author-run` assistant speaker gutters
 * - User & Assistant file attachments (`MessageAttachmentGrid`) + Lightbox / FileStage viewers
 * - Live activity feedback while assistants respond or use tools
 * - Floating Scroll-to-Bottom CTA (`sand-scroll-bottom-btn`)
 * - Unified Grok Bot `<ChatComposer />` with `+` picker, paste capture, staged tray, `@mention` popover
 */
import { DesktopHistory } from '../components/desktop-controls.js';
import { formatRoutineFinishedBody, formatTeamBotDuplicateReply } from '../../shared/i18n/notification-copy.js';
import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { MemoryReceipts, memoryOnlyFailure } from '../components/memory-receipts.js';
import { localizeApproval } from '../transcript-store/index.js';
import type {
  AgentProfile,
  AttachmentPreviewPayload,
  AttachmentRef,
  PickedAttachmentPayload,
  StagedAttachment,
} from '../../shared/ea-types.js';
import { resolveBoroMoodFromActivity } from '../boro-3d/index.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAgentWork,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../bot-config-navigation/index.js';
import {
  admitPickedAttachments,
  readBrowserFilesAsPayloads,
} from '../chat-composer-draft-flow/attachments.js';
import {
  buildPromptWithReplyQuote,
  shouldCapturePrintableKeyForComposer,
  type ReplyTarget,
} from '../chat-composer-input/index.js';
import {
  AgentAvatar,
  ChatComposer,
  FileStageModal,
  GroupAvatar,
  Icon,
  IconButton,
  MarkdownContent,
  MediaLightboxModal,
  MessageAttachmentGrid,
  RepoPeerActivityBanner,
  TeamBotTeammateIntro,
  UserQuestionCard,
} from '../components/index.js';
import {
  findMatchingTranscriptIds,
  resolveAssistantActivityLabel,
} from '../transcript-row-actions/index.js';
import { getVisibleTranscriptItems } from '../transcript-store/index.js';
import {
  humanAvatarColor,
  humanAuthorOf,
  humanIdentityBadge,
  humanInitials,
  isSelfHumanMessage,
} from '../chat-stage-identity/index.js';
import { useI18n } from '../i18n/index.js';
import { TeamBotLiveQueueBanner } from '../components/team-bot-live-queue.js';
import { TeamBotActivityText } from '../components/team-bot-activity-text.js';
import type { Locale } from '../i18n/index.js';
import { translate } from '../../shared/i18n/index.js';

const BOTTOM_THRESHOLD = 24;

function formatTimeSeparator(tsMs: number, locale: Locale): string {
  const d = new Date(tsMs);
  const now = new Date();
  const hhmm = new Intl.DateTimeFormat(locale, {
    hour: '2-digit',
    minute: '2-digit',
  }).format(d);
  if (
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate()
  ) {
    return translate(locale, 'time.today', { time: hhmm });
  }
  const day = new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric' }).format(d);
  return `${day} ${hhmm}`;
}

export const TranscriptStage: React.FC = () => {
  const runtime = useAppRuntime();
  const loadAttachmentPreview = useCallback((sid: string, aid: string) => runtime.getAttachmentPreview(sid, aid), [runtime]);
  const loadOfficePreview = useCallback((sid: string, aid: string) => runtime.getOfficePreview(sid, aid), [runtime]);
  const loadSlideImage = useCallback((sid: string, aid: string, page: number) => runtime.getOfficeSlideImage(sid, aid, page), [runtime]);
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);
  const { t, locale } = useI18n();

  const [draft, setDraft] = useState('');
  const [stagedAttachments, setStagedAttachments] = useState<StagedAttachment[]>([]);
  const [attachmentNotice, setAttachmentNotice] = useState<string | null>(null);
  const [replyTarget, setReplyTarget] = useState<ReplyTarget | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [justCompleted, setJustCompleted] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [dismissedPeerSig, setDismissedPeerSig] = useState<string | null>(null);
  const [showScrollBottom, setShowScrollBottom] = useState(false);
  const [resolvingApprovalIds, setResolvingApprovalIds] = useState<Set<string>>(() => new Set());
  const [resolvingQuestionIds, setResolvingQuestionIds] = useState<Set<string>>(() => new Set());

  // Attachment preview modals (Media Lightbox & FileStage)
  const [lightboxTarget, setLightboxTarget] = useState<{
    sessionId: string;
    activeId: string;
    initialPreview: AttachmentPreviewPayload | null;
  } | null>(null);
  const [fileStageTarget, setFileStageTarget] = useState<{
    sessionId: string;
    attachment: AttachmentRef;
  } | null>(null);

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
  const scrollContentRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const rowRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const prevTurnActiveRef = useRef(false);
  const dragDepthRef = useRef(0);
  const isPinnedBottomRef = useRef(true);
  const scrollDimensionsRef = useRef({ height: 0, viewport: 0 });

  const activeAgent =
    state.agents.find((a) => a.id === state.selectedAgentId) ??
    resolvePrimaryBoroAgent(state.agents);
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const currentPrincipal = state.authSession?.principal ?? null;
  const activeProactiveReply =
    state.replyToProactiveMessage &&
    (!state.replyToProactiveMessage.sessionId ||
      state.replyToProactiveMessage.sessionId === activeSession?.session_id)
      ? state.replyToProactiveMessage
      : null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const isTeamBot = activeAgent?.kind === 'team_bot';
  const teamBotQueue = useAgentWork(isTeamBot ? activeAgent.id : undefined)?.queue;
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
      groupMembers.find((m) => m.id === activeAgent.primary_agent_id) ?? groupMembers[0] ?? null
    );
  }, [isGroupRoom, activeAgent, groupMembers]);

  const mentionSuggestions = useMemo(() => {
    if (!isGroupRoom || !mentionMatch) return [];
    const q = mentionMatch.query.toLowerCase();
    return groupMembers.filter(
      (m) => m.handle.toLowerCase().includes(q) || m.name.toLowerCase().includes(q),
    );
  }, [isGroupRoom, mentionMatch, groupMembers]);

  const visiblePeers = useMemo(() => {
    const raw =
      transcript?.peerActivity?.peers && transcript.peerActivity.peers.length > 0
        ? transcript.peerActivity.peers
        : state.activeRepoPeers;
    return raw.filter((p) => p.session_id !== activeSession?.session_id);
  }, [transcript?.peerActivity?.peers, state.activeRepoPeers, activeSession?.session_id]);

  const peerSignature = useMemo(
    () =>
      visiblePeers.map((p) => `${p.session_id}:${p.status}:${p.touched_files.length}`).join('|'),
    [visiblePeers],
  );

  useEffect(() => {
    setDismissedPeerSig(null);
  }, [state.selectedSessionId]);

  const isRunning = Boolean(transcript?.turnActive);
  const explainFailure = (reason: string) => {
    if (/tool_arguments_truncated/.test(reason)) return t('chat.toolTruncated');
    if (/output_truncated/.test(reason)) return t('chat.outputTruncated');
    if (/incomplete_stream|provider_stream_error/.test(reason)) return t('chat.streamLost');
    if (/empty_response/.test(reason)) return t('chat.emptyResponse');
    if (/no_progress/.test(reason)) return t('chat.noProgress');
    if (/budget_exceeded:\s*context|context_fixed_prefix_exceeded|input_chunk_limit/.test(reason)) return t('chat.windowLimit');
    if (/budget_exceeded:\s*steps?/.test(reason)) return t('chat.stepLimit');
    if (/budget_exceeded:\s*generation/.test(reason)) return t('chat.generationLimit');
    if (/budget_exceeded:\s*calls/.test(reason)) return t('chat.callLimit');
    if (/budget_exceeded:\s*deadline/.test(reason)) return t('chat.timeLimit');
    if (/budget_exceeded/.test(reason)) return t('chat.limitReached');
    if (/needs_review|tool_verification_failed/.test(reason)) return t('chat.checkResult');
    if (/memory_write_failed/.test(reason)) return t('chat.memoryNotSaved');
    if (/history_write_failed|checkpoint_failed|context_archive_failed|input_(claim|commit)_failed/.test(reason)) return t('chat.storageFailed');
    if (/truncated|invalid_generation|missing_tool_call|generation_blocked|conflicting_finish/.test(reason)) return t('chat.interruptedWork');
    return reason;
  };
  const since=transcript?.organizingSince;
  const [organizing,setOrganizing]=useState(false);
  useEffect(()=>{
    setOrganizing(false);
    if(since===undefined)return;
    const timer=setTimeout(()=>setOrganizing(true),Math.max(0,2000-(Date.now()-since)));
    return ()=>clearTimeout(timer);
  },[since]);
  const lastItem = transcript?.items.at(-1);
  const hasStreamingText = Boolean(
    isRunning && lastItem?.kind === 'assistant-turn' && lastItem.text.trim().length > 0,
  );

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
    overrideMood: null,
  });

  const updateScrollPosition = useCallback(() => {
    const list = scrollRef.current;
    if (!list) return;
    scrollDimensionsRef.current = { height: list.scrollHeight, viewport: list.clientHeight };
    if (isPinnedBottomRef.current) list.scrollTop = list.scrollHeight;
    setShowScrollBottom(list.scrollHeight - list.clientHeight - list.scrollTop > BOTTOM_THRESHOLD);
  }, []);

  const scrollToLatest = useCallback(() => {
    isPinnedBottomRef.current = true;
    updateScrollPosition();
  }, [updateScrollPosition]);

  useLayoutEffect(scrollToLatest, [state.selectedSessionId, scrollToLatest]);
  useLayoutEffect(updateScrollPosition, [transcript?.maxSeq, updateScrollPosition]);

  useLayoutEffect(() => {
    const list = scrollRef.current;
    const contents = scrollContentRef.current;
    if (!list || !contents || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(updateScrollPosition);
    observer.observe(list);
    observer.observe(contents);
    return () => observer.disconnect();
  }, [updateScrollPosition]);

  useEffect(() => {
    setReplyTarget(null);
    setMentionMatch(null);
  }, [state.selectedSessionId]);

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
      if (activeEl?.closest('.sand-assistant-reasoning__content')) return;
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
          modalOpen: state.modal !== null || lightboxTarget !== null || fileStageTarget !== null,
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
  }, [findOpen, state.modal, lightboxTarget, fileStageTarget]);

  const visibleItems = useMemo(
    () => getVisibleTranscriptItems(transcript?.items ?? []),
    [transcript?.items],
  );
  const activeTurnId = transcript?.activeTurnId;
  const liveTurn =
    isRunning
      ? visibleItems.findLast(
          (item) =>
            item.kind === 'assistant-turn' &&
            item.status === 'running' &&
            item.turnId === activeTurnId &&
            !item.duplicateTask,
        )
      : undefined;
  const liveTeamBotTurn = isTeamBot ? liveTurn : undefined;
  const progressLabel = organizing ? t('chat.organizing')
    : transcript?.taskPhase === 'finishing' ? t('chat.nearLimit')
    : (transcript?.segment ?? 1) > 1 ? t('chat.continuing', { n: String(transcript?.segment) })
    : transcript?.taskPhase === 'continuing' ? t('chat.stillRunning')
    : null;
  const queueTask = teamBotQueue?.active;
  const activeQueueTask = queueTask?.session_id === state.selectedSessionId ? queueTask : undefined;
  const teamBotWaitingForApproval = Boolean(liveTeamBotTurn) && (
    activeQueueTask?.status === 'waiting_approval' ||
    visibleItems.some((item) => item.kind === 'approval' && item.approval.turnId === activeTurnId) ||
    visibleItems.some(
      (item) =>
        item.kind === 'user-question' &&
        item.questionRequest.turnId === activeTurnId &&
        item.questionRequest.resolvedResponse === null,
    )
  );
  let teamBotActivity: string | null = null;
  if (liveTeamBotTurn?.kind === 'assistant-turn') {
    const currentToolActivity = activeQueueTask?.current_step === 'thinking'
      ? null
      : resolveAssistantActivityLabel(liveTeamBotTurn, locale);
    teamBotActivity = teamBotWaitingForApproval
      ? t('teamBotQueue.waitingApproval')
      : currentToolActivity ?? t(liveTeamBotTurn.text.trim() ? 'activity.processing' : 'activity.thinking');
  }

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
    if (el) {
      isPinnedBottomRef.current = false;
      el.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }
  };

  useEffect(() => {
    if (highlightedId) {
      scrollToRow(highlightedId);
    }
  }, [highlightedId]);

  const sessionImages = useMemo<AttachmentRef[]>(() => {
    const sid = activeSession?.session_id;
    const fromSession = sid ? (state.sessionAttachments[sid] ?? []) : [];
    const fromTurns = visibleItems.flatMap((it) =>
      it.kind === 'user' ? (it.attachments ?? []) : it.kind === 'assistant-turn' ? (it.deliveredAttachments ?? []) : [],
    );
    const map = new Map<string, AttachmentRef>();
    for (const att of [...fromSession, ...fromTurns]) {
      if (att.kind === 'image') map.set(att.attachment_id, att);
    }
    return [...map.values()];
  }, [activeSession?.session_id, state.sessionAttachments, visibleItems]);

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

  const showNotice = (msg: string) => {
    setAttachmentNotice(msg);
    window.setTimeout(() => setAttachmentNotice(null), 4500);
  };

  const admitPayloads = (payloads: PickedAttachmentPayload[]) => {
    setStagedAttachments((prev) => {
      const { next, notice } = admitPickedAttachments(prev, payloads);
      if (notice) showNotice(notice);
      return next;
    });
  };

  const handlePickFiles = async () => {
    try {
      const picked = await runtime.mainRpc.pickAttachmentFiles();
      if (picked.length > 0) admitPayloads(picked);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleBrowserFiles = async (files: File[]) => {
    try {
      const payloads = await readBrowserFilesAsPayloads(
        files,
        (f) => window.grokDesktop?.getPathForFile(f) ?? '',
        (p) => runtime.mainRpc.readLocalFileForAttachment({ filePath: p }),
      );
      admitPayloads(payloads);
    } catch (err) {
      showNotice(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSend = (promptText?: string) => {
    const raw = (promptText ?? draft).trim();
    const filesToSend = promptText ? [] : stagedAttachments;
    if ((!raw && filesToSend.length === 0) || !activeAgent) return;

    const currentReplyTarget = promptText ? null : replyTarget;
    const packaged = promptText ? raw : buildPromptWithReplyQuote(raw, currentReplyTarget);
    const mentionedAgentIds: string[] = [];
    if (isGroupRoom && packaged) {
      for (const m of groupMembers) {
        const tokenRe = new RegExp(`(?:^|\\s)@${m.handle}(?:\\b|\\s|$)`, 'i');
        if (tokenRe.test(packaged) && !mentionedAgentIds.includes(m.id)) {
          mentionedAgentIds.push(m.id);
        }
      }
    }

    if (!promptText) {
      setDraft('');
      setStagedAttachments([]);
      setReplyTarget(null);
      setMentionMatch(null);
      textareaRef.current?.focus();
    }
    scrollToLatest();
    void runtime
      .sendOrCreateAndSend(packaged, {
        mentionedAgentIds: mentionedAgentIds.length > 0 ? mentionedAgentIds : undefined,
        stagedAttachments: filesToSend,
        replyToSeq: currentReplyTarget?.seq,
        inReplyToMessageId: promptText ? undefined : activeProactiveReply?.messageId,
      })
      .catch((err) => {
        runtime.setError(err instanceof Error ? err.message : String(err));
      });
  };

  const handleCopy = (id: string, text: string) => {
    if (!text) return;
    void navigator.clipboard?.writeText(text).catch(() => {});
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1500);
  };

  const openAttachmentViewer = (
    att: AttachmentRef,
    initialPreview: AttachmentPreviewPayload | null,
  ) => {
    const sid = activeSession?.session_id ?? att.session_id;
    if (!sid) return;
    if (att.kind === 'image') {
      setLightboxTarget({ sessionId: sid, activeId: att.attachment_id, initialPreview });
    } else {
      setFileStageTarget({ sessionId: sid, attachment: att });
    }
  };

  const handleDownloadAttachment = (att: AttachmentRef) => {
    const sid = activeSession?.session_id ?? att.session_id;
    if (!sid) return;
    void runtime.downloadAttachment(sid, att.attachment_id, att.filename).catch((err) => {
      runtime.setError(err instanceof Error ? err.message : String(err));
    });
  };

  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? t('chat.configureModel');
  const isEmptyChat = visibleItems.length === 0;
  const isRoutineView = Boolean(activeSession?.title.startsWith('[Routine]'));
  const mountStageLive3D = !sidebar.infoPaneOpen;

  return (
    <main
      className="sand-chat-frame sand-chat-main"
      data-drag-over={dragOver ? 'true' : 'false'}
      onDragEnter={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        e.stopPropagation();
        dragDepthRef.current += 1;
        setDragOver(true);
      }}
      onDragOver={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        e.stopPropagation();
        e.dataTransfer.dropEffect = 'copy';
      }}
      onDragLeave={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.stopPropagation();
        dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
        if (dragDepthRef.current === 0) setDragOver(false);
      }}
      onDrop={(e) => {
        if (!e.dataTransfer?.types?.includes('Files')) return;
        e.preventDefault();
        e.stopPropagation();
        dragDepthRef.current = 0;
        setDragOver(false);
        const files = Array.from(e.dataTransfer?.files ?? []);
        if (files.length > 0) void handleBrowserFiles(files);
      }}
    >
      {dragOver && (
        <div className="sand-chat-drop-overlay" aria-hidden="true">
          <div className="sand-chat-drop-overlay__badge">{t('chat.dropOverlay')}</div>
        </div>
      )}

      <header className="sand-chat-header">
        {activeAgent ? (
          isGroupRoom ? (
            <button
              type="button"
              className="sand-title-island sand-chat-header__identity"
              title={t('chat.groupInfoTitle')}
              onClick={() => {
                if (!sidebar.infoPaneOpen) runtime.toggleInfoPane();
              }}
            >
              <GroupAvatar members={groupMembers} theme={state.theme} size="sm" />
              <span className="sand-title-text">
                <span className="sand-title-name">{activeAgent.name}</span>
                <span className="sand-title-sub">
                  {t('chat.groupMembersLead', {
                    count: groupMembers.length,
                    handle: primaryLead?.handle ?? 'boro',
                  })}
                </span>
              </span>
            </button>
          ) : isTeamBot ? (
            <button
              type="button"
              className="sand-title-island sand-chat-header__identity"
              title={canTuneActiveBot ? t('chat.configureTeamBot') : t('chat.viewDetails')}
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
                  @{activeAgent.handle}
                  {canTuneActiveBot ? t('chat.configurable') : ''}
                </span>
              </span>
            </button>
          ) : (
            <button
              type="button"
              className="sand-title-island sand-chat-header__identity"
              title={t('chat.viewAssistantDetails')}
              onClick={() => runtime.toggleInfoPane()}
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
                      ? t('chat.typing')
                      : t('common.online')}
                </span>
              </span>
            </button>
          )
        ) : (
          <span className="sand-title-name" style={{ paddingLeft: '8px' }}>
            {t('app.boroName')}
          </span>
        )}

        <div className="sand-toolbar-actions sand-chat-header__controls">
          {isRoutineView && (
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              onClick={() => void runtime.openPrimaryChat()}
            >
              {t('chat.backToChat')}
            </button>
          )}

          <IconButton
            icon="magnifying-glass"
            label={t('chat.findTitle')}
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
            label={sidebar.infoPaneOpen ? t('chat.closeDetails') : t('chat.openDetails')}
            onClick={() => runtime.toggleInfoPane()}
          />
        </div>
      </header>

      {findOpen && (
        <div className="sand-find-bar">
          <Icon name="magnifying-glass" size="xs" />
          <input
            ref={findInputRef}
            placeholder={t('chat.findPlaceholder')}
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
                ? t('chat.noMatches')
                : `${(findMatchIdx % matchingIds.length) + 1} / ${matchingIds.length}`}
            </span>
          )}
          <IconButton
            icon="close"
            label={t('chat.closeSearch')}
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
            label={t('chat.closeNotice')}
            size="sm"
            onClick={() => runtime.setError(null)}
          />
        </div>
      )}

      {teamBotQueue && activeAgent && (
        <TeamBotLiveQueueBanner
          key={activeAgent.id}
          queue={teamBotQueue}
          principalId={currentPrincipal?.id ?? state.activePrincipalId}
          showActivityMotion={!liveTeamBotTurn && !activeQueueTask}
        />
      )}

      {visiblePeers.length > 0 && dismissedPeerSig !== peerSignature && (
        <RepoPeerActivityBanner
          peers={visiblePeers}
          overlapHint={transcript?.peerActivity?.overlapHint}
          onSwitchSession={(sid) => void runtime.selectSession(sid)}
          onDismiss={() => setDismissedPeerSig(peerSignature)}
        />
      )}

      <div
        className="sand-transcript-scroll sand-virtual-transcript"
        ref={scrollRef}
        onScroll={(e) => {
          const el = e.currentTarget;
          const { height, viewport } = scrollDimensionsRef.current;
          // A layout change may dispatch scroll before the ResizeObserver callback.
          if (isPinnedBottomRef.current && (height !== el.scrollHeight || viewport !== el.clientHeight)) {
            updateScrollPosition();
            return;
          }
          const distFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
          isPinnedBottomRef.current = distFromBottom <= BOTTOM_THRESHOLD;
          setShowScrollBottom(!isPinnedBottomRef.current);
        }}
      >
        <div className="sand-transcript-column sand-virtual-transcript__inner" ref={scrollContentRef}>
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
                    {activeAgent.description ||
                      t('chat.teamBotDefaultDesc', { handle: activeAgent.handle })}
                  </p>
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
                  <GroupAvatar members={groupMembers} theme={state.theme} size="lg" />
                  <h2 className="sand-teammate-title">{activeAgent.name}</h2>
                  <p className="sand-teammate-desc">
                    {activeAgent.description ||
                      t('chat.groupWelcome', {
                        count: groupMembers.length,
                        lead: primaryLead?.handle ?? 'boro',
                      })}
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
                          <span className="sand-lead-pill">{t('common.lead')}</span>
                        )}
                      </span>
                    ))}
                  </div>
                  <div className="sand-group-starters">
                    {[
                      t('chat.groupStarter1'),
                      t('chat.groupStarter2', {
                        lead: primaryLead?.handle ?? 'boro',
                      }),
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
                  onPickPrompt={(prompt) => void handleSend(prompt)}
                />
              )
            ) : (
              <div className="sand-teammate-intro">
                <h2 className="sand-teammate-title">{t('app.boroName')}</h2>
                <p className="sand-teammate-desc">{t('chat.assistantConnecting')}</p>
              </div>
            )
          ) : (
            visibleItems.map((item, idx) => {
              const isHighlighted = highlightedId === item.id;
              const prevItem = idx > 0 ? visibleItems[idx - 1] : null;
              const curTs =
                item.kind === 'user' || item.kind === 'assistant-turn'
                  ? item.timestampMs
                  : undefined;
              const prevTs =
                prevItem && (prevItem.kind === 'user' || prevItem.kind === 'assistant-turn')
                  ? prevItem.timestampMs
                  : undefined;
              const showTimeSep = Boolean(
                curTs && (idx === 0 || (prevTs && curTs - prevTs > 10 * 60_000)),
              );

              let rowContent: React.ReactNode = null;
              switch (item.kind) {
                case 'user': {
                  const hasText = item.prompt.trim().length > 0;
                  const atts = item.attachments ?? [];
                  const viewerId = currentPrincipal?.id ?? state.activePrincipalId;
                  const humanAuthor = humanAuthorOf(item.author);
                  const isSelfMessage = isSelfHumanMessage({
                    author: item.author,
                    viewerId,
                    isGroupRoom,
                    sessionCallerId: activeSession?.caller_id,
                  });
                  const displayName =
                    humanAuthor?.display_name ??
                    (isSelfMessage ? t('chat.you') : t('chat.unknownEmployee'));
                  const identityBadge = humanIdentityBadge(humanAuthor);
                  const messageSeq = Number.parseInt(item.id.split('-')[1] ?? '', 10);
                  const threadAgent = isGroupRoom ? primaryLead : activeAgent;
                  const replyAuthor = humanAuthor ? humanAuthor.display_name : 'user';
                  const messageActions = (
                    <>
                      <IconButton
                        icon="reply"
                        label={t('chat.quoteReply')}
                        size="sm"
                        onClick={() => {
                          setReplyTarget({
                            id: item.id,
                            author: replyAuthor,
                            quote: item.prompt,
                            seq: Number.isFinite(messageSeq) ? messageSeq : undefined,
                          });
                          textareaRef.current?.focus();
                        }}
                      />
                      <IconButton
                        icon={copiedId === item.id ? 'check' : 'copy'}
                        label={t('common.copy')}
                        size="sm"
                        onClick={() => handleCopy(item.id, item.prompt)}
                      />
                      {threadAgent && activeSession && Number.isFinite(messageSeq) && (
                        <IconButton
                          icon="git-branch"
                          label={t('chat.startThread')}
                          size="sm"
                          onClick={() => {
                            void runtime
                              .createTaskThread({
                                agentId: threadAgent.id,
                                parentSessionId: activeSession.session_id,
                                sourceEntrySeq: messageSeq,
                              })
                              .catch((err) =>
                                runtime.setError(err instanceof Error ? err.message : String(err)),
                              );
                          }}
                        />
                      )}
                    </>
                  );

                  if (!isSelfMessage) {
                    rowContent = (
                      <div
                        ref={(el) => {
                          if (el) rowRefs.current.set(item.id, el);
                          else rowRefs.current.delete(item.id);
                        }}
                        className="sand-author-run sand-peer-human-row sand-message-row sand-transcript-row"
                        data-highlighted={isHighlighted}
                      >
                        <div className="sand-author-run__gutter">
                          <span
                            className="sand-human-avatar"
                            style={{
                              background: humanAvatarColor(
                                humanAuthor?.principal_id ?? item.id,
                              ),
                            }}
                            aria-hidden="true"
                          >
                            {humanInitials(displayName)}
                          </span>
                        </div>
                        <div className="sand-author-run__column">
                          <div className="sand-sender-header">
                            <span className="sand-transcript-sender-name">{displayName}</span>
                            {identityBadge && (
                              <span className="sand-peer-human-badge">{identityBadge}</span>
                            )}
                            <div className="sand-message-hover-actions" data-align="left">
                              {messageActions}
                            </div>
                          </div>
                          {atts.length > 0 && activeSession && (
                            <MessageAttachmentGrid
                              sessionId={activeSession.session_id}
                              attachments={atts}
                              align="left"
                              loadPreview={loadAttachmentPreview}
                              onOpenAttachment={openAttachmentViewer}
                              onDownloadAttachment={handleDownloadAttachment}
                            />
                          )}
                          {hasText && <div className="sand-peer-human-bubble">{item.prompt}</div>}
                        </div>
                      </div>
                    );
                    break;
                  }

                  rowContent = (
                    <div
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                      className="sand-user-row sand-message-row sand-transcript-row"
                      data-highlighted={isHighlighted}
                    >
                      {isGroupRoom && humanAuthor && (
                        <div className="sand-self-identity">
                          <span>{`${humanAuthor.display_name} (${t('chat.you')})`}</span>
                          {identityBadge && (
                            <span className="sand-self-identity__badge">{identityBadge}</span>
                          )}
                        </div>
                      )}
                      {atts.length > 0 && activeSession && (
                        <MessageAttachmentGrid
                          sessionId={activeSession.session_id}
                          attachments={atts}
                          align="right"
                          loadPreview={loadAttachmentPreview}
                          onOpenAttachment={openAttachmentViewer}
                          onDownloadAttachment={handleDownloadAttachment}
                        />
                      )}

                      {item.pendingAttachments &&
                        item.pendingAttachments.some((p) => p.state !== 'ready') && (
                          <div className="sand-attachment-uploading-strip">
                            {item.pendingAttachments
                              .filter((p) => p.state !== 'ready')
                              .map((p) => (
                                <span
                                  key={p.attachmentId}
                                  className="sand-attachment-uploading-chip"
                                  data-state={p.state}
                                >
                                  {p.filename} ·{' '}
                                  {p.state === 'failed'
                                    ? p.error || t('chat.attachmentFailed')
                                    : t('chat.attachmentUploading')}
                                </span>
                              ))}
                          </div>
                        )}

                      {hasText && (
                        <div className="sand-user-bubble-wrap">
                          <div className="sand-message-hover-actions" data-align="right">
                            {!item.queue && messageActions}
                          </div>
                          <div className="sand-user-bubble">{item.prompt}</div>
                        </div>
                      )}
                      {item.deliveryState &&
                        item.deliveryState !== 'accepted' &&
                        item.deliveryState !== 'consumed' && (
                          <div
                            className="sand-user-msg-status"
                            data-state={item.deliveryState}
                          >
                            <span>
                              {item.deliveryState === 'sending'
                                ? t('chat.msgSending')
                                : item.deliveryState === 'uploading'
                                  ? t('chat.msgUploading')
                                  : item.deliveryState === 'waiting'
                                    ? item.deliveryReasonCode === 'queued_behind_own_pending'
                                      ? t('chat.msgWaitingPending')
                                      : t('chat.msgWaitingBotBusy')
                                    : item.deliveryReasonCode === 'server_upgrade_required'
                                      ? t('chat.msgServerUpgradeRequired')
                                      : item.deliveryError || t('chat.msgFailed')}
                            </span>
                            {item.deliveryState === 'failed' &&
                              item.clientMessageId &&
                              activeSession && runtime.canRetryContinuousMessage(activeSession.session_id, item.clientMessageId) && (
                                <button
                                  type="button"
                                  className="sand-user-msg-retry"
                                  onClick={() =>
                                    void runtime.retryContinuousMessage(
                                      activeSession.session_id,
                                      item.clientMessageId!,
                                    )
                                  }
                                >
                                  {t('chat.msgRetry')}
                                </button>
                              )}
                          </div>
                        )}
                      {item.queue && (
                        <span className="sand-team-queue__message-state">
                          {item.queue.cancelled
                            ? t('teamBotQueue.cancelled')
                            : t('teamBotQueue.messagePosition', { position: item.queue.position })}
                        </span>
                      )}
                    </div>
                  );
                  break;
                }

                case 'proactive': {
                  const meta = item.proactiveMeta;
                  rowContent = (
                    <div
                      className="sand-proactive-delivery-badge"
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                    >
                      <span>
                        {item.title
                          ? t('notifications.proactiveDelivery', { title: item.title })
                          : t('notifications.proactiveUpdate')}
                      </span>
                      {meta && (
                        <span className="sand-proactive-meta-pill">
                          {t('notifications.proactiveMetaBadge', {
                            runId: meta.run_id ?? meta.message_id,
                            step: meta.step_key ?? meta.action_kind,
                          })}
                        </span>
                      )}
                      {meta?.reply_required && (
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          data-testid="proactive-reply-btn"
                          onClick={() => {
                            runtime.setReplyToProactiveMessage({
                              messageId: meta.message_id,
                              runId: meta.run_id ?? meta.message_id,
                              stepKey: meta.step_key ?? meta.action_kind,
                              sessionId: activeSession?.session_id ?? null,
                            });
                            textareaRef.current?.focus();
                          }}
                        >
                          {t('notifications.proactiveReplyAction')}
                        </button>
                      )}
                    </div>
                  );
                  break;
                }

                case 'side-question': {
                  rowContent = (
                    <div
                      className="sand-side-question-card sand-transcript-row"
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                    >
                      <div className="sand-side-question-card__header">
                        <span className="sand-side-question-card__badge">
                          {t('composer.sideQuestionBadge')}
                        </span>
                        {item.elapsedMs !== undefined && (
                          <span className="sand-side-question-card__meta">
                            {`${item.elapsedMs}ms`}
                          </span>
                        )}
                      </div>
                      <div className="sand-side-question-card__question">{item.question}</div>
                      {item.status === 'running' ? (
                        <div className="sand-side-question-card__pending">
                          {t('composer.sideQuestionPending')}
                        </div>
                      ) : item.answer ? (
                        <div className="sand-side-question-card__answer">
                          <MarkdownContent content={item.answer} />
                        </div>
                      ) : null}
                    </div>
                  );
                  break;
                }

                case 'assistant-turn': {
                  const liveStatus = resolveAssistantActivityLabel(item);
                  const agentSpeaker = item.speaker?.kind === 'agent' ? item.speaker : null;
                  const speakerAgent = agentSpeaker
                    ? state.agents.find((a) => a.id === agentSpeaker.agent_id)
                    : activeAgent;
                  const speakerName = agentSpeaker
                    ? (speakerAgent?.name ?? agentSpeaker.name)
                    : (activeAgent?.name ?? t('app.boroName'));
                  const speakerHandle = agentSpeaker ? agentSpeaker.handle : speakerAgent?.handle;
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
                  const waitingForText = item.status === 'running' && item.text.trim().length === 0;
                  const isPassAcknowledgement =
                    isGroupRoom && item.text.trim().toUpperCase() === '[PASS]';

                  rowContent = (
                    <div
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                      className="sand-author-run sand-message-row sand-transcript-row"
                      data-highlighted={isHighlighted}
                    >
                      <div className="sand-author-run__gutter">
                        {isBoroSpeaker ? (
                          <AgentAvatar
                            size="sm"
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
                            style={{
                              width: 28,
                              height: 28,
                              fontSize: 12,
                              background: speakerAgent?.avatar_color || '#6366f1',
                            }}
                          >
                            {speakerName.slice(0, 1).toUpperCase()}
                          </span>
                        )}
                      </div>

                      <div className="sand-author-run__column">
                        <div className="sand-sender-header">
                          <span className="sand-transcript-sender-name">{speakerName}</span>
                          {isGroupRoom && speakerHandle && (
                            <span className="sand-sender-handle">@{speakerHandle}</span>
                          )}
                          {isLeadSpeaker && (
                            <span className="sand-lead-pill">{t('common.lead')}</span>
                          )}
                          {isSpecialistSpeaker && (
                            <span className="sand-collab-pill">{t('chat.collabDelegate')}</span>
                          )}
                          {item.status !== 'running' &&
                            item.text.trim().length > 0 &&
                            !isPassAcknowledgement && (
                            <div className="sand-message-hover-actions" data-align="left">
                              <IconButton
                                icon="reply"
                                label={t('chat.quoteReply')}
                                size="sm"
                                onClick={() => {
                                  setReplyTarget({
                                    id: item.id,
                                    author: isBoroSpeaker ? 'boro' : speakerName,
                                    quote: item.text,
                                    seq: Number.parseInt(item.id.split('-')[1] ?? '', 10),
                                  });
                                  textareaRef.current?.focus();
                                }}
                              />
                              <IconButton
                                icon={copiedId === item.id ? 'check' : 'copy'}
                                label={t('chat.copyReply')}
                                size="sm"
                                onClick={() => handleCopy(item.id, item.text)}
                              />
                              {(isGroupRoom ? speakerAgent : activeAgent) && activeSession && (
                                <IconButton
                                  icon="git-branch"
                                  label={t('chat.startThread')}
                                  size="sm"
                                  onClick={() => {
                                    const seq = Number.parseInt(item.id.split('-')[1] ?? '', 10);
                                    const taskAgent = isGroupRoom ? speakerAgent : activeAgent;
                                    if (!Number.isFinite(seq) || !taskAgent) return;
                                    void runtime.createTaskThread({
                                      agentId: taskAgent.id,
                                      parentSessionId: activeSession.session_id,
                                      sourceEntrySeq: seq,
                                    });
                                  }}
                                />
                              )}
                            </div>
                          )}
                        </div>

                        {waitingForText && !isTeamBot && (
                          <div className="sand-message-typing" aria-live="polite">
                            <span className="sand-message-typing__dots" aria-hidden="true">
                              <span className="sand-message-typing__dot" />
                              <span className="sand-message-typing__dot" />
                              <span className="sand-message-typing__dot" />
                            </span>
                            {liveStatus && (
                              <span className="sand-message-typing__label">{liveStatus}</span>
                            )}
                          </div>
                        )}

                        {item.reasoning.trim() && (
                          <details className="sand-assistant-reasoning">
                            <summary onClick={(event) => {
                              const disclosure = event.currentTarget.parentElement as HTMLDetailsElement;
                              if (!disclosure.open) isPinnedBottomRef.current = false;
                            }}>
                              <Icon name="chevron-right" size="sm" />
                              <span>{t('chat.reasoning')}</span>
                            </summary>
                            <div className="sand-assistant-reasoning__content" tabIndex={0}>
                              <MarkdownContent content={item.reasoning} />
                            </div>
                          </details>
                        )}

                        {item.duplicateTask ? (
                          <div className="sand-agent-bubble sand-team-queue__reply">
                            {formatTeamBotDuplicateReply(item.duplicateTask, t)}
                          </div>
                        ) : item.text && !isPassAcknowledgement && (
                          <div className="sand-agent-bubble">
                            <MarkdownContent
                              content={item.proactiveRoutine ? formatRoutineFinishedBody(item.text, t) : item.text}
                            />
                          </div>
                        )}

                        {item.deliveredAttachments && item.deliveredAttachments.length > 0 && (
                          <MessageAttachmentGrid
                            align="left"
                            sessionId={activeSession?.session_id ?? item.deliveredAttachments[0].session_id}
                            attachments={item.deliveredAttachments}
                            labels={item.deliveryLabels}
                            loadPreview={loadAttachmentPreview}
                            onOpenAttachment={openAttachmentViewer}
                            onDownloadAttachment={handleDownloadAttachment}
                          />
                        )}

                        {item === liveTeamBotTurn && teamBotActivity && (
                          <div className="sand-team-bot-turn-activity" role="status">
                            <TeamBotActivityText moving={!teamBotWaitingForApproval}>
                              {teamBotActivity}
                            </TeamBotActivityText>
                          </div>
                        )}

                        {item === liveTurn && progressLabel && !teamBotWaitingForApproval && (
                          <small role="status" data-testid="task-progress">{progressLabel}</small>
                        )}
                        {item.usage?.effective_window && (
                          <details className="sand-reliability" data-testid="task-usage">
                            <summary>{t('chat.usageTitle',{pct:String(item.usage.estimated_context_pct)})}</summary>
                            <div>{t('chat.usageWindow',{window:String(item.usage.effective_window),input:String(item.usage.estimated_input??'—'),output:String(item.usage.reserved_output??'—')})}</div>
                            {item.usage.budget && <div>{t('chat.usageTask',{n:String(item.usage.budget.segment),cap:String(item.usage.budget.segment_limit),calls:String(item.usage.budget.calls),generated:String(item.usage.budget.generated),summary:String(item.usage.budget.compression),unknown:String(item.usage.budget.unresolved)})}</div>}
                          </details>
                        )}
                        <MemoryReceipts key={JSON.stringify([activeSession?.session_id, currentPrincipal?.id, item.id])}
                          tools={item.tools} running={item.status === 'running'}
                          forget={!isGroupRoom && activeSession?.agent_kind === 'personal'
                            ? async (row) => (await runtime.mainRpc.deleteGrokBotMemory({
                                memoryId: row.id, privateRevision: row.updated_at_ms,
                              })).deleted : undefined}
                          lookup={activeSession?.agent_id && !isGroupRoom && activeSession.agent_kind !== 'group'
                            ? (exact) => runtime.mainRpc.listGrokBotMemories({
                                agentId: activeSession.agent_id ?? undefined,
                                workspace_cwd: activeSession.source_repo_cwd ?? activeSession.cwd,
                                exact,
                              }) : undefined}
                        />
                        {item.error && !memoryOnlyFailure(item) && <div className="sand-error-strip">{explainFailure(item.error)}</div>}
                      </div>
                    </div>
                  );
                  break;
                }

                case 'approval': {
                  const ap = item.approval;
                  const approvalCopy = localizeApproval(ap, t);
                  const standingDisabled =
                    ap.standingGrantDisabledReason === 'group-chat' || isGroupRoom;
                  const isResolving = resolvingApprovalIds.has(ap.approvalId);
                  const decideApproval = (
                    decision:
                      | { kind: 'approve_once' }
                      | { kind: 'allow_for_session' }
                      | { kind: 'deny'; reason: string },
                  ) => {
                    if (!activeSession || isResolving) return;
                    setResolvingApprovalIds((prev) => {
                      const next = new Set(prev);
                      next.add(ap.approvalId);
                      return next;
                    });
                    void runtime
                      .resolveApproval(activeSession.session_id, ap.approvalId, decision)
                      .catch((err) => {
                        runtime.setError(err instanceof Error ? err.message : String(err));
                      })
                      .finally(() => {
                        setResolvingApprovalIds((prev) => {
                          if (!prev.has(ap.approvalId)) return prev;
                          const next = new Set(prev);
                          next.delete(ap.approvalId);
                          return next;
                        });
                      });
                  };
                  rowContent = (
                    <div className="sand-approval-card">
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
                            {t('chat.approvalNeeded', { title: approvalCopy.title })}
                          </strong>
                        </div>
                        {ap.speaker?.kind === 'agent' && (
                          <span className="sand-sender-handle">
                            {t('chat.requester', { handle: ap.speaker.handle })}
                          </span>
                        )}
                      </div>
                      {standingDisabled && (
                        <div className="sand-standing-lock-badge">
                          {t('chat.groupApprovalPolicy')}
                        </div>
                      )}
                      {approvalCopy.detail && (
                        <div style={{ fontSize: '13px', color: 'var(--sand-text-secondary)' }}>
                          {approvalCopy.detail}
                        </div>
                      )}
                      <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className="sand-btn"
                          data-variant="primary"
                          data-size="sm"
                          disabled={isResolving}
                          onClick={() => decideApproval({ kind: 'approve_once' })}
                        >
                          {t('chat.allowOnce')}
                        </button>
                        {!standingDisabled && ap.category !== 'connector_write' && ap.category !== 'computer_action' && (
                          <button
                            type="button"
                            className="sand-btn"
                            data-size="sm"
                            disabled={isResolving}
                            onClick={() => decideApproval({ kind: 'allow_for_session' })}
                          >
                            {t('chat.allowAlways')}
                          </button>
                        )}
                        <button
                          type="button"
                          className="sand-btn"
                          data-variant="danger"
                          data-size="sm"
                          disabled={isResolving}
                          onClick={() =>
                            decideApproval({ kind: 'deny', reason: t('chat.denyReason') })
                          }
                        >
                          {t('chat.deny')}
                        </button>
                      </div>
                    </div>
                  );
                  break;
                }

                case 'user-question': {
                  const uq = item.questionRequest;
                  const isSubmittingQuestion = resolvingQuestionIds.has(uq.requestId);
                  const canRespondToQuestion =
                    activeAgent?.viewer_role !== 'viewer' && Boolean(activeSession);
                  rowContent = (
                    <div
                      ref={(el) => {
                        if (el) rowRefs.current.set(item.id, el);
                        else rowRefs.current.delete(item.id);
                      }}
                    >
                      <UserQuestionCard
                        entry={uq}
                        submitting={isSubmittingQuestion}
                        canRespond={canRespondToQuestion}
                        onRespond={(response) => {
                          if (!activeSession || isSubmittingQuestion) return;
                          setResolvingQuestionIds((prev) => {
                            const next = new Set(prev);
                            next.add(uq.requestId);
                            return next;
                          });
                          void runtime
                            .answerUserQuestion(activeSession.session_id, uq.requestId, response)
                            .catch((err) => {
                              runtime.setError(err instanceof Error ? err.message : String(err));
                            })
                            .finally(() => {
                              setResolvingQuestionIds((prev) => {
                                if (!prev.has(uq.requestId)) return prev;
                                const next = new Set(prev);
                                next.delete(uq.requestId);
                                return next;
                              });
                            });
                        }}
                      />
                    </div>
                  );
                  break;
                }

                case 'error':
                  rowContent = (
                    <div className="sand-error-strip">
                      {item.message === 'An attachment was not uploaded to this session.'
                        ? t('composer.attachmentUnavailable')
                        : explainFailure(item.message)}
                    </div>
                  );
                  break;
              }

              if (!rowContent) return null;
              return (
                <React.Fragment key={item.id}>
                  {showTimeSep && curTs && (
                    <div className="sand-transcript-time-separator">
                      {formatTimeSeparator(curTs, locale)}
                    </div>
                  )}
                  {rowContent}
                </React.Fragment>
              );
            })
          )}
        </div>
      </div>

      {showScrollBottom && (
        <div className="sand-scroll-bottom-anchor">
          <button
            type="button"
            className="sand-scroll-bottom-btn"
            aria-label={t('chat.scrollLatest')}
            title={t('chat.scrollLatest')}
            onClick={() => {
              scrollToLatest();
              textareaRef.current?.focus({ preventScroll: true });
            }}
          >
            <Icon name="arrow-down" size="md" />
          </button>
        </div>
      )}

      {isGroupRoom && (transcript?.groupActiveMembers.length ?? 0) > 0 && (
        <div className="sand-group-activity-dock">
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
        </div>
      )}

      {activeProactiveReply && (
        <div className="sand-proactive-reply-bar" data-testid="proactive-reply-banner">
          <span>
            {t('notifications.proactiveReplyingHint', {
              runId: activeProactiveReply.runId,
              step: activeProactiveReply.stepKey,
            })}
          </span>
          <IconButton
            icon="close"
            size="sm"
            label={t('notifications.proactiveCancelReply')}
            onClick={() => runtime.setReplyToProactiveMessage(null)}
          />
        </div>
      )}

      {activeSession?.project_id && currentPrincipal && <DesktopHistory key={JSON.stringify([currentPrincipal.id,activeSession.session_id])} sessionId={activeSession.session_id} />}
      <ChatComposer
        textareaRef={textareaRef}
        draft={draft}
        onDraftChange={(val, cursor) => {
          setDraft(val);
          updateMentionDetector(val, cursor);
        }}
        stagedAttachments={stagedAttachments}
        onRemoveAttachment={(localId) =>
          setStagedAttachments((prev) => prev.filter((item) => item.localId !== localId))
        }
        onPickFiles={() => void handlePickFiles()}
        onBrowserFilesSelected={(files) => void handleBrowserFiles(files)}
        attachmentNotice={attachmentNotice}
        onSend={() => void handleSend()}
        onInterrupt={() => void runtime.interruptActiveRun()}
        isRunning={isRunning}
        disabled={!activeAgent}
        placeholder={
          isGroupRoom
            ? t('chat.composerGroup', { lead: primaryLead?.handle ?? 'boro' })
            : isRunning
              ? t('chat.composerRunning')
              : t('chat.composerIdle', { name: activeAgent?.name ?? t('app.boroName') })
        }
        isGroupRoom={isGroupRoom}
        primaryLeadHandle={primaryLead?.handle}
        mentionSuggestions={mentionSuggestions}
        mentionCursor={mentionCursor}
        onMentionCursorChange={setMentionCursor}
        onApplyMention={applyMentionSuggestion}
        onDismissMention={() => setMentionMatch(null)}
        replyTarget={replyTarget}
        onClearReply={() => setReplyTarget(null)}
        onJumpToReply={scrollToRow}
        activeModelLabel={activeModelLabel}
        canConfigureModels={isSysAdmin}
        onOpenModelSettings={() => runtime.openModal({ kind: 'settings', section: 'models' })}
        onInsertMentionChar={
          isGroupRoom
            ? () => {
                const ta = textareaRef.current;
                const prefix = draft && !draft.endsWith(' ') ? `${draft} @` : `${draft}@`;
                setDraft(prefix);
                updateMentionDetector(prefix, prefix.length);
                ta?.focus();
              }
            : undefined
        }
      />

      {lightboxTarget && sessionImages.length > 0 && (
        <MediaLightboxModal
          sessionId={lightboxTarget.sessionId}
          images={sessionImages}
          activeId={lightboxTarget.activeId}
          initialPreview={lightboxTarget.initialPreview}
          loadPreview={loadAttachmentPreview}
          onDownload={handleDownloadAttachment}
          onClose={() => setLightboxTarget(null)}
        />
      )}

      {fileStageTarget && (
        <FileStageModal
          sessionId={fileStageTarget.sessionId}
          attachment={fileStageTarget.attachment}
          loadOfficePreview={loadOfficePreview}
          loadSlideImage={loadSlideImage}
          loadPreview={loadAttachmentPreview}
          onDownload={handleDownloadAttachment}
          onClose={() => setFileStageTarget(null)}
        />
      )}
    </main>
  );
};

function eventStep(current: number, delta: number, length: number): number {
  if (length <= 0) return 0;
  return (current + delta + length) % length;
}
