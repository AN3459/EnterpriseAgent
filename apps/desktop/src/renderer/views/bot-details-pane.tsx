/**
 * Right-hand Info Pane (`sand-info-pane`) modeled directly on `grok-bot-client-source/src/renderer/chat-info-pane/`:
 * - Clean identity header (compact Boro 3D / Team Bot badge / `<GroupAvatar />` without noisy 8-mood toolbar)
 * - Group Members management (`sand-group-members-section`: lead switch, add/remove member, click to DM)
 * - Shared Files (`共享文件` modeled on `qlnp99`, listing session attachments with click-to-preview & download)
 * - Clean RBAC-gated capabilities, Checkpoints, and Conversation Reset / Group Delete
 */
import React, { useCallback, useEffect, useState } from 'react';
import { FileBadge, officeFileCount } from '../components/attachment-cards.js';
import type {
  AgentProfile,
  AgentTaskView,
  AttachmentPreviewPayload,
  AttachmentRef,
  DepartmentProjectView,
  EffectiveTools,
  GroupSharedArtifact,
  GroupSharedArtifactContent,
  PersistedRunApproval,
  PersistedRunStep,
  PersistedRunSummary,
  ProjectChangeSetPreview,
  TeamReviewItem,
  WorkspaceDiagnosticReport,
  BotConversationView,
  BotConversationDetailView,
  SharedEntryView,
  SharedReadResponse,
  DepartmentDispatchPreview,
  KnowledgeEntryView,
} from '../../shared/ea-types.js';
import { BoroCompanion3D, resolveBoroMoodFromActivity } from '../boro-3d/index.js';
import {
  resolvePrimaryBoroAgent,
  useAppRuntime,
  useAgentWork,
  useAppState,
  useSessionTranscript,
  useSidebarState,
} from '../app-runtime/index.js';
import { GitRequests, PublishShared, SharedDiff } from '../components/delivery-controls.js';
import { BotDeliveryReceipt, receiptLabel } from '../components/bot-delivery-receipt.js';
import { RdPipelineBoard } from '../components/rd-pipeline-board.js';
import { canApproveAgentAction, canConfigureSystem, canManageTeamBot } from '../bot-config-navigation/index.js';
import {
  formatAttachmentBytes,
  formatAttachmentExtension,
} from '../chat-composer-draft-flow/attachments.js';
import {
  BotBrainDocsCards,
  CardDialog,
  CardField,
  CardItem,
  CardItems,
  FileStageModal,
  GroupAvatar,
  Icon,
  IconButton,
  MarkdownContent,
  MediaLightboxModal,
  SearchField,
  WorktreeApplyCard,
} from '../components/index.js';
import { connectorLoadErrorLabel, useAgentConnectors } from './tabs/connectors-tab.js';
import { useI18n } from '../i18n/index.js';
import { TeamBotQueueDetails } from '../components/team-bot-live-queue.js';

const EMPTY_PROJECTS: DepartmentProjectView[] = [];

export const BotDetailsPane: React.FC = () => {
  const runtime = useAppRuntime();
  const loadAttachmentPreview = useCallback((sid: string, aid: string) => runtime.getAttachmentPreview(sid, aid), [runtime]);
  const loadOfficePreview = useCallback((sid: string, aid: string) => runtime.getOfficePreview(sid, aid), [runtime]);
  const loadSlideImage = useCallback((sid: string, aid: string, page: number) => runtime.getOfficeSlideImage(sid, aid, page), [runtime]);
  const state = useAppState();
  const sidebar = useSidebarState();
  const transcript = useSessionTranscript(state.selectedSessionId);
  const { t } = useI18n();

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
  const [taskThreads, setTaskThreads] = useState<AgentTaskView[]>([]);
  const agentWork = useAgentWork(sidebar.infoPaneOpen ? state.selectedAgentId ?? undefined : undefined, true);
  const [pendingReviews, setPendingReviews] = useState<TeamReviewItem[]>([]);
  const [humanQuery, setHumanQuery] = useState('');
  const [sharedArtifacts, setSharedArtifacts] = useState<GroupSharedArtifact[]>([]);
  const [artifactPreview, setArtifactPreview] = useState<GroupSharedArtifactContent | null>(null);
  const [sessionRuns, setSessionRuns] = useState<PersistedRunSummary[]>([]);
  const [expandedRunId, setExpandedRunId] = useState<string | null>(null);
  const [runSteps, setRunSteps] = useState<PersistedRunStep[]>([]);
  const [runApprovals, setRunApprovals] = useState<PersistedRunApproval[]>([]);
  const [effectiveTools, setEffectiveTools] = useState<EffectiveTools | null>(null);
  const [workspaceDiag, setWorkspaceDiag] = useState<WorkspaceDiagnosticReport | null>(null);
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagCopied, setDiagCopied] = useState(false);
  const [projectChanges, setProjectChanges] = useState<ProjectChangeSetPreview | null>(null);
  const [publishingChanges, setPublishingChanges] = useState(false);
  const [publishFeedback, setPublishFeedback] = useState<string | null>(null);
  const [publishError, setPublishError] = useState<string | null>(null);
  const [authorizedProjects, setAuthorizedProjects] = useState<DepartmentProjectView[]>(EMPTY_PROJECTS);
  const [selectedProjectForNewSession, setSelectedProjectForNewSession] = useState('');
  const [collabThreads, setCollabThreads] = useState<BotConversationView[]>([]);
  const [selectedCollabId, setSelectedCollabId] = useState<string | null>(null);
  const [selectedCollabDetail, setSelectedCollabDetail] = useState<BotConversationDetailView | null>(
    null,
  );
  const [sharedDeliverables, setSharedDeliverables] = useState<SharedEntryView[]>([]);
  const [sharedPreview, setSharedPreview] = useState<SharedReadResponse | null>(null);
  const [collabBusy, setCollabBusy] = useState(false);
  const [knowledgeSearch, setKnowledgeSearch] = useState('');
  const [knowledgeEntries, setKnowledgeEntries] = useState<KnowledgeEntryView[]>([]);
  const [knowledgeReviews, setKnowledgeReviews] = useState<KnowledgeEntryView[]>([]);
  const [knowledgeTopic, setKnowledgeTopic] = useState('');
  const [knowledgeContent, setKnowledgeContent] = useState('');
  const [knowledgeSourceRef, setKnowledgeSourceRef] = useState('');
  const [knowledgeNotice, setKnowledgeNotice] = useState<string | null>(null);
  const [knowledgeBusy, setKnowledgeBusy] = useState(false);
  const [dispatchPrompt, setDispatchPrompt] = useState('');
  const [dispatchPreview, setDispatchPreview] = useState<DepartmentDispatchPreview | null>(null);
  const [dispatchBusy, setDispatchBusy] = useState(false);

  const panelVersion = React.useRef(0);
  const detailVersion = React.useRef(0);
  const scopeKey = JSON.stringify([
    state.authSession?.principal.id, state.selectedAgentId, state.selectedSessionId,
    state.sessions.find((s) => s.session_id === state.selectedSessionId)?.project_id,
    state.departments.find((d) => d.bots.some((b) => b.agent_id === state.selectedAgentId))?.id,
  ]);
  const liveScope = React.useRef(scopeKey);
  React.useLayoutEffect(() => {
    liveScope.current = scopeKey;
    panelVersion.current++;
    detailVersion.current++;
    setSelectedCollabId(null);
    setSelectedCollabDetail(null);
    setSharedPreview(null);
    setCollabThreads([]);
    setSharedDeliverables([]);
    setCollabBusy(false);
  }, [scopeKey]);

  const loadAgentPanels = async () => {
    if (scopeKey !== liveScope.current) return;
    const version = ++panelVersion.current;
    const detail = detailVersion.current;
    const agentId = state.selectedAgentId;
    const sessionId = state.selectedSessionId;
    if (!agentId) {
      setTaskThreads([]);
      setPendingReviews([]);
      setSharedArtifacts([]);
      setSessionRuns([]);
      setProjectChanges(null);
      setAuthorizedProjects(EMPTY_PROJECTS);
      setCollabThreads([]);
      setSelectedCollabId(null);
      setSelectedCollabDetail(null);
      setSharedDeliverables([]);
      setSharedPreview(null);
      setKnowledgeEntries([]);
      setKnowledgeReviews([]);
      return;
    }
    const agent = state.agents.find((a) => a.id === agentId);
    const activeSess = state.sessions.find((s) => s.session_id === sessionId) ?? null;
    const deptId =
      activeSess?.department_id ??
      state.departments.find((d) => d.bots.some((b) => b.agent_id === agentId))?.id ??
      null;
    const principal = state.authSession?.principal ?? null;
    const canReview = agent?.kind === 'team_bot' && canManageTeamBot(agent, principal);
    const [
      tasks,
      reviews,
      artifacts,
      runs,
      effTools,
      projChanges,
      deptProjs,
      convs,
      sharedList,
      foundKnowledge,
      pendingKnowledge,
    ] = await Promise.all([
      runtime.mainRpc.listAgentTasks?.({ agentId }).catch(() => []) ?? Promise.resolve([]),
      canReview
        ? runtime.mainRpc
            .listAgentReviews?.({ agentId, status: 'pending' })
            .catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
      sessionId
        ? runtime.mainRpc.listSessionArtifacts?.({ sessionId }).catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
      sessionId && agent?.kind === 'team_bot'
        ? runtime.mainRpc.listSessionRuns?.({ sessionId }).catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
      sessionId && agent?.kind === 'team_bot'
        ? runtime.getSessionEffectiveTools?.(sessionId).catch(() => null) ?? Promise.resolve(null)
        : Promise.resolve(null),
      sessionId && activeSess?.project_id
        ? runtime.getSessionProjectChanges?.(sessionId).catch(() => null) ?? Promise.resolve(null)
        : Promise.resolve(null),
      deptId && agent?.kind === 'team_bot'
        ? runtime.listDepartmentProjects?.(deptId).catch(() => EMPTY_PROJECTS) ??
          Promise.resolve(EMPTY_PROJECTS)
        : Promise.resolve(EMPTY_PROJECTS),
      agent?.kind === 'team_bot'
        ? runtime.listBotConversations?.({ agentId, session_id: sessionId ?? undefined }).catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
      agent?.kind === 'team_bot'
        ? runtime.listSharedArtifacts?.({session_id: sessionId ?? undefined}).catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
      sessionId && agent?.kind === 'team_bot'
        ? runtime.searchSessionKnowledge?.(sessionId, knowledgeSearch).catch(() => []) ??
          Promise.resolve([])
        : Promise.resolve([]),
      sessionId && agent?.kind === 'team_bot' && canReview
        ? runtime.listSessionKnowledgeReviews?.(sessionId).catch(() => []) ?? Promise.resolve([])
        : Promise.resolve([]),
    ]);
    if (version !== panelVersion.current) return;
    setTaskThreads(tasks);
    setPendingReviews(reviews);
    setSharedArtifacts(artifacts);
    setSessionRuns(runs);
    setEffectiveTools(effTools);
    setProjectChanges(projChanges);
    setCollabThreads(convs ?? []);
    setSharedDeliverables(sharedList ?? []);
    setKnowledgeEntries(foundKnowledge ?? []);
    setKnowledgeReviews(pendingKnowledge ?? []);
    if (selectedCollabId && detail === detailVersion.current) {
      const available = convs?.some((conv) => conv.conversation_id === selectedCollabId);
      const refreshed = available
        ? await runtime.getBotConversation?.(selectedCollabId, sessionId ?? undefined).catch(() => null)
        : null;
      if (version !== panelVersion.current || detail !== detailVersion.current) return;
      setSelectedCollabDetail(refreshed ?? null);
      if (!refreshed) setSharedPreview(null);
    }
    const matchingProjects = (deptProjs ?? EMPTY_PROJECTS).filter(
      (p) => p.allowed_bots.length === 0 || p.allowed_bots.includes(agentId),
    );
    setAuthorizedProjects(matchingProjects);
    if (matchingProjects.length > 0 && !selectedProjectForNewSession) {
      setSelectedProjectForNewSession(matchingProjects[0].id);
    }
  };

  useEffect(() => {
    if (!expandedRunId) {
      setRunSteps([]);
      setRunApprovals([]);
      return;
    }
    let cancelled = false;
    void Promise.all([
      runtime.mainRpc.getRunSteps?.({ runId: expandedRunId }).catch(() => []) ?? Promise.resolve([]),
      runtime.mainRpc.getRunApprovals?.({ runId: expandedRunId }).catch(() => []) ?? Promise.resolve([]),
    ]).then(([steps, apprs]) => {
      if (cancelled) return;
      setRunSteps(steps);
      setRunApprovals(apprs);
    });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [expandedRunId, state.stateRevisions.work]);

  useEffect(() => {
    void loadAgentPanels();
    const timer = window.setInterval(() => void loadAgentPanels(), 10_000);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scopeKey, selectedCollabId, state.stateRevisions.byAgent['*'], state.stateRevisions.tasks, state.stateRevisions.reviews, state.stateRevisions.artifacts, state.stateRevisions.routines, state.stateRevisions.byAgent[state.selectedAgentId ?? '']]);

  const selectedAgent = state.agents.find((agent) => agent.id === state.selectedAgentId)
    ?? resolvePrimaryBoroAgent(state.agents);
  const connectorData = useAgentConnectors(
    sidebar.infoPaneOpen && selectedAgent?.kind !== 'group' ? selectedAgent?.id : undefined,
  );
  const renderConnectors = (agentId: string) => {
    const active = connectorData && 'connectors' in connectorData
      ? connectorData.connectors.filter((connector) => connector.connected)
      : [];
    const accounts = active.flatMap((connector) =>
      connector.server.account_identity ? [connector.server.account_identity] : [],
    );
    const count = active.filter((connector) => !connector.kind.startsWith('builtin_')).length;
    return <CardItem
      title={t('botConfig.tabs.connectors')}
      description={[...accounts, ...(count ? [t('connectors.summary', { count })] : [])].join(' · ')
        || t(connectorData === undefined ? 'common.loading'
          : 'error' in connectorData ? connectorLoadErrorLabel[connectorData.error] : 'connectors.summaryEmpty')}
      leading={<Icon name="globe" size="md" />}
      onClick={() => runtime.openModal({ kind: 'bot-config', agentId, initialTab: 'connectors' })}
    />;
  };

  if (!sidebar.infoPaneOpen || state.composingNewChat) {
    return null;
  }

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const boro = resolvePrimaryBoroAgent(state.agents);
  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? boro;
  const brainRefreshTrigger = `${activeAgent?.updated_at_ms ?? 0}:${transcript?.turnActive ? 'running' : 'idle'}`;
  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  const isGroupRoom = activeAgent?.kind === 'group';
  const isTeamBot = activeAgent?.kind === 'team_bot';
  const canTuneTeamBot = canManageTeamBot(activeAgent, currentPrincipal);
  const activeBotDepartment =
    activeAgent && isTeamBot
      ? state.departments.find(
          (d) =>
            (activeSession?.department_id && d.id === activeSession.department_id) ||
            d.bots.some((b) => b.agent_id === activeAgent.id),
        ) ?? null
      : null;
  const isDepartmentLeader = Boolean(
    activeAgent &&
      activeBotDepartment &&
      activeBotDepartment.leader_agent_id === activeAgent.id,
  );
  const groupMemberIds = activeAgent?.member_agent_ids ?? [];
  const groupMembers = groupMemberIds
    .map((id) => {
      const found = state.agents.find((a) => a.id === id);
      if (found) return found;
      if (id.startsWith('agt_personal_') && activeAgent) {
        return {
          ...(boro ?? activeAgent),
          id,
          kind: 'personal' as const,
          name: `Boro · ${activeAgent.name || '群助手'}`,
          handle: 'boro',
          avatar_shape: 'boro',
        };
      }
      return undefined;
    })
    .filter((a): a is NonNullable<typeof a> => Boolean(a));
  const candidateToAdd = state.agents.filter(
    (a) => a.kind !== 'group' && !groupMemberIds.includes(a.id),
  );
  const humanMemberIds = activeAgent?.human_member_ids ?? [];
  const humanMembers = humanMemberIds
    .map((id) => state.principals.find((p) => p.id === id))
    .filter((p): p is NonNullable<typeof p> => Boolean(p));
  const candidateHumans = state.principals.filter((p) => {
    if (humanMemberIds.includes(p.id)) return false;
    const q = humanQuery.trim().toLowerCase();
    return (
      !q ||
      [p.display_name, p.employee_id, p.department, p.email]
        .join(' ')
        .toLowerCase()
        .includes(q)
    );
  });
  const groupCheckpoints = transcript?.checkpoints ?? [];

  const sessionFiles = activeSession
    ? (state.sessionAttachments[activeSession.session_id] ?? [])
    : [];
  const sessionImages = sessionFiles.filter((f) => f.kind === 'image');

  const isRunning = Boolean(transcript?.turnActive);
  let lastAssistantText: string | undefined;
  if (transcript?.items) {
    for (let i = transcript.items.length - 1; i >= 0; i--) {
      const it = transcript.items[i];
      if (it?.kind === 'assistant-turn' && it.text.trim().length > 0) {
        lastAssistantText = it.text;
        break;
      }
    }
  }
  const lastItem = transcript?.items.at(-1);
  const hasStreamingText = Boolean(
    isRunning && lastItem?.kind === 'assistant-turn' && lastItem.text.trim().length > 0,
  );
  const boroMood = resolveBoroMoodFromActivity({
    turnActive: isRunning,
    hasStreamingText,
    overrideMood: null,
  });

  const openTab = (tab: 'skills' | 'automations') => {
    if (!boro) return;
    runtime.openModal({ kind: 'bot-config', agentId: boro.id, initialTab: tab });
  };

  const agentRoutines = boro
    ? state.routines.filter((r) => !r.agent_id || r.agent_id === boro.id)
    : [];
  const activeAgentRoutines = activeAgent
    ? state.routines.filter((r) =>
        activeAgent.kind === 'personal'
          ? !r.agent_id || r.agent_id === activeAgent.id
          : r.agent_id === activeAgent.id,
      )
    : [];
  const activeModelLabel =
    activeSession?.provider.model ?? state.daemonConfig?.provider.model ?? t('chat.configureModel');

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
    <CardItems title={t('details.sharedFiles', { count: sessionFiles.length })}>
      {sessionFiles.length === 0 ? (
        <div className="sand-info-empty">{t('details.noFiles')}</div>
      ) : (
        sessionFiles.map((file) => {
          const ext = formatAttachmentExtension(file.filename);
          const sizeLabel = formatAttachmentBytes(file.byte_size);
          return (
            <CardItem
              key={file.attachment_id}
              title={file.filename}
              description={[ext, sizeLabel, officeFileCount(file, t)].filter(Boolean).join(' · ')}
              leading={file.kind === 'spreadsheet' || file.kind === 'presentation' || /^(XLSX?|XLSM|PPTX?)$/.test(ext)
                ? <FileBadge kind={file.kind} extension={ext} />
                : <Icon name={file.kind === 'image' ? 'image' : 'file-text'} size="md" />}
              onClick={() => openSharedFile(file)}
              trailing={
                <IconButton
                  icon="download"
                  label={t('details.download', { name: file.filename })}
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

  const runtimeLabel = (stateValue: AgentTaskView['runtime_state']) =>
    t(
      stateValue === 'blocked'
        ? 'details.runtimeBlocked'
        : stateValue === 'in_progress'
          ? 'details.runtimeInProgress'
          : stateValue === 'done'
            ? 'details.runtimeDone'
            : 'details.runtimeIdle',
    );

  const patchTask = async (
    task: AgentTaskView,
    patch: { status?: 'open' | 'done'; pinned?: boolean; lastReadSeq?: number },
  ) => {
    if (!state.selectedAgentId) return;
    try {
      await runtime.mainRpc.patchAgentTask({
        agentId: state.selectedAgentId,
        taskId: task.task_id,
        ...patch,
      });
      await loadAgentPanels();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const renderTaskSection = () => (
    <CardItems title={t('details.tasks', { count: taskThreads.length })}>
      {taskThreads.length === 0 ? (
        <div className="sand-info-empty">{t('details.noTasks')}</div>
      ) : (
        taskThreads.slice(0, 8).map((task) => (
          <CardItem
            key={task.task_id}
            title={
              <span>
                {task.pinned_at_ms ? t('details.pinned') : ''}
                {task.title}
                {task.unread_count > 0 && (
                  <span className="sand-unread-dot" style={{ marginLeft: 6 }}>
                    {task.unread_count}
                  </span>
                )}
              </span>
            }
            description={`${task.status} · ${runtimeLabel(task.runtime_state)}${
              task.source_entry_seq
                ? ` · ${t('details.threadSource', { seq: String(task.source_entry_seq) })}`
                : ''
            }`}
            onClick={() => {
              if (task.unread_count > 0) {
                void patchTask(task, {
                  lastReadSeq: task.last_read_seq + task.unread_count,
                });
              }
              void runtime.selectSession(task.thread_session_id);
            }}
            trailing={
              <div
                style={{ display: 'flex', alignItems: 'center', gap: '4px' }}
                onClick={(e) => e.stopPropagation()}
              >
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => void patchTask(task, { pinned: !task.pinned_at_ms })}
                >
                  {task.pinned_at_ms ? t('details.unpin') : t('details.pin')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    void patchTask(task, { status: task.status === 'done' ? 'open' : 'done' })
                  }
                >
                  {task.status === 'done' ? t('details.markOpen') : t('details.markDone')}
                </button>
              </div>
            }
          />
        ))
      )}
    </CardItems>
  );

  const renderBackgroundWorkSection = () => (
    <CardItems title={t('details.backgroundWork')}>
      <CardItem
        title={`${t('details.subagents')}: ${agentWork?.subagents.length ?? 0}`}
        description={
          agentWork && agentWork.subagents.length > 0
            ? agentWork.subagents.map((s) => `${s.role} · ${s.status}`).join(', ')
            : t('details.none')
        }
      />
      <CardItem
        title={`${t('details.asyncTasks')}: ${agentWork?.async_tasks.length ?? 0}`}
        description={
          agentWork && agentWork.async_tasks.length > 0
            ? agentWork.async_tasks.map((a) => `${a.mode} · ${a.status}`).join(', ')
            : t('details.none')
        }
      />
    </CardItems>
  );

  const renderReviewsSection = () =>
    pendingReviews.length > 0 ? (
      <CardItems title={t('details.pendingReviews')}>
        {pendingReviews.map((item) => (
          <CardItem
            key={item.id}
            title={`${item.kind === 'memory' ? t('details.reviewMemory') : t('details.reviewSkill')} · ${item.key_or_name}`}
            description={item.summary || item.proposed_content.slice(0, 160)}
            trailing={
              <div style={{ display: 'flex', gap: '4px' }}>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    void runtime.mainRpc
                      .resolveAgentReview({
                        agentId: item.agent_id,
                        reviewId: item.id,
                        decision: 'approve',
                      })
                      .then(loadAgentPanels)
                  }
                >
                  {t('details.approve')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    void runtime.mainRpc
                      .resolveAgentReview({
                        agentId: item.agent_id,
                        reviewId: item.id,
                        decision: 'reject',
                      })
                      .then(loadAgentPanels)
                  }
                >
                  {t('details.reject')}
                </button>
              </div>
            }
          />
        ))}
      </CardItems>
    ) : null;

  const runStateLabel = (rawState: string) => {
    switch (rawState) {
      case 'queued':
        return t('details.runStateQueued');
      case 'running':
        return t('details.runStateRunning');
      case 'waiting_approval':
        return t('details.runStateWaitingApproval');
      case 'needs_review':
        return t('details.runStateNeedsReview');
      case 'completed':
        return t('details.runStateCompleted');
      case 'cancelled':
        return t('details.runStateCancelled');
      case 'failed':
        return t('details.runStateFailed');
      default:
        return rawState;
    }
  };

  const renderRunsSection = () => {
    if (!activeSession || !isTeamBot) return null;
    if (sessionRuns.length === 0) return null;
    return (
      <CardItems title={t('details.runsTitle', { count: sessionRuns.length })}>
        {sessionRuns.slice(0, 6).map((run) => {
          const isExpanded = expandedRunId === run.run_id;
          const canCancel =
            run.state === 'queued' || run.state === 'running' || run.state === 'waiting_approval';
          const canResume = run.state === 'needs_review';
          return (
            <div key={run.run_id}>
              <CardItem
                title={`${runStateLabel(run.state)} · ${run.run_id.slice(0, 10)}`}
                description={new Date(run.updated_at_ms).toLocaleTimeString()}
                onClick={() => setExpandedRunId(isExpanded ? null : run.run_id)}
                trailing={
                  <div
                    style={{ display: 'flex', alignItems: 'center', gap: '4px' }}
                    onClick={(e) => e.stopPropagation()}
                  >
                    {canCancel && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() =>
                          void runtime.mainRpc
                            .cancelRun?.({
                              runId: run.run_id,
                              expectedRevision: run.revision,
                              requestKey: `cancel_${Date.now()}`,
                            })
                            .then(() => loadAgentPanels())
                            .catch((err) =>
                              runtime.setError(err instanceof Error ? err.message : String(err)),
                            )
                        }
                      >
                        {t('details.runCancel')}
                      </button>
                    )}
                    {canResume && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() =>
                          void runtime.mainRpc
                            .resumeRun?.({
                              runId: run.run_id,
                              expectedRevision: run.revision,
                              requestKey: `resume_${Date.now()}`,
                            })
                            .then(() => loadAgentPanels())
                            .catch((err) =>
                              runtime.setError(err instanceof Error ? err.message : String(err)),
                            )
                        }
                      >
                        {t('details.runResume')}
                      </button>
                    )}
                  </div>
                }
              />
              {isExpanded && (
                <div className="sand-run-detail-steps">
                  {runSteps.length > 0 && (
                    <div>
                      <strong>{t('details.runSteps')}:</strong>{' '}
                      {runSteps.map((s) => `${s.revision}:${runStateLabel(s.state)}`).join(' -> ')}
                    </div>
                  )}
                  {runApprovals.length > 0 && (
                    <div>
                      <strong>{t('details.runApprovals')}:</strong>{' '}
                      {runApprovals.map((a) => `${a.action_summary || a.approval_id} (${a.status})`).join(', ')}
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })}
      </CardItems>
    );
  };

  const renderArtifactsSection = () =>
    sharedArtifacts.length > 0 ? (
      <CardItems title={t('details.sharedDocs', { count: sharedArtifacts.length })}>
        {sharedArtifacts.slice(0, 8).map((artifact) => (
          <CardItem
            key={artifact.path}
            title={artifact.name}
            description={t('details.docKind', {
              kind: artifact.kind,
              size: String(artifact.byte_size),
            })}
            leading={<Icon name="file-text" size="md" />}
            onClick={() => {
              if (!state.selectedSessionId) return;
              void runtime.mainRpc
                .readSessionArtifact({
                  sessionId: state.selectedSessionId,
                  path: artifact.path,
                })
                .then(setArtifactPreview)
                .catch((err) =>
                  runtime.setError(err instanceof Error ? err.message : String(err)),
                );
            }}
          />
        ))}
      </CardItems>
    ) : null;

  return (
    <aside className="sand-info-pane" data-details-pane="true">
      <div className="sand-info-header">
        <span style={{ fontSize: '13px', fontWeight: 500, color: 'var(--sand-text-secondary)' }}>
          {isGroupRoom
            ? t('details.groupTitle')
            : isTeamBot
              ? t('details.teamBotTitle')
              : t('details.chatTitle')}
        </span>
        <IconButton
          icon="close"
          label={t('details.close')}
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

          {activeAgent && <BotBrainDocsCards agent={activeAgent} refreshTrigger={brainRefreshTrigger} />}

          <CardItems title={t('details.members', { count: groupMembers.length })}>
            {groupMembers.map((member) => {
              const isLead = activeAgent.primary_agent_id === member.id;
              return (
                <CardItem
                  key={member.id}
                  title={member.name}
                  description={`@${member.handle}${isLead ? t('details.memberLead') : ''}`}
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
                    <>
                      {isLead ? (
                        <span className="sand-lead-pill">{t('common.lead')}</span>
                      ) : (
                        canTuneTeamBot && (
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
                            {t('details.setLead')}
                          </button>
                        )
                      )}
                      {canTuneTeamBot && groupMembers.length > 1 && (
                        <IconButton
                          icon="close"
                          label={t('details.removeMember', { name: member.name })}
                          size="sm"
                          onClick={() => {
                            const nextMembers = groupMemberIds.filter((id) => id !== member.id);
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
                    </>
                  }
                />
              );
            })}
          </CardItems>

          <CardItems title={t('details.humanMembers', { count: humanMembers.length })}>
            {humanMembers.map((person) => {
              const isOwner = person.id === activeAgent.owner_id;
              const isManager = (activeAgent.managers ?? []).includes(person.id);
              return (
                <CardItem
                  key={`human-${person.id}`}
                  title={person.display_name}
                  description={`${person.employee_id || person.id} · ${person.department || '—'} · ${
                    isOwner ? t('details.groupOwner') : person.role_title || '—'
                  }${isManager ? ` · ${t('details.groupManager')}` : ''}`}
                  trailing={
                    canTuneTeamBot && !isOwner ? (
                      <div className="sand-group-human-actions">
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          onClick={() =>
                            void runtime.setGroupMembers(activeAgent.id, {
                              member_agent_ids: groupMemberIds,
                              primary_agent_id: activeAgent.primary_agent_id,
                              human_member_ids: humanMemberIds,
                              managers: isManager
                                ? (activeAgent.managers ?? []).filter((m) => m !== person.id)
                                : [...(activeAgent.managers ?? []), person.id],
                            })
                          }
                        >
                          {isManager ? t('details.removeManager') : t('details.setManager')}
                        </button>
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          onClick={() =>
                            void runtime.setGroupMembers(activeAgent.id, {
                              member_agent_ids: groupMemberIds,
                              primary_agent_id: activeAgent.primary_agent_id,
                              human_member_ids: humanMemberIds.filter((id) => id !== person.id),
                              managers: (activeAgent.managers ?? []).filter((m) => m !== person.id),
                            })
                          }
                        >
                          {t('details.removeFromGroup')}
                        </button>
                      </div>
                    ) : isOwner ? (
                      <span className="sand-lead-pill">{t('details.groupOwner')}</span>
                    ) : undefined
                  }
                />
              );
            })}
            {canTuneTeamBot && (
              <>
                <div className="sand-card-inset">
                  <SearchField
                    label={t('details.searchHumans')}
                    value={humanQuery}
                    onChange={setHumanQuery}
                  />
                </div>
                {candidateHumans.slice(0, 12).map((person) => (
                  <CardItem
                    key={`cand-${person.id}`}
                    title={person.display_name}
                    description={`${person.employee_id || person.id} · ${person.department || '—'}`}
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() =>
                          void runtime.setGroupMembers(activeAgent.id, {
                            member_agent_ids: groupMemberIds,
                            primary_agent_id: activeAgent.primary_agent_id,
                            human_member_ids: [...humanMemberIds, person.id],
                            managers: activeAgent.managers ?? [],
                          })
                        }
                      >
                        {t('adminConsole.adminAdd')}
                      </button>
                    }
                  />
                ))}
                <div className="sand-card-inset">
                  <CardField label={t('details.visibility')}>
                    <select
                      value={activeAgent.visibility}
                      onChange={(e) =>
                        void runtime.setGroupMembers(activeAgent.id, {
                          member_agent_ids: groupMemberIds,
                          primary_agent_id: activeAgent.primary_agent_id,
                          human_member_ids: humanMemberIds,
                          managers: activeAgent.managers ?? [],
                          visibility: e.target.value as AgentProfile['visibility'],
                        })
                      }
                    >
                      <option value="restricted">{t('adminConsole.adminRestricted')}</option>
                      <option value="organization">{t('adminConsole.adminPublic')}</option>
                    </select>
                  </CardField>
                </div>
              </>
            )}
          </CardItems>

          <CardItems title={t('botConfig.tabs.automations')}>
            <CardItem
              title={t('botConfig.tabs.automations')}
              description={t('details.routines', { count: activeAgentRoutines.length })}
              leading={<Icon name="clock" size="md" />}
              onClick={() =>
                runtime.openModal({
                  kind: 'bot-config',
                  agentId: activeAgent.id,
                  initialTab: 'automations',
                })
              }
            />
          </CardItems>

          {canTuneTeamBot && (
            <label className="sand-checkbox-row">
              <input
                type="checkbox"
                checked={activeAgent.allow_member_add_bot ?? true}
                onChange={(e) =>
                  void runtime.updateAgent(activeAgent.id, {
                    allow_member_add_bot: e.target.checked,
                  })
                }
              />
              <span>{t('details.allowMemberAdd')}</span>
            </label>
          )}

          {candidateToAdd.length > 0 && (
            <CardItems title={t('details.addMembers')}>
              {candidateToAdd.map((bot) => (
                <CardItem
                  key={bot.id}
                  title={`${bot.name} (@${bot.handle})`}
                  description={bot.description || t('details.addMemberDesc')}
                  trailing={
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() =>
                        void runtime.setGroupMembers(activeAgent.id, {
                          member_agent_ids: [...groupMemberIds, bot.id],
                          ...(canTuneTeamBot
                            ? {
                                primary_agent_id: activeAgent.primary_agent_id,
                                human_member_ids: activeAgent.human_member_ids,
                              }
                            : {}),
                        })
                      }
                    >
                      {t('details.add')}
                    </button>
                  }
                />
              ))}
            </CardItems>
          )}

          {activeSession && (transcript?.groupActiveMembers.length ?? 0) > 0 && (
            <CardItems title={t('details.activeGroupTurns')}>
              {transcript?.groupActiveMembers.map((member) => (
                <CardItem
                  key={member.agent_id}
                  title={`${member.name} (@${member.handle})`}
                  description={member.role ? t(member.role === 'primary' ? 'details.primaryActor' : 'details.advisoryReadonly') : `${member.status}${member.detail ? ` · ${member.detail}` : ''}`}
                  trailing={
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() =>
                        void runtime.cancelGroupMemberTurn(
                          activeSession.session_id,
                          member.agent_id,
                          'cancelled from details pane',
                        )
                      }
                    >
                      {t('common.cancel')}
                    </button>
                  }
                />
              ))}
            </CardItems>
          )}
          {activeSession && activeAgent && (
            <div className="sand-workspace-card" data-testid="bot-workspace-card">
              <div className="sand-workspace-meta-row">
                <strong>{t('workspaceGovernance.workspaceKindLabel')}:</strong>
                <span className="sand-tool-pill" data-testid="bot-workspace-kind-badge">
                  {activeSession.workspace_kind === 'managed_git_repo'
                    ? t('workspaceGovernance.kindManagedGitRepo')
                    : activeSession.workspace_kind === 'authorized_project_copy'
                      ? t('workspaceGovernance.kindAuthorizedProjectCopy')
                      : activeSession.workspace_kind === 'legacy_shared'
                        ? t('workspaceGovernance.kindLegacyShared')
                        : t('workspaceGovernance.kindDocumentDir')}
                </span>
                {activeSession.git_initialized && (
                  <span className="sand-tool-pill" data-testid="bot-workspace-git-pill">
                    {t('workspaceGovernance.gitReadyLabel')}
                  </span>
                )}
              </div>
              {(activeSession.task_branch || activeSession.baseline_sha) && (
                <div className="sand-workspace-meta-row">
                  {activeSession.task_branch && (
                    <span>
                      {t('workspaceGovernance.branchLabel')}: {activeSession.task_branch}
                    </span>
                  )}
                  {activeSession.baseline_sha && (
                    <span data-testid="bot-workspace-sha">
                      {t('workspaceGovernance.shaLabel')}: {activeSession.baseline_sha.slice(0, 7)}
                    </span>
                  )}
                </div>
              )}
              <div className="sand-workspace-meta-row">
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-check-env-btn"
                  disabled={diagBusy}
                  onClick={() => {
                    setDiagBusy(true);
                    setDiagCopied(false);
                    void runtime
                      .diagnoseWorkspace?.({
                        sessionId: activeSession.session_id,
                        agentId: activeAgent.id,
                        probe_write: activeSession.mode === 'execute',
                      })
                      .then((res) => setWorkspaceDiag(res))
                      .catch((err) =>
                        runtime.setError(err instanceof Error ? err.message : String(err)),
                      )
                      .finally(() => setDiagBusy(false));
                  }}
                >
                  {diagBusy
                    ? t('workspaceGovernance.checkingEnvironment')
                    : t('workspaceGovernance.checkEnvironmentBtn')}
                </button>
                {workspaceDiag && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-copy-diag-btn"
                    onClick={() => {
                      if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
                        void navigator.clipboard.writeText(workspaceDiag.copyable_report);
                      }
                      setDiagCopied(true);
                    }}
                  >
                    {diagCopied
                      ? t('workspaceGovernance.copiedReport')
                      : t('workspaceGovernance.copyReportBtn')}
                  </button>
                )}
              </div>
              {workspaceDiag && (
                <div className="sand-diag-list" data-testid="bot-workspace-diag-results">
                  {workspaceDiag.checks.map((chk) => (
                    <div key={chk.id} className="sand-diag-item" data-status={chk.status}>
                      <strong>
                        {chk.label} ({chk.status.toUpperCase()})
                      </strong>
                      <span>{chk.detail}</span>
                    </div>
                  ))}
                </div>
              )}
              {authorizedProjects.length > 0 && (
                <div className="sand-workspace-meta-row">
                  <select
                    data-testid="bot-session-project-select"
                    aria-label={t('workspaceGovernance.defaultProjectLabel')}
                    value={selectedProjectForNewSession || authorizedProjects[0]?.id || ''}
                    onChange={(e) => setSelectedProjectForNewSession(e.target.value)}
                  >
                    {authorizedProjects.map((proj) => (
                      <option key={proj.id} value={proj.id}>
                        {proj.name}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-open-project-session-btn"
                    onClick={() => {
                      const pid = selectedProjectForNewSession || authorizedProjects[0]?.id;
                      if (!pid) return;
                      void runtime.createSession({
                        agentId: activeAgent.id,
                        projectId: pid,
                      });
                    }}
                  >
                    {t('workspaceGovernance.openWithProjectBtn')}
                  </button>
                </div>
              )}
            </div>
          )}

          {activeSession?.project_id && projectChanges && (
            <div className="sand-workspace-card" data-testid="bot-project-changes-card">
              <div className="sand-workspace-meta-row">
                <strong>
                  {t('workspaceGovernance.projectChangesTitle', {
                    count: String(projectChanges.changes.length),
                  })}
                </strong>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-refresh-project-changes-btn"
                  onClick={() => void loadAgentPanels()}
                >
                  {t('workspaceGovernance.refreshBtn')}
                </button>
              </div>
              {projectChanges.changes.length === 0 ? (
                <span className="sand-admin-empty">
                  {t('workspaceGovernance.noProjectChanges')}
                </span>
              ) : (
                <div className="sand-project-changes-list">
                  {projectChanges.changes.map((chg) => (
                    <div
                      key={chg.relative_path}
                      className="sand-project-change-row"
                      data-conflict={chg.conflict ? 'true' : 'false'}
                      data-testid={`project-change-${chg.relative_path}`}
                    >
                      <span>
                        [{chg.kind}] {chg.relative_path}
                      </span>
                      {chg.conflict && (
                        <span className="sand-tool-pill">{chg.conflict_reason || 'conflict'}</span>
                      )}
                    </div>
                  ))}
                </div>
              )}
              {publishError && (
                <p className="sand-admin-error" role="alert" data-testid="bot-publish-error">
                  {publishError}
                </p>
              )}
              {publishFeedback && (
                <p className="sand-tool-status" data-testid="bot-publish-success">
                  {publishFeedback}
                </p>
              )}
              {projectChanges.changes.length > 0 && projectChanges.can_publish && (
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-variant="primary"
                  data-testid="bot-publish-changes-btn"
                  disabled={publishingChanges}
                  onClick={() => {
                    setPublishingChanges(true);
                    setPublishError(null);
                    setPublishFeedback(null);
                    void runtime
                      .publishSessionProjectChanges?.(activeSession.session_id, {
                        changes: projectChanges.changes.map((c) => ({
                          relative_path: c.relative_path,
                          expected_root_digest: c.root_digest ?? null,
                          expected_copy_digest: c.copy_digest ?? null,
                        })),
                      })
                      .then((res) => {
                        setPublishFeedback(
                          t('workspaceGovernance.publishSuccess', {
                            count: String(res.published_count),
                          }),
                        );
                        return loadAgentPanels();
                      })
                      .catch((err) => {
                        const msg = err instanceof Error ? err.message : String(err);
                        setPublishError(
                          msg.includes('conflict') || msg.includes('409')
                            ? t('workspaceGovernance.publishConflictError')
                            : msg,
                        );
                      })
                      .finally(() => setPublishingChanges(false));
                  }}
                >
                  {publishingChanges
                    ? t('workspaceGovernance.publishingChanges')
                    : t('workspaceGovernance.publishChangesBtn')}
                </button>
              )}
            </div>
          )}

          {renderSharedFilesSection()}
          {renderArtifactsSection()}

          {groupCheckpoints.length > 0 && (
            <CardItems title={t('details.checkpoints', { count: groupCheckpoints.length })}>
              {groupCheckpoints.slice(0, 5).map((cp) => (
                <CardItem
                  key={cp.checkpoint_id}
                  title={cp.label}
                  description={t('details.fileChanges', { count: cp.files_changed.length })}
                  trailing={
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => void runtime.rollbackToCheckpoint(cp.checkpoint_id)}
                    >
                      {t('details.rollback')}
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
                  {t('details.confirmDeleteGroup')}
                </button>
                <button type="button" className="sand-btn" onClick={() => setConfirmReset(false)}>
                  {t('common.cancel')}
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="sand-btn"
                data-variant="danger"
                onClick={() => setConfirmReset(true)}
              >
                {t('details.deleteGroup')}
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

          <BotBrainDocsCards agent={activeAgent} refreshTrigger={brainRefreshTrigger} />
          {effectiveTools && effectiveTools.revoked_since_session_start.length > 0 && (
            <div className="sand-stale-policy-banner" data-testid="stale-tool-policy-banner" role="status">
              <p>
                {t('toolsPolicy.staleSessionBanner', {
                  tools: effectiveTools.revoked_since_session_start.join(', '),
                })}
              </p>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-testid="open-new-session-for-tools-btn"
                onClick={() => void runtime.createSession({ agentId: activeAgent.id })}
              >
                {t('toolsPolicy.openNewSessionBtn')}
              </button>
            </div>
          )}
          {agentWork?.queue && (
            <TeamBotQueueDetails
              key={activeAgent.id}
              queue={agentWork.queue}
              principalId={currentPrincipal?.id ?? state.activePrincipalId}
            />
          )}

          {activeSession && activeAgent && (
            <div className="sand-workspace-card" data-testid="bot-workspace-card">
              <div className="sand-workspace-meta-row">
                <strong>{t('workspaceGovernance.workspaceKindLabel')}:</strong>
                <span className="sand-tool-pill" data-testid="bot-workspace-kind-badge">
                  {activeSession.workspace_kind === 'managed_git_repo'
                    ? t('workspaceGovernance.kindManagedGitRepo')
                    : activeSession.workspace_kind === 'authorized_project_copy'
                      ? t('workspaceGovernance.kindAuthorizedProjectCopy')
                      : activeSession.workspace_kind === 'legacy_shared'
                        ? t('workspaceGovernance.kindLegacyShared')
                        : t('workspaceGovernance.kindDocumentDir')}
                </span>
                {activeSession.git_initialized && (
                  <span className="sand-tool-pill" data-testid="bot-workspace-git-pill">
                    {t('workspaceGovernance.gitReadyLabel')}
                  </span>
                )}
              </div>
              {(activeSession.task_branch || activeSession.baseline_sha) && (
                <div className="sand-workspace-meta-row">
                  {activeSession.task_branch && (
                    <span>
                      {t('workspaceGovernance.branchLabel')}: {activeSession.task_branch}
                    </span>
                  )}
                  {activeSession.baseline_sha && (
                    <span data-testid="bot-workspace-sha">
                      {t('workspaceGovernance.shaLabel')}: {activeSession.baseline_sha.slice(0, 7)}
                    </span>
                  )}
                </div>
              )}
              <div className="sand-workspace-meta-row">
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-check-env-btn"
                  disabled={diagBusy}
                  onClick={() => {
                    setDiagBusy(true);
                    setDiagCopied(false);
                    void runtime
                      .diagnoseWorkspace?.({
                        sessionId: activeSession.session_id,
                        agentId: activeAgent.id,
                        probe_write: activeSession.mode === 'execute',
                      })
                      .then((res) => setWorkspaceDiag(res))
                      .catch((err) =>
                        runtime.setError(err instanceof Error ? err.message : String(err)),
                      )
                      .finally(() => setDiagBusy(false));
                  }}
                >
                  {diagBusy
                    ? t('workspaceGovernance.checkingEnvironment')
                    : t('workspaceGovernance.checkEnvironmentBtn')}
                </button>
                {workspaceDiag && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-copy-diag-btn"
                    onClick={() => {
                      if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
                        void navigator.clipboard.writeText(workspaceDiag.copyable_report);
                      }
                      setDiagCopied(true);
                    }}
                  >
                    {diagCopied
                      ? t('workspaceGovernance.copiedReport')
                      : t('workspaceGovernance.copyReportBtn')}
                  </button>
                )}
              </div>
              {isTeamBot && activeSession.git_initialized && <GitRequests sessionId={activeSession.session_id}
                canDecide={canTuneTeamBot || Boolean(activeBotDepartment?.can_manage) || canApproveAgentAction(activeAgent, currentPrincipal?.id ?? '')} />}
              {workspaceDiag && (
                <div className="sand-diag-list" data-testid="bot-workspace-diag-results">
                  {workspaceDiag.checks.map((chk) => (
                    <div key={chk.id} className="sand-diag-item" data-status={chk.status}>
                      <strong>
                        {chk.label} ({chk.status.toUpperCase()})
                      </strong>
                      <span>{chk.detail}</span>
                    </div>
                  ))}
                </div>
              )}
              {authorizedProjects.length > 0 && (
                <div className="sand-workspace-meta-row">
                  <select
                    data-testid="bot-session-project-select"
                    aria-label={t('workspaceGovernance.defaultProjectLabel')}
                    value={selectedProjectForNewSession || authorizedProjects[0]?.id || ''}
                    onChange={(e) => setSelectedProjectForNewSession(e.target.value)}
                  >
                    {authorizedProjects.map((proj) => (
                      <option key={proj.id} value={proj.id}>
                        {proj.name}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-open-project-session-btn"
                    onClick={() => {
                      const pid = selectedProjectForNewSession || authorizedProjects[0]?.id;
                      if (!pid) return;
                      void runtime.createSession({
                        agentId: activeAgent.id,
                        projectId: pid,
                      });
                    }}
                  >
                    {t('workspaceGovernance.openWithProjectBtn')}
                  </button>
                </div>
              )}
            </div>
          )}

          {activeSession?.project_id && projectChanges && (
            <div className="sand-workspace-card" data-testid="bot-project-changes-card">
              <div className="sand-workspace-meta-row">
                <strong>
                  {t('workspaceGovernance.projectChangesTitle', {
                    count: String(projectChanges.changes.length),
                  })}
                </strong>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-refresh-project-changes-btn"
                  onClick={() => void loadAgentPanels()}
                >
                  {t('workspaceGovernance.refreshBtn')}
                </button>
              </div>
              {projectChanges.changes.length === 0 ? (
                <span className="sand-admin-empty">
                  {t('workspaceGovernance.noProjectChanges')}
                </span>
              ) : (
                <div className="sand-project-changes-list">
                  {projectChanges.changes.map((chg) => (
                    <div
                      key={chg.relative_path}
                      className="sand-project-change-row"
                      data-conflict={chg.conflict ? 'true' : 'false'}
                      data-testid={`project-change-${chg.relative_path}`}
                    >
                      <span>
                        [{chg.kind}] {chg.relative_path}
                      </span>
                      {chg.conflict && (
                        <span className="sand-tool-pill">{chg.conflict_reason || 'conflict'}</span>
                      )}
                    </div>
                  ))}
                </div>
              )}
              {publishError && (
                <p className="sand-admin-error" role="alert" data-testid="bot-publish-error">
                  {publishError}
                </p>
              )}
              {publishFeedback && (
                <p className="sand-tool-status" data-testid="bot-publish-success">
                  {publishFeedback}
                </p>
              )}
              {projectChanges.changes.length > 0 && projectChanges.can_publish && (
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-variant="primary"
                  data-testid="bot-publish-changes-btn"
                  disabled={publishingChanges}
                  onClick={() => {
                    setPublishingChanges(true);
                    setPublishError(null);
                    setPublishFeedback(null);
                    void runtime
                      .publishSessionProjectChanges?.(activeSession.session_id, {
                        changes: projectChanges.changes.map((c) => ({
                          relative_path: c.relative_path,
                          expected_root_digest: c.root_digest ?? null,
                          expected_copy_digest: c.copy_digest ?? null,
                        })),
                      })
                      .then((res) => {
                        setPublishFeedback(
                          t('workspaceGovernance.publishSuccess', {
                            count: String(res.published_count),
                          }),
                        );
                        return loadAgentPanels();
                      })
                      .catch((err) => {
                        const msg = err instanceof Error ? err.message : String(err);
                        setPublishError(
                          msg.includes('conflict') || msg.includes('409')
                            ? t('workspaceGovernance.publishConflictError')
                            : msg,
                        );
                      })
                      .finally(() => setPublishingChanges(false));
                  }}
                >
                  {publishingChanges
                    ? t('workspaceGovernance.publishingChanges')
                    : t('workspaceGovernance.publishChangesBtn')}
                </button>
              )}
            </div>
          )}

          {renderSharedFilesSection()}
          {renderTaskSection()}
          {renderRunsSection()}
          {renderBackgroundWorkSection()}
          {renderReviewsSection()}
          {renderArtifactsSection()}

          <div className="sand-collab-card" data-testid="bot-collab-threads-card">
            <div className="sand-workspace-meta-row">
              <strong>{t('botCollab.threadsTitle')}</strong>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-testid="bot-collab-refresh-btn"
                disabled={collabBusy}
                onClick={() => void loadAgentPanels()}
              >
                {t('botCollab.refreshCollabBtn')}
              </button>
            </div>
            {collabThreads.length === 0 ? (
              <span className="sand-hint">{t('botCollab.threadsEmpty')}</span>
            ) : (
              <div className="sand-collab-list">
                {collabThreads.map((conv) => (
                  <div
                    key={conv.conversation_id}
                    role="button"
                    tabIndex={0}
                    className="sand-collab-thread-row"
                    data-active={selectedCollabId === conv.conversation_id ? 'true' : 'false'}
                    data-testid={`bot-collab-thread-${conv.conversation_id}`}
                    onClick={() => {
                      detailVersion.current++;
                      setSelectedCollabDetail(null);
                      setSharedPreview(null);
                      if (selectedCollabId === conv.conversation_id) void loadAgentPanels();
                      else setSelectedCollabId(conv.conversation_id);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        e.currentTarget.click();
                      }
                    }}
                  >
                    <div>
                      <strong>{conv.title}</strong>
                      <small>
                        {t('botCollab.budgetBadge', {
                          used: String(conv.budget_used),
                          limit: String(conv.budget_limit),
                        })}
                      </small>
                    </div>
                    <span className="sand-tool-pill">
                      {conv.status === 'closed'
                        ? t('botCollab.statusClosed')
                        : conv.status === 'escalated'
                          ? t('botCollab.statusEscalated')
                          : t('botCollab.statusOpen')}
                    </span>
                  </div>
                ))}
              </div>
            )}

            {selectedCollabDetail && (
              <div
                className="sand-collab-timeline"
                data-testid={`bot-collab-detail-${selectedCollabDetail.conversation.conversation_id}`}
              >
                <div className="sand-workspace-meta-row">
                  <strong>{t('botCollab.messagesHeading')}</strong>
                  {selectedCollabDetail.conversation.status === 'open' && (
                    <>
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        data-testid="bot-collab-escalate-btn"
                        disabled={collabBusy}
                        onClick={() => {
                          setCollabBusy(true);
                          void runtime
                            .escalateBotConversation?.(
                              selectedCollabDetail.conversation.conversation_id, activeSession?.session_id,
                            )
                            .then(() => loadAgentPanels())
                            .finally(() => setCollabBusy(false));
                        }}
                      >
                        {t('botCollab.escalateThreadBtn')}
                      </button>
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        data-testid="bot-collab-close-btn"
                        disabled={collabBusy}
                        onClick={() => {
                          setCollabBusy(true);
                          void runtime
                            .closeBotConversation?.(
                              selectedCollabDetail.conversation.conversation_id, activeSession?.session_id,
                            )
                            .then(() => loadAgentPanels())
                            .finally(() => setCollabBusy(false));
                        }}
                      >
                        {t('botCollab.closeThreadBtn')}
                      </button>
                    </>
                  )}
                </div>
                {selectedCollabDetail.messages.map((m) => (
                  <div key={m.message_id} className="sand-collab-msg">
                    <div>
                      <strong>
                        #{m.seq} {m.sender_job_code}
                      </strong>{' '}
                      <span>({receiptLabel(t, m.kind)})</span>
                    </div>
                    <div>{m.body}</div>
                    {m.artifacts.length > 0 && (
                      <div className="sand-workspace-meta-row">
                        {m.artifacts.map((a) => (
                          <button
                            key={`${a.entry_id}@${a.version}`}
                            type="button"
                            className="sand-tool-pill"
                            onClick={() => {
                              void runtime
                                .readSharedArtifactVersion?.(
                                  a.entry_id,
                                  a.version,
                                  selectedCollabDetail.conversation.conversation_id, activeSession?.session_id,
                                )
                                .then((res) => { if (scopeKey === liveScope.current) setSharedPreview(res ?? null); });
                            }}
                          >
                            {a.path} (
                            {t('botCollab.versionBadge', { version: String(a.version) })})
                          </button>
                        ))}
                      </div>
                    )}
                    {selectedCollabDetail.deliveries.filter((d) => d.message_id === m.message_id).map((d) => (
                      <BotDeliveryReceipt
                        key={d.delivery_id}
                        receipt={d}
                        busy={collabBusy}
                        onRetry={(id) => {
                          setCollabBusy(true);
                          void runtime.retryBotDelivery(id, activeSession?.session_id)
                            .catch(() => null)
                            .then(() => loadAgentPanels())
                            .finally(() => setCollabBusy(false));
                        }}
                      />
                    ))}
                  </div>
                ))}
              </div>
            )}
          </div>

          <RdPipelineBoard
            key={scopeKey}
            activeAgent={activeAgent}
            activeSession={activeSession}
            latestAssistantText={lastAssistantText}
            departmentId={activeBotDepartment?.id ?? null}
            isSystemAdmin={isSysAdmin}
            canManageDepartment={Boolean(activeBotDepartment?.can_manage)}
            revisionTrigger={`${state.stateRevisions.artifacts}:${state.stateRevisions.workflows}:${state.stateRevisions.work}`}
            onPreviewShared={(res) => { if (scopeKey === liveScope.current) setSharedPreview(res); }}
            onReloadPanels={loadAgentPanels}
          />

          <div className="sand-collab-card" data-testid="bot-shared-deliverables-card">
            <div className="sand-workspace-meta-row">
              <strong>{t('botCollab.deliverablesTitle')}</strong>
            </div>
            {activeSession && <PublishShared sessionId={activeSession.session_id} entries={sharedDeliverables} reload={loadAgentPanels} />}
            {sharedDeliverables.length === 0 ? (
              <span className="sand-hint">{t('botCollab.deliverablesEmpty')}</span>
            ) : (
              <div className="sand-collab-list">
                {sharedDeliverables.map((entry) => (
                  <div
                    key={entry.entry_id}
                    className="sand-collab-thread-row"
                    data-testid={`shared-entry-${entry.entry_id}`}
                  >
                    <div>
                      <strong>{entry.logical_path}</strong>
                      <small>
                        {t('botCollab.versionBadge', {
                          version: String(entry.latest_version),
                        })}{' '}
                        · {entry.publisher_id}
                      </small>
                    </div>
                    <div className="sand-workspace-meta-row">
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        data-testid={`shared-preview-btn-${entry.entry_id}`}
                        disabled={collabBusy}
                        onClick={() => {
                          setCollabBusy(true);
                          void runtime
                            .readSharedArtifactVersion?.(entry.entry_id, entry.latest_version, undefined, activeSession?.session_id)
                            .then((res) => { if (scopeKey === liveScope.current) setSharedPreview(res ?? null); })
                            .finally(() => setCollabBusy(false));
                        }}
                      >
                        {t('botCollab.previewVersionBtn', {
                          version: String(entry.latest_version),
                        })}
                      </button>
                      {canTuneTeamBot && (
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          data-testid={`shared-revoke-btn-${entry.entry_id}`}
                          disabled={collabBusy}
                          onClick={() => {
                            setCollabBusy(true);
                            void runtime
                              .revokeSharedArtifact?.(entry.entry_id, { reason: 'revoked in UI', session_id: activeSession?.session_id })
                              .then(() => {
                                if (sharedPreview?.entry_id === entry.entry_id) {
                                  setSharedPreview(null);
                                }
                                return loadAgentPanels();
                              })
                              .finally(() => setCollabBusy(false));
                          }}
                        >
                          {t('botCollab.revokeArtifactBtn')}
                        </button>
                      )}
                    </div>
                    {entry.latest_version > 1 && <SharedDiff key={entry.latest_version} entry={entry} sessionId={activeSession?.session_id} />}
                  </div>
                ))}
              </div>
            )}

            {sharedPreview && (
              <div
                className="sand-collab-timeline"
                data-testid={`shared-preview-panel-${sharedPreview.entry_id}`}
              >
                <div className="sand-workspace-meta-row">
                  <strong>
                    {sharedPreview.logical_path} (v{sharedPreview.version})
                  </strong>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="shared-close-preview-btn"
                    onClick={() => setSharedPreview(null)}
                  >
                    {t('botCollab.closePreviewBtn')}
                  </button>
                </div>
                <small>
                  {t('botCollab.digestLabel', {
                    digest: sharedPreview.digest.slice(0, 12),
                  })}
                </small>
                <pre className="sand-mono-box" style={{ maxHeight: '200px', overflow: 'auto' }}>
                  {sharedPreview.content}
                </pre>
              </div>
            )}
          </div>

          {activeBotDepartment && isDepartmentLeader && (
            <div className="sand-collab-card" data-testid="bot-dispatch-preview-card">
              <div className="sand-workspace-meta-row">
                <strong>{t('stageF.dispatchPreviewTitle')}</strong>
              </div>
              <div className="sand-stagef-input-row">
                <input
                  className="sand-input"
                  data-testid="dispatch-preview-input"
                  placeholder={t('stageF.dispatchPromptPlaceholder')}
                  value={dispatchPrompt}
                  onChange={(e) => setDispatchPrompt(e.target.value)}
                />
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="dispatch-preview-btn"
                  disabled={dispatchBusy || !dispatchPrompt.trim()}
                  onClick={() => {
                    setDispatchBusy(true);
                    void runtime
                      .dispatchDepartmentPreview?.(activeBotDepartment.id, dispatchPrompt.trim())
                      .then((res) => setDispatchPreview(res ?? null))
                      .catch((err) =>
                        runtime.setError(err instanceof Error ? err.message : String(err)),
                      )
                      .finally(() => setDispatchBusy(false));
                  }}
                >
                  {t('stageF.dispatchPreviewBtn')}
                </button>
              </div>
              {dispatchPreview && (
                <div className="sand-tool-status" data-testid="dispatch-preview-result">
                  {t('stageF.dispatchPreviewResult', {
                    route: dispatchPreview.route,
                    calls: String(dispatchPreview.leader_calls),
                    agent: dispatchPreview.leader_agent_id,
                  })}
                </div>
              )}
            </div>
          )}

          {activeSession && (
            <div className="sand-collab-card" data-testid="bot-knowledge-card">
              <div className="sand-workspace-meta-row">
                <strong>{t('stageF.knowledgeTitle')}</strong>
              </div>
              <div className="sand-stagef-input-row">
                <input
                  className="sand-input"
                  data-testid="knowledge-search-input"
                  placeholder={t('stageF.knowledgeSearchPlaceholder')}
                  value={knowledgeSearch}
                  onChange={(e) => {
                    const nextQ = e.target.value;
                    setKnowledgeSearch(nextQ);
                    void runtime
                      .searchSessionKnowledge?.(activeSession.session_id, nextQ)
                      .then((rows) => setKnowledgeEntries(rows ?? []))
                      .catch(() => {});
                  }}
                />
              </div>
              {knowledgeEntries.length === 0 ? (
                <span className="sand-hint">{t('stageF.knowledgeEmpty')}</span>
              ) : (
                <div className="sand-collab-list">
                  {knowledgeEntries.map((entry) => (
                    <div
                      key={entry.entry_id}
                      className="sand-stagef-row"
                      data-testid={`knowledge-entry-${entry.entry_id}`}
                    >
                      <div>
                        <strong>
                          {entry.topic} (v{entry.version})
                        </strong>
                        <small>{entry.content}</small>
                      </div>
                      {canTuneTeamBot && (
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          data-testid={`knowledge-revoke-btn-${entry.entry_id}`}
                          disabled={knowledgeBusy}
                          onClick={() => {
                            setKnowledgeBusy(true);
                            void runtime
                              .decideSessionKnowledge?.({
                                sessionId: activeSession.session_id,
                                entryId: entry.entry_id,
                                action: 'revoke',
                                digest: entry.digest,
                              })
                              .then(() => loadAgentPanels())
                              .finally(() => setKnowledgeBusy(false));
                          }}
                        >
                          {t('stageF.knowledgeRevokeBtn')}
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              )}

              <div className="sand-stagef-section">
                <input
                  className="sand-input"
                  data-testid="knowledge-topic-input"
                  placeholder={t('stageF.knowledgeTopicPlaceholder')}
                  value={knowledgeTopic}
                  onChange={(e) => setKnowledgeTopic(e.target.value)}
                />
                <input
                  className="sand-input"
                  data-testid="knowledge-source-input"
                  placeholder={t('stageF.knowledgeSourcePlaceholder')}
                  value={knowledgeSourceRef}
                  onChange={(e) => setKnowledgeSourceRef(e.target.value)}
                />
                <textarea
                  className="sand-stagef-textarea"
                  data-testid="knowledge-content-input"
                  placeholder={t('stageF.knowledgeContentPlaceholder')}
                  value={knowledgeContent}
                  onChange={(e) => setKnowledgeContent(e.target.value)}
                />
                <div className="sand-workspace-meta-row">
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    data-size="sm"
                    data-testid="knowledge-propose-btn"
                    disabled={
                      knowledgeBusy ||
                      !knowledgeTopic.trim() ||
                      !knowledgeContent.trim()
                    }
                    onClick={() => {
                      const safeRef = (knowledgeSourceRef.trim() || 'desktop_ui_proposal').replace(
                        /[^A-Za-z0-9_.:-]/g,
                        '_',
                      );
                      setKnowledgeBusy(true);
                      setKnowledgeNotice(null);
                      void runtime
                        .proposeSessionKnowledge?.({
                          sessionId: activeSession.session_id,
                          topic: knowledgeTopic.trim(),
                          content: knowledgeContent.trim(),
                          source_ref: safeRef,
                          valid_until: Date.now() + 30 * 86_400_000,
                        })
                        .then(() => {
                          setKnowledgeTopic('');
                          setKnowledgeContent('');
                          setKnowledgeSourceRef('');
                          setKnowledgeNotice(t('stageF.knowledgeProposed'));
                          return loadAgentPanels();
                        })
                        .catch((err) =>
                          runtime.setError(err instanceof Error ? err.message : String(err)),
                        )
                        .finally(() => setKnowledgeBusy(false));
                    }}
                  >
                    {knowledgeBusy
                      ? t('stageF.proposingKnowledge')
                      : t('stageF.proposeKnowledgeBtn')}
                  </button>
                  {knowledgeNotice && (
                    <span className="sand-tool-status" data-testid="knowledge-proposed-notice">
                      {knowledgeNotice}
                    </span>
                  )}
                </div>
              </div>

              {canTuneTeamBot && knowledgeReviews.length > 0 && (
                <div className="sand-stagef-section" data-testid="knowledge-reviews-list">
                  <strong>{t('stageF.knowledgeReviewsTitle')}</strong>
                  {knowledgeReviews.map((item) => {
                    const selfAuthored =
                      Boolean(currentPrincipal?.id) && item.proposer_id === currentPrincipal?.id;
                    return (
                      <div
                        key={item.entry_id}
                        className="sand-stagef-row"
                        data-testid={`knowledge-review-${item.entry_id}`}
                      >
                        <div>
                          <strong>
                            {item.topic} (v{item.version}) · {item.state}
                          </strong>
                          <small>{item.content}</small>
                        </div>
                        <div className="sand-workspace-meta-row">
                          {item.state === 'pending' && (
                            <button
                              type="button"
                              className="sand-btn"
                              data-variant="primary"
                              data-size="sm"
                              data-testid={`knowledge-approve-btn-${item.entry_id}`}
                              disabled={knowledgeBusy || selfAuthored}
                              title={selfAuthored ? t('stageF.knowledgeSelfReviewHint') : undefined}
                              onClick={() => {
                                setKnowledgeBusy(true);
                                void runtime
                                  .decideSessionKnowledge?.({
                                    sessionId: activeSession.session_id,
                                    entryId: item.entry_id,
                                    action: 'publish',
                                    digest: item.digest,
                                  })
                                  .then(() => loadAgentPanels())
                                  .finally(() => setKnowledgeBusy(false));
                              }}
                            >
                              {t('stageF.knowledgeApproveBtn')}
                            </button>
                          )}
                          {(item.state === 'pending' || item.state === 'published') && (
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              data-testid={`knowledge-review-revoke-btn-${item.entry_id}`}
                              disabled={knowledgeBusy}
                              onClick={() => {
                                setKnowledgeBusy(true);
                                void runtime
                                  .decideSessionKnowledge?.({
                                    sessionId: activeSession.session_id,
                                    entryId: item.entry_id,
                                    action: 'revoke',
                                    digest: item.digest,
                                  })
                                  .then(() => loadAgentPanels())
                                  .finally(() => setKnowledgeBusy(false));
                              }}
                            >
                              {t('stageF.knowledgeRevokeBtn')}
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {activeSession && state.worktreeDiff?.isolated && (
            <CardItems title={t('details.workspaceApply')}>
              <WorktreeApplyCard
                sessionId={activeSession.session_id}
                isolated
                turnActive={isRunning}
                applyResult={state.worktreeApplyResult}
                onApply={(dryRun) => runtime.applySessionWorktree(activeSession.session_id, dryRun)}
                onAskBotRegenerate={async (files) => {
                  await runtime.sendOrCreateAndSend(
                    t('details.regenerateRequest', { files: files.join(', ') }),
                  );
                }}
              />
            </CardItems>
          )}

          <CardItems title={t('details.teamBotManagement')}>
            {renderConnectors(activeAgent.id)}
            <CardItem
              title={t('botConfig.tabs.automations')}
              description={t('details.routines', { count: activeAgentRoutines.length })}
              leading={<Icon name="clock" size="md" />}
              onClick={() =>
                runtime.openModal({
                  kind: 'bot-config',
                  agentId: activeAgent.id,
                  initialTab: 'automations',
                })
              }
            />
            <CardItem
              title={t('details.skills', { count: activeAgent.skill_names.length })}
              description={
                activeAgent.skill_names.length > 0
                  ? activeAgent.skill_names.join(', ')
                  : t('details.noSkills')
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
                title={t('botConfig.tabs.teamRuntime')}
                description={t('details.tuneDesc')}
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
                title={t('details.readonlyTitle')}
                description={t('details.readonlyDesc')}
                leading={<Icon name="shield" size="md" />}
              />
            )}
          </CardItems>
        </div>
      ) : !boro ? (
        <div className="sand-info-scroll">
          <span style={{ fontSize: '13px', color: 'var(--sand-text-tertiary)' }}>
            {t('details.loading')}
          </span>
        </div>
      ) : (
        <div className="sand-info-scroll">
          <div className="sand-info-hero">
            <BoroCompanion3D size={132} mood={boroMood} theme={state.theme} interactiveOrbit />
            <div
              style={{ display: 'flex', flexDirection: 'column', gap: '2px', alignItems: 'center' }}
            >
              <strong style={{ fontSize: '15px', fontWeight: 600 }}>{boro.name}</strong>
              <span style={{ fontSize: '12px', color: 'var(--sand-text-tertiary)' }}>
                {isRunning ? t('details.processing') : t('details.online')}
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

          <BotBrainDocsCards agent={boro} refreshTrigger={brainRefreshTrigger} />

          {activeSession && activeAgent && (
            <div className="sand-workspace-card" data-testid="bot-workspace-card">
              <div className="sand-workspace-meta-row">
                <strong>{t('workspaceGovernance.workspaceKindLabel')}:</strong>
                <span className="sand-tool-pill" data-testid="bot-workspace-kind-badge">
                  {activeSession.workspace_kind === 'managed_git_repo'
                    ? t('workspaceGovernance.kindManagedGitRepo')
                    : activeSession.workspace_kind === 'authorized_project_copy'
                      ? t('workspaceGovernance.kindAuthorizedProjectCopy')
                      : activeSession.workspace_kind === 'legacy_shared'
                        ? t('workspaceGovernance.kindLegacyShared')
                        : t('workspaceGovernance.kindDocumentDir')}
                </span>
                {activeSession.git_initialized && (
                  <span className="sand-tool-pill" data-testid="bot-workspace-git-pill">
                    {t('workspaceGovernance.gitReadyLabel')}
                  </span>
                )}
              </div>
              {(activeSession.task_branch || activeSession.baseline_sha) && (
                <div className="sand-workspace-meta-row">
                  {activeSession.task_branch && (
                    <span>
                      {t('workspaceGovernance.branchLabel')}: {activeSession.task_branch}
                    </span>
                  )}
                  {activeSession.baseline_sha && (
                    <span data-testid="bot-workspace-sha">
                      {t('workspaceGovernance.shaLabel')}: {activeSession.baseline_sha.slice(0, 7)}
                    </span>
                  )}
                </div>
              )}
              <div className="sand-workspace-meta-row">
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-check-env-btn"
                  disabled={diagBusy}
                  onClick={() => {
                    setDiagBusy(true);
                    setDiagCopied(false);
                    void runtime
                      .diagnoseWorkspace?.({
                        sessionId: activeSession.session_id,
                        agentId: activeAgent.id,
                        probe_write: activeSession.mode === 'execute',
                      })
                      .then((res) => setWorkspaceDiag(res))
                      .catch((err) =>
                        runtime.setError(err instanceof Error ? err.message : String(err)),
                      )
                      .finally(() => setDiagBusy(false));
                  }}
                >
                  {diagBusy
                    ? t('workspaceGovernance.checkingEnvironment')
                    : t('workspaceGovernance.checkEnvironmentBtn')}
                </button>
                {workspaceDiag && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-copy-diag-btn"
                    onClick={() => {
                      if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
                        void navigator.clipboard.writeText(workspaceDiag.copyable_report);
                      }
                      setDiagCopied(true);
                    }}
                  >
                    {diagCopied
                      ? t('workspaceGovernance.copiedReport')
                      : t('workspaceGovernance.copyReportBtn')}
                  </button>
                )}
              </div>
              {workspaceDiag && (
                <div className="sand-diag-list" data-testid="bot-workspace-diag-results">
                  {workspaceDiag.checks.map((chk) => (
                    <div key={chk.id} className="sand-diag-item" data-status={chk.status}>
                      <strong>
                        {chk.label} ({chk.status.toUpperCase()})
                      </strong>
                      <span>{chk.detail}</span>
                    </div>
                  ))}
                </div>
              )}
              {authorizedProjects.length > 0 && (
                <div className="sand-workspace-meta-row">
                  <select
                    data-testid="bot-session-project-select"
                    aria-label={t('workspaceGovernance.defaultProjectLabel')}
                    value={selectedProjectForNewSession || authorizedProjects[0]?.id || ''}
                    onChange={(e) => setSelectedProjectForNewSession(e.target.value)}
                  >
                    {authorizedProjects.map((proj) => (
                      <option key={proj.id} value={proj.id}>
                        {proj.name}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="bot-open-project-session-btn"
                    onClick={() => {
                      const pid = selectedProjectForNewSession || authorizedProjects[0]?.id;
                      if (!pid) return;
                      void runtime.createSession({
                        agentId: activeAgent.id,
                        projectId: pid,
                      });
                    }}
                  >
                    {t('workspaceGovernance.openWithProjectBtn')}
                  </button>
                </div>
              )}
            </div>
          )}

          {activeSession?.project_id && projectChanges && (
            <div className="sand-workspace-card" data-testid="bot-project-changes-card">
              <div className="sand-workspace-meta-row">
                <strong>
                  {t('workspaceGovernance.projectChangesTitle', {
                    count: String(projectChanges.changes.length),
                  })}
                </strong>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="bot-refresh-project-changes-btn"
                  onClick={() => void loadAgentPanels()}
                >
                  {t('workspaceGovernance.refreshBtn')}
                </button>
              </div>
              {projectChanges.changes.length === 0 ? (
                <span className="sand-admin-empty">
                  {t('workspaceGovernance.noProjectChanges')}
                </span>
              ) : (
                <div className="sand-project-changes-list">
                  {projectChanges.changes.map((chg) => (
                    <div
                      key={chg.relative_path}
                      className="sand-project-change-row"
                      data-conflict={chg.conflict ? 'true' : 'false'}
                      data-testid={`project-change-${chg.relative_path}`}
                    >
                      <span>
                        [{chg.kind}] {chg.relative_path}
                      </span>
                      {chg.conflict && (
                        <span className="sand-tool-pill">{chg.conflict_reason || 'conflict'}</span>
                      )}
                    </div>
                  ))}
                </div>
              )}
              {publishError && (
                <p className="sand-admin-error" role="alert" data-testid="bot-publish-error">
                  {publishError}
                </p>
              )}
              {publishFeedback && (
                <p className="sand-tool-status" data-testid="bot-publish-success">
                  {publishFeedback}
                </p>
              )}
              {projectChanges.changes.length > 0 && projectChanges.can_publish && (
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-variant="primary"
                  data-testid="bot-publish-changes-btn"
                  disabled={publishingChanges}
                  onClick={() => {
                    setPublishingChanges(true);
                    setPublishError(null);
                    setPublishFeedback(null);
                    void runtime
                      .publishSessionProjectChanges?.(activeSession.session_id, {
                        changes: projectChanges.changes.map((c) => ({
                          relative_path: c.relative_path,
                          expected_root_digest: c.root_digest ?? null,
                          expected_copy_digest: c.copy_digest ?? null,
                        })),
                      })
                      .then((res) => {
                        setPublishFeedback(
                          t('workspaceGovernance.publishSuccess', {
                            count: String(res.published_count),
                          }),
                        );
                        return loadAgentPanels();
                      })
                      .catch((err) => {
                        const msg = err instanceof Error ? err.message : String(err);
                        setPublishError(
                          msg.includes('conflict') || msg.includes('409')
                            ? t('workspaceGovernance.publishConflictError')
                            : msg,
                        );
                      })
                      .finally(() => setPublishingChanges(false));
                  }}
                >
                  {publishingChanges
                    ? t('workspaceGovernance.publishingChanges')
                    : t('workspaceGovernance.publishChangesBtn')}
                </button>
              )}
            </div>
          )}

          {renderSharedFilesSection()}
          {renderTaskSection()}
          {renderRunsSection()}
          {renderBackgroundWorkSection()}
          {renderArtifactsSection()}

          <CardItems title={t('details.assistantSettings')}>
            {renderConnectors(boro.id)}
            <CardItem
              title={t('botConfig.tabs.automations')}
              description={t('details.routines', { count: agentRoutines.length })}
              leading={<Icon name="clock" size="md" />}
              onClick={() => openTab('automations')}
            />
            <CardItem
              title={t('botConfig.tabs.skills')}
              description={t('details.skillsCount', { count: boro.skill_names.length })}
              leading={<Icon name="lightbulb" size="md" />}
              onClick={() => openTab('skills')}
            />
            <CardItem
              title={isSysAdmin ? t('settings.sections.models') : t('details.accountAppearance')}
              description={isSysAdmin ? activeModelLabel : t('details.accountAppearanceDesc')}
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
                  {t('details.confirmClear')}
                </button>
                <button type="button" className="sand-btn" onClick={() => setConfirmReset(false)}>
                  {t('common.cancel')}
                </button>
              </div>
            ) : (
              <button type="button" className="sand-btn" onClick={() => setConfirmReset(true)}>
                {t('details.clearHistory')}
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
          loadPreview={loadAttachmentPreview}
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
          loadOfficePreview={loadOfficePreview}
          loadSlideImage={loadSlideImage}
          loadPreview={loadAttachmentPreview}
          onDownload={(att) =>
            void runtime.downloadAttachment(fileStageAtt.sessionId, att.attachment_id, att.filename)
          }
          onClose={() => setFileStageAtt(null)}
        />
      )}

      {artifactPreview && (
        <CardDialog
          size="lg"
          title={artifactPreview.name}
          onClose={() => setArtifactPreview(null)}
        >
          {artifactPreview.kind === 'markdown' ? (
            <MarkdownContent content={artifactPreview.text} />
          ) : artifactPreview.kind === 'html' || artifactPreview.kind === 'svg' ? (
            <iframe
              title={artifactPreview.name}
              sandbox=""
              srcDoc={artifactPreview.text}
              style={{ width: '100%', height: '60vh', border: '1px solid var(--sand-border)' }}
            />
          ) : (
            <pre className="sand-mono-box" style={{ maxHeight: '60vh', overflow: 'auto' }}>
              {artifactPreview.text}
            </pre>
          )}
        </CardDialog>
      )}
    </aside>
  );
};
