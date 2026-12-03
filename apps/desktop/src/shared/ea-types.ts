/**
 * Canonical TypeScript mirror of `crates/ea-protocol` wire structures and daemon REST payloads.
 */

export type AgentMode = 'plan' | 'execute';
export type SecurityPreset = 'auto_safe' | 'strict_ask' | 'full_auto';
export type ProviderKind = 'deep_seek' | 'open_ai_compat' | 'mock';

export interface ProviderConfig {
  kind: ProviderKind;
  base_url: string;
  api_key?: string | null;
  model: string;
  context_window: number;
  max_output_tokens: number;
  temperature?: number | null;
}

export interface DaemonConfig {
  provider: ProviderConfig;
  security: SecurityPreset;
  allowed_egress_hosts: string[];
  allow_private_egress_ips: boolean;
  notification_webhook_url?: string | null;
  /** Host directories on the daemon server scanned for selectable repositories/workspaces. */
  workspace_roots?: string[];
}

export interface ServerWorkspaceEntry {
  /** Empty string `""` denotes the daemon-managed per-session isolated sandbox. */
  path: string;
  name: string;
  /** `managed_sandbox` | `git_repo` | `directory` */
  kind: 'managed_sandbox' | 'git_repo' | 'directory';
  is_git_repo: boolean;
}

export type SystemRole = 'system_admin' | 'team_bot_admin' | 'member';

export interface PrincipalRecord {
  id: string;
  employee_id?: string;
  display_name: string;
  email: string;
  role_title: string;
  department?: string;
  location?: string;
  manager_name?: string;
  system_role?: SystemRole;
}

export interface AuthCapabilities {
  can_configure_system: boolean;
  can_manage_team_bots: boolean;
  can_manage_skills: boolean;
  managed_team_bot_ids: string[];
}

export interface AuthSessionInfo {
  session_token: string;
  principal: PrincipalRecord;
  capabilities: AuthCapabilities;
  remember_me: boolean;
  issued_at_ms: number;
  expires_at_ms: number;
  source: string;
}

export type AgentKind = 'personal' | 'team_bot' | 'group';

export type McpInheritance =
  | { mode: 'all' }
  | { mode: 'none' }
  | { mode: 'named'; servers: string[] }
  | { mode: 'except'; servers: string[] };

export type MessageAuthor =
  | { kind: 'human'; principal_id: string; display_name: string }
  | { kind: 'agent'; agent_id: string; handle: string; name: string };

export interface GroupMemberActivity {
  agent_id: string;
  handle: string;
  name: string;
  status: string;
  detail?: string | null;
}

export interface AgentProfile {
  id: string;
  kind: AgentKind;
  name: string;
  handle: string;
  description: string;
  instructions: string;
  avatar_shape: string;
  avatar_color: string;
  owner_id: string;
  owner_display_name: string;
  managers: string[];
  published: boolean;
  default_mode: AgentMode;
  default_security: SecurityPreset;
  isolate_worktree: boolean;
  service_account_label?: string | null;
  skill_names: string[];
  mcp_server_ids: string[];
  mcp_inheritance?: McpInheritance;
  allow_bot_collaboration?: boolean;
  allow_collaborator_routines: boolean;
  approver_ids: string[];
  suggested_prompts: string[];
  is_group?: boolean;
  member_agent_ids?: string[];
  primary_agent_id?: string | null;
  human_member_ids?: string[];
  created_at_ms: number;
  updated_at_ms: number;
}

export interface BotSecretView {
  id: string;
  agent_id: string;
  name: string;
  description: string;
  target_host: string;
  header_name: string;
  redacted_preview: string;
  updated_at_ms: number;
}

export interface SessionMeta {
  session_id: string;
  title: string;
  cwd: string;
  mode: AgentMode;
  security: SecurityPreset;
  provider: ProviderConfig;
  created_at_ms: number;
  updated_at_ms: number;
  last_seq: number;
  agent_id?: string | null;
  agent_kind?: AgentKind | null;
  caller_id?: string | null;
  caller_display_name?: string | null;
  source_repo_cwd?: string | null;
}

export interface CheckpointRecord {
  checkpoint_id: string;
  session_id: string;
  label: string;
  files_changed: string[];
  created_at_ms: number;
}

export interface WorktreeDiffPayload {
  session_id: string;
  isolated: boolean;
  cwd: string;
  source_repo_cwd?: string | null;
  diff: string;
}

export interface PeerTaskSummary {
  session_id: string;
  agent_id?: string | null;
  agent_handle?: string | null;
  caller_id?: string | null;
  caller_display_name?: string | null;
  isolated_worktree: boolean;
  status: string;
  prompt_summary: string;
  touched_files: string[];
  started_at_ms: number;
  updated_at_ms: number;
}

export interface RepoPeerActivityState {
  repoCwd: string;
  peers: PeerTaskSummary[];
  overlapHint?: string | null;
}

export interface WorktreeApplyOutcome {
  applied: boolean;
  dry_run: boolean;
  conflict: boolean;
  changed_files: string[];
  conflicting_files: string[];
  message: string;
}

export interface AuditRecord {
  id: number;
  timestamp_ms: number;
  session_id: string;
  actor: string;
  category: string;
  target: string;
  decision: string;
  reason: string;
}

export type DecisionKind =
  | { kind: 'approve_once' }
  | { kind: 'allow_for_session' }
  | { kind: 'deny'; reason?: string | null };

export type ApprovalCategory = 'shell_command' | 'file_write' | 'network_egress';

export type AttachmentKind = 'image' | 'text' | 'pdf' | 'file';

export interface AttachmentRef {
  attachment_id: string;
  session_id: string;
  filename: string;
  mime_type: string;
  byte_size: number;
  storage_path: string;
  workspace_rel_path?: string | null;
  kind: string;
  created_at_ms: number;
}

export interface AttachmentPreviewPayload {
  attachment: AttachmentRef;
  kind: string;
  text_preview?: string | null;
  truncated: boolean;
  data_url?: string | null;
}

export interface PickedAttachmentPayload {
  filename: string;
  mimeType: string;
  byteSize: number;
  kind: AttachmentKind;
  sourcePath?: string;
  bytesBase64: string;
  previewDataUrl?: string;
}

export interface StagedAttachment extends PickedAttachmentPayload {
  localId: string;
  status: 'ready' | 'uploading' | 'error';
  error?: string;
}

export type Op =
  | {
      type: 'configure_session';
      mode?: AgentMode | null;
      security?: SecurityPreset | null;
      provider?: ProviderConfig | null;
    }
  | {
      type: 'user_turn';
      prompt: string;
      author?: MessageAuthor;
      mentioned_agent_ids?: string[];
      reply_to_seq?: number;
      attachments?: AttachmentRef[];
      client_turn_id?: string | null;
    }
  | { type: 'steer'; message: string }
  | { type: 'approval_decision'; approval_id: string; decision: DecisionKind }
  | { type: 'interrupt' }
  | { type: 'undo_to_checkpoint'; checkpoint_id: string }
  | { type: 'compact_now' };

export interface Submission {
  id: string;
  session_id: string;
  op: Op;
}

export interface TurnUsage {
  prompt_tokens: number;
  completion_tokens: number;
  cached_tokens: number;
  estimated_context_pct: number;
}

export type EventMsg =
  | { type: 'session_configured'; session: SessionMeta }
  | {
      type: 'turn_started';
      turn_id: string;
      user_prompt: string;
      mode: AgentMode;
      author?: MessageAuthor | null;
      speaker?: MessageAuthor | null;
      mentioned_agent_ids?: string[];
      attachments?: AttachmentRef[];
      client_turn_id?: string | null;
    }
  | { type: 'steer_applied'; message: string }
  | { type: 'reasoning_delta'; delta: string; speaker?: MessageAuthor | null }
  | { type: 'text_delta'; delta: string; speaker?: MessageAuthor | null }
  | {
      type: 'tool_call_started';
      call_id: string;
      tool_name: string;
      args_summary: string;
      is_mutating: boolean;
      speaker?: MessageAuthor | null;
    }
  | {
      type: 'tool_output_delta';
      call_id: string;
      stream: string;
      chunk: string;
      speaker?: MessageAuthor | null;
    }
  | {
      type: 'file_diff_applied';
      call_id: string;
      path: string;
      unified_diff: string;
      speaker?: MessageAuthor | null;
    }
  | {
      type: 'approval_required';
      approval_id: string;
      category: ApprovalCategory;
      title: string;
      detail: string;
      command_or_origin: string;
      speaker?: MessageAuthor | null;
      standing_grant_disabled_reason?: string | null;
    }
  | { type: 'approval_resolved'; approval_id: string; decision: DecisionKind }
  | { type: 'group_turn_state_changed'; active_members: GroupMemberActivity[] }
  | {
      type: 'checkpoint_created';
      checkpoint_id: string;
      label: string;
      files_changed: string[];
      created_at_ms: number;
    }
  | { type: 'checkpoint_restored'; checkpoint_id: string; files_restored: number }
  | { type: 'context_compacted'; before_tokens: number; after_tokens: number; summary: string }
  | {
      type: 'subagent_update';
      subagent_id: string;
      role: string;
      status: string;
      summary?: string | null;
    }
  | {
      type: 'repo_peer_activity';
      repo_cwd: string;
      peers: PeerTaskSummary[];
      overlap_hint?: string | null;
    }
  | {
      type: 'turn_completed';
      turn_id: string;
      usage: TurnUsage;
      status: 'completed' | 'interrupted' | 'failed';
      error?: string;
      speaker?: MessageAuthor | null;
    }
  | { type: 'error'; message: string };

export interface Event {
  seq: number;
  timestamp_ms: number;
  session_id: string;
  turn_id?: string | null;
  msg: EventMsg;
}

export type McpTransportSpec =
  | {
      transport: 'stdio';
      command: string;
      args: string[];
      env: Record<string, string>;
    }
  | {
      transport: 'http';
      url: string;
      headers: Record<string, string>;
    };

export interface McpServerRecord {
  id: string;
  name: string;
  enabled: boolean;
  spec: McpTransportSpec;
  created_at_ms: number;
}

export interface McpToolBrief {
  name: string;
  qualified_name: string;
  description: string;
}

export interface McpServerStatus {
  server: McpServerRecord;
  connected: boolean;
  tools: McpToolBrief[];
  error?: string | null;
  source?: string | null;
  startup_timeout_sec?: number | null;
  tool_timeout_sec?: number | null;
  oauth_status?: string | null;
}

export interface McpDoctorReport {
  server_id: string;
  server_name: string;
  ok: boolean;
  latency_ms: number;
  transport: string;
  tool_count: number;
  oauth_status: string;
  detail: string;
  checked_at_ms: number;
}

export type RoutineTrigger =
  | { kind: 'cron'; expr: string }
  | { kind: 'interval'; seconds: number }
  | { kind: 'once'; run_at_ms: number }
  | { kind: 'webhook' };

export interface RoutineRecord {
  id: string;
  name: string;
  cwd: string;
  prompt: string;
  mode: AgentMode;
  trigger: RoutineTrigger;
  webhook_secret: string;
  enabled: boolean;
  created_at_ms: number;
  last_run_ms?: number | null;
  next_run_ms?: number | null;
  last_session_id?: string | null;
  last_status?: string | null;
  agent_id?: string | null;
  created_by?: string | null;
}

export type MemoryScope = 'global' | 'workspace' | 'agent';

export interface MemoryRecord {
  id: string;
  scope: MemoryScope;
  workspace_cwd?: string | null;
  agent_id?: string | null;
  author_id?: string | null;
  key: string;
  content: string;
  tags: string[];
  updated_at_ms: number;
}

export interface SkillRecord {
  name: string;
  description: string;
  scope: string;
  path: string;
  instructions: string;
}

export interface HookRuleRecord {
  id: string;
  name: string;
  event: string;
  tool_matcher?: string | null;
  command?: string | null;
  webhook_url?: string | null;
  enabled: boolean;
  created_at_ms: number;
}

export interface HealthStatus {
  status: string;
  version: string;
  active_sessions: number;
  default_provider: ProviderConfig;
  auth_required: boolean;
}

export interface HostDaemonDiagnostics {
  reachable: boolean;
  daemonUrl: string;
  managedByApp: boolean;
  pid: number | null;
  binaryPath: string | null;
  lastError: string | null;
  health: HealthStatus | null;
  logs: string[];
}

export interface SidebarSectionConfig {
  id: string;
  name: string;
  agentIds: string[];
}
