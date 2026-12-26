/**
 * Centralized Renderer AppRuntime & React Context modeled on `src/renderer/app-runtime/`.
 * Coordinates `mainRpc` (`dune-rpc:main:*`), Coordinator `MessagePort` v3 (`WireFrame`),
 * `TranscriptStoreRegistry`, `SidebarUiState`, theme/shortcut handling, and smoke verification.
 */
import { formatLocalizedNotification } from '../../shared/i18n/notification-copy.js';
import React, { createContext, useContext, useEffect, useState } from 'react';
import type {
  AdminOpsOverview,
  AgentKind,
  AgentMode,
  AgentProfile,
  AgentTaskView,
  AgentWorkSnapshot,
  AttachmentPreviewPayload,
  OfficePreview,
  OfficeSlideImage,
  OfficeTemplate,
  OfficeTemplateUpload,
  AttachmentRef,
  AuditRecord,
  AuthSessionInfo,
  BotAccessGrant,
  BotSecretView,
  BotTemplateRecipe,
  BotVisibility,
  BatchPromoteMemoriesResponse,
  BotPlacementInput,
  DaemonConfig,
  DaemonDrainResult,
  DaemonReadiness,
  DecisionKind,
  DeliveryMode,
  DepartmentView,
  HookRuleRecord,
  HostDaemonDiagnostics,
  InputAttachmentState,
  McpDoctorReport,
  McpInheritance,
  McpServerStatus,
  MemoryFolderView,
  MemoryRecord,
  MemoryScope,
  MemoryTier,
  MessageAuthor,
  NotificationPreferences,
  NotificationRecord,
  NotificationToast,
  PeerTaskSummary,
  PendingAttachmentSpec,
  PrincipalRecord,
  ProactiveItemActionInput,
  ProactiveMessageRecord,
  ProactivePreferences,
  ProactiveResponseResult,
  ProviderConfig,
  RoutineRecord,
  RoutineTrigger,
  SecurityPreset,
  ServerWorkspaceEntry,
  SessionMeta,
  SkillDocument,
  SkillRecord,
  TeamContextSummaryView,
  ToolCatalogEntry,
  ToolProfilePreviewRequest,
  ToolProfilePreviewResponse,
  ToolEnvMigrationPreview,
  AgentToolBindingView,
  DepartmentToolProfilesView,
  EffectiveTools,
  SaveDepartmentProfileRequest,
  SaveDepartmentProfileResponse,
  SaveAgentToolBindingRequest,
  SaveAgentToolBindingResponse,
  StagedAttachment,
  UserPushEvent,
  WorktreeApplyOutcome,
  WorktreeDiffPayload,
  BotWorkspaceConfig,
  WorkspaceDiagnosticReport,
  ProjectRootEntry,
  DepartmentProjectView,
  ProjectMemberView,
  ProjectChangeSetPreview,
  ProjectPublishResult,
  LegacyWorkspaceMigrationPreview,
  LegacyWorkspaceMigrationResult,
  GitRemoteApprovalView,
  BotConversationView,
  BotConversationDetailView,
  PolicySnapshot,
  SharedEntryView,
  SharedReadResponse,
  WorkflowDefinitionRecord,
  PinnedSharedSpecView,
  RdPipelineResult,
  RdPipelineRunView,
  RdWebhookConfigReceipt,
  WorkflowRunRecord,
  MaintenanceItemRecord,
  RoutineBindingRecord,
  DepartmentDispatchPreview,
  KnowledgeEntryView,
  KnowledgeProposalReceipt,
} from '../../shared/ea-types.js';
import { buildDefaultGroupName } from '../chat-composer-draft-flow/attachments.js';
import type { AppRoute, BotConfigurationTab } from '../../shared/link-registry/index.js';
import { translate } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';
import type { DaemonEndpointSettings } from '../../shared/daemon-endpoint.js';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type { GrokDesktopGlobal } from '../../preload/index.js';
import { getActiveLocale, setActiveLocale, t } from '../i18n/index.js';
import { createNamedStore, useStore } from '../reactive-store/index.js';
import type { MutableStore } from '../reactive-store/index.js';
import { createSidebarUiStore } from '../sidebar-runtime/index.js';
import type { SidebarUiState } from '../sidebar-runtime/index.js';
import { createCoordinatorSource, createPortSession } from '../source-transport/index.js';
import { sessionIsGroup } from '../chat-stage-identity/index.js';
import { planNotificationDelivery } from '../notification-delivery.js';
import { UserNotificationStream } from '../user-notification-stream.js';
import type {
  CoordinatorPortClient,
  CoordinatorSource,
  TransportState,
} from '../source-transport/index.js';
import { deliveryFromReceipt, TranscriptStoreRegistry } from '../transcript-store/index.js';

export type SettingsSectionId =
  'account' | 'models' | 'daemon' | 'appearance' | 'language' | 'security' | 'principals' | 'notifications' | 'office';

export type ActiveModalState =
  | null
  | { kind: 'bot-config'; agentId: string; initialTab?: BotConfigurationTab }
  | { kind: 'brain-doc'; agentId: string; docKind: 'soul' | 'memory' }
  | { kind: 'settings'; section?: SettingsSectionId }
  | { kind: 'infra'; section?: 'mcp' | 'hooks' | 'principals' | 'audit' }
  | { kind: 'command-palette' }
  | { kind: 'create-group' }
  | { kind: 'create-team-bot' };

/**
 * Picks Boro (`kind === 'personal'` / `@boro`) as the logged-in employee's primary personal companion.
 */
export function resolvePrimaryBoroAgent(agents: readonly AgentProfile[]): AgentProfile | null {
  return agents.find((a) => a.kind === 'personal') ?? null;
}

export function resolveTeamEntry(
  agents: readonly AgentProfile[],
  sessions: readonly Pick<SessionMeta, 'agent_id' | 'caller_id' | 'title' | 'session_id' | 'parent_session_id' | 'updated_at_ms'>[],
  principalId: string | undefined,
  leaderId?: string | null,
): string | null {
  const visible = new Set(agents.filter((a) => a.kind !== 'personal').map((a) => a.id));
  const recent = sessions
    .filter((s) => s.agent_id && visible.has(s.agent_id) && principalId && s.caller_id === principalId
      && !s.title.startsWith('[Routine]') && !s.parent_session_id && !s.session_id.startsWith('gw_'))
    .sort((a, b) => b.updated_at_ms - a.updated_at_ms)[0];
  return recent?.agent_id ?? (leaderId && visible.has(leaderId) ? leaderId : null);
}

export interface StateRevisions {
  routines: number;
  memories: number;
  soul: number;
  skills: number;
  secrets: number;
  reviews: number;
  tasks: number;
  artifacts: number;
  integrations: number;
  connectors: number;
  work: number;
  departments: number;
  workflows: number;
  proactiveMessages: number;
  ops: number;
  byAgent: Record<string, number>;
}

export interface ReplyToProactiveTarget {
  messageId: string;
  runId: string;
  stepKey: string;
  sessionId?: string | null;
}

export interface AppStateSnapshot {
  booting: boolean;
  authChecked: boolean;
  authSession: AuthSessionInfo | null;
  errorBanner: string | null;
  transportState: TransportState;
  theme: 'dark' | 'light';
  locale: Locale;
  defaultWorkspace: string;
  activePrincipalId: string;
  principals: PrincipalRecord[];
  daemonStatus: HostDaemonDiagnostics | null;
  daemonConfig: DaemonConfig | null;
  endpointSettings: DaemonEndpointSettings | null;
  agents: AgentProfile[];
  sessions: SessionMeta[];
  departments: DepartmentView[];
  proactiveMessages: ProactiveMessageRecord[];
  replyToProactiveMessage: ReplyToProactiveTarget | null;
  adminOpsOverview: AdminOpsOverview | null;
  selectedAgentId: string | null;
  selectedSessionId: string | null;
  skills: SkillRecord[];
  mcpServers: McpServerStatus[];
  memories: MemoryRecord[];
  routines: RoutineRecord[];
  secrets: BotSecretView[];
  hooks: HookRuleRecord[];
  audits: AuditRecord[];
  worktreeDiff: WorktreeDiffPayload | null;
  worktreeApplyResult: WorktreeApplyOutcome | null;
  activeRepoPeers: PeerTaskSummary[];
  sessionAttachments: Record<string, AttachmentRef[]>;
  notifications: NotificationRecord[];
  unreadNotificationCount: number;
  notificationPreferences: NotificationPreferences | null;
  notificationCenterOpen: boolean;
  notificationToasts: NotificationToast[];
  composingNewChat: boolean;
  composingGroupMode: boolean;
  modal: ActiveModalState;
  stateRevisions: StateRevisions;
  agentWork: { agentId: string; principalId: string; data: AgentWorkSnapshot | null } | null;
}

function getDesktopBridge(): GrokDesktopGlobal {
  if (!window.grokDesktop) {
    throw new Error('window.grokDesktop preload bridge is unavailable.');
  }
  return window.grokDesktop;
}

function upsertSessionList(list: SessionMeta[], item: SessionMeta): SessionMeta[] {
  const idx = list.findIndex((s) => s.session_id === item.session_id);
  if (idx === -1) return [item, ...list];
  const next = [...list];
  next[idx] = item;
  return next.sort((a, b) => b.updated_at_ms - a.updated_at_ms);
}

export class AppRuntime {
  readonly desktop = getDesktopBridge();
  readonly mainRpc = this.desktop.mainRpc;
  readonly transcripts = new TranscriptStoreRegistry();
  /** Public per-account cache slots: `${principalId}::${agentId}`. */
  readonly userBotMemoriesCache: Record<string, MemoryRecord[]> = {};
  readonly teamSummaryCache: Record<string, TeamContextSummaryView> = {};
  private readonly memorySlotCache = new Map<
    string,
    { memories: MemoryRecord[]; summary: TeamContextSummaryView }
  >();
  private agentWorkRequest: { key: string; request: Promise<void> } | null = null;
  private readonly memoryRefreshInFlight = new Set<string>();
  private readonly memoryRefreshPending = new Set<string>();
  private outboxGeneration = 0;
  private clientStreamId: string =
    typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
      ? crypto.randomUUID()
      : `stream_${Date.now()}`;
  private clientSeqCounter = 0;
  private readonly pendingSessionCreates = new Map<string, Promise<SessionMeta>>();
  private readonly sessionSendQueues = new Map<string, Promise<void>>();
  private readonly failedOutboxPayloads = new Map<
    string,
    {
      sessionId: string;
      clientMessageId: string;
      clientStreamId: string;
      clientSeq: number;
      prompt: string;
      stagedAttachments: StagedAttachment[];
      pendingAttachments: PendingAttachmentSpec[];
      uploadedAttachments: AttachmentRef[];
      mentionedAgentIds?: string[];
      author?: MessageAuthor;
      replyToSeq?: number;
      inReplyToMessageId?: string;
      timestampMs?: number;
    }
  >();
  private readonly userStream = new UserNotificationStream(
    (event) => this.handleUserPushEvent(event),
    () => void this.syncNotifications(),
  );
  private readonly toastTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly deliveredNotificationIds = new Set<string>();
  readonly sidebarStore: MutableStore<SidebarUiState> = createSidebarUiStore();
  readonly appStore: MutableStore<AppStateSnapshot> = createNamedStore<AppStateSnapshot>(
    {
      booting: true,
      authChecked: false,
      authSession: null,
      errorBanner: null,
      transportState: 'down',
      theme: 'dark',
      locale: getActiveLocale(),
      defaultWorkspace: '',
      activePrincipalId: 'usr_alice',
      principals: [],
      daemonStatus: null,
      daemonConfig: null,
      endpointSettings: null,
      agents: [],
      sessions: [],
      departments: [],
      proactiveMessages: [],
      replyToProactiveMessage: null,
      adminOpsOverview: null,
      selectedAgentId: null,
      selectedSessionId: null,
      skills: [],
      mcpServers: [],
      memories: [],
      routines: [],
      secrets: [],
      hooks: [],
      audits: [],
      worktreeDiff: null,
      worktreeApplyResult: null,
      activeRepoPeers: [],
      sessionAttachments: {},
      notifications: [],
      unreadNotificationCount: 0,
      notificationPreferences: null,
      notificationCenterOpen: false,
      notificationToasts: [],
      composingNewChat: false,
      composingGroupMode: false,
      agentWork: null,
      stateRevisions: {
        routines: 0,
        memories: 0,
        soul: 0,
        skills: 0,
        secrets: 0,
        reviews: 0,
        tasks: 0,
        artifacts: 0,
        integrations: 0,
        connectors: 0,
        work: 0,
        departments: 0,
        workflows: 0,
        proactiveMessages: 0,
        ops: 0,
        byAgent: {},
      },
      modal: null,
    },
    'app-state',
  );

  private portClient: CoordinatorPortClient | null = null;
  private coordinator: CoordinatorSource | null = null;
  private activeTailSessionId: string | null = null;
  private cleanupFns: Array<() => void> = [];
  private bootPromise: Promise<void> | null = null;

  boot(): Promise<void> {
    if (!this.bootPromise) {
      this.bootPromise = this.runBoot();
    }
    return this.bootPromise;
  }

  private async runBoot(): Promise<void> {
    try {
      const [
        theme,
        locale,
        defaultWorkspace,
        activePrincipalId,
        pinnedAgentIds,
        collapsed,
        endpointSettings,
        daemonStatus,
      ] = await Promise.all([
        this.mainRpc.getThemePreference(),
        this.mainRpc.getLocalePreference(),
        this.mainRpc.getDefaultWorkspace(),
        this.mainRpc.getActivePrincipal(),
        this.mainRpc.getHostPinnedAgents(),
        this.mainRpc.getSidebarCollapsedPref(),
        this.mainRpc.getEndpointSettings(),
        this.mainRpc.getHostDaemonStatus(),
      ]);

      document.documentElement.dataset.theme = theme;
      setActiveLocale(locale);
      this.sidebarStore.update((prev) => ({
        ...prev,
        isCollapsed: collapsed,
        pinnedAgentIds,
      }));
      this.appStore.update((prev) => ({
        ...prev,
        theme,
        locale,
        defaultWorkspace,
        activePrincipalId,
        endpointSettings,
        daemonStatus,
      }));

      this.subscribeMainEvents();
      await this.connectCoordinator();

      if (this.desktop.isSmokeTest) {
        const smokeAuth = await this.mainRpc.loginWithEmployeeId({
          employee_id: 'E1001',
          password: '123456',
          remember_me: false,
        });
        await this.completeLogin(smokeAuth);
        await this.runSmokeSelfCheck(defaultWorkspace);
        return;
      }

      const existingSession = await this.mainRpc.getCurrentAuthSession();
      if (existingSession) {
        await this.completeLogin(existingSession);
      } else {
        this.appStore.update((prev) => ({
          ...prev,
          authSession: null,
          authChecked: true,
        }));
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.setError(msg);
      this.appStore.update((prev) => ({ ...prev, authChecked: true }));
      if (this.desktop.isSmokeTest) {
        this.desktop.notifySmokeReady({ ok: false, error: msg });
      }
    } finally {
      this.appStore.update((prev) => ({ ...prev, booting: false }));
    }
  }

  async saveDaemonEndpoint(input: { daemonUrl: string; authToken: string }) {
    const { serverChanged, ...endpointSettings } = await this.mainRpc.setEndpointSettings(input);
    if (serverChanged && this.appStore.get().authSession) {
      await this.resetWorkspaceForIdentitySwitch();
      this.appStore.update((state) => ({
        ...state,
        activePrincipalId: 'usr_alice',
        principals: [],
        authSession: null,
        modal: null,
        errorBanner: null,
      }));
    }
    const [defaultWorkspace, daemonStatus] = await Promise.all([
      this.mainRpc.getDefaultWorkspace(),
      this.mainRpc.getHostDaemonStatus(),
    ]);
    this.appStore.update((state) => ({ ...state, endpointSettings, defaultWorkspace, daemonStatus }));
    return { ...endpointSettings, serverChanged };
  }

  /** Verifies employee credentials via IPC without leaving `<LoginPage />` before tear-off completes. */
  async authenticateEmployee(input: {
    employee_id: string;
    password: string;
    remember_me: boolean;
  }): Promise<AuthSessionInfo> {
    return this.mainRpc.loginWithEmployeeId(input);
  }

  /** Activates an authenticated employee session in the workspace and hydrates roster/RBAC state. */
  async completeLogin(session: AuthSessionInfo): Promise<void> {
    await this.resetWorkspaceForIdentitySwitch();
    const principals = await this.mainRpc
      .listEnterprisePrincipals()
      .catch(() => [session.principal]);
    this.appStore.update((prev) => ({
      ...prev,
      authSession: session,
      authChecked: true,
      activePrincipalId: session.principal.id,
      principals,
      selectedAgentId: null,
      selectedSessionId: null,
      modal: null,
      errorBanner: null,
    }));
    await this.refreshAll();
    await this.startUserNotifications();
  }

  /** Signs out the current employee session and returns cleanly to `<LoginPage />`. */
  async logout(): Promise<void> {
    this.clearPersistedOutboxForPrincipal(this.currentPrincipalIdForOutbox());
    await this.resetWorkspaceForIdentitySwitch();
    await this.mainRpc.logoutAuthSession();
    this.appStore.update((prev) => ({
      ...prev,
      authSession: null,
      authChecked: true,
      activePrincipalId: 'usr_alice',
      modal: null,
      errorBanner: null,
    }));
  }

  private currentPrincipalIdForOutbox(): string | null {
    const state = this.appStore.get();
    const id = state.authSession?.principal.id || state.activePrincipalId;
    return id && id.trim().length > 0 ? id.trim() : null;
  }

  private pendingOutboxStorageKey(principalId?: string | null): string | null {
    const id = (principalId ?? this.currentPrincipalIdForOutbox())?.trim();
    return id ? `ea:pending-outbound:v1:${id}` : null;
  }

  private getBrowserStorage(): Storage | null {
    try {
      if (typeof window !== 'undefined' && window.localStorage) return window.localStorage;
      if (typeof globalThis !== 'undefined' && 'localStorage' in globalThis) {
        return (globalThis as { localStorage?: Storage }).localStorage ?? null;
      }
    } catch {
      return null;
    }
    return null;
  }

  private persistOutboxForCurrentPrincipal(): void {
    const storage = this.getBrowserStorage();
    const key = this.pendingOutboxStorageKey();
    if (!storage || !key) return;
    const entries = Array.from(this.failedOutboxPayloads.values());
    if (entries.length === 0) {
      try {
        storage.removeItem(key);
      } catch {
        // ignore storage quota / privacy errors
      }
      return;
    }
    try {
      storage.setItem(key, JSON.stringify(entries));
    } catch {
      try {
        // Fallback when base64 payloads exceed localStorage quota: preserve retryable text/metadata.
        const compact = entries.map((entry) => ({
          ...entry,
          stagedAttachments: entry.stagedAttachments.map((att) => ({ ...att, bytesBase64: '' })),
        }));
        storage.setItem(key, JSON.stringify(compact));
      } catch {
        // ignore storage failures
      }
    }
  }

  private clearPersistedOutboxForPrincipal(principalId?: string | null): void {
    const storage = this.getBrowserStorage();
    const key = this.pendingOutboxStorageKey(principalId);
    if (!storage || !key) return;
    try {
      storage.removeItem(key);
    } catch {
      // ignore storage errors
    }
  }

  private restorePersistedOutbox(filterSessionId?: string): void {
    const storage = this.getBrowserStorage();
    const key = this.pendingOutboxStorageKey();
    if (!storage || !key) return;
    let raw: string | null = null;
    try {
      raw = storage.getItem(key);
    } catch {
      return;
    }
    if (!raw) return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    if (!Array.isArray(parsed)) return;

    const sessions = this.appStore.get().sessions;
    let mutated = false;
    for (const candidate of parsed) {
      if (!candidate || typeof candidate !== 'object') continue;
      const entry = candidate as {
        sessionId?: unknown;
        clientMessageId?: unknown;
        clientStreamId?: unknown;
        clientSeq?: unknown;
        prompt?: unknown;
        stagedAttachments?: unknown;
        pendingAttachments?: unknown;
        uploadedAttachments?: unknown;
        mentionedAgentIds?: unknown;
        author?: MessageAuthor;
        replyToSeq?: number;
        inReplyToMessageId?: string;
        timestampMs?: number;
      };
      if (
        typeof entry.sessionId !== 'string' ||
        typeof entry.clientMessageId !== 'string' ||
        typeof entry.clientStreamId !== 'string' ||
        typeof entry.clientSeq !== 'number' ||
        typeof entry.prompt !== 'string'
      ) {
        continue;
      }
      if (filterSessionId && entry.sessionId !== filterSessionId) continue;
      const targetSession = sessions.find((s) => s.session_id === entry.sessionId);
      const transcriptItems = this.transcripts.getOrCreate(entry.sessionId).get().items;
      const retryKey = `${entry.sessionId}::${entry.clientMessageId}`;
      const alreadyOnServer = transcriptItems.some(
        (item) =>
          item.kind === 'user' &&
          item.clientMessageId === entry.clientMessageId &&
          item.deliveryState !== 'failed' &&
          item.deliveryState !== 'sending',
      );
      if (alreadyOnServer) {
        if (this.failedOutboxPayloads.delete(retryKey)) mutated = true;
        continue;
      }
      const normalized = {
        sessionId: entry.sessionId,
        clientMessageId: entry.clientMessageId,
        clientStreamId: entry.clientStreamId,
        clientSeq: entry.clientSeq,
        prompt: entry.prompt,
        stagedAttachments: Array.isArray(entry.stagedAttachments)
          ? (entry.stagedAttachments as StagedAttachment[])
          : [],
        pendingAttachments: Array.isArray(entry.pendingAttachments)
          ? (entry.pendingAttachments as PendingAttachmentSpec[])
          : [],
        uploadedAttachments: Array.isArray(entry.uploadedAttachments)
          ? (entry.uploadedAttachments as AttachmentRef[])
          : [],
        mentionedAgentIds: Array.isArray(entry.mentionedAgentIds)
          ? (entry.mentionedAgentIds as string[])
          : undefined,
        author: entry.author,
        replyToSeq: entry.replyToSeq,
        inReplyToMessageId: entry.inReplyToMessageId,
        timestampMs: typeof entry.timestampMs === 'number' ? entry.timestampMs : Date.now(),
      };
      this.clientSeqCounter = Math.max(this.clientSeqCounter, normalized.clientSeq);
      this.failedOutboxPayloads.set(retryKey, normalized);
      this.transcripts.addOptimisticUserMessage(entry.sessionId, {
        id: `u-in-${normalized.clientMessageId}`,
        kind: 'user',
        prompt: normalized.prompt,
        mode: targetSession?.mode ?? 'execute',
        author: normalized.author,
        mentionedAgentIds: normalized.mentionedAgentIds,
        clientMessageId: normalized.clientMessageId,
        deliveryState: 'failed',
        deliveryError: translate(getActiveLocale(), 'chat.msgFailed'),
        ...(normalized.uploadedAttachments.length > 0
          ? { attachments: normalized.uploadedAttachments }
          : {}),
        ...(normalized.pendingAttachments.length > 0
          ? {
              pendingAttachments: normalized.pendingAttachments.map((p) => ({
                attachmentId: p.attachment_id,
                filename: p.filename,
                mimeType: p.mime_type,
                byteSize: p.byte_size,
                state: 'uploading' as InputAttachmentState,
              })),
            }
          : {}),
        timestampMs: normalized.timestampMs ?? Date.now(),
      });
    }
    if (mutated) {
      this.persistOutboxForCurrentPrincipal();
    }
  }

  /** Clears every account-scoped memory/UI surface before loading another employee. */
  private async resetWorkspaceForIdentitySwitch(): Promise<void> {
    if (this.activeTailSessionId && this.coordinator) {
      await this.coordinator.closeAgentTail(this.activeTailSessionId).catch(() => {});
    }
    this.activeTailSessionId = null;
    this.transcripts.clear();
    this.memorySlotCache.clear();
    for (const key of Object.keys(this.userBotMemoriesCache)) delete this.userBotMemoriesCache[key];
    for (const key of Object.keys(this.teamSummaryCache)) delete this.teamSummaryCache[key];
    this.memoryRefreshInFlight.clear();
    this.memoryRefreshPending.clear();
    this.outboxGeneration += 1;
    this.clientStreamId =
      typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? crypto.randomUUID()
        : `stream_${Date.now()}`;
    this.clientSeqCounter = 0;
    this.pendingSessionCreates.clear();
    this.sessionSendQueues.clear();
    this.failedOutboxPayloads.clear();
    this.userStream.close();
    void this.mainRpc.setUnreadBadgeCount({ count: 0 }).catch(() => {});
    for (const timer of this.toastTimers.values()) clearTimeout(timer);
    this.toastTimers.clear();
    this.deliveredNotificationIds.clear();
    this.appStore.update((prev) => ({
      ...prev,
      agents: [],
      sessions: [],
      departments: [],
      proactiveMessages: [],
      replyToProactiveMessage: null,
      adminOpsOverview: null,
      sessionAttachments: {},
      notifications: [],
      unreadNotificationCount: 0,
      notificationCenterOpen: false,
      notificationToasts: [],
      memories: [],
      routines: [],
      secrets: [],
      audits: [],
      activeRepoPeers: [],
      worktreeDiff: null,
      worktreeApplyResult: null,
      selectedAgentId: null,
      selectedSessionId: null,
      composingNewChat: false,
      composingGroupMode: false,
      modal: null,
      agentWork: null,
      stateRevisions: {
        routines: 0,
        memories: 0,
        soul: 0,
        skills: 0,
        secrets: 0,
        reviews: 0,
        tasks: 0,
        artifacts: 0,
        integrations: 0,
        connectors: 0,
        work: 0,
        departments: 0,
        workflows: 0,
        proactiveMessages: 0,
        ops: 0,
        byAgent: {},
      },
      errorBanner: null,
    }));
  }

  private subscribeMainEvents(): void {
    const unsub = this.mainRpc.subscribe?.({
      'notification-clicked': (raw) => {
        const payload = raw as { id?: string; targetSessionId?: string | null } | null;
        if (!payload?.id) return;
        void this.markNotificationRead(payload.id);
        if (payload.targetSessionId) {
          void this.selectSession(payload.targetSessionId).catch(() => {});
        }
      },
      'open-notification-center': () => {
        this.appStore.update((prev) => ({ ...prev, notificationCenterOpen: true }));
      },
      'notification-preferences-changed': (raw) => {
        this.appStore.update((prev) => ({
          ...prev,
          notificationPreferences: raw as NotificationPreferences,
        }));
      },
      'principal-changed': (raw) => {
        const payload = raw as { principalId?: string } | null;
        const current = this.appStore.get().authSession;
        if (!payload?.principalId || !current) return;
        if (payload.principalId === current.principal.id) {
          this.appStore.update((prev) => ({ ...prev, activePrincipalId: payload.principalId! }));
          void this.refreshRosterAndSessions();
          return;
        }
        // An administrator switched the active principal without a new login. The main process
        // has cleared the old session token, so return to the login page instead of refreshing
        // with a stale transcript/token pair.
        void this.resetWorkspaceForIdentitySwitch().then(() => {
          this.appStore.update((prev) => ({
            ...prev,
            authSession: null,
            authChecked: true,
            activePrincipalId: payload.principalId!,
          }));
        });
      },
      'deep-link': (raw) => {
        if (raw && typeof raw === 'object' && 'kind' in raw) {
          void this.applyAppRoute(raw as AppRoute);
        }
      },
    });
    if (unsub) {
      this.cleanupFns.push(unsub);
    }
  }

  private async connectCoordinator(): Promise<void> {
    const claimed = await new Promise<CoordinatorPortClient>((resolve, reject) => {
      const timer = setTimeout(() => {
        reject(new Error(translate(getActiveLocale(), 'app.errors.coordinatorTimeout')));
      }, 8000);
      const lease = this.desktop.coordinatorBridge.claim({
        onPort(port) {
          clearTimeout(timer);
          resolve(createPortSession(port));
        },
      });
      if (!lease) {
        clearTimeout(timer);
        reject(new Error(translate(getActiveLocale(), 'app.errors.coordinatorRejected')));
        return;
      }
      this.cleanupFns.push(() => lease.release());
      lease.request();
    });

    this.portClient = claimed;
    this.coordinator = createCoordinatorSource(claimed);

    const unsub = claimed.subscribe({
      'coordinator-transport-state': ({ state }) => {
        this.appStore.update((prev) => ({ ...prev, transportState: state }));
      },
      'transcript-event': ({ sessionId, event }) => {
        if (event.msg.type === 'agent_state_changed') {
          this.handleAgentStateChanged(
            event.msg.agent_id,
            event.msg.families,
          );
          return;
        }
        if (sessionId === 'global') return;
        this.transcripts.applyEvent(sessionId, event);
        if (event.msg.type === 'input_consumed' || event.msg.type === 'input_accepted') {
          this.clearConsumedSend(sessionId, event.msg.client_turn_id);
        }
        if (event.msg.type === 'session_configured') {
          const updatedSession = event.msg.session;
          this.appStore.update((prev) => ({
            ...prev,
            sessions: upsertSessionList(prev.sessions, updatedSession),
          }));
        } else if (event.msg.type === 'assistant_attachment_delivered') {
          const attachment = event.msg.attachment;
          this.appStore.update((prev) => {
            const files = prev.sessionAttachments[attachment.session_id] ?? [];
            if (files.some((file) => file.attachment_id === attachment.attachment_id)) return prev;
            return { ...prev, sessionAttachments: { ...prev.sessionAttachments, [attachment.session_id]: [...files, attachment] } };
          });
        } else if (event.msg.type === 'checkpoint_created') {
          if (this.appStore.get().selectedSessionId === sessionId) {
            void this.refreshSelectedSessionArtifacts(sessionId);
          }
        } else if (event.msg.type === 'turn_completed') {
          if (this.appStore.get().selectedSessionId === sessionId) {
            const agentId = this.appStore.get().selectedAgentId;
            if (agentId) void this.refreshAgentInspectorData(agentId);
            void this.refreshSelectedSessionArtifacts(sessionId);
          }
        }
      },
    });
    this.cleanupFns.push(unsub);
    await claimed.ready();
  }

  private async runSmokeSelfCheck(defaultWorkspace: string): Promise<void> {
    const ping = await this.mainRpc.pingMainEdge();
    if (!ping.ok) {
      throw new Error(translate(getActiveLocale(), 'app.errors.rpcPingFailed'));
    }
    const coord = this.requireCoordinator();
    const roster = await coord.getServerAgentRoster();
    if (!Array.isArray(roster.agents)) {
      throw new Error('Coordinator roster missing agents array');
    }
    const boro = roster.agents.find((agent) => agent.kind === 'personal');
    const cfg = await this.mainRpc.getDaemonConfig();
    if (cfg.enterprise?.personal_agent_enabled === false) {
      if (boro || !roster.agents.some((a) => a.kind === 'team_bot')) {
        throw new Error('Personal-off roster check failed');
      }
      const teamBot = roster.agents.find((a) => a.kind === 'team_bot')!;
      const [depts, proactive, ops, botConnectors] = await Promise.all([
        this.mainRpc.listDepartments(),
        this.mainRpc.listProactiveMessages({}),
        this.mainRpc.getAdminOpsOverview(),
        this.mainRpc.listAgentConnectors({ agentId: teamBot.id }),
      ]);
      if (!Array.isArray(depts) || !Array.isArray(proactive) || !ops.inference_pool || !ops.queue_summary) {
        throw new Error('Enterprise P7/P8 API smoke check failed');
      }
      if ('error' in botConnectors || !Array.isArray(botConnectors.connectors)) {
        throw new Error('Team Bot connector check failed in personal-off mode');
      }
    } else {
    if (!boro) throw new Error('Connector smoke test requires a personal Boro');
    const connectors = await this.mainRpc.listAgentConnectors({ agentId: boro.id });
    if ('error' in connectors || !connectors.can_configure || !Array.isArray(connectors.connectors)) {
      throw new Error('Connector smoke test could not load the personal Boro configuration');
    }
    const presets = await this.mainRpc.listMcpPresets();
    if (!presets.some((preset) => preset.id === 'outlook')) {
      throw new Error('Connector smoke test could not load the Outlook preset');
    }
    }
    const targetAgent = boro ?? roster.agents.find((a) => a.kind === 'team_bot');
    if (!targetAgent) throw new Error('Smoke requires an accessible agent');
    const created = await coord.createAgentSession({
      agentId: targetAgent?.id ?? null,
      cwd: defaultWorkspace,
      title: '__smoke__',
    });
    await coord.openAgentTail(created.session_id, 0);
    await coord.deleteSession(created.session_id);

    const nonGroupBots = roster.agents.filter((a) => a.kind !== 'group');
    if (nonGroupBots.length >= 2) {
      const smokeGroup = await this.mainRpc.createGrokBotGroup({
        name: '__smoke_group__',
        member_agent_ids: [nonGroupBots[0].id, nonGroupBots[1].id],
        primary_agent_id: nonGroupBots[0].id,
      });
      const groupSession = await coord.createAgentSession({
        agentId: smokeGroup.id,
        cwd: defaultWorkspace,
        title: '__smoke_group_session__',
      });
      await coord.openAgentTail(groupSession.session_id, 0);
      await coord.deleteSession(groupSession.session_id);
      await this.mainRpc.deleteGrokBotAgent({ agentId: smokeGroup.id });
    }

    // Verify end-to-end attachment upload, listing, preview, and deletion
    const attSess = await coord.createAgentSession({
      agentId: targetAgent?.id ?? null,
      cwd: defaultWorkspace,
      title: '__smoke_att__',
    });
    const uploaded = await coord.uploadSessionAttachment({
      sessionId: attSess.session_id,
      filename: 'smoke-note.txt',
      mimeType: 'text/plain',
      dataBase64: btoa('Smoke Attachment Hello'),
    });
    const attList = await coord.listSessionAttachments(attSess.session_id);
    if (!attList.some((a) => a.attachment_id === uploaded.attachment_id)) {
      throw new Error('Smoke attachment check failed: uploaded file missing in listing');
    }
    const preview = await coord.getAttachmentPreview(attSess.session_id, uploaded.attachment_id);
    if (preview.text_preview !== 'Smoke Attachment Hello') {
      throw new Error('Smoke attachment check failed: preview mismatch');
    }
    await coord.deleteSessionAttachment(attSess.session_id, uploaded.attachment_id);
    await coord.deleteSession(attSess.session_id);

    // Verify 3-tier RBAC across Member (E1003), TeamBotAdmin (E1002), and SystemAdmin (E1001)
    if ((cfg.enterprise?.mode !== 'legacy' && cfg.enterprise?.mode !== 'enterprise') || !cfg.inference) {
      throw new Error('Smoke daemon did not expose a valid enterprise/legacy configuration');
    }
    if (cfg.enterprise.mode === 'enterprise') {
      const readiness = await this.mainRpc.getDaemonReadiness();
      if (!readiness.ready || readiness.deployment_mode !== 'enterprise' || !readiness.enterprise_prerequisites_ok) {
        throw new Error('Smoke daemon enterprise readiness check failed');
      }
    }
    const bobSession = await this.mainRpc.loginWithEmployeeId({
      employee_id: 'E1003',
      password: '123456',
      remember_me: false,
    });
    if (
      bobSession.capabilities.can_configure_system ||
      bobSession.capabilities.can_manage_team_bots
    ) {
      throw new Error('Smoke RBAC check failed: E1003 Member must not hold admin capabilities');
    }
    const projection = await this.mainRpc.getDaemonConfig();
    if (bobSession.server?.negotiated_version !== 2 || projection.provider.base_url ||
        projection.inference || projection.provider.api_key || projection.notification_webhook_url) {
      throw new Error('Smoke capability negotiation or member projection failed');
    }
    let bobConfigDenied = false;
    try {
      await this.mainRpc.updateDaemonConfig(cfg);
    } catch {
      bobConfigDenied = true;
    }
    if (!bobConfigDenied) {
      throw new Error('Smoke RBAC check failed: Member was allowed to call updateDaemonConfig');
    }

    const carolSession = await this.mainRpc.loginWithEmployeeId({
      employee_id: 'E1002',
      password: '123456',
      remember_me: false,
    });
    if (
      carolSession.capabilities.can_configure_system ||
      !carolSession.capabilities.can_manage_team_bots
    ) {
      throw new Error('Smoke RBAC check failed: E1002 capabilities mismatch');
    }
    const aliceSession = await this.mainRpc.loginWithEmployeeId({
      employee_id: 'E1001',
      password: '123456',
      remember_me: false,
    });
    await this.completeLogin(aliceSession);

    // Verify live language switching: catalog, DOM lang/title, React re-render, and persistence.
    const localeChecks = [
      { locale: 'ja-JP' as const, probe: 'グループ' },
      { locale: 'zh-CN' as const, probe: '群聊' },
      { locale: 'en-US' as const, probe: 'Groups' },
    ];
    for (const check of localeChecks) {
      await this.setLocale(check.locale);
      await new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      });
      if (document.documentElement.lang !== check.locale) {
        throw new Error(`Smoke locale check failed: html lang is ${document.documentElement.lang}`);
      }
      if (!document.body.textContent?.includes(check.probe)) {
        throw new Error(`Smoke locale check failed: UI copy for ${check.locale} was not applied`);
      }
      const persisted = await this.mainRpc.getLocalePreference();
      if (persisted !== check.locale) {
        throw new Error(`Smoke locale check failed: ${check.locale} was not persisted`);
      }
    }

    this.desktop.notifySmokeReady({ ok: true });
  }

  private requireCoordinator(): CoordinatorSource {
    if (!this.coordinator) {
      throw new Error(translate(getActiveLocale(), 'app.errors.coordinatorUnavailable'));
    }
    return this.coordinator;
  }

  dispose(): void {
    if (this.activeTailSessionId && this.coordinator) {
      void this.coordinator.closeAgentTail(this.activeTailSessionId).catch(() => {});
    }
    for (const fn of this.cleanupFns) fn();
    this.cleanupFns = [];
    this.portClient?.dispose();
    this.portClient = null;
    this.coordinator = null;
  }

  setError(message: string | null): void {
    this.appStore.update((prev) => ({ ...prev, errorBanner: message }));
  }

  openModal(modal: ActiveModalState): void {
    this.appStore.update((prev) => ({ ...prev, modal }));
  }

  startNewConversation(options?: { groupMode?: boolean }): void {
    this.appStore.update((prev) => ({
      ...prev,
      composingNewChat: true,
      composingGroupMode: Boolean(options?.groupMode),
      modal: null,
    }));
    void this.mainRpc
      .listEnterprisePrincipals()
      .then((principals) => {
        if (principals.length > 0) {
          this.appStore.update((prev) => ({ ...prev, principals }));
        }
      })
      .catch(() => {});
  }

  cancelNewConversation(): void {
    this.appStore.update((prev) => ({
      ...prev,
      composingNewChat: false,
      composingGroupMode: false,
    }));
  }

  setInfoTab(tab: BotConfigurationTab): void {
    this.sidebarStore.update((prev) => ({ ...prev, infoPaneOpen: true, infoTab: tab }));
  }

  toggleInfoPane(): void {
    this.sidebarStore.update((prev) => ({ ...prev, infoPaneOpen: !prev.infoPaneOpen }));
  }

  async toggleSidebarCollapsed(): Promise<void> {
    const next = !this.sidebarStore.get().isCollapsed;
    this.sidebarStore.update((prev) => ({ ...prev, isCollapsed: next }));
    await this.mainRpc.setSidebarCollapsedPref({ collapsed: next });
  }

  async setLocale(next: Locale): Promise<void> {
    setActiveLocale(next);
    this.appStore.update((prev) => ({ ...prev, locale: next }));
    try {
      await this.mainRpc.setLocalePreference({ locale: next });
    } catch (err) {
      this.setError(err instanceof Error ? err.message : String(err));
    }
  }

  async setTheme(next: 'dark' | 'light'): Promise<void> {
    document.documentElement.dataset.theme = next;
    this.appStore.update((prev) => ({ ...prev, theme: next }));
    await this.mainRpc.setThemePreference({ theme: next });
  }

  async toggleTheme(): Promise<void> {
    const next = this.appStore.get().theme === 'dark' ? 'light' : 'dark';
    await this.setTheme(next);
  }

  async togglePinnedAgent(agentId: string): Promise<void> {
    const current = this.sidebarStore.get().pinnedAgentIds;
    const next = current.includes(agentId)
      ? current.filter((id) => id !== agentId)
      : [...current, agentId];
    const saved = await this.mainRpc.setHostPinnedAgents({ pinnedAgentIds: next });
    this.sidebarStore.update((prev) => ({ ...prev, pinnedAgentIds: saved }));
  }

  async applyAppRoute(route: AppRoute): Promise<void> {
    if (route.kind === 'settings') {
      this.openModal({ kind: 'settings', section: 'models' });
      return;
    }
    if (route.kind === 'infra') {
      const { agents, selectedAgentId } = this.appStore.get();
      const agent = agents.find((item) => item.id === selectedAgentId && item.kind !== 'group')
        ?? resolvePrimaryBoroAgent(agents);
      if (agent) this.openModal({ kind: 'bot-config', agentId: agent.id, initialTab: 'connectors' });
      return;
    }
    await this.selectAgent(route.agentId, route.sessionId ?? null);
    if (route.tab) {
      this.openModal({ kind: 'bot-config', agentId: route.agentId, initialTab: route.tab });
    }
  }

  /** Rehydrates auth capabilities, principals and visible catalog after a permission push. */
  async refreshAuthAndCatalog(checkRevocation = false): Promise<void> {
    const token = this.appStore.get().authSession?.session_token;
    const [session, principals] = await Promise.all([
      this.mainRpc.getCurrentAuthSession().catch(() => null),
      this.mainRpc.listEnterprisePrincipals().catch(() => []),
    ]);
    if (this.appStore.get().authSession?.session_token !== token) return;
    if (checkRevocation && token && !session) {
      await this.resetWorkspaceForIdentitySwitch();
      this.appStore.update((prev) => ({ ...prev, authSession: null, authChecked: true, modal: null }));
      return;
    }
    if (session) {
      this.appStore.update((prev) => ({
        ...prev,
        authSession: session,
        principals: principals.length > 0 ? principals : prev.principals,
      }));
    } else if (principals.length > 0) {
      this.appStore.update((prev) => ({ ...prev, principals }));
    }
    await this.refreshAll();
  }

  async refreshAll(): Promise<void> {
    await Promise.all([this.refreshRosterAndSessions(), this.refreshGlobalIntegrations()]);
  }

  async refreshRosterAndSessions(): Promise<void> {
    const coord = this.requireCoordinator();
    const { agents, sessions } = await coord.getServerAgentRoster();
    const prev = this.appStore.get();
    const server = prev.authSession?.server;
    const teamOnly = server?.features.personal_agent_enabled === false;
    const primaryBoro = teamOnly ? null : resolvePrimaryBoroAgent(agents);
    const entry = teamOnly ? resolveTeamEntry(agents, sessions, prev.authSession?.principal.id,
      server.primary_leader_agent_id) : primaryBoro?.id;
    const nextAgentId =
      prev.selectedAgentId && agents.some((a) => a.id === prev.selectedAgentId)
        ? prev.selectedAgentId
        : (entry ?? null);

    const nonRoutineSessions = sessions.filter(
      (s) => s.agent_id === nextAgentId && !s.title.startsWith('[Routine]')
        && (!teamOnly || (s.caller_id === prev.authSession?.principal.id && !s.parent_session_id)),

    );
    let nextSessionId = prev.selectedSessionId;
    if (
      nextSessionId &&
      !sessions.some((s) => s.session_id === nextSessionId && s.agent_id === nextAgentId)
    ) {
      nextSessionId = null;
    }
    if (!nextSessionId && nextAgentId) {
      nextSessionId =
        nonRoutineSessions[0]?.session_id ??
        (teamOnly ? null : sessions.find((s) => s.agent_id === nextAgentId)?.session_id) ??
        null;
    }

    this.appStore.update((s) => ({
      ...s,
      agents,
      sessions,
      selectedAgentId: nextAgentId,
      composingNewChat: teamOnly && !nextAgentId ? true : s.composingNewChat,
      selectedSessionId: nextSessionId,
    }));

    // Automatically ensure a continuous 1:1 conversation exists for Boro without requiring "+ New Thread".
    if (
      !nextSessionId &&
      primaryBoro &&
      nextAgentId === primaryBoro.id &&
      !this.desktop.isSmokeTest
    ) {
      const created = await coord.createAgentSession({
        agentId: primaryBoro.id,
        cwd: '',
        title: 'Boro',
        mode: 'execute',
        security: primaryBoro.default_security ?? 'auto_safe',
        useWorktree: false,
      });
      this.appStore.update((s) => ({
        ...s,
        sessions: upsertSessionList(s.sessions, created),
        selectedSessionId: created.session_id,
      }));
      nextSessionId = created.session_id;
    }

    this.restorePersistedOutbox();
    if (nextAgentId) {
      await this.refreshAgentInspectorData(nextAgentId);
    }
    if (nextSessionId) {
      await this.attachSessionTail(nextSessionId);
    }
  }

  async refreshGlobalIntegrations(): Promise<void> {
    const workspaceCwd = this.appStore.get().defaultWorkspace || undefined;
    const [mcpServers, skills, hooks, daemonConfig, daemonStatus] = await Promise.all([
      this.mainRpc.listMcpServers(),
      this.mainRpc.listSkillsCatalog({ workspace_cwd: workspaceCwd }),
      this.mainRpc.listLifecycleHooks(),
      this.mainRpc.getDaemonConfig().catch(() => null),
      this.mainRpc.getHostDaemonStatus(),
    ]);
    this.appStore.update((prev) => ({
      ...prev,
      mcpServers,
      skills,
      hooks,
      daemonConfig,
      daemonStatus,
    }));
    await Promise.all([
      this.refreshDepartments().catch(() => []),
      this.refreshProactiveMessages().catch(() => []),
    ]);
  }

  async refreshDepartments(): Promise<DepartmentView[]> {
    const list = await this.mainRpc.listDepartments?.().catch(() => null);
    if (!list) return [];
    this.appStore.update((prev) => ({ ...prev, departments: list }));
    return list;
  }

  async refreshProactiveMessages(input?: {
    reply_state?: string;
    status?: string;
    department_id?: string;
    limit?: number;
  }): Promise<ProactiveMessageRecord[]> {
    const replyState = input?.reply_state ?? input?.status;
    const list =
      (await this.mainRpc
        .listProactiveMessages?.({
          ...(input?.limit !== undefined ? { limit: input.limit } : {}),
          ...(replyState ? { reply_state: replyState } : {}),
          ...(input?.department_id ? { department_id: input.department_id } : {}),
        })
        .catch(() => null)) ?? null;
    if (!list) return [];
    this.appStore.update((prev) => ({ ...prev, proactiveMessages: list }));
    return list;
  }

  async refreshAdminOpsOverview(): Promise<AdminOpsOverview | null> {
    const overview = await this.mainRpc.getAdminOpsOverview?.().catch(() => null);
    if (!overview) return null;
    this.appStore.update((prev) => ({ ...prev, adminOpsOverview: overview }));
    return overview;
  }

  async getDaemonReadiness(): Promise<DaemonReadiness | null> {
    return (await this.mainRpc.getDaemonReadiness?.().catch(() => null)) ?? null;
  }

  async setDaemonDrain(draining: boolean): Promise<DaemonDrainResult> {
    const res = await this.mainRpc.setDaemonDrain({ draining });
    await this.refreshAdminOpsOverview().catch(() => null);
    return res;
  }

  async getProactivePreferences(): Promise<ProactivePreferences | null> {
    return (await this.mainRpc.getProactivePreferences?.().catch(() => null)) ?? null;
  }

  async updateProactivePreferences(prefs: ProactivePreferences): Promise<ProactivePreferences> {
    return this.mainRpc.updateProactivePreferences(prefs);
  }

  setReplyToProactiveMessage(target: ReplyToProactiveTarget | null): void {
    this.appStore.update((prev) => ({ ...prev, replyToProactiveMessage: target }));
  }

  async respondToProactiveMessage(
    messageId: string,
    body: {
      reply_text: string;
      response_key?: string;
      action?: string;
      expected_revision?: number;
      selected_item_keys?: string[];
      item_actions?: ProactiveItemActionInput[];
      session_id?: string;
    },
  ): Promise<ProactiveResponseResult | null> {
    const result = (await this.mainRpc.respondProactiveMessage?.({ messageId, ...body })) ?? null;
    await this.refreshProactiveMessages().catch(() => []);
    return result;
  }

  async refreshAgentRoutines(agentId: string): Promise<RoutineRecord[]> {
    const coord = this.requireCoordinator();
    const routines = await coord.getAgentAutomations(agentId);
    const latest = this.appStore.get();
    const modalBotId =
      latest.modal && latest.modal.kind === 'bot-config' ? latest.modal.agentId : null;
    if (latest.selectedAgentId === agentId || modalBotId === agentId) {
      this.appStore.update((prev) => ({ ...prev, routines }));
    }
    return routines;
  }

  async refreshAgentInspectorData(agentId: string): Promise<void> {
    const coord = this.requireCoordinator();
    const snapshot = this.appStore.get();
    const activeSession = snapshot.sessions.find(
      (s) => s.session_id === snapshot.selectedSessionId && s.agent_id === agentId,
    );
    const workspaceCwd = activeSession?.department_id ? activeSession.cwd : undefined;
    const [routines, memories, secrets] = await Promise.all([
      coord.getAgentAutomations(agentId),
      this.mainRpc.listGrokBotMemories({
        agentId,
        workspace_cwd: workspaceCwd,
      }),
      this.mainRpc.listGrokBotSecrets({ agentId }).catch(() => []),
    ]);
    if (this.appStore.get().selectedAgentId === agentId) {
      this.appStore.update((prev) => ({ ...prev, routines, memories, secrets }));
    }
  }

  private async attachSessionTail(sessionId: string): Promise<void> {
    const coord = this.requireCoordinator();
    if (this.activeTailSessionId && this.activeTailSessionId !== sessionId) {
      await coord.closeAgentTail(this.activeTailSessionId).catch(() => {});
    }
    this.activeTailSessionId = sessionId;
    const store = this.transcripts.getOrCreate(sessionId);
    await coord.openAgentTail(sessionId, store.get().maxSeq);
    this.restorePersistedOutbox(sessionId);
    await this.refreshSelectedSessionArtifacts(sessionId);
  }

  async refreshSelectedSessionArtifacts(sessionId: string): Promise<void> {
    const coord = this.requireCoordinator();
    const session = this.appStore.get().sessions.find((s) => s.session_id === sessionId);
    const repoCwd =
      session?.source_repo_cwd || session?.cwd || this.appStore.get().defaultWorkspace;
    const [checkpoints, diff, attachments, peers] = await Promise.all([
      coord.getSessionCheckpoints(sessionId).catch(() => []),
      coord.getSessionWorktreeDiff(sessionId).catch(() => null),
      coord.listSessionAttachments(sessionId).catch(() => []),
      repoCwd ? coord.getRepoActiveClaims(repoCwd, sessionId).catch(() => []) : Promise.resolve([]),
    ]);
    const store = this.transcripts.getOrCreate(sessionId);
    store.update((prev) => ({ ...prev, checkpoints }));
    this.appStore.update((prev) => ({
      ...prev,
      ...(prev.selectedSessionId === sessionId
        ? { worktreeDiff: diff, activeRepoPeers: peers }
        : {}),
      sessionAttachments: {
        ...prev.sessionAttachments,
        [sessionId]: attachments,
      },
    }));
  }

  async refreshRepoActiveClaims(
    repoCwd?: string,
    excludeSessionId?: string,
  ): Promise<PeerTaskSummary[]> {
    const targetCwd = repoCwd || this.appStore.get().defaultWorkspace;
    if (!targetCwd || !this.coordinator) return [];
    const peers = await this.coordinator
      .getRepoActiveClaims(targetCwd, excludeSessionId)
      .catch(() => []);
    this.appStore.update((prev) => ({ ...prev, activeRepoPeers: peers }));
    return peers;
  }

  async applySessionWorktree(sessionId: string, dryRun = false): Promise<WorktreeApplyOutcome> {
    const outcome = await this.requireCoordinator().applySessionWorktree(sessionId, dryRun);
    this.appStore.update((prev) => ({ ...prev, worktreeApplyResult: outcome }));
    if (outcome.applied) {
      await this.refreshSelectedSessionArtifacts(sessionId);
    }
    return outcome;
  }

  async refreshSessionAttachments(sessionId: string): Promise<AttachmentRef[]> {
    const list = await this.requireCoordinator().listSessionAttachments(sessionId);
    this.appStore.update((prev) => ({
      ...prev,
      sessionAttachments: {
        ...prev.sessionAttachments,
        [sessionId]: list,
      },
    }));
    return list;
  }

  async getOfficePreview(sessionId: string, attachmentId: string): Promise<OfficePreview> {
    const preview = await this.requireCoordinator().getOfficePreview(sessionId, attachmentId);
    if (preview.kind === 'slide_image') throw new Error('Unexpected slide image response');
    return preview;
  }

  async getOfficeSlideImage(sessionId: string, attachmentId: string, page: number): Promise<string | null> {
    const preview: OfficePreview | OfficeSlideImage = await this.requireCoordinator().getOfficePreview(sessionId, attachmentId, page);
    return preview.kind === 'slide_image' ? preview.image_data_url : null;
  }

  listOfficeTemplates(): Promise<OfficeTemplate[]> {
    return this.requireCoordinator().listOfficeTemplates();
  }

  uploadOfficeTemplate(args: OfficeTemplateUpload): Promise<OfficeTemplate> {
    return this.requireCoordinator().uploadOfficeTemplate(args);
  }

  deleteOfficeTemplate(id: string): Promise<{ deleted: boolean }> {
    return this.requireCoordinator().deleteOfficeTemplate(id);
  }

  async getAttachmentPreview(
    sessionId: string,
    attachmentId: string,
  ): Promise<AttachmentPreviewPayload> {
    return this.requireCoordinator().getAttachmentPreview(sessionId, attachmentId);
  }

  async downloadAttachment(
    sessionId: string,
    attachmentId: string,
    suggestedName?: string,
  ): Promise<{ saved: boolean; savedPath?: string }> {
    return this.mainRpc.saveAttachmentToDisk({ sessionId, attachmentId, suggestedName });
  }

  async selectAgent(agentId: string, preferredSessionId?: string | null): Promise<void> {
    const state = this.appStore.get();
    const sessions = state.sessions;
    const agent = state.agents.find((a) => a.id === agentId);
    const callerId = state.authSession?.principal.id;
    const agentSessions = sessions.filter(
      (s) =>
        s.agent_id === agentId &&
        !s.parent_session_id &&
        !s.task_id &&
        (!callerId || !s.caller_id || s.caller_id === callerId),
    );
    const nextSessionId =
      preferredSessionId !== undefined
        ? preferredSessionId
        : (agent?.viewer_session_id ?? agentSessions[0]?.session_id ?? null);

    this.appStore.update((prev) => ({
      ...prev,
      selectedAgentId: agentId,
      selectedSessionId: nextSessionId,
      worktreeDiff: null,
      worktreeApplyResult: null,
      composingNewChat: false,
    }));

    await this.refreshAgentInspectorData(agentId);
    if (nextSessionId) {
      await this.attachSessionTail(nextSessionId);
    } else if (this.activeTailSessionId && this.coordinator) {
      await this.coordinator.closeAgentTail(this.activeTailSessionId).catch(() => {});
      this.activeTailSessionId = null;
    }
  }

  async selectSession(sessionId: string): Promise<void> {
    const session = this.appStore.get().sessions.find((s) => s.session_id === sessionId);
    const agentId = session?.agent_id ?? this.appStore.get().selectedAgentId;
    this.appStore.update((prev) => ({
      ...prev,
      selectedAgentId: agentId,
      selectedSessionId: sessionId,
      worktreeDiff: null,
      worktreeApplyResult: null,
      composingNewChat: false,
    }));
    await this.attachSessionTail(sessionId);
    if (agentId) {
      await this.refreshAgentInspectorData(agentId);
    }
  }

  async switchPrincipal(principalId: string): Promise<void> {
    // Close the old employee's user stream before the token/principal switch so no notification
    // or cache slot can bleed into the next account.
    this.userStream.close();
    this.appStore.update((prev) => ({
      ...prev,
      notifications: [],
      unreadNotificationCount: 0,
      notificationToasts: [],
    }));
    void this.mainRpc.setUnreadBadgeCount({ count: 0 }).catch(() => {});
    this.outboxGeneration += 1;
    this.clientSeqCounter = 0;
    this.sessionSendQueues.clear();
    this.failedOutboxPayloads.clear();
    this.transcripts.clear();
    await this.mainRpc.setActivePrincipal({ principalId });
    this.appStore.update((prev) => ({ ...prev, activePrincipalId: principalId }));
    await this.refreshRosterAndSessions();
  }

  async listServerWorkspaces(): Promise<ServerWorkspaceEntry[]> {
    return this.requireCoordinator().listServerWorkspaces();
  }

  async createSession(input: {
    agentId: string;
    cwd?: string;
    title?: string;
    mode?: AgentMode;
    security?: SecurityPreset;
    useWorktree?: boolean;
    projectId?: string;
  }): Promise<SessionMeta> {
    const created = await this.requireCoordinator().createAgentSession({
      agentId: input.agentId,
      cwd: input.cwd ?? '',
      title: input.title || null,
      mode: input.mode,
      security: input.security,
      useWorktree: input.useWorktree,
      projectId: input.projectId,
    });
    this.appStore.update((prev) => ({
      ...prev,
      sessions: upsertSessionList(prev.sessions, created),
      selectedAgentId: input.agentId,
      selectedSessionId: created.session_id,
      modal: null,
    }));
    await this.attachSessionTail(created.session_id);
    await this.refreshAgentInspectorData(input.agentId);
    return created;
  }

  async renameSession(sessionId: string, title: string): Promise<void> {
    const trimmed = title.trim();
    if (!trimmed) return;
    const updated = await this.requireCoordinator().renameSession(sessionId, trimmed);
    this.appStore.update((prev) => ({
      ...prev,
      sessions: upsertSessionList(prev.sessions, updated),
    }));
  }

  async deleteSession(sessionId: string): Promise<void> {
    await this.requireCoordinator().deleteSession(sessionId);
    if (this.activeTailSessionId === sessionId) {
      this.activeTailSessionId = null;
    }
    this.transcripts.delete(sessionId);
    const state = this.appStore.get();
    const remaining = state.sessions.filter((s) => s.session_id !== sessionId);
    const nextSessionId =
      state.selectedSessionId === sessionId
        ? (remaining.find((s) => s.agent_id === state.selectedAgentId)?.session_id ?? null)
        : state.selectedSessionId;

    this.appStore.update((prev) => ({
      ...prev,
      sessions: remaining,
      selectedSessionId: nextSessionId,
      worktreeDiff: nextSessionId ? prev.worktreeDiff : null,
    }));
    if (nextSessionId) {
      await this.attachSessionTail(nextSessionId);
    }
  }

  private resolveOrCreateSessionForSend(
    gen: number,
    options?: {
      preferredSessionId?: string;
      targetAgentId?: string;
      workspaceCwd?: string;
    },
  ): Promise<SessionMeta> | { immediateSessionId: string } {
    const state = this.appStore.get();
    const preferredSessionValid = Boolean(
      options?.preferredSessionId &&
        state.sessions.some((s) => s.session_id === options.preferredSessionId),
    );
    const existingSelected = preferredSessionValid
      ? options!.preferredSessionId!
      : state.selectedSessionId;
    if (existingSelected && (!options?.targetAgentId || preferredSessionValid)) {
      return { immediateSessionId: existingSelected };
    }

    const targetId = options?.targetAgentId ?? state.selectedAgentId;
    const teamFallbackId = resolveTeamEntry(
      state.agents,
      state.sessions,
      state.authSession?.principal.id,
      state.authSession?.server?.primary_leader_agent_id,
    );
    const agent =
      state.agents.find((a) => a.id === targetId) ??
      resolvePrimaryBoroAgent(state.agents) ??
      (teamFallbackId ? state.agents.find((a) => a.id === teamFallbackId) : undefined);
    if (!agent) {
      throw new Error(translate(getActiveLocale(), 'app.errors.boroUnavailable'));
    }
    const callerId = state.authSession?.principal.id ?? state.activePrincipalId;
    const ownSessions = state.sessions.filter(
      (s) =>
        s.agent_id === agent.id &&
        !s.title.startsWith('[Routine]') &&
        !s.parent_session_id &&
        !s.task_id &&
        (!callerId || !s.caller_id || s.caller_id === callerId),
    );
    const existing = agent.viewer_session_id
      ? ownSessions.find((s) => s.session_id === agent.viewer_session_id)
      : ownSessions[0];
    if (existing) {
      if (!existingSelected || existingSelected !== existing.session_id) {
        void this.selectSession(existing.session_id).catch(() => {});
      }
      return { immediateSessionId: existing.session_id };
    }

    const createKey = `${callerId}::${agent.id}::${options?.workspaceCwd ?? ''}`;
    const inFlight = this.pendingSessionCreates.get(createKey);
    if (inFlight) {
      return inFlight;
    }
    const promise = this.createSession({
      agentId: agent.id,
      cwd: options?.workspaceCwd ?? '',
      title: agent.name,
      mode: agent.kind === 'group' ? agent.default_mode : 'execute',
      security: agent.default_security,
      useWorktree: false,
    }).finally(() => {
      if (this.outboxGeneration === gen) {
        this.pendingSessionCreates.delete(createKey);
      }
    });
    this.pendingSessionCreates.set(createKey, promise);
    return promise;
  }

  private enqueueSessionSend<T>(sessionId: string, fn: () => Promise<T>): Promise<T> {
    const prev = this.sessionSendQueues.get(sessionId) ?? Promise.resolve();
    const next = prev.catch(() => {}).then(fn);
    const tail = next.then(
      () => undefined,
      () => undefined,
    );
    this.sessionSendQueues.set(sessionId, tail);
    void tail.then(() => {
      if (this.sessionSendQueues.get(sessionId) === tail) {
        this.sessionSendQueues.delete(sessionId);
      }
    });
    return next;
  }

  private uploadPendingAttachmentsInBackground(
    gen: number,
    coord: CoordinatorSource,
    sessionId: string,
    clientMessageId: string,
    staged: StagedAttachment[],
    specs: PendingAttachmentSpec[],
    uploadedStore: AttachmentRef[],
  ): void {
    if (staged.length === 0 || !coord.markInputAttachmentReady) return;
    staged.forEach((item, index) => {
      const spec = specs[index];
      if (!spec) return;
      void (async () => {
        try {
          const uploaded = await coord.uploadSessionAttachment({
            sessionId,
            filename: item.filename,
            mimeType: item.mimeType,
            dataBase64: item.bytesBase64,
          });
          if (this.outboxGeneration !== gen) return;
          uploadedStore.push(uploaded);
          await this.refreshSessionAttachments(sessionId).catch(() => {});
          if (this.outboxGeneration !== gen) return;
          await coord.markInputAttachmentReady!({
            sessionId,
            clientMessageId,
            attachmentId: spec.attachment_id,
            state: 'ready',
            attachment: uploaded,
          });
        } catch (err) {
          if (this.outboxGeneration !== gen) return;
          const message = err instanceof Error ? err.message : String(err);
          await coord.markInputAttachmentReady!({
            sessionId,
            clientMessageId,
            attachmentId: spec.attachment_id,
            state: 'failed',
            error: message,
          }).catch(() => {});
        }
      })();
    });
  }

  async sendOrCreateAndSend(
    prompt: string,
    options?: {
      mentionedAgentIds?: string[];
      stagedAttachments?: StagedAttachment[];
      targetAgentId?: string;
      workspaceCwd?: string;
      replyToSeq?: number;
      inReplyToMessageId?: string;
      preferredSessionId?: string;
      deliveryMode?: DeliveryMode;
    },
  ): Promise<void> {
    const text = prompt.trim();
    const staged = options?.stagedAttachments ?? [];
    if (!text && staged.length === 0) return;

    const coord = this.requireCoordinator();
    const gen = this.outboxGeneration;
    const streamId = this.clientStreamId;
    const seq = ++this.clientSeqCounter;
    const clientMessageId =
      typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? `msg_${crypto.randomUUID()}`
        : `msg_${Date.now()}_${seq}`;
    const pendingAttachments: PendingAttachmentSpec[] = staged.map((item, idx) => ({
      attachment_id: item.localId || `att_${clientMessageId}_${idx}`,
      filename: item.filename,
      mime_type: item.mimeType,
      byte_size: item.byteSize,
    }));

    const initState = this.appStore.get();
    const activePrincipal =
      initState.authSession?.principal ??
      initState.principals.find((p) => p.id === initState.activePrincipalId);
    const author: MessageAuthor | undefined = activePrincipal
      ? {
          kind: 'human',
          principal_id: activePrincipal.id,
          display_name: activePrincipal.display_name,
        }
      : undefined;

    const sessionResolution = this.resolveOrCreateSessionForSend(gen, {
      preferredSessionId: options?.preferredSessionId,
      targetAgentId: options?.targetAgentId,
      workspaceCwd: options?.workspaceCwd,
    });
    const sessionId =
      'immediateSessionId' in sessionResolution
        ? sessionResolution.immediateSessionId
        : (await sessionResolution).session_id;
    if (this.outboxGeneration !== gen) return;

    const freshState = this.appStore.get();
    const targetSession = freshState.sessions.find((s) => s.session_id === sessionId);
    const isGroup = sessionIsGroup(targetSession);
    const activeProactiveTarget = freshState.replyToProactiveMessage;
    const inReplyToMessageId =
      options?.inReplyToMessageId ??
      (activeProactiveTarget &&
      (!activeProactiveTarget.sessionId || activeProactiveTarget.sessionId === sessionId)
        ? activeProactiveTarget.messageId
        : undefined);
    if (inReplyToMessageId) {
      this.appStore.update((prev) => ({ ...prev, replyToProactiveMessage: null }));
    }

    const supportsBackgroundAttachments =
      !isGroup && !inReplyToMessageId && Boolean(coord.markInputAttachmentReady);
    this.transcripts.addOptimisticUserMessage(sessionId, {
      id: `u-in-${clientMessageId}`,
      kind: 'user',
      prompt: text,
      mode: targetSession?.mode ?? 'execute',
      author,
      mentionedAgentIds: options?.mentionedAgentIds,
      clientMessageId,
      deliveryState: staged.length > 0 ? 'uploading' : 'sending',
      ...(pendingAttachments.length > 0
        ? {
            pendingAttachments: pendingAttachments.map((p) => ({
              attachmentId: p.attachment_id,
              filename: p.filename,
              mimeType: p.mime_type,
              byteSize: p.byte_size,
              state: 'uploading' as InputAttachmentState,
            })),
          }
        : {}),
      timestampMs: Date.now(),
    });

    const isLegacyBusyServer =
      freshState.authSession?.server?.continuous_chat_v1 === false &&
      this.transcripts.getOrCreate(sessionId).get().turnActive;
    const retryKey = `${sessionId}::${clientMessageId}`;
    const uploadedAttachments: AttachmentRef[] = [];
    this.failedOutboxPayloads.set(retryKey, {
      sessionId,
      clientMessageId,
      clientStreamId: streamId,
      clientSeq: seq,
      prompt: text,
      stagedAttachments: staged,
      pendingAttachments,
      uploadedAttachments,
      mentionedAgentIds: options?.mentionedAgentIds,
      author,
      replyToSeq: options?.replyToSeq,
      inReplyToMessageId,
      timestampMs: Date.now(),
    });
    this.persistOutboxForCurrentPrincipal();

    if (isLegacyBusyServer) {
      const msg = translate(getActiveLocale(), 'chat.msgServerUpgradeRequired');
      this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
        deliveryState: 'failed',
        deliveryReasonCode: 'server_upgrade_required',
        deliveryError: msg,
      });
      return;
    }

    await this.enqueueSessionSend(sessionId, async () => {
      if (this.outboxGeneration !== gen) return;
      try {
        let syncUploadedRefs: AttachmentRef[] = [];
        if (staged.length > 0 && !supportsBackgroundAttachments) {
          syncUploadedRefs = await Promise.all(
            staged.map((item) =>
              coord.uploadSessionAttachment({
                sessionId,
                filename: item.filename,
                mimeType: item.mimeType,
                dataBase64: item.bytesBase64,
              }),
            ),
          );
          if (this.outboxGeneration !== gen) return;
          uploadedAttachments.push(...syncUploadedRefs);
          await this.refreshSessionAttachments(sessionId).catch(() => {});
        }

        if (supportsBackgroundAttachments && staged.length > 0) {
          this.uploadPendingAttachmentsInBackground(
            gen,
            coord,
            sessionId,
            clientMessageId,
            staged,
            pendingAttachments,
            uploadedAttachments,
          );
        }

        const receipt = await coord.sendPrompt(sessionId, text, {
          clientMessageId,
          clientStreamId: streamId,
          clientSeq: seq,
          pendingAttachments: supportsBackgroundAttachments ? pendingAttachments : undefined,
          mentionedAgentIds: options?.mentionedAgentIds,
          author,
          attachments: syncUploadedRefs.length > 0 ? syncUploadedRefs : undefined,
          replyToSeq: options?.replyToSeq,
          ...(inReplyToMessageId ? { inReplyToMessageId } : {}),
        });
        if (this.outboxGeneration !== gen) return;

        if (this.clearConsumedSend(sessionId, clientMessageId)) return;
        if (receipt && receipt.accepted === false) {
          this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
            deliveryState: 'failed',
            deliveryReasonCode: receipt.reason_code ?? null,
            deliveryError:
              receipt.error ?? translate(getActiveLocale(), 'chat.msgFailed'),
          });
          return;
        }

        this.failedOutboxPayloads.delete(retryKey);
        this.persistOutboxForCurrentPrincipal();
        this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
          ...(receipt?.server_seq ? { serverSeq: receipt.server_seq } : {}),
          ...(syncUploadedRefs.length > 0 ? { attachments: syncUploadedRefs } : {}),
          deliveryState: deliveryFromReceipt(receipt?.state, receipt?.reason_code,
            supportsBackgroundAttachments && staged.length > 0),
          deliveryReasonCode: receipt?.reason_code ?? null,
          deliveryError: receipt?.error ?? null,
        });
      } catch (err) {
        if (this.outboxGeneration !== gen || this.clearConsumedSend(sessionId, clientMessageId)) return;
        const message = err instanceof Error ? err.message : String(err);
        this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
          deliveryState: 'failed',
          deliveryError: message,
        });
      }
    });
  }

  // The stream may acknowledge consumption before the send RPC responds or times out.
  // A consumed message must not reappear in the persisted retry outbox.
  private clearConsumedSend(sessionId: string, clientMessageId: string): boolean {
    const consumed = this.transcripts.getOrCreate(sessionId).get().items.some(
      item => item.kind === 'user' && item.clientMessageId === clientMessageId && item.deliveryState === 'consumed',
    );
    if (consumed && this.failedOutboxPayloads.delete(`${sessionId}::${clientMessageId}`)) {
      this.persistOutboxForCurrentPrincipal();
    }
    return consumed;
  }

  canRetryContinuousMessage(sessionId: string, clientMessageId: string): boolean {
    return this.failedOutboxPayloads.has(`${sessionId}::${clientMessageId}`);
  }

  async retryContinuousMessage(sessionId: string, clientMessageId: string): Promise<void> {
    const retryKey = `${sessionId}::${clientMessageId}`;
    const entry = this.failedOutboxPayloads.get(retryKey);
    if (!entry || this.clearConsumedSend(sessionId, clientMessageId)) return;
    const coord = this.requireCoordinator();
    const gen = this.outboxGeneration;
    this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
      deliveryState: 'sending',
      deliveryReasonCode: null,
      deliveryError: null,
    });
    await this.enqueueSessionSend(sessionId, async () => {
      if (this.outboxGeneration !== gen) return;
      try {
        const supportsBackgroundAttachments =
          !entry.inReplyToMessageId && Boolean(coord.markInputAttachmentReady);
        let readyAttachments = [...entry.uploadedAttachments];
        if (
          entry.stagedAttachments.length > 0 &&
          readyAttachments.length < entry.stagedAttachments.length &&
          !supportsBackgroundAttachments
        ) {
          readyAttachments = await Promise.all(
            entry.stagedAttachments.map((item) =>
              coord.uploadSessionAttachment({
                sessionId,
                filename: item.filename,
                mimeType: item.mimeType,
                dataBase64: item.bytesBase64,
              }),
            ),
          );
          if (this.outboxGeneration !== gen) return;
          entry.uploadedAttachments = readyAttachments;
        }
        const receipt = await coord.sendPrompt(sessionId, entry.prompt, {
          clientMessageId: entry.clientMessageId,
          clientStreamId: entry.clientStreamId,
          clientSeq: entry.clientSeq,
          pendingAttachments: supportsBackgroundAttachments ? entry.pendingAttachments : undefined,
          mentionedAgentIds: entry.mentionedAgentIds,
          author: entry.author,
          attachments: readyAttachments.length > 0 ? readyAttachments : undefined,
          replyToSeq: entry.replyToSeq,
          ...(entry.inReplyToMessageId ? { inReplyToMessageId: entry.inReplyToMessageId } : {}),
        });
        if (this.outboxGeneration !== gen) return;
        if (receipt && receipt.accepted === false) {
          if (this.clearConsumedSend(sessionId, clientMessageId)) return;
          this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
            deliveryState: 'failed',
            deliveryReasonCode: receipt.reason_code ?? null,
            deliveryError:
              receipt.error ?? translate(getActiveLocale(), 'chat.msgFailed'),
          });
          return;
        }
        if (
          supportsBackgroundAttachments &&
          entry.stagedAttachments.length > 0 &&
          entry.uploadedAttachments.length === 0
        ) {
          this.uploadPendingAttachmentsInBackground(
            gen,
            coord,
            sessionId,
            clientMessageId,
            entry.stagedAttachments,
            entry.pendingAttachments,
            entry.uploadedAttachments,
          );
        }
        if (this.clearConsumedSend(sessionId, clientMessageId)) return;
        this.failedOutboxPayloads.delete(retryKey);
        this.persistOutboxForCurrentPrincipal();
        this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
          ...(receipt?.server_seq ? { serverSeq: receipt.server_seq } : {}),
          deliveryState: deliveryFromReceipt(receipt?.state, receipt?.reason_code,
            supportsBackgroundAttachments && entry.uploadedAttachments.length < entry.stagedAttachments.length),
          deliveryReasonCode: receipt?.reason_code ?? null,
          deliveryError: null,
        });
      } catch (err) {
        if (this.outboxGeneration !== gen || this.clearConsumedSend(sessionId, clientMessageId)) return;
        const message = err instanceof Error ? err.message : String(err);
        this.transcripts.updateOptimisticUserMessage(sessionId, clientMessageId, {
          deliveryState: 'failed',
          deliveryError: message,
        });
      }
    });
  }

  /**
   * Launches a 1:1 conversation or a multi-bot Group Chat from Grok Bot's inline `To:` composer,
   * optionally uploading staged files and sending the opening message atomically.
   */
  async launchConversationFromComposer(input: {
    recipientAgentIds: string[];
    recipientHumanIds?: string[];
    groupName?: string;
    primaryAgentId?: string | null;
    visibility?: BotVisibility;
    prompt: string;
    stagedAttachments?: StagedAttachment[];
    workspaceCwd?: string;
  }): Promise<void> {
    const state = this.appStore.get();
    const humanIds = Array.from(
      new Set(
        [state.activePrincipalId, ...(input.recipientHumanIds ?? [])].filter(
          (id): id is string => Boolean(id),
        ),
      ),
    );
    let ids = Array.from(new Set(input.recipientAgentIds)).filter(Boolean);
    if (ids.length === 0 && (input.recipientHumanIds?.length ?? 0) > 0) {
      const boroId = resolvePrimaryBoroAgent(state.agents)?.id;
      if (boroId) ids = [boroId];
    }
    if (ids.length === 0) return;
    const isGroup = this.appStore.get().composingGroupMode
      || ids.length >= 2
      || (input.recipientHumanIds?.length ?? 0) >= 1;
    if (!isGroup) {
      const targetId = ids[0];
      if (input.workspaceCwd) {
        // An explicit server/local workspace means "start a thread here" rather than
        // silently reusing the agent's previous continuous chat in another directory.
        const callerId = state.authSession?.principal.id;
        const existing = state.sessions.find(
          (s) =>
            s.agent_id === targetId &&
            s.cwd === input.workspaceCwd &&
            !s.title.startsWith('[Routine]') &&
            !s.parent_session_id &&
            !s.task_id &&
            (!callerId || !s.caller_id || s.caller_id === callerId),
        );
        if (existing) {
          await this.selectSession(existing.session_id);
        } else {
          const agent = state.agents.find((a) => a.id === targetId);
          await this.createSession({
            agentId: targetId,
            cwd: input.workspaceCwd,
            title: agent?.name,
            mode: agent?.kind === 'group' ? agent.default_mode : 'execute',
            security: agent?.default_security,
            useWorktree: false,
          });
        }
      } else {
        await this.selectAgent(targetId);
      }
      if (input.prompt.trim() || (input.stagedAttachments?.length ?? 0) > 0) {
        await this.sendOrCreateAndSend(input.prompt, {
          targetAgentId: targetId,
          stagedAttachments: input.stagedAttachments,
          workspaceCwd: input.workspaceCwd,
          preferredSessionId: this.appStore.get().selectedSessionId ?? undefined,
        });
      }
      return;
    }

    const memberNames = ids
      .map((id) => state.agents.find((a) => a.id === id)?.name ?? id)
      .filter(Boolean);
    const groupName = input.groupName?.trim() || buildDefaultGroupName(memberNames);
    const createdGroup = await this.createGroup({
      name: groupName,
      member_agent_ids: ids,
      primary_agent_id:
        input.primaryAgentId && ids.includes(input.primaryAgentId) ? input.primaryAgentId : ids[0],
      human_member_ids: humanIds,
      visibility: input.visibility,
      workspaceCwd: input.workspaceCwd,
    });
    this.cancelNewConversation();

    if (input.prompt.trim() || (input.stagedAttachments?.length ?? 0) > 0) {
      await this.sendOrCreateAndSend(input.prompt, {
        targetAgentId: createdGroup.id,
        stagedAttachments: input.stagedAttachments,
        preferredSessionId: this.appStore.get().selectedSessionId ?? undefined,
      });
    }
  }

  /**
   * Switches back to Boro's primary continuous chat session (creating it automatically if absent).
   */
  async openPrimaryChat(): Promise<void> {
    const state = this.appStore.get();
    const boro = resolvePrimaryBoroAgent(state.agents);
    if (!boro) {
      const entryId = resolveTeamEntry(
        state.agents,
        state.sessions,
        state.authSession?.principal.id,
        state.authSession?.server?.primary_leader_agent_id,
      );
      if (entryId) {
        await this.selectAgent(entryId);
      }
      return;
    }
    const primarySession = state.sessions.find(
      (s) =>
        s.agent_id === boro.id &&
        !s.title.startsWith('[Routine]') &&
        !s.parent_session_id &&
        !s.task_id,
    );
    if (primarySession) {
      await this.selectSession(primarySession.session_id);
      return;
    }
    await this.createSession({
      agentId: boro.id,
      cwd: '',
      title: 'Boro',
      mode: 'execute',
      security: boro.default_security,
      useWorktree: false,
    });
  }

  /**
   * Resets Boro's continuous conversation by clearing existing non-routine sessions and starting fresh.
   */
  async clearConversationHistory(): Promise<void> {
    const state = this.appStore.get();
    const boro = resolvePrimaryBoroAgent(state.agents);
    if (!boro) return;
    const chatSessions = state.sessions.filter(
      (s) =>
        s.agent_id === boro.id &&
        !s.title.startsWith('[Routine]') &&
        !s.parent_session_id &&
        !s.task_id,
    );
    for (const ses of chatSessions) {
      await this.deleteSession(ses.session_id);
    }
    await this.createSession({
      agentId: boro.id,
      cwd: '',
      title: 'Boro',
      mode: 'execute',
      security: boro.default_security,
      useWorktree: false,
    });
  }

  async steerActiveRun(message: string): Promise<void> {
    const sessionId = this.appStore.get().selectedSessionId;
    if (!sessionId || !message.trim()) return;
    await this.requireCoordinator().steerAgentRun(sessionId, message.trim());
  }

  async interruptActiveRun(): Promise<void> {
    const sessionId = this.appStore.get().selectedSessionId;
    if (!sessionId) return;
    await this.requireCoordinator().interruptAgentRun(sessionId);
  }

  async configureActiveSession(patch: {
    mode?: AgentMode | null;
    security?: SecurityPreset | null;
    provider?: ProviderConfig | null;
  }): Promise<void> {
    const sessionId = this.appStore.get().selectedSessionId;
    if (!sessionId) return;
    await this.requireCoordinator().configureSession({ sessionId, ...patch });
  }

  async resolveApproval(
    sessionId: string,
    approvalId: string,
    decision: DecisionKind,
  ): Promise<void> {
    await this.requireCoordinator().resolveLocalToolPermission(sessionId, approvalId, decision);
  }

  async answerUserQuestion(
    sessionId: string,
    requestId: string,
    response: import('../../shared/ea-types.js').UserQuestionResponse,
  ): Promise<void> {
    await this.requireCoordinator().answerUserQuestion(sessionId, requestId, response);
  }

  async rollbackToCheckpoint(checkpointId: string): Promise<void> {
    const sessionId = this.appStore.get().selectedSessionId;
    if (!sessionId) return;
    await this.requireCoordinator().rollBackConversation(sessionId, checkpointId);
    await this.refreshSelectedSessionArtifacts(sessionId);
  }

  async compactActiveSession(): Promise<void> {
    const sessionId = this.appStore.get().selectedSessionId;
    if (!sessionId) return;
    await this.requireCoordinator().compactConversation(sessionId);
  }

  async createAgent(input: {
    kind: AgentKind;
    name: string;
    handle?: string;
    description?: string;
    instructions?: string;
    default_mode?: AgentMode;
    default_security?: SecurityPreset;
    isolate_worktree?: boolean;
    service_account_label?: string | null;
    avatar_shape?: string;
    avatar_color?: string;
  }): Promise<AgentProfile> {
    const created = await this.mainRpc.createGrokBotAgent(input);
    this.appStore.update((prev) => ({
      ...prev,
      agents: [...prev.agents, created],
      selectedAgentId: created.id,
      selectedSessionId: null,
      modal: null,
    }));
    await this.refreshAgentInspectorData(created.id);
    return created;
  }

  async createTeamBot(input: Omit<MainArguments<'createGrokBotAgent'>, 'kind'>): Promise<AgentProfile> {
    const token = this.appStore.get().authSession?.session_token;
    const created = await this.mainRpc.createGrokBotAgent({ ...input, kind: 'team_bot' });
    if (this.appStore.get().authSession?.session_token !== token) return created;
    this.appStore.update((prev) => ({
      ...prev,
      agents: [...prev.agents.filter((agent) => agent.id !== created.id), created],
      modal: null,
    }));
    this.sidebarStore.update((prev) => ({ ...prev, infoPaneOpen: true }));
    if (input.placement) {
      await this.refreshDepartments().catch(() => []);
    }
    await this.selectAgent(created.id).catch(() => {});
    return created;
  }

  async updateAgent(
    agentId: string,
    patch: {
      name?: string;
      handle?: string;
      description?: string;
      instructions?: string;
      title?: string | null;
      role?: string | null;
      avatar_shape?: string;
      avatar_color?: string;
      managers?: string[];
      published?: boolean;
      visibility?: BotVisibility;
      access_grants?: BotAccessGrant[];
      allow_member_add_bot?: boolean;
      default_mode?: AgentMode;
      default_security?: SecurityPreset;
      isolate_worktree?: boolean;
      default_workspace_cwd?: string | null;
      service_account_label?: string;
      skill_names?: string[];
      mcp_server_ids?: string[];
      mcp_inheritance?: McpInheritance;
      allow_bot_collaboration?: boolean;
      allow_collaborator_routines?: boolean;
      approver_ids?: string[];
      suggested_prompts?: string[];
    },
  ): Promise<AgentProfile> {
    const updated = await this.mainRpc.updateGrokBotAgent({
      agentId,
      ...patch,
    });
    this.appStore.update((prev) => ({
      ...prev,
      agents: prev.agents.map((a) => (a.id === updated.id ? updated : a)),
    }));
    return updated;
  }

  async deleteAgent(agentId: string): Promise<void> {
    await this.mainRpc.deleteGrokBotAgent({ agentId });
    this.appStore.update((prev) => ({
      ...prev,
      agents: prev.agents.filter((agent) => agent.id !== agentId),
      ...(prev.selectedAgentId === agentId && { selectedAgentId: null, selectedSessionId: null }),
      ...(prev.modal?.kind === 'bot-config' && prev.modal.agentId === agentId && { modal: null }),
    }));
    await this.refreshRosterAndSessions().catch(() => {});
  }

  async togglePublished(agent: AgentProfile): Promise<AgentProfile> {
    const updated = agent.published
      ? await this.mainRpc.unpublishGrokBotAgent({ agentId: agent.id })
      : await this.mainRpc.publishGrokBotAgent({ agentId: agent.id });
    this.appStore.update((prev) => ({
      ...prev,
      agents: prev.agents.map((a) => (a.id === updated.id ? updated : a)),
    }));
    return updated;
  }

  async duplicateAgent(
    agentId: string,
    options?: { name?: string; handle?: string; as_personal?: boolean; placement?: BotPlacementInput | null },
  ): Promise<AgentProfile> {
    const result = await this.mainRpc.duplicateGrokBotAgent({ agentId, ...options });
    const cloned = result.agent;
    this.appStore.update((prev) => ({
      ...prev,
      agents: [...prev.agents, cloned],
      // Receipt guard: only navigate away if the user is still looking at the source Bot.
      ...(prev.selectedAgentId === agentId
        ? { selectedAgentId: cloned.id, selectedSessionId: null }
        : {}),
    }));
    if (options?.placement) {
      await this.refreshDepartments().catch(() => []);
    }
    if (this.appStore.get().selectedAgentId === cloned.id) {
      await this.refreshAgentInspectorData(cloned.id);
    }
    return cloned;
  }

  async cancelGroupMemberTurn(sessionId: string, agentId: string, reason?: string): Promise<void> {
    await this.mainRpc.cancelGroupMemberTurn({ sessionId, agentId, reason });
  }

  async createTaskThread(input: {
    agentId: string;
    title?: string;
    parentSessionId?: string;
    sourceEntrySeq?: number;
    initialPrompt?: string;
    cwd?: string;
  }): Promise<AgentTaskView> {
    const task = await this.mainRpc.createAgentTask(input);
    await this.refreshRosterAndSessions();
    await this.selectSession(task.thread_session_id).catch(() => {});
    return task;
  }

  async saveSkill(document: SkillDocument): Promise<'saved' | 'conflict'> {
    const result = await this.mainRpc.saveSkillDocument({ ...document, create_only: true });
    if ('error' in result) return result.error;
    await this.refreshSkillsCatalog();
    return 'saved';
  }

  async deleteSkill(name: string): Promise<void> {
    await this.mainRpc.deleteSkillDocument({ name });
    await Promise.all([this.refreshSkillsCatalog(), this.refreshRosterAndSessions()]);
  }

  async revokeSkill(name: string): Promise<void> {
    await this.mainRpc.revokeSkillDocument({ name });
    await Promise.all([this.refreshSkillsCatalog(), this.refreshRosterAndSessions()]);
  }

  async restoreSkill(name: string): Promise<void> {
    await this.mainRpc.restoreSkillDocument({ name });
    await Promise.all([this.refreshSkillsCatalog(), this.refreshRosterAndSessions()]);
  }

  async getToolCatalog(): Promise<ToolCatalogEntry[]> {
    return this.mainRpc.getToolCatalog();
  }

  async listDepartmentToolProfiles(departmentId: string): Promise<DepartmentToolProfilesView> {
    return this.mainRpc.listDepartmentToolProfiles({ departmentId });
  }

  async saveDepartmentToolProfile(
    departmentId: string,
    payload: SaveDepartmentProfileRequest,
  ): Promise<SaveDepartmentProfileResponse> {
    const res = await this.mainRpc.saveDepartmentToolProfile({ departmentId, ...payload });
    await this.refreshDepartments().catch(() => []);
    return res;
  }

  async previewToolProfile(
    payload: ToolProfilePreviewRequest,
  ): Promise<ToolProfilePreviewResponse> {
    return this.mainRpc.previewToolProfile(payload);
  }

  async getAgentToolBinding(agentId: string): Promise<AgentToolBindingView> {
    return this.mainRpc.getAgentToolBinding({ agentId });
  }

  async saveAgentToolBinding(
    agentId: string,
    payload: SaveAgentToolBindingRequest,
  ): Promise<SaveAgentToolBindingResponse> {
    const res = await this.mainRpc.saveAgentToolBinding({ agentId, ...payload });
    this.handleAgentStateChanged(agentId, ['toolBinding', 'effectiveTools']);
    return res;
  }

  async getSessionEffectiveTools(sessionId: string): Promise<EffectiveTools> {
    return this.mainRpc.getSessionEffectiveTools({ sessionId });
  }

  async getToolEnvMigrationPreview(): Promise<ToolEnvMigrationPreview> {
    return this.mainRpc.getToolEnvMigrationPreview();
  }

  async applyToolEnvMigration(
    overwriteConflicts: boolean,
    changeReason: string,
  ): Promise<ToolEnvMigrationPreview> {
    const res = await this.mainRpc.applyToolEnvMigration({
      overwrite_conflicts: overwriteConflicts,
      change_reason: changeReason,
    });
    await this.refreshRosterAndSessions().catch(() => {});
    return res;
  }

  async listProjectRoots(): Promise<ProjectRootEntry[]> {
    return this.mainRpc.listProjectRoots();
  }

  async listDepartmentProjects(departmentId: string): Promise<DepartmentProjectView[]> {
    return this.mainRpc.listDepartmentProjects({ departmentId });
  }

  async createDepartmentProject(
    departmentId: string,
    payload: Omit<MainArguments<'createDepartmentProject'>, 'departmentId'>,
  ): Promise<{ project_id: string; name: string; write_policy: string }> {
    return this.mainRpc.createDepartmentProject({ departmentId, ...payload });
  }

  async updateDepartmentProject(
    projectId: string,
    payload: Omit<MainArguments<'updateDepartmentProject'>, 'projectId'>,
  ): Promise<{ project_id: string; name: string; write_policy: string }> {
    return this.mainRpc.updateDepartmentProject({ projectId, ...payload });
  }

  async upsertProjectMember(
    projectId: string,
    principalId: string,
    role: string,
  ): Promise<ProjectMemberView> {
    return this.mainRpc.upsertProjectMember({
      projectId,
      principal_id: principalId,
      role,
    });
  }

  async removeProjectMember(projectId: string, memberId: string): Promise<{ deleted: boolean }> {
    return this.mainRpc.removeProjectMember({ projectId, memberId });
  }

  async getBotWorkspaceConfig(agentId: string): Promise<BotWorkspaceConfig> {
    return this.mainRpc.getBotWorkspaceConfig({ agentId });
  }

  async updateBotWorkspaceConfig(
    agentId: string,
    payload: Omit<MainArguments<'updateBotWorkspaceConfig'>, 'agentId'>,
  ): Promise<BotWorkspaceConfig> {
    const updated = await this.mainRpc.updateBotWorkspaceConfig({ agentId, ...payload });
    this.handleAgentStateChanged(agentId, ['workspaceConfig']);
    return updated;
  }

  async diagnoseWorkspace(
    payload: MainArguments<'diagnoseWorkspace'>,
  ): Promise<WorkspaceDiagnosticReport> {
    return this.mainRpc.diagnoseWorkspace(payload);
  }

  async getSessionProjectChanges(sessionId: string): Promise<ProjectChangeSetPreview> {
    return this.mainRpc.getSessionProjectChanges({ sessionId });
  }

  async publishSessionProjectChanges(
    sessionId: string,
    payload?: Omit<MainArguments<'publishSessionProjectChanges'>, 'sessionId'>,
  ): Promise<ProjectPublishResult> {
    return this.mainRpc.publishSessionProjectChanges({ sessionId, ...payload });
  }

  async getLegacyWorkspaceMigrationPreview(
    agentId: string,
  ): Promise<LegacyWorkspaceMigrationPreview> {
    return this.mainRpc.getLegacyWorkspaceMigrationPreview({ agentId });
  }

  async migrateLegacyWorkspace(
    agentId: string,
    payload: Omit<MainArguments<'migrateLegacyWorkspace'>, 'agentId'>,
  ): Promise<LegacyWorkspaceMigrationResult> {
    const res = await this.mainRpc.migrateLegacyWorkspace({ agentId, ...payload });
    await this.refreshDepartments().catch(() => []);
    this.handleAgentStateChanged(agentId, ['workspaceConfig']);
    return res;
  }

  async createGitRemoteApproval(payload: MainArguments<'createGitRemoteApproval'>) {
    return this.mainRpc.createGitRemoteApproval(payload);
  }

  async listGitRemoteApprovals(sessionId: string): Promise<GitRemoteApprovalView[]> {
    return this.mainRpc.listGitRemoteApprovals({ sessionId });
  }

  async decideGitRemoteApproval(
    sessionId: string,
    approvalId: string,
    action: 'approve' | 'reject' | 'revoke',
    options?: { reason?: string; allow_protected_branch?: boolean },
  ): Promise<GitRemoteApprovalView> {
    return this.mainRpc.decideGitRemoteApproval({
      sessionId,
      approvalId,
      action,
      ...options,
    });
  }

  async listBotConversations(payload?: {
    session_id?: string;
    departmentId?: string;
    agentId?: string;
  }): Promise<BotConversationView[]> {
    return this.mainRpc.listBotConversations(payload ?? {});
  }

  async getBotConversation(conversationId: string, session_id?: string): Promise<BotConversationDetailView> {
    return this.mainRpc.getBotConversation({ conversationId, session_id });
  }

  async closeBotConversation(conversationId: string, session_id?: string): Promise<{ conversation_id: string; status: string }> {
    const res = await this.mainRpc.closeBotConversation({ conversationId, session_id });
    this.handleAgentStateChanged('*', ['bot_conversations']);
    return res;
  }

  async escalateBotConversation(conversationId: string, session_id?: string): Promise<{ conversation_id: string; status: string }> {
    const res = await this.mainRpc.escalateBotConversation({ conversationId, session_id });
    this.handleAgentStateChanged('*', ['bot_conversations']);
    return res;
  }

  async retryBotDelivery(deliveryId: string, session_id?: string): Promise<{ delivery_id: string; status: string }> {
    const res = await this.mainRpc.retryBotDelivery({ deliveryId, session_id });
    this.handleAgentStateChanged('*', ['bot_conversations']);
    return res;
  }

  async listCollabPolicies(departmentId: string): Promise<PolicySnapshot> {
    return this.mainRpc.listCollabPolicies({ departmentId });
  }

  async updateCollabPolicies(
    departmentId: string,
    policies: MainArguments<'updateCollabPolicies'>['policies'],
    etag: string,
  ): Promise<PolicySnapshot> {
    const res = await this.mainRpc.updateCollabPolicies({ departmentId, policies, etag });
    this.handleAgentStateChanged('*', ['bot_conversations']);
    return res;
  }

  async publishSharedArtifact(payload: MainArguments<'publishSharedArtifact'>) {
    const result = await this.mainRpc.publishSharedArtifact(payload);
    this.handleAgentStateChanged('*', ['shared_artifacts', 'bot_conversations']);
    return result;
  }

  async listSharedArtifacts(payload?: {
    session_id?: string;
    prefix?: string;
    conversationId?: string;
    taskId?: string;
  }): Promise<SharedEntryView[]> {
    return this.mainRpc.listSharedArtifacts(payload ?? {});
  }

  async readSharedArtifactVersion(
    entryId: string,
    version: number,
    conversationId?: string,
    session_id?: string,
  ): Promise<SharedReadResponse> {
    return this.mainRpc.readSharedArtifactVersion({ entryId, version, conversationId, session_id });
  }

  async revokeSharedArtifact(
    entryId: string,
    options?: { session_id?: string; version?: number; reason?: string },
  ): Promise<{ entry_id: string; version?: number | null; revoked: boolean }> {
    const res = await this.mainRpc.revokeSharedArtifact({ entryId, ...options });
    this.handleAgentStateChanged('*', ['shared_artifacts', 'bot_conversations']);
    return res;
  }

  async listDepartmentWorkflows(departmentId: string): Promise<WorkflowDefinitionRecord[]> {
    return this.mainRpc.listDepartmentWorkflows({ departmentId });
  }

  async registerDepartmentWorkflow(
    payload: MainArguments<'registerDepartmentWorkflow'>,
  ): Promise<WorkflowDefinitionRecord> {
    const res = await this.mainRpc.registerDepartmentWorkflow(payload);
    this.handleAgentStateChanged('*', ['workflows', 'departments']);
    return res;
  }

  async listDepartmentWorkflowRuns(departmentId: string): Promise<WorkflowRunRecord[]> {
    return this.mainRpc.listDepartmentWorkflowRuns({ departmentId });
  }

  async startDepartmentWorkflowRun(
    payload: MainArguments<'startDepartmentWorkflowRun'>,
  ): Promise<WorkflowRunRecord> {
    const res = await this.mainRpc.startDepartmentWorkflowRun(payload);
    this.handleAgentStateChanged('*', ['workflows', 'routines']);
    return res;
  }

  async getWorkflowRun(runId: string): Promise<WorkflowRunRecord> {
    return this.mainRpc.getWorkflowRun({ runId });
  }

  async cancelWorkflowRun(runId: string): Promise<{ cancelled: boolean }> {
    const res = await this.mainRpc.cancelWorkflowRun({ runId });
    this.handleAgentStateChanged('*', ['workflows']);
    return res;
  }

  async resumeWorkflowRun(runId: string): Promise<WorkflowRunRecord> {
    const res = await this.mainRpc.resumeWorkflowRun({ runId });
    this.handleAgentStateChanged('*', ['workflows']);
    return res;
  }

  async listDepartmentMaintenanceItems(departmentId: string): Promise<MaintenanceItemRecord[]> {
    return this.mainRpc.listDepartmentMaintenanceItems({ departmentId });
  }

  async bindRoutineWorkflow(
    payload: MainArguments<'bindRoutineWorkflow'>,
  ): Promise<RoutineBindingRecord> {
    const res = await this.mainRpc.bindRoutineWorkflow(payload);
    this.handleAgentStateChanged('*', ['routines', 'workflows']);
    return res;
  }

  async dispatchDepartmentPreview(
    departmentId: string,
    prompt: string,
  ): Promise<DepartmentDispatchPreview> {
    return this.mainRpc.dispatchDepartmentPreview({ departmentId, prompt });
  }

  async searchSessionKnowledge(sessionId: string, q?: string): Promise<KnowledgeEntryView[]> {
    return this.mainRpc.searchSessionKnowledge({ sessionId, q });
  }

  async getRdPipelineStatus(payload?: {
    departmentId?: string;
    sessionId?: string;
  }): Promise<RdPipelineResult> {
    return this.mainRpc.getRdPipelineStatus({
      departmentId: payload?.departmentId,
      sessionId: payload?.sessionId,
    });
  }

  async bootstrapRdPipeline(departmentId?: string): Promise<RdPipelineResult> {
    const res = await this.mainRpc.bootstrapRdPipeline({ departmentId });
    if (!('error' in res)) this.handleAgentStateChanged('*', ['departments', 'workflows', 'rd_pipeline']);
    return res;
  }

  async publishSessionRdSpec(
    payload: MainArguments<'publishSessionRdSpec'>,
  ): Promise<PinnedSharedSpecView> {
    const res = await this.mainRpc.publishSessionRdSpec(payload);
    this.handleAgentStateChanged('*', ['shared_artifacts', 'rd_pipeline', 'tasks']);
    return res;
  }

  async configureRdWebhook(
    payload: MainArguments<'configureRdWebhook'>,
  ): Promise<RdWebhookConfigReceipt> {
    const res = await this.mainRpc.configureRdWebhook(payload);
    this.handleAgentStateChanged('*', ['rd_pipeline']);
    return res;
  }

  async startRdPipelineRun(
    payload: MainArguments<'startRdPipelineRun'>,
  ): Promise<RdPipelineRunView> {
    const res = await this.mainRpc.startRdPipelineRun(payload);
    this.handleAgentStateChanged('*', ['workflows', 'rd_pipeline']);
    return res;
  }

  async proposeSessionKnowledge(
    payload: MainArguments<'proposeSessionKnowledge'>,
  ): Promise<KnowledgeProposalReceipt> {
    const res = await this.mainRpc.proposeSessionKnowledge(payload);
    this.handleAgentStateChanged('*', ['knowledge']);
    return res;
  }

  async listSessionKnowledgeReviews(sessionId: string): Promise<KnowledgeEntryView[]> {
    return this.mainRpc.listSessionKnowledgeReviews({ sessionId });
  }

  async decideSessionKnowledge(
    payload: MainArguments<'decideSessionKnowledge'>,
  ): Promise<{ ok: boolean }> {
    const res = await this.mainRpc.decideSessionKnowledge(payload);
    this.handleAgentStateChanged('*', ['knowledge']);
    return res;
  }

  private async refreshSkillsCatalog(): Promise<void> {
    const current = this.appStore.get();
    const skills = await this.mainRpc.listSkillsCatalog({
      workspace_cwd: current.defaultWorkspace || undefined,
    });
    this.appStore.update((prev) =>
      prev.authSession === current.authSession && prev.defaultWorkspace === current.defaultWorkspace
        ? { ...prev, skills }
        : prev,
    );
  }

  private async startUserNotifications(): Promise<void> {
    const state = this.appStore.get();
    const session = state.authSession;
    const endpoint = state.endpointSettings;
    if (!session || !endpoint) return;
    try {
      const preferences = await this.mainRpc.getNotificationPreferences();
      this.appStore.update((prev) => ({ ...prev, notificationPreferences: preferences }));
    } catch {
      // native preferences are optional on non-desktop hosts
    }
    await this.syncNotifications().catch(() => {});
    this.userStream.connect({
      baseUrl: endpoint.daemonUrl,
      authToken: endpoint.authToken,
      sessionToken: session.session_token,
      principalId: session.principal.id,
    });
  }

  async syncNotifications(): Promise<void> {
    try {
      const inbox = await this.mainRpc.listUserNotifications({ limit: 50 });
      this.appStore.update((prev) => ({
        ...prev,
        notifications: inbox.notifications,
        unreadNotificationCount: inbox.unread_count,
      }));
      await this.mainRpc
        .setUnreadBadgeCount({ count: inbox.unread_count })
        .catch(() => {});
    } catch {
      // offline; the stream will retry/sync on reconnect
    }
  }

  private handleUserPushEvent(event: UserPushEvent): void {
    if (event.type === 'connected' || event.type === 'notifications_synced') {
      this.appStore.update((prev) => ({
        ...prev,
        unreadNotificationCount: event.unread_count,
      }));
      void this.mainRpc
        .setUnreadBadgeCount({ count: event.unread_count })
        .catch(() => {});
      return;
    }
    if (event.type === 'agent_state_changed') {
      this.handleAgentStateChanged(event.agent_id, event.families);
      return;
    }
    if (event.type === 'permissions_updated') {
      void this.refreshAuthAndCatalog(event.reason === 'password_changed').catch(() => {});
      return;
    }
    if (event.type !== 'notification_created') return;
    this.appStore.update((prev) => ({
      ...prev,
      notifications: [
        event.notification,
        ...prev.notifications.filter((n) => n.id !== event.notification.id),
      ].slice(0, 100),
      unreadNotificationCount: event.unread_count,
    }));
    void this.mainRpc
      .setUnreadBadgeCount({ count: event.unread_count })
      .catch(() => {});
    void this.deliverNotification(event.notification, event.unread_count);
  }

  private async deliverNotification(
    notification: NotificationRecord,
    unreadCount: number,
    suppressNative = false,
  ): Promise<void> {
    if (this.deliveredNotificationIds.has(notification.id)) return;
    this.deliveredNotificationIds.add(notification.id);
    const prefs = this.appStore.get().notificationPreferences;
    const isVisible =
      typeof document === 'undefined' ? true : document.visibilityState === 'visible';
    const isFocused = typeof document === 'undefined' ? true : document.hasFocus();
    const plan = planNotificationDelivery({
      kind: notification.kind,
      isVisible,
      isFocused,
      activeSessionId: this.appStore.get().selectedSessionId,
      targetSessionId: notification.target_session_id,
      doNotDisturb: prefs?.doNotDisturb ?? false,
      desktopNotifications: prefs?.desktopNotifications ?? true,
    });
    if (plan.autoMarkReadInActiveChat) {
      await this.markNotificationRead(notification.id);
    }
    if (plan.sendNativeOsNotification && !suppressNative) {
      const copy = formatLocalizedNotification(notification, t);
      await this.mainRpc
        .showNativeNotification({
          id: notification.id,
          ...copy,
          priority: notification.priority,
          targetSessionId: notification.target_session_id ?? undefined,
          unreadCount,
        })
        .catch(() => {});
    }
    if (!plan.showInAppToast) {
      if (plan.autoMarkReadInActiveChat) return;
      return;
    }
    const toast: NotificationToast = {
      id: notification.id,
      kind: notification.kind,
      title: notification.title,
      body: notification.body,
      priority: notification.priority,
      targetSessionId: notification.target_session_id,
      persistent: notification.priority === 'urgent',
    };
    this.appStore.update((prev) => ({
      ...prev,
      notificationToasts: [...prev.notificationToasts.filter((t) => t.id !== toast.id), toast],
    }));
    if (!toast.persistent) {
      const timer = setTimeout(() => this.dismissNotificationToast(toast.id), 6000);
      this.toastTimers.set(toast.id, timer);
    }
  }

  dismissNotificationToast(id: string): void {
    const timer = this.toastTimers.get(id);
    if (timer) clearTimeout(timer);
    this.toastTimers.delete(id);
    this.appStore.update((prev) => ({
      ...prev,
      notificationToasts: prev.notificationToasts.filter((t) => t.id !== id),
    }));
  }

  async openNotification(notification: NotificationRecord): Promise<void> {
    await this.markNotificationRead(notification.id);
    this.appStore.update((prev) => ({ ...prev, notificationCenterOpen: false }));
    if (notification.target_session_id) {
      await this.selectSession(notification.target_session_id).catch(() => {});
    } else if (notification.kind === 'team_bot_task_status' && notification.agent_id) {
      await this.selectAgent(notification.agent_id).catch(() => {});
    }
    if (notification.proactive_message_id) {
      const existing = this.appStore
        .get()
        .proactiveMessages.find((m) => m.message_id === notification.proactive_message_id);
      if (!existing || existing.reply_required) {
        this.setReplyToProactiveMessage({
          messageId: notification.proactive_message_id,
          runId: existing?.run_id ?? notification.run_id ?? '',
          stepKey: existing?.step_key ?? 'reply',
          sessionId: notification.target_session_id ?? null,
        });
      }
    }
  }

  async markNotificationRead(id: string): Promise<void> {
    const result = await this.mainRpc.markNotificationRead({ notificationId: id }).catch(() => null);
    if (!result) return;
    this.appStore.update((prev) => ({
      ...prev,
      unreadNotificationCount: result.unread_count,
      notifications: prev.notifications.map((n) =>
        n.id === id ? { ...n, read_at_ms: n.read_at_ms ?? Date.now() } : n,
      ),
    }));
    await this.mainRpc.setUnreadBadgeCount({ count: result.unread_count }).catch(() => {});
  }

  async markAllNotificationsRead(): Promise<void> {
    const result = await this.mainRpc.markAllNotificationsRead();
    this.appStore.update((prev) => ({
      ...prev,
      unreadNotificationCount: result.unread_count,
      notifications: prev.notifications.map((n) => ({
        ...n,
        read_at_ms: n.read_at_ms ?? Date.now(),
      })),
    }));
    await this.mainRpc.setUnreadBadgeCount({ count: result.unread_count }).catch(() => {});
  }

  async clearReadNotifications(): Promise<void> {
    await this.mainRpc.clearReadNotifications();
    this.appStore.update((prev) => ({
      ...prev,
      notifications: prev.notifications.filter((n) => !n.read_at_ms),
    }));
  }

  async sendTestNotification() {
    const result = await this.mainRpc.sendTestNotification();
    // The settings test button must exercise the native path even while the window is focused.
    const delivery = await this.mainRpc
      .showNativeNotification({
        id: result.notification.id,
        ...formatLocalizedNotification(result.notification, t),
        priority: result.notification.priority,
        unreadCount: result.unread_count,
      })
      .catch(() => ({ delivered: false, deliveredVia: 'blocked' as const }));
    // The explicit native path above is enough for the diagnostic feedback; avoid a second OS banner.
    await this.deliverNotification(result.notification, result.unread_count, true);
    return delivery;
  }

  async updateNotificationPreferences(
    patch: Partial<NotificationPreferences>,
  ): Promise<NotificationPreferences> {
    const next = await this.mainRpc.updateNotificationPreferences(patch);
    this.appStore.update((prev) => ({ ...prev, notificationPreferences: next }));
    return next;
  }

  toggleNotificationCenter(open?: boolean): void {
    this.appStore.update((prev) => ({
      ...prev,
      notificationCenterOpen: open ?? !prev.notificationCenterOpen,
    }));
  }

  loadAgentWork(agentId: string): Promise<void> {
    const state = this.appStore.get();
    const auth = state.authSession;
    const principalId = auth?.principal.id ?? state.activePrincipalId;
    const key = JSON.stringify([principalId, agentId, state.stateRevisions.byAgent[agentId],
      state.stateRevisions.byAgent['*']]);
    if (this.agentWorkRequest?.key === key) return this.agentWorkRequest.request;

    const request = Promise.resolve()
      .then(() => this.mainRpc.getAgentWork({ agentId }))
      .catch(() => null)
      .then((data) => {
        if (this.agentWorkRequest?.request === request && this.appStore.get().authSession === auth) {
          this.appStore.update((prev) => ({ ...prev, agentWork: { agentId, principalId, data } }));
        }
      })
      .finally(() => {
        if (this.agentWorkRequest?.request === request) this.agentWorkRequest = null;
      });
    this.agentWorkRequest = { key, request };
    return request;
  }

  async cancelAgentQueuedTask(agentId: string, queueId: string): Promise<void> {
    try {
      await this.mainRpc.cancelAgentQueuedTask({ agentId, queueId });
    } finally {
      this.handleAgentStateChanged(agentId, ['work', 'queue']);
    }
  }

  /** Public cache-invalidation entry point used by WS `AgentStateChanged` frames and tests. */
  handleAgentStateChanged(agentId: string, families: string[]): void {
    const known = new Set([
      'routines', 'memoryFacts', 'teamSummary', 'memoryDoc', 'soulProfile', 'soulDoc',
      'skills', 'secrets', 'reviews', 'tasks', 'artifacts', 'shared_artifacts', 'bot_conversations',
      'rd_pipeline', 'sessions', 'integrations', 'connectors', 'work', 'queue', 'agentCatalog',
      'departments', 'workflows', 'proactiveMessages', 'ops',
    ]);
    const supported = [...new Set(families.filter((family) => known.has(family)))];
    if (supported.length === 0) return;

    if (
      agentId &&
      typeof window !== 'undefined' &&
      typeof window.dispatchEvent === 'function'
    ) {
      window.dispatchEvent(
        new CustomEvent('ea:brain-docs-changed', { detail: { agentId, families: supported } }),
      );
    }

    const current = this.appStore.get();
    const modalBotId =
      current.modal && current.modal.kind === 'bot-config' ? current.modal.agentId : null;
    const targetAgentId =
      agentId === '*' ? (current.selectedAgentId ?? modalBotId) : agentId;
    const isCurrent =
      agentId === '*' ||
      agentId === current.selectedAgentId ||
      agentId === modalBotId;
    const bump = (patch: Partial<StateRevisions>) => {
      this.appStore.update((prev) => {
        const byAgent = { ...prev.stateRevisions.byAgent };
        byAgent[agentId] = (byAgent[agentId] ?? 0) + 1;
        return {
          ...prev,
          stateRevisions: {
            ...prev.stateRevisions,
            ...Object.fromEntries(
              Object.entries(patch).map(([key, value]) => [
                key,
                ((prev.stateRevisions as unknown as Record<string, number>)[key] ?? 0) +
                  Number(value ?? 0),
              ]),
            ),
            byAgent,
          },
        };
      });
    };

    if (supported.includes('connectors')) bump({ connectors: 1 });
    if (supported.includes('work') || supported.includes('queue')) bump({ work: 1 });

    if (supported.some((f) => ['routines'].includes(f)) && targetAgentId) {
      bump({ routines: 1 });
      try {
        void this.requireCoordinator()
          .getAgentAutomations(targetAgentId)
          .then((routines) => {
            const latest = this.appStore.get();
            const relevant =
              targetAgentId === latest.selectedAgentId ||
              targetAgentId ===
                (latest.modal && latest.modal.kind === 'bot-config' ? latest.modal.agentId : null);
            if (relevant) {
              this.appStore.update((prev) => ({ ...prev, routines }));
            }
          })
          .catch(() => {});
      } catch {
        // Coordinator not attached yet; revisions still notify subscribers.
      }
    }
    if (supported.some((f) => ['memoryFacts', 'teamSummary', 'memoryDoc'].includes(f))) {
      bump({ memories: 1 });
      if (targetAgentId) this.refreshMemorySlot(targetAgentId);
    }
    const soulChanged = supported.includes('soulProfile') || supported.includes('soulDoc');
    if (soulChanged) bump({ soul: 1 });
    if (soulChanged || supported.includes('agentCatalog')) {
      void this.refreshRosterAndSessions().catch(() => {});
    }
    if (supported.includes('skills')) {
      bump({ skills: 1 });
      void this.refreshGlobalIntegrations();
    }
    if (supported.includes('secrets')) {
      bump({ secrets: 1 });
      if (targetAgentId && isCurrent) {
        void this.mainRpc
          .listGrokBotSecrets({ agentId: targetAgentId })
          .then((secrets) => this.appStore.update((prev) => ({ ...prev, secrets })))
          .catch(() => {});
      }
    }
    if (supported.includes('reviews')) bump({ reviews: 1 });
    if (supported.includes('tasks')) bump({ tasks: 1 });
    if (
      supported.includes('artifacts') ||
      supported.includes('shared_artifacts') ||
      supported.includes('bot_conversations') ||
      supported.includes('rd_pipeline')
    ) {
      bump({ artifacts: 1 });
    }
    if (supported.includes('rd_pipeline')) {
      bump({ workflows: 1, work: 1 });
    }
    if (supported.includes('sessions')) {
      void this.refreshSessionsSilently();
    }
    if (supported.includes('integrations')) {
      bump({ integrations: 1 });
      void this.refreshGlobalIntegrations();
    }
    if (supported.includes('departments')) {
      bump({ departments: 1 });
      void this.refreshDepartments().catch(() => {});
    }
    if (supported.includes('workflows')) bump({ workflows: 1 });
    if (supported.includes('proactiveMessages')) {
      bump({ proactiveMessages: 1 });
      void this.refreshProactiveMessages().catch(() => {});
    }
    if (supported.includes('ops')) bump({ ops: 1 });
  }

  private refreshMemorySlot(agentId: string): void {
    const principalId = this.appStore.get().activePrincipalId;
    if (!principalId) return;
    const key = `${principalId}::${agentId}`;
    if (this.memoryRefreshInFlight.has(key)) {
      this.memoryRefreshPending.add(key);
      return;
    }
    void this.runMemoryRefreshPass(key, agentId, principalId);
  }

  private async refreshSessionsSilently(): Promise<void> {
    try {
      const coord = this.requireCoordinator();
      const roster = await coord.getServerAgentRoster();
      this.appStore.update((prev) => {
        const selectedStillExists = roster.sessions.some(
          (s) => s.session_id === prev.selectedSessionId,
        );
        return {
          ...prev,
          sessions: roster.sessions,
          selectedSessionId: selectedStillExists ? prev.selectedSessionId : prev.selectedSessionId,
        };
      });
    } catch {
      // Keep the last known session catalog.
    }
  }

  private async runMemoryRefreshPass(
    key: string,
    agentId: string,
    principalId: string,
  ): Promise<void> {
    this.memoryRefreshInFlight.add(key);
    let passes = 0;
    try {
      do {
        this.memoryRefreshPending.delete(key);
        try {
          const [memories, summary] = await Promise.all([
            this.mainRpc.listGrokBotMemories({ agentId }),
            this.mainRpc.getGrokBotMemorySummary({ agentId }),
          ]);
          if (this.appStore.get().activePrincipalId === principalId) {
            this.memorySlotCache.set(key, { memories, summary });
            this.userBotMemoriesCache[key] = memories;
            this.teamSummaryCache[key] = summary;
            const latest = this.appStore.get();
            const modalBotId =
              latest.modal && latest.modal.kind === 'bot-config' ? latest.modal.agentId : null;
            if (agentId === latest.selectedAgentId || agentId === modalBotId) {
              this.appStore.update((prev) => ({
                ...prev,
                memories,
                stateRevisions: {
                  ...prev.stateRevisions,
                  memories: prev.stateRevisions.memories + 1,
                  byAgent: {
                    ...prev.stateRevisions.byAgent,
                    [agentId]: (prev.stateRevisions.byAgent[agentId] ?? 0) + 1,
                  },
                },
              }));
            }
          }
        } catch {
          // Keep the previous slot snapshot; the next invalidation retries.
        }
        passes += 1;
      } while (this.memoryRefreshPending.has(key) && passes < 2);
    } finally {
      this.memoryRefreshInFlight.delete(key);
    }
  }

  getCachedAgentMemory(agentId: string): {
    memories: MemoryRecord[];
    summary: TeamContextSummaryView;
  } | null {
    const principalId = this.appStore.get().activePrincipalId;
    return this.memorySlotCache.get(`${principalId}::${agentId}`) ?? null;
  }

  async listBotTemplates(): Promise<BotTemplateRecipe[]> {
    return this.mainRpc.listBotTemplates();
  }

  async createBotFromTemplate(input: {
    templateId: string;
    name?: string;
    role?: string;
    tools?: string[];
    creatorContext?: string;
    initiator?: string;
    placement?: BotPlacementInput | null;
    tool_binding?: SaveAgentToolBindingRequest | null;
  }): Promise<AgentProfile> {
    const agent = await this.mainRpc.createBotFromTemplate(input);
    await this.refreshRosterAndSessions();
    if (input.placement) {
      await this.refreshDepartments().catch(() => []);
    }
    return agent;
  }

  async getAgentMemorySummary(agentId: string): Promise<TeamContextSummaryView> {
    return this.mainRpc.getGrokBotMemorySummary({ agentId });
  }

  async getAgentMemoryFolder(agentId: string): Promise<MemoryFolderView> {
    return this.mainRpc.getGrokBotMemoryFolder({ agentId });
  }

  async dreamAgentMemory(agentId: string): Promise<TeamContextSummaryView> {
    const summary = await this.mainRpc.dreamGrokBotMemory({ agentId });
    this.handleAgentStateChanged(agentId, ['memoryFacts', 'teamSummary']);
    return summary;
  }

  async promoteMemoriesBatch(
    factIds: string[],
    targetAgentId: string,
  ): Promise<BatchPromoteMemoriesResponse> {
    const result = await this.mainRpc.promoteGrokBotMemoriesBatch({
      factIds,
      targetAgentId,
    });
    this.handleAgentStateChanged(targetAgentId, ['memoryFacts', 'teamSummary']);
    return result;
  }

  async upsertMemory(input: {
    scope: MemoryScope;
    workspace_cwd?: string | null;
    agent_id?: string | null;
    key: string;
    content: string;
    tags?: string[];
    tier?: MemoryTier;
    learned_at_ms?: number;
  }): Promise<void> {
    await this.mainRpc.upsertGrokBotMemory(input);
    const selectedAgentId = this.appStore.get().selectedAgentId;
    if (selectedAgentId) {
      await this.refreshAgentInspectorData(selectedAgentId);
    }
  }

  async deleteMemory(memoryId: string): Promise<void> {
    await this.mainRpc.deleteGrokBotMemory({ memoryId });
    const selectedAgentId = this.appStore.get().selectedAgentId;
    if (selectedAgentId) {
      await this.refreshAgentInspectorData(selectedAgentId);
    }
  }

  async promoteMemoryToTeam(memoryId: string, targetAgentId: string): Promise<void> {
    await this.mainRpc.promoteGrokBotMemoriesToTeam({ memoryId, targetAgentId });
    const selectedAgentId = this.appStore.get().selectedAgentId;
    if (selectedAgentId) {
      await this.refreshAgentInspectorData(selectedAgentId);
    }
  }

  async createRoutine(input: {
    name: string;
    cwd: string;
    prompt: string;
    mode?: AgentMode;
    trigger: RoutineTrigger;
    agentId: string;
  }): Promise<RoutineRecord> {
    const created = await this.requireCoordinator().createAgentAutomation({
      ...input,
      enabled: true,
    });
    await this.refreshAgentInspectorData(input.agentId);
    return created;
  }

  async toggleRoutineEnabled(routine: RoutineRecord): Promise<void> {
    await this.requireCoordinator().setAgentAutomationEnabled(routine.id, !routine.enabled);
    if (routine.agent_id) {
      await this.refreshAgentInspectorData(routine.agent_id);
    }
  }

  async runRoutineNow(routine: RoutineRecord): Promise<void> {
    await this.requireCoordinator().runAgentAutomationNow(routine.id);
    await this.refreshRosterAndSessions();
  }

  async deleteRoutine(routine: RoutineRecord): Promise<void> {
    await this.requireCoordinator().deleteAgentAutomation(routine.id);
    if (routine.agent_id) {
      await this.refreshAgentInspectorData(routine.agent_id);
    }
  }

  async putSecret(input: {
    agentId: string;
    name: string;
    description?: string;
    target_host: string;
    header_name: string;
    value: string;
  }): Promise<void> {
    await this.mainRpc.putGrokBotSecret(input);
    await this.refreshAgentInspectorData(input.agentId);
  }

  async deleteSecret(agentId: string, name: string): Promise<void> {
    await this.mainRpc.deleteGrokBotSecret({ agentId, name });
    await this.refreshAgentInspectorData(agentId);
  }

  async refreshSentinelAudits(sessionId?: string): Promise<void> {
    const audits = await this.mainRpc.listSentinelAudit({
      session_id: sessionId,
      limit: 60,
    });
    this.appStore.update((prev) => ({ ...prev, audits }));
  }

  /** Creates a composite multi-bot Group room and immediately initializes a live room session. */
  async createGroup(input: {
    name: string;
    description?: string;
    member_agent_ids: string[];
    primary_agent_id?: string | null;
    human_member_ids?: string[];
    default_mode?: AgentMode;
    default_security?: SecurityPreset;
    visibility?: BotVisibility;
    workspaceCwd?: string;
  }): Promise<AgentProfile> {
    const { workspaceCwd, ...groupBody } = input;
    const created = await this.mainRpc.createGrokBotGroup({
      ...groupBody,
      client_nonce:
        typeof crypto !== 'undefined' && 'randomUUID' in crypto
          ? crypto.randomUUID()
          : `group-${Date.now()}`,
    });
    const state = this.appStore.get();
    this.appStore.update((prev) => ({
      ...prev,
      agents: [...prev.agents, created],
      selectedAgentId: created.id,
      selectedSessionId: null,
      modal: null,
    }));
    await this.createSession({
      agentId: created.id,
      cwd: workspaceCwd ?? '',
      title: created.name,
      mode: created.default_mode,
      security: created.default_security,
      useWorktree: false,
    });
    return created;
  }

  /** Updates bot membership, Primary Lead, or human members on an existing Group room. */
  async setGroupMembers(
    groupId: string,
    patch: {
      member_agent_ids: string[];
      primary_agent_id?: string | null;
      human_member_ids?: string[];
      managers?: string[];
      visibility?: AgentProfile['visibility'];
    },
  ): Promise<AgentProfile> {
    const updated = await this.mainRpc.updateGrokBotGroupMembers({
      groupId,
      ...patch,
    });
    this.appStore.update((prev) => ({
      ...prev,
      agents: prev.agents.map((a) => (a.id === updated.id ? updated : a)),
    }));
    return updated;
  }

  /** Runs an on-demand diagnostic probe (`POST /api/mcp/servers/:id/doctor`) for an MCP server. */
  async doctorMcpServer(serverId: string): Promise<McpDoctorReport> {
    const report = await this.mainRpc.doctorMcpServer({ serverId });
    await this.refreshGlobalIntegrations();
    return report;
  }
}

const AppRuntimeContext = createContext<AppRuntime | null>(null);

export const AppRuntimeProvider: React.FC<{
  runtime: AppRuntime;
  children: React.ReactNode;
}> = ({ runtime, children }) => {
  useEffect(() => {
    void runtime.boot();
    return () => {
      runtime.dispose();
    };
  }, [runtime]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key === ',') {
        event.preventDefault();
        const isSysAdmin = Boolean(
          runtime.appStore.get().authSession?.capabilities.can_configure_system,
        );
        runtime.openModal({ kind: 'settings', section: isSysAdmin ? 'models' : 'appearance' });
      } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        const cur = runtime.appStore.get().modal;
        runtime.openModal(cur?.kind === 'command-palette' ? null : { kind: 'command-palette' });
      } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'i') {
        event.preventDefault();
        runtime.toggleInfoPane();
      } else if (event.key === 'Escape') {
        if (runtime.appStore.get().modal) {
          runtime.openModal(null);
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [runtime]);

  return React.createElement(AppRuntimeContext.Provider, { value: runtime }, children);
};

export function useAppRuntime(): AppRuntime {
  const ctx = useContext(AppRuntimeContext);
  if (!ctx) {
    throw new Error('useAppRuntime must be used inside <AppRuntimeProvider>.');
  }
  return ctx;
}

export function useAppState(): AppStateSnapshot {
  return useStore(useAppRuntime().appStore);
}

export function useSidebarState(): SidebarUiState {
  return useStore(useAppRuntime().sidebarStore);
}

export function useAgentWork(agentId: string | undefined, poll = false): AgentWorkSnapshot | null {
  const runtime = useAppRuntime();
  const state = useAppState();
  const principalId = state.authSession?.principal.id ?? state.activePrincipalId;
  const revision = state.stateRevisions.byAgent[agentId ?? ''];
  const globalRevision = state.stateRevisions.byAgent['*'];
  const transport = state.transportState;
  useEffect(() => {
    if (!agentId) return;
    void runtime.loadAgentWork(agentId);
    if (!poll) return;
    const timer = window.setInterval(() => void runtime.loadAgentWork(agentId), 10_000);
    return () => window.clearInterval(timer);
  }, [runtime, agentId, principalId, revision, globalRevision, transport, poll]);
  const work = state.agentWork;
  return work && work.agentId === agentId && work.principalId === principalId ? work.data : null;
}

export function useSessionTranscript(sessionId: string | null) {
  const runtime = useAppRuntime();
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!sessionId) return;
    const store = runtime.transcripts.getOrCreate(sessionId);
    return store.subscribe(() => setTick((t) => t + 1));
  }, [runtime, sessionId]);
  void tick;
  return sessionId ? runtime.transcripts.getOrCreate(sessionId).get() : null;
}
