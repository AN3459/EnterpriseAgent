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

export interface EnterpriseConfig {
  mode: 'legacy' | 'enterprise';
  personal_agent_enabled: boolean;
  personal_routines_enabled: boolean;
  personal_connectors_enabled: boolean;
  team_bot_enabled: boolean;
  group_chat_enabled: boolean;
  group_boro_enabled: boolean;
  cloud_fallback_enabled: boolean;
}

export interface InferenceConfig {
  max_in_flight: number;
  max_heavy_test_runners?: number;
  max_heavy_tasks_per_user: number;
  max_subagents_per_task: number;
  interactive_context_tokens: number;
  task_context_tokens: number;
  interactive_output_tokens: number;
  task_output_tokens: number;
  automatic_compaction?: boolean;
  conversation_memory_writes?: boolean;
  automatic_personal_memory?: boolean;
  max_task_segments?: number;
  max_pending: number;
  background_idle_only: boolean;
  mac_studio_preset?: ProviderConfig;
}

export interface DaemonConfig {
  desktop?: { enabled:boolean; host_pool:string };
  browser?: { enabled:boolean; slots:number };
  enterprise?: EnterpriseConfig;
  inference?: InferenceConfig;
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

export type BulkUserConflictMode = 'skip' | 'update';

export interface BulkImportUserRow {
  row_number: number;
  id?: string;
  employee_id: string;
  display_name: string;
  email?: string;
  department?: string;
  role_title?: string;
  location?: string;
  manager_name?: string;
  system_role?: SystemRole;
  password?: string;
}

export interface BulkImportUsersRequest {
  rows: BulkImportUserRow[];
  on_conflict: BulkUserConflictMode;
  default_password?: string;
}

export interface BulkImportRowFailure {
  row_number: number;
  employee_id: string;
  reason: string;
}

export interface BulkImportUsersResult {
  created_count: number;
  updated_count: number;
  skipped_count: number;
  failures: BulkImportRowFailure[];
}

export type EmployeeSheetError =
  | 'legacy_xls'
  | 'unsupported_file'
  | 'file_too_large'
  | 'malformed_sheet'
  | 'missing_headers'
  | 'duplicate_headers'
  | 'too_many_rows'
  | 'no_rows'
  | 'file_io';

export interface ParsedEmployeeSheet {
  filename: string;
  rows: BulkImportUserRow[];
  failures: BulkImportRowFailure[];
}

export type EmployeeSheetResult =
  | { ok: true; sheet: ParsedEmployeeSheet }
  | { ok: false; error: EmployeeSheetError };

export interface AuthCapabilities {
  can_configure_system: boolean;
  can_manage_team_bots: boolean;
  can_manage_skills: boolean;
  managed_team_bot_ids: string[];
}

export interface ServerCapabilities {
  protocol_version: number;
  minimum_client_version: number;
  negotiated_version: number;
  continuous_chat_v1?: boolean;
  protocol_features?: string[];
  features: EnterpriseConfig;
  capabilities: AuthCapabilities;
  visible_departments: string[];
  default_entry: 'personal' | 'team';
  primary_leader_agent_id?: string | null;
}

export interface AuthSessionInfo {
  server?: ServerCapabilities;
  session_token: string;
  principal: PrincipalRecord;
  capabilities: AuthCapabilities;
  remember_me: boolean;
  issued_at_ms: number;
  expires_at_ms: number;
  source: string;
}

export type AgentKind = 'personal' | 'team_bot' | 'group';

export type BotVisibility = 'private' | 'restricted' | 'department' | 'organization';
export type BotAccessRole = 'owner' | 'manager' | 'collaborator' | 'viewer';
export type GrantSubjectKind = 'user' | 'department' | 'organization';

export interface BotAccessGrant {
  subject_kind: GrantSubjectKind;
  subject_id: string;
  role: BotAccessRole;
}

export type McpInheritance =
  | { mode: 'all' }
  | { mode: 'none' }
  | { mode: 'named'; servers: string[] }
  | { mode: 'except'; servers: string[] };

export type MessageAuthor =
  | {
      kind: 'human';
      principal_id: string;
      display_name: string;
      employee_id?: string | null;
      role_title?: string | null;
      department?: string | null;
    }
  | { kind: 'agent'; agent_id: string; handle: string; name: string };

export interface GroupMemberActivity {
  role?: 'primary' | 'advisory' | null;
  agent_id: string;
  handle: string;
  name: string;
  status: string;
  detail?: string | null;
}

export interface AdminUserSummary {
  principal: PrincipalRecord;
  managed_bot_ids: string[];
  managed_group_ids: string[];
  approver_agent_ids: string[];
  joined_group_ids: string[];
  has_personal_boro: boolean;
}

export interface AdminPersonalBotSummary {
  id: string;
  name: string;
  owner_id: string;
  owner_display_name: string;
  owner_department: string;
  updated_at_ms: number;
}

export interface AdminSystemStats {
  total_users: number;
  system_admin_count: number;
  team_bot_admin_count: number;
  bot_scoped_manager_count: number;
  total_team_bots: number;
  published_team_bots: number;
  total_groups: number;
  total_personal_bots: number;
}

export interface DepartmentMembership {
  principal_id: string;
  role: 'admin' | 'member';
  status: 'active' | 'inactive';
  is_primary: boolean;
}

export interface DepartmentBotView {
  agent_id: string;
  job_code: string;
  status: 'active' | 'retiring' | 'archived';
  is_leader: boolean;
}

export interface DepartmentView {
  id: string;
  name: string;
  owner_principal_id: string;
  leader_agent_id?: string | null;
  status: 'draft' | 'active' | 'disabled';
  revision: number;
  can_manage: boolean;
  members: DepartmentMembership[];
  bots: DepartmentBotView[];
}

export interface ProactiveMessageItemRecord {
  item_key: string;
  project_id: string;
  run_id?: string | null;
  step_key?: string | null;
  expected_revision: number;
  recipient_id: string;
  state: string;
}

export interface ProactiveMessageMeta {
  message_id: string;
  run_id?: string | null;
  step_key?: string | null;
  reply_required: boolean;
  action_kind: string;
  department_id?: string | null;
  speaker_agent_id?: string | null;
  origin_agent_id?: string | null;
  expires_at_ms?: number | null;
  item_keys?: string[];
}

export interface ProactiveMessageRecord {
  message_id: string;
  event_key: string;
  run_id?: string | null;
  step_key?: string | null;
  department_id?: string | null;
  origin_agent_id?: string | null;
  speaker_agent_id: string;
  recipient_id: string;
  target_session_id?: string | null;
  expected_revision: number;
  action_kind: string;
  reply_required: boolean;
  title: string;
  body: string;
  delivery_state: string;
  reply_state: string;
  expires_at_ms?: number | null;
  created_at_ms: number;
  updated_at_ms: number;
  items: ProactiveMessageItemRecord[];
}

export interface ProactiveItemResult {
  item_key: string;
  project_id: string;
  action: string;
  qa_agent_id?: string | null;
  qa_session_id?: string | null;
  qa_run_id?: string | null;
  task_id?: string | null;
  deferred_until_ms?: number | null;
}

export interface ProactiveResponseResult {
  status: string;
  message_id: string;
  executed: boolean;
  reason?: string;
  routed_leader_agent_id?: string;
  historical_speaker_agent_id?: string;
  target_session_id?: string;
  run_id?: string;
  item_results?: ProactiveItemResult[];
}

export interface ProactivePreferences {
  timezone: string;
  quiet_start_hour?: number | null;
  quiet_end_hour?: number | null;
  cooldown_secs: number;
}

export interface ProactiveItemActionInput {
  item_key: string;
  action: 'qa' | 'defer';
  deferred_until_ms?: number | null;
}

export interface BotPlacementInput {
  department_id: string;
  expected_revision: number;
  job_code: string;
  workspace_policy: 'isolated' | 'shared';
  workspace_kind?: WorkspaceKind;
  default_project_id?: string | null;
}

export interface DepartmentServiceIdentity {
  identity_id: string;
  provider: string;
  external_ref: string;
  display_label: string;
  default_mailbox: boolean;
  status: string;
  revision: number;
}

export interface DepartmentConnectorCeiling {
  action: string;
  resource_scope: string;
  may_write: boolean;
}

export interface DepartmentConnectorBinding {
  connector_id: string;
  identity_id: string;
  mcp_server_id: string;
  status: string;
  revision: number;
  runtime_connected: boolean;
  ceilings: DepartmentConnectorCeiling[];
}

export interface DepartmentConnectorTestResult {
  connector_id: string;
  department_id: string;
  identity_id: string;
  mcp_server_id: string;
  status: string;
  runtime_connected: boolean;
  active_revision?: number | null;
  ceiling_count: number;
  ok: boolean;
}

export interface DepartmentConnectorGrant {
  grant_id: string;
  agent_id: string;
  action: string;
  resource: string;
  expires_at_ms: number;
  status: string;
  approval_policy: string;
  revision: number;
  leader_only: boolean;
}

export interface DepartmentDelegationRule {
  delegation_id: string;
  grant_id: string;
  principal_id: string;
  approver_id: string;
  task_id: string;
  trigger_source: string;
  expires_at_ms: number;
  status: string;
  revision: number;
}

export interface DepartmentMigrationEmployeeRow {
  principal_id: string;
  legacy_label: string;
  candidates: string[];
  selected?: string | null;
  decision: string;
}

export interface DepartmentMigrationPreview {
  employees: DepartmentMigrationEmployeeRow[];
  unassigned_bots: string[];
  ambiguous_grants: string[];
  groups_to_review: string[];
}

export interface DaemonReadiness {
  ready: boolean;
  draining: boolean;
  deployment_mode?: 'legacy' | 'enterprise';
  enterprise_prerequisites_ok?: boolean;
  business?: {
    status: string;
    active_sessions: number;
    queued_runs: number;
    running_runs: number;
    waiting_approval_runs: number;
    waiting_child_runs: number;
  };
  inference?: {
    provider_kind: ProviderKind;
    model: string;
    base_url_configured: boolean;
    pool_running: number;
    pool_pending: number;
    max_in_flight: number;
    max_pending: number;
    cloud_fallback_enabled: boolean;
  };
  tools?: {
    shell_sandbox: string;
    office_python_configured: boolean;
    db_bytes: number;
    latest_backup_at_ms?: number | null;
  };
}

export interface DaemonDrainResult {
  draining: boolean;
  active_sessions: number;
  queued_runs: number;
  running_runs: number;
  waiting_approval_runs: number;
  waiting_child_runs: number;
  sqlite_integrity: string;
}

export interface AdminOpsDepartmentStat {
  department_id: string;
  department_name: string;
  status: string;
  total_runs: number;
  completed_runs: number;
  failed_runs: number;
  active_runs: number;
  queued_runs?: number;
  running_runs?: number;
  waiting_approval_runs?: number;
  waiting_child_runs?: number;
  pending_approvals?: number;
  max_queue_age_ms?: number;
  failed_runs_24h?: number;
  success_rate_pct: number;
}

export interface AdminOpsOverview {
  generated_at_ms: number;
  draining?: boolean;
  inference_pool: {
    running: number;
    pending: number;
    max_in_flight: number;
    max_pending: number;
    background_wait_ms: number;
  };
  queue_summary: {
    queued_runs: number;
    running_runs: number;
    waiting_approval_runs: number;
    waiting_child_runs: number;
    max_queue_age_ms: number;
    pending_approvals: number;
    recent_failures_24h: number;
  };
  failure_breakdown?: {
    failed: number;
    needs_review: number;
    budget_exceeded: number;
  };
  reliability?: {segments:number; continued:number; paused:number; unconfirmed:number} | null;
  bot_collab_health?: {
    open_conversations: number;
    escalated_conversations: number;
    queued_deliveries: number;
    needs_review_deliveries: number;
  };
  departments: AdminOpsDepartmentStat[];
  storage: {
    db_bytes: number;
    shared_blobs_bytes?: number;
    free_disk_bytes?: number | null;
    latest_backup_at_ms?: number | null;
    backup_status: string;
  };
}

export interface AdminSystemOverview {
  users: AdminUserSummary[];
  virtual_employees: AgentProfile[];
  groups: AgentProfile[];
  personal_bots: AdminPersonalBotSummary[];
  stats: AdminSystemStats;
  generated_at_ms: number;
}

export interface BotMarkdownDocView {
  agent_id: string;
  doc_kind: 'soul' | 'memory';
  filename: 'SOUL.md' | 'MEMORY.md' | string;
  subtitle: string;
  markdown: string;
  preview_excerpt: string;
  entry_count: number;
  memory_version?: number | null;
  can_edit: boolean;
  governance_hint: string;
  updated_at_ms: number;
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
  owner_department?: string;
  managers: string[];
  published: boolean;
  visibility?: BotVisibility;
  access_grants?: BotAccessGrant[];
  allow_member_add_bot?: boolean;
  title?: string | null;
  role?: string | null;
  creator_context?: string | null;
  template_id?: string | null;
  setup_completed?: boolean;
  setup_handled_by_server?: boolean;
  default_mode: AgentMode;
  default_security: SecurityPreset;
  isolate_worktree: boolean;
  default_workspace_cwd?: string | null;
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
  viewer_is_owner?: boolean | null;
  viewer_can_manage?: boolean | null;
  viewer_role?: BotAccessRole | null;
  viewer_session_id?: string | null;
  running_session_ids?: string[];
  awaiting_session_ids?: string[];
  active_group_room_ids?: string[];
  last_publish_receipt?: string | null;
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
  department_id?: string | null;
  project_id?: string | null;
  thread_purpose?: string | null;
  parent_session_id?: string | null;
  task_id?: string | null;
  workspace_kind?: WorkspaceKind | null;
  baseline_sha?: string | null;
  task_branch?: string | null;
  git_initialized?: boolean | null;
}

export interface AgentTaskView {
  collaboration?: {
    work_id: string;
    owner: string | null;
    input_revision: number;
    state: string;
    reason: string | null;
  } | null;
  task_id: string;
  agent_id: string;
  owner_principal_id: string;
  parent_session_id?: string | null;
  thread_session_id: string;
  source_entry_seq?: number | null;
  source_quote?: string | null;
  title: string;
  status: 'open' | 'done';
  pinned_at_ms?: number | null;
  last_read_seq: number;
  created_at_ms: number;
  updated_at_ms: number;
  completed_at_ms?: number | null;
  runtime_state: 'blocked' | 'in_progress' | 'idle' | 'done';
  unread_count: number;
}

export interface SubagentRecord {
  subagent_id: string;
  role: string;
  status: string;
  summary?: string | null;
  started_at_ms: number;
  fresh_until_ms: number;
}

export interface AsyncBotTaskView {
  delivery_id: string;
  sender_agent_id?: string | null;
  target_agent_id: string;
  caller_id?: string | null;
  mode: string;
  status: string;
  prompt_summary: string;
  session_id?: string | null;
  started_at_ms: number;
  updated_at_ms: number;
}

export type TeamBotQueueStatus = 'running' | 'waiting_approval' | 'queued';

export interface TeamBotQueueItemView {
  queue_id: string;
  agent_id: string;
  session_id: string;
  caller_id: string;
  caller_display_name: string;
  caller_employee_id?: string | null;
  prompt_summary: string;
  status: TeamBotQueueStatus;
  position: number;
  current_step?: string | null;
  enqueued_at_ms: number;
  started_at_ms?: number | null;
  can_cancel: boolean;
}

export interface TeamBotCompletedTaskSummary {
  queue_id: string;
  caller_display_name: string;
  prompt_summary: string;
  status: string;
  finished_at_ms: number;
}

export interface TeamBotQueueSnapshot {
  shared_workspace_cwd: string;
  active?: TeamBotQueueItemView | null;
  queued: TeamBotQueueItemView[];
  recent_completed?: TeamBotCompletedTaskSummary[];
  allowed_operations?: string[];
}

export interface TeamBotDuplicateTask {
  caller_name: string;
  prompt_summary: string;
  status: TeamBotQueueStatus;
  position: number;
  subscribed: boolean;
}

export interface AgentWorkSnapshot {
  agent_id: string;
  tasks: AgentTaskView[];
  subagents: SubagentRecord[];
  async_tasks: AsyncBotTaskView[];
  routines: RoutineRecord[];
  generated_at_ms: number;
  queue?: TeamBotQueueSnapshot | null;
}

export interface TeamReviewItem {
  id: string;
  agent_id: string;
  kind: 'memory' | 'skill' | 'soul';
  status: 'pending' | 'approved' | 'rejected';
  key_or_name: string;
  summary: string;
  proposed_content: string;
  tags: string[];
  proposer_id?: string | null;
  proposer_name?: string | null;
  source_session_id?: string | null;
  reviewer_id?: string | null;
  reviewer_name?: string | null;
  review_note?: string | null;
  created_at_ms: number;
  reviewed_at_ms?: number | null;
}

export interface ChannelInstallation {
  id: string;
  agent_id: string;
  provider: 'slack' | 'teams';
  workspace_or_tenant_id: string;
  workspace_name: string;
  status: 'not_connected' | 'pending_admin_approval' | 'connected' | 'update_required' | 'error';
  bot_token_secret_name?: string | null;
  signing_secret?: string | null;
  installed_by?: string | null;
  approved_by?: string | null;
  updated_at_ms: number;
}

export interface ChannelIdentityLink {
  provider: 'slack' | 'teams';
  external_user_id: string;
  principal_id: string;
  updated_at_ms: number;
}

export interface GroupSharedArtifact {
  name: string;
  path: string;
  kind: string;
  byte_size: number;
  updated_at_ms: number;
}

export interface GroupSharedArtifactContent {
  name: string;
  path: string;
  kind: 'markdown' | 'html' | 'svg' | 'json' | 'csv';
  text: string;
  truncated: boolean;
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

export interface UserQuestionOption {
  label: string;
  description: string;
}

export interface UserQuestionItem {
  id: string;
  header: string;
  question: string;
  multi_select: boolean;
  options: UserQuestionOption[];
}

export interface UserQuestionAnswer {
  selected_labels: string[];
  custom_text?: string | null;
}

export type UserQuestionResponse =
  | { outcome: 'submitted'; answers: Record<string, UserQuestionAnswer> }
  | { outcome: 'skipped' }
  | { outcome: 'superseded_by_chat' };

export type ApprovalCategory = 'shell_command' | 'file_write' | 'network_egress' | 'connector_write' | 'computer_action';

export type AttachmentKind = 'image' | 'text' | 'pdf' | 'spreadsheet' | 'presentation' | 'file';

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
  office_count?: number;
}

export interface AttachmentPreviewPayload {
  attachment: AttachmentRef;
  kind: string;
  text_preview?: string | null;
  truncated: boolean;
  data_url?: string | null;
}

export interface OfficeCell {
  cell: string;
  row: number;
  col: number;
  value: string;
  formula?: string;
  is_numeric: boolean;
  row_span: number;
  col_span: number;
  merged_into?: string | null;
}

export interface OfficeSheet {
  name: string;
  cells: OfficeCell[];
  total_rows: number;
  total_cols: number;
  truncated: boolean;
}

export interface OfficeShape {
  shape_id: string;
  placeholder_type: string;
  x_pct: number;
  y_pct: number;
  w_pct: number;
  h_pct: number;
  pt: number;
  text: string;
  table?: string[][];
  chart_title?: string;
}

export interface OfficeSlide {
  page: number;
  title: string;
  notes: string;
  shapes: OfficeShape[];
  layout_warnings: string[];
}

export type OfficePreview =
  | { kind: 'workbook'; sheets: OfficeSheet[] }
  | { kind: 'presentation'; images_available: boolean; deck: { aspect_ratio: number; slides: OfficeSlide[] } };

export interface OfficeSlideImage {
  kind: 'slide_image';
  page: number;
  image_data_url: string | null;
}

export interface OfficeTemplate {
  id: string;
  name: string;
  description: string;
  builtin: boolean;
  scope: 'global' | 'agent_id';
  agent_id?: string | null;
  layouts: { name: string; kind: string; slots: { kind: string; index?: string | null; name: string }[] }[];
}

export interface OfficeTemplateUpload {
  name: string;
  description: string;
  agent_id?: string;
  data_base64: string;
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

export type DeliveryMode = 'auto' | 'btw' | 'steer' | 'queue' | 'interrupt_and_send';

export interface PendingAttachmentSpec {
  attachment_id: string;
  filename: string;
  mime_type: string;
  byte_size: number;
  expected_digest?: string | null;
}

export type SessionInputState =
  | 'received'
  | 'attached'
  | 'consumed'
  | 'completed'
  | 'rejected'
  | 'cancelled';

export type InputAttachmentState = 'uploading' | 'ready' | 'failed' | 'removed';

export interface ContinuousSubmitReceipt {
  accepted: boolean;
  client_turn_id: string;
  session_id: string;
  server_seq?: number;
  state?: SessionInputState;
  run_id?: string | null;
  reason_code?: string | null;
  error?: string | null;
}

export interface PersistedRunSummary {
  run_id: string;
  state: string;
  revision: number;
  source: string;
  created_at_ms: number;
  updated_at_ms: number;
  task_id?: string | null;
  parent_run_id?: string | null;
  link?: string | null;
}

export interface PersistedRunStep {
  revision: number;
  state: string;
  at_ms: number;
}

export interface PersistedRunApproval {
  approval_id: string;
  run_id?: string;
  status: string;
  category?: string;
  action_summary?: string;
  deadline?: number;
  approver_id?: string | null;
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
      display_text?: string | null;
      initiator?: string | null;
      delivery_mode?: DeliveryMode | null;
      in_reply_to_message_id?: string | null;
      client_stream_id?: string | null;
      client_seq?: number | null;
      pending_attachments?: PendingAttachmentSpec[];
    }
  | {
      type: 'attachment_ready';
      client_turn_id: string;
      attachment_id: string;
      state: InputAttachmentState;
      attachment?: AttachmentRef | null;
      error?: string | null;
    }
  | { type: 'steer'; message: string; attachments?: AttachmentRef[] }
  | {
      type: 'side_question';
      question: string;
      attachments?: AttachmentRef[];
      author?: MessageAuthor | null;
      client_turn_id?: string | null;
    }
  | { type: 'approval_decision'; approval_id: string; decision: DecisionKind }
  | {
      type: 'answer_user_question';
      request_id: string;
      response: UserQuestionResponse;
      answered_by?: MessageAuthor | null;
    }
  | { type: 'interrupt' }
  | { type: 'undo_to_checkpoint'; checkpoint_id: string }
  | { type: 'compact_now' };

export interface Submission {
  id: string;
  session_id: string;
  op: Op;
}

export interface MemoryCandidate {
  id: string;
  revision: string;
  updated_at_ms: number;
  isolated: boolean;
  reason: 'legacy_flush' | 'summary';
}

export interface TurnUsage {
  effective_window?: number;
  estimated_input?: number;
  reserved_output?: number;
  budget?: {segment:number; segment_limit:number; generated:number; calls:number; compression:number; unresolved:number};
  calls?: number;
  missing_usage_calls?: number;
  missing_cache_calls?: number;
  last_step?: Pick<TurnUsage, 'prompt_tokens' | 'completion_tokens' | 'cached_tokens'>;
  prompt_tokens: number;
  completion_tokens: number;
  cached_tokens: number;
  estimated_context_pct: number;
}

export type EventMsg =
  | { type: 'session_configured'; session: SessionMeta }
  | {
      type: 'input_accepted';
      client_turn_id: string;
      session_id: string;
      server_seq: number;
      state: SessionInputState;
      run_id?: string | null;
      reason_code?: string | null;
      client_stream_id?: string | null;
      client_seq?: number | null;
      prompt?: string;
      attachments?: AttachmentRef[];
      pending_attachments?: PendingAttachmentSpec[];
      author?: MessageAuthor | null;
    }
  | {
      type: 'input_rejected';
      client_turn_id: string;
      session_id: string;
      reason_code: string;
      message: string;
    }
  | {
      type: 'input_consumed';
      client_turn_id: string;
      session_id: string;
      server_seq: number;
      run_id?: string | null;
      turn_id?: string | null;
      step: number;
    }
  | {
      type: 'input_attachment_updated';
      client_turn_id: string;
      session_id: string;
      attachment_id: string;
      state: InputAttachmentState;
      attachment?: AttachmentRef | null;
      error?: string | null;
    }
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
      display_text?: string | null;
      initiator?: string | null;
      duplicate_task?: TeamBotDuplicateTask | null;
      proactive_meta?: ProactiveMessageMeta | null;
    }
  | {
      type: 'turn_queued';
      queue_id: string;
      position: number;
      active_caller_name: string;
      active_prompt_summary: string;
      user_prompt?: string | null;
      attachments?: AttachmentRef[];
      author?: MessageAuthor | null;
      client_turn_id?: string | null;
    }
  | { type: 'turn_dequeued'; queue_id: string; reason: string; client_turn_id?: string | null }
  | { type: 'steer_applied'; message: string }
  | {
      type: 'side_question_started';
      question_id: string;
      question: string;
      author?: MessageAuthor | null;
    }
  | {
      type: 'side_question_answered';
      question_id: string;
      question: string;
      answer: string;
      speaker?: MessageAuthor | null;
      elapsed_ms?: number;
    }
  | { type: 'reasoning_delta'; delta: string; speaker?: MessageAuthor | null }
  | { type: 'text_delta'; delta: string; speaker?: MessageAuthor | null }
  | { type: 'assistant_attachment_delivered'; attachment: AttachmentRef; label?: string | null; speaker?: MessageAuthor | null }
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
      requested_by?: string | null;
    }
  | { type: 'approval_resolved'; approval_id: string; decision: DecisionKind }
  | {
      type: 'user_question_required';
      request_id: string;
      call_id: string;
      questions: UserQuestionItem[];
      speaker?: MessageAuthor | null;
      requested_by?: string | null;
    }
  | {
      type: 'user_question_resolved';
      request_id: string;
      response: UserQuestionResponse;
      answered_by?: MessageAuthor | null;
    }
  | { type: 'group_turn_state_changed'; active_members: GroupMemberActivity[] }
  | {
      type: 'group_member_settlement';
      agent_id: string;
      handle: string;
      name: string;
      status: string;
      detail?: string | null;
    }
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
      type: 'agent_state_changed';
      agent_id: string;
      families: string[];
      changed_at_ms: number;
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

export type OutlookAuthConfig =
  | {
      mode: 'delegated_oauth';
      tenant_id: string;
      client_id: string;
      access_token?: string;
      refresh_token?: string;
      expires_at_ms?: number;
    }
  | {
      mode: 'client_credentials';
      tenant_id: string;
      client_id: string;
      client_secret: string;
      mailbox_email: string;
    };

export type McpTransportSpec =
  | { transport: 'stdio'; command: string; args: string[]; env: Record<string, string> }
  | { transport: 'http'; url: string; headers: Record<string, string> }
  | {
      transport: 'builtin_outlook';
      graph_base_url?: string;
      authority_base_url?: string;
      account_email?: string;
      account_display_name?: string;
      pub_auth: OutlookAuthConfig;
      require_write_approval: boolean;
    }
  | {
      transport: 'builtin_gitea';
      base_url: string;
      access_token: string;
      default_owner?: string;
      account_login?: string;
      account_email?: string;
      require_write_approval: boolean;
    };

export interface McpServerRecord {
  id: string;
  name: string;
  enabled: boolean;
  spec: McpTransportSpec;
  created_at_ms: number;
  owner_agent_id?: string;
  preset_id?: string;
  account_identity?: string;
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

export interface AgentConnector {
  server: Pick<McpServerRecord, 'id' | 'name' | 'enabled'> &
    Partial<Pick<McpServerRecord, 'spec' | 'preset_id' | 'account_identity'>>;
  connected: boolean;
  kind: McpTransportSpec['transport'];
  tool_count: number;
  error?: string | null;
  tools?: McpToolBrief[];
}

export interface AgentConnectorsResponse {
  can_configure: boolean;
  connectors: AgentConnector[];
}

export type AgentConnectorsLoadError = 'not_found' | 'sign_in' | 'forbidden' | 'unavailable';

export type AgentConnectorsResult =
  | AgentConnectorsResponse
  | { error: AgentConnectorsLoadError };

export interface McpPresetTemplate {
  id: string;
  icon: string;
  audience: 'personal' | 'team_bot' | 'both';
  transport: McpTransportSpec['transport'];
  title_key: string;
  personal_title_key?: string | null;
  description_key: string;
  fields: { name: string; label_key: string; secret: boolean; required: boolean; default?: string | null }[];
  command?: string | null;
  args: string[];
  url?: string | null;
}

export interface McpRuntimeCheck {
  name: string;
  available: boolean;
  version?: string | null;
}

export interface McpSnippetServer {
  name: string;
  spec: McpTransportSpec;
  sensitive_fields: string[];
  draft_id?: string | null;
}

export interface DeviceCodeChallenge {
  challenge_id: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
}

export type DeviceCodePoll =
  | { state: 'pending'; interval: number }
  | { state: 'expired' | 'denied' }
  | { state: 'authorized'; status: McpServerStatus };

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
  timezone?: string;
  budget?: { context_tokens: number; output_tokens: number };
  dry_run?: { workflow?: string | null; draining: boolean; manual_allowed: boolean };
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
  run_as_display_name?: string | null;
  run_as_is_viewer?: boolean | null;
  viewer_can_trigger?: boolean | null;
  viewer_can_toggle?: boolean | null;
  viewer_can_delete?: boolean | null;
  origin_session_id?: string | null;
  notify_on_complete?: boolean;
}

export type NotificationPriority = 'info' | 'success' | 'warning' | 'urgent';

export interface NativeNotificationDelivery {
  delivered: boolean;
  deliveredVia: 'electron' | 'macos_osascript' | 'win_balloon' | 'blocked';
}

export interface NotificationPreferences {
  minimizeToTray: boolean;
  desktopNotifications: boolean;
  notificationSound: boolean;
  doNotDisturb: boolean;
}

export interface NotificationToast {
  id: string;
  kind: string;
  title: string;
  body: string;
  priority: NotificationPriority;
  targetSessionId?: string | null;
  persistent: boolean;
}

export interface NotificationInbox {
  notifications: NotificationRecord[];
  unread_count: number;
}

export interface NotificationRecord {
  id: string;
  recipient_principal_id: string;
  kind: string;
  priority: NotificationPriority;
  title: string;
  body: string;
  agent_id?: string | null;
  agent_name?: string | null;
  target_session_id?: string | null;
  report_session_id?: string | null;
  routine_id?: string | null;
  proactive_message_id?: string | null;
  run_id?: string | null;
  read_at_ms?: number | null;
  created_at_ms: number;
}

export type UserPushEvent =
  | { type: 'connected'; principal_id: string; unread_count: number }
  | { type: 'notification_created'; notification: NotificationRecord; unread_count: number }
  | { type: 'notifications_synced'; unread_count: number }
  | { type: 'agent_state_changed'; agent_id: string; families: string[]; changed_at_ms: number }
  | {
      type: 'permissions_updated';
      principal_id: string;
      reason: string;
      updated_at_ms: number;
    };

export type MemoryScope = 'global' | 'workspace' | 'agent' | 'user';
export type MemoryTier = 'profile' | 'log' | 'journal';

export interface MemoryRecord {
  id: string;
  scope: MemoryScope;
  workspace_cwd?: string | null;
  agent_id?: string | null;
  author_id?: string | null;
  key: string;
  content: string;
  tags: string[];
  tier: MemoryTier;
  learned_at_ms: number;
  updated_at_ms: number;
}

export interface TeamContextSummaryView {
  agent_id: string;
  memory_version: number;
  generated_at_ms: number;
  prose: string;
  summary_model: string;
  approved_fact_count: number;
  pending_review_count: number;
}

export interface MemoryFolderView {
  agent_id: string;
  profile: MemoryRecord[];
  logs: Record<string, MemoryRecord[]>;
}

export interface ImportedPersonalMemoryDoc {
  doc: BotMarkdownDocView;
  imported_fact_count: number;
  skipped_credential_count: number;
}

export interface ImportMemoryResponse {
  session_id: string;
  target_agent_id: string;
  imported_char_count: number;
  imported_fact_count: number;
  skipped_credential_count: number;
}

export interface BatchPromoteMemoriesResponse {
  target_agent_id: string;
  created_count: number;
  already_shared_count: number;
  kept_private_count: number;
  queued_for_review: boolean;
}

export interface BotTemplateRecipe {
  id: string;
  name: string;
  description: string;
  title?: string | null;
  role?: string | null;
  instructions: string;
  suggested_prompts: string[];
  skill_names: string[];
  mcp_server_ids: string[];
  routines: Array<{
    name: string;
    prompt: string;
    cron?: string | null;
    interval_secs?: number | null;
  }>;
  memories: Array<{ key: string; content: string; tier: MemoryTier }>;
  trusted: boolean;
  tags: string[];
}

export interface SkillRecord {
  name: string;
  title?: string;
  description: string;
  scope: string;
  path: string;
  instructions: string;
  version?: string | null;
  content_digest?: string | null;
  allowed_job_codes?: string[];
  required_tools?: string[];
  revoked?: boolean;
}

export interface SkillDocument {
  name: string;
  title: string;
  description: string;
  instructions: string;
  version?: string | null;
  allowed_job_codes?: string[];
  required_tools?: string[];
}

export type ToolSelectionMode = 'inherit' | 'explicit';

export type ToolRiskLevel =
  | 'read_only'
  | 'network'
  | 'workspace_write'
  | 'shell_exec'
  | 'external_action'
  | 'governance';

export interface ToolCatalogEntry {
  id: string;
  group_id: string;
  label_key: string;
  description_key: string;
  risk: ToolRiskLevel;
  requires_approval_hint: string;
  schema_bytes: number;
  estimated_tokens: number;
  paired_tools?: string[];
  sub_tools?: string[];
}

export interface ToolProfileRevision {
  profile_id: string;
  department_id?: string | null;
  job_code: string;
  name: string;
  version: number;
  parent_revision?: number | null;
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  updated_by: string;
  created_at_ms: number;
  change_reason: string;
}

export interface ToolBinding {
  agent_id: string;
  department_id?: string | null;
  job_code?: string | null;
  profile_id?: string | null;
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  revision: number;
  updated_by: string;
  updated_at_ms: number;
  change_reason: string;
}

export interface EffectiveToolItem {
  tool_id: string;
  exposed_to_model: boolean;
  callable_now: boolean;
  approval_owner?: string | null;
  source: string;
  blocked_reason?: string | null;
}

export interface ToolDependencyWarning {
  code: string;
  message_key: string;
  missing_tools?: string[];
  affected_skills?: string[];
  suggested_add_tool?: string | null;
}

export interface EffectiveTools {
  session_id: string;
  agent_id?: string | null;
  template_version: string;
  schema_hash: string;
  policy_revision: number;
  live_policy_revision: number;
  pinned_tools: string[];
  live_allowed_tools: string[];
  revoked_since_session_start: string[];
  items: EffectiveToolItem[];
}

export interface ToolPromptBreakdown {
  tool_definitions_tokens: number;
  static_prompt_tokens: number;
  skills_prompt_tokens: number;
  history_tokens: number;
  token_estimator: string;
}

export interface ToolProfilePreviewRequest {
  agent_id?: string | null;
  department_id?: string | null;
  job_code?: string | null;
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  skill_names: string[];
}

export interface ToolProfilePreviewResponse {
  provider_kind?: string;
  model: string;
  template_version: string;
  schema_hash: string;
  current_tool_count: number;
  proposed_tool_count: number;
  current_schema_bytes: number;
  proposed_schema_bytes: number;
  delta_schema_bytes: number;
  current_estimated_tokens: number;
  proposed_estimated_tokens: number;
  delta_estimated_tokens: number;
  breakdown: ToolPromptBreakdown;
  resolved_allowed_tools: string[];
  items: EffectiveToolItem[];
  warnings: ToolDependencyWarning[];
  affected_session_count: number;
  effective_timing_note_key: string;
}

export interface ToolEnvMigrationEntry {
  agent_id: string;
  existing_binding_revision?: number | null;
  status: string;
}

export interface ToolEnvMigrationPreview {
  env_var_set: boolean;
  raw_value: string;
  entries: ToolEnvMigrationEntry[];
  applied_at_ms?: number | null;
}

export interface SaveDepartmentProfileRequest {
  job_code: string;
  name?: string;
  expected_revision?: number;
  rollback_to_version?: number | null;
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  change_reason: string;
}

export interface SaveDepartmentProfileResponse {
  profile: ToolProfileRevision;
  previous_revision: number;
  affected_session_count: number;
}

export interface SaveAgentToolBindingRequest {
  department_id?: string | null;
  job_code?: string | null;
  profile_id?: string | null;
  expected_revision?: number;
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  change_reason: string;
}

export interface SaveAgentToolBindingResponse {
  binding: ToolBinding;
  previous_revision: number;
  affected_session_count: number;
  effective_timing_note_key: string;
}

export interface DepartmentToolProfilesView {
  department_id: string;
  profiles: ToolProfileRevision[];
  builtin_templates: ToolProfileRevision[];
}

export interface AgentToolBindingView {
  agent_id: string;
  department_id?: string | null;
  job_code?: string | null;
  binding?: ToolBinding | null;
  policy_revision: number;
  source: string;
  ceiling_tools?: string[] | null;
  resolved_allowed_tools: string[];
  items: EffectiveToolItem[];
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
  active_sessions?: number;
  default_provider?: ProviderConfig;
  auth_required: boolean;
  pid?: number;
  binary_mtime_ms?: number | null;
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

export type WorkspaceKind =
  | 'document_dir'
  | 'managed_git_repo'
  | 'authorized_project_copy'
  | 'legacy_shared';

export interface BotWorkspaceConfig {
  agent_id: string;
  workspace_kind: WorkspaceKind;
  default_project_id?: string | null;
  pinned_baseline_ref?: string | null;
  author_name: string;
  author_email: string;
  allow_remote_git: boolean;
  updated_at_ms: number;
  updated_by: string;
}

export interface WorkspaceDiagnosticCheck {
  id: string;
  label: string;
  status: 'pass' | 'warn' | 'fail';
  detail: string;
  remediation?: string | null;
}

export interface WorkspaceDiagnosticReport {
  checked_at_ms: number;
  workspace_kind: WorkspaceKind;
  mode: string;
  sandbox_enforced: boolean;
  git_initialized: boolean;
  branch?: string | null;
  baseline_sha?: string | null;
  author_name?: string | null;
  author_email?: string | null;
  overall_status: 'pass' | 'warn' | 'fail';
  checks: WorkspaceDiagnosticCheck[];
  copyable_report: string;
}

export interface ProjectRootEntry {
  resource_id: string;
  name?: string | null;
}

export interface ProjectMemberView {
  principal_id: string;
  role: string;
}

export interface DepartmentProjectView {
  id: string;
  department_id: string;
  name: string;
  root_path: string;
  write_policy: 'read_only' | 'publish_via_copy' | string;
  allowed_bots: string[];
  members: ProjectMemberView[];
  created_at_ms: number;
}

export interface ProjectFileChange {
  relative_path: string;
  kind: 'added' | 'modified' | 'deleted';
  baseline_digest?: string | null;
  copy_digest?: string | null;
  root_digest?: string | null;
  conflict: boolean;
  conflict_reason?: string | null;
}

export interface ProjectChangeSetPreview {
  session_id: string;
  project_id: string;
  project_name: string;
  write_policy: string;
  can_publish: boolean;
  has_conflicts: boolean;
  changes: ProjectFileChange[];
}

export interface ProjectPublishSelection {
  relative_path: string;
  expected_root_digest?: string | null;
  expected_copy_digest?: string | null;
}

export interface ProjectPublishResult {
  published_count: number;
  published_paths: string[];
  skipped_paths: string[];
  baseline_updated: boolean;
}

export interface LegacyWorkspaceMigrationPreview {
  agent_id: string;
  legacy_path_label: string;
  file_count: number;
  total_bytes: number;
  sample_files: string[];
  has_git_dir: boolean;
  active_session_count: number;
  can_migrate: boolean;
  blocked_reason?: string | null;
}

export interface LegacyWorkspaceMigrationResult {
  agent_id: string;
  target_workspace_kind: WorkspaceKind;
  copied_files: number;
  backup_id: string;
  switched: boolean;
  legacy_preserved: boolean;
}

export interface GitRemoteApprovalView {
  id: string;
  session_id: string;
  agent_id: string;
  department_id: string;
  requester_id: string;
  job_code: string;
  repo: string;
  target_ref: string;
  baseline_sha: string;
  commit_sha: string;
  diff_summary: string;
  status: string;
  expires_at_ms: number;
  decided_by?: string | null;
  decided_at_ms?: number | null;
  consumed_at_ms?: number | null;
  reason?: string | null;
  created_at_ms: number;
}

export type BotMessageKind = 'notice' | 'question' | 'reply' | 'delegation' | 'result';

export interface SharedArtifactRef {
  entry_id: string;
  path: string;
  version: number;
  digest: string;
  byte_size: number;
  commit_sha?: string | null;
}

export interface BotConversationMemberView {
  agent_id: string;
  job_code: string;
  role: string;
  joined_at_ms: number;
  left_at_ms?: number | null;
  visible_from_seq: number;
}

export interface BotConversationMessageView {
  message_id: string;
  conversation_id: string;
  seq: number;
  sender_type: string;
  sender_id: string;
  sender_job_code: string;
  reply_to_message_id?: string | null;
  kind: BotMessageKind;
  body: string;
  artifacts: SharedArtifactRef[];
  request_key?: string | null;
  status: string;
  created_at_ms: number;
  expires_at_ms?: number | null;
}

export interface BotDeliveryReceiptView {
  run_state?: string;
  run_revision?: number;
  verification_status?: string;
  reason_code?: string;
  can_retry?: boolean;
  delivery_id: string;
  message_id: string;
  conversation_id: string;
  target_agent_id: string;
  target_job_code: string;
  status: string;
  attempts: number;
  max_attempts: number;
  lease_epoch: number;
  run_id?: string | null;
  last_error?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface BotConversationView {
  conversation_id: string;
  department_id: string;
  project_id?: string | null;
  root_task_id?: string | null;
  root_run_id?: string | null;
  title: string;
  status: 'open' | 'closed' | 'escalated' | string;
  next_seq: number;
  members: BotConversationMemberView[];
  message_count: number;
  budget_used: number;
  budget_limit: number;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface BotConversationDetailView {
  conversation: BotConversationView;
  messages: BotConversationMessageView[];
  deliveries: BotDeliveryReceiptView[];
}

export interface PolicySnapshot {
  policies: BotCollabPolicyView[];
  etag: string | null;
  mode: string | null;
}

export interface BotCollabPolicyView {
  department_id: string;
  source_job_code: string;
  target_job_code: string;
  allowed: boolean;
  allow_service_trigger: boolean;
  max_turns_per_task: number;
  max_depth: number;
  max_fanout: number;
  max_tokens_per_task: number;
  updated_at_ms: number;
  updated_by: string;
}

export interface SharedEntryView {
  entry_id: string;
  department_id: string;
  project_id?: string | null;
  task_id?: string | null;
  logical_path: string;
  latest_version: number;
  latest_digest: string;
  byte_size: number;
  commit_sha?: string | null;
  publisher_id: string;
  revoked: boolean;
  created_at_ms: number;
  updated_at_ms: number;
}

export interface SharedReadResponse {
  entry_id: string;
  logical_path: string;
  version: number;
  digest: string;
  byte_size: number;
  commit_sha?: string | null;
  content: string;
  truncated: boolean;
}

export interface WorkflowDefinitionRecord {
  definition_id: string;
  version: number;
  department_id: string;
  name: string;
  script_body: string;
  script_digest: string;
  args_schema: Record<string, unknown>;
  phases: string[];
  allowed_jobs: string[];
  allowed_tools: string[];
  budget: Record<string, unknown>;
  approved_by?: string | null;
  status: string;
}

export interface WorkflowRunRecord {
  parent_workflow_run_id?: string | null;
  workflow_run_id: string;
  department_id: string;
  definition_id: string;
  definition_version: number;
  requester_id: string;
  state: string;
  phase?: string | null;
  args: Record<string, unknown>;
  summary?: Record<string, unknown> | null;
  tokens_used: number;
  elapsed_ms: number;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
}

export interface MaintenanceItemRecord {
  item_key?: string;
  package_name?: string;
  advisory_id?: string;
  status?: string;
  item_id: string;
  department_id: string;
  workflow_run_id?: string | null;
  kind: string;
  title: string;
  severity: string;
  state: string;
  evidence_artifact?: string | null;
  created_at_ms: number;
}

export interface RoutineBindingRecord {
  routine_id: string;
  definition_id: string;
  definition_version: number;
  department_id: string;
  agent_id: string;
  authority_scope: string;
}

export interface DepartmentDispatchPreview {
  route: string;
  leader_calls: number;
  leader_agent_id: string;
}

export interface KnowledgeEntryView {
  entry_id: string;
  topic: string;
  content: string;
  source_ref: string;
  version: number;
  digest: string;
  valid_until: number;
  proposer_id: string;
  supersedes?: string | null;
  state: string;
}

export interface KnowledgeProposalReceipt {
  entry_id: string;
  version: number;
  digest: string;
}

export interface PinnedSharedSpecView {
  entry_id: string;
  path: string;
  version: number;
  digest: string;
  byte_size: number;
  task_id?: string | null;
  session_id?: string | null;
  sections: string[];
  acceptance_criteria: string[];
  pinned_by: string;
  pinned_at_ms: number;
}

export interface RdPipelineGateStageView {
  stage_id: string;
  job_code: string;
  status: string;
  agent_id?: string | null;
  verified_evidence: boolean;
  summary: string;
  findings: string[];
  tokens_used: number;
  duration_ms: number;
}

export interface RdPipelineRunView {
  pipeline_id: string;
  workflow_run_id: string;
  department_id: string;
  trigger_source: string;
  repo: string;
  branch: string;
  target_commit_sha: string;
  pr_number?: number | null;
  pr_url?: string | null;
  pinned_spec?: PinnedSharedSpecView | null;
  verdict: string;
  workflow_state: string;
  gitea_sync_status: string;
  gitea_review_event?: string | null;
  stages: RdPipelineGateStageView[];
  requester_id: string;
  created_at_ms: number;
  updated_at_ms: number;
}

export type RdPipelineResult =
  | RdDepartmentStatusView
  | { error: 'unsupported' | 'sign_in' | 'forbidden' | 'unavailable' | 'initialization_failed' };

export interface RdDepartmentStatusView {
  ready: boolean;
  department_id?: string | null;
  department_name?: string | null;
  workflow_definition_id: string;
  workflow_registered: boolean;
  webhook_configured: boolean;
  active_jobs: string[];
  pinned_specs: PinnedSharedSpecView[];
  recent_runs: RdPipelineRunView[];
}

export interface RdWebhookConfigReceipt {
  department_id: string;
  webhook_path: string;
  configured: boolean;
  auto_post_pr_review: boolean;
  updated_at_ms: number;
}

export type DesktopEvent = { tool?:string|null; event_id:string; run_id:string; event_seq:number; phase:string; at:number; revision:number; allowed_commands:string[] };
export type DesktopDevice = {maintenance?:boolean;id:string; state:string; department:string; revision:number;seen:number};
export type DesktopRule = {scope:string;host:string;target:string;resource:string;identity:string;enabled:boolean;mode:string;actions:string[];expires_ms:number;max_steps:number};
export type DesktopReview = { action_id:string; host_id:string; run_id:string; updated_ms:number };
export type DesktopOverview = {native_capable?:boolean;native_ready?:boolean;egress?:string[];
  reviews?:DesktopReview[];audit?:{actor:string;at:number;revision:number;reason:string;rules:DesktopRule[]|null}[];
  hosts:DesktopDevice[];browser:{enabled:boolean;slots:number};desktop:{enabled:boolean;host_pool:string};revision:number;rules:DesktopRule[];queue:{run:string;host:string;phase:string;at:number}[]};
