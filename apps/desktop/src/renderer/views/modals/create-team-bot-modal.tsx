import { pinyin } from 'pinyin-pro';
import React, { useEffect, useId, useMemo, useState } from 'react';
import type {
  AgentMode,
  BotTemplateRecipe,
  BotVisibility,
  DepartmentProjectView,
  SecurityPreset,
  ServerWorkspaceEntry,
  WorkspaceDiagnosticReport,
  WorkspaceKind,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canCreateTeamBot } from '../../bot-config-navigation/index.js';
import { CardDialog, CardField, Icon, SearchField, ToolPolicyEditor } from '../../components/index.js';
import type { ToolPolicyDraft } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

const colors = [
  ['blue', '#2563a6'],
  ['teal', '#287b70'],
  ['green', '#4c7741'],
  ['violet', '#7058a6'],
  ['amber', '#9b632c'],
  ['rose', '#a24e67'],
] as const;

const templateLabels = {
  req_analyst: 'reqAnalyst',
  dev_engineer: 'devEngineer',
  qa_verifier: 'qaVerifier',
  secops_guardian: 'secops',
  sre_ops: 'sreOps',
  release_steward: 'release',
  backend_maintainer: 'backend',
  product_analyst: 'product',
} as const;

const blankDraft = {
  name: '',
  handle: '',
  title: '',
  description: '',
  role: '',
  instructions: '',
  directives: '',
  prompts: '',
};
const lines = (text: string) =>
  text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);

export function teamBotHandle(name: string): string {
  const latin = /\p{Script=Han}/u.test(name)
    ? pinyin(name, { toneType: 'none', nonZh: 'consecutive', v: true })
    : name;
  const slug = latin
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '');
  if (slug) return slug;
  if (!name.trim()) return '';
  let hash = 2166136261;
  for (const char of name.trim()) hash = Math.imul(hash ^ char.codePointAt(0)!, 16777619);
  return `team-bot-${(hash >>> 0).toString(36)}`;
}

const EMPTY_TOOLS: string[] = [];
const EMPTY_PROJECTS: DepartmentProjectView[] = [];

export function defaultWorkspaceKindForJob(jobCode: string): WorkspaceKind {
  const j = jobCode.trim().toLowerCase();
  if (
    ['dev', 'qa', 'backend', 'frontend', 'fullstack', 'secops', 'release', 'sre', 'engineer'].includes(
      j,
    ) ||
    j.startsWith('dev_') ||
    j.startsWith('dev-') ||
    j.startsWith('qa_') ||
    j.startsWith('qa-')
  ) {
    return 'managed_git_repo';
  }
  return 'document_dir';
}

function workspaceKindHintKey(
  kind: WorkspaceKind,
):
  | 'workspaceGovernance.kindHintManagedGitRepo'
  | 'workspaceGovernance.kindHintAuthorizedProjectCopy'
  | 'workspaceGovernance.kindHintLegacyShared'
  | 'workspaceGovernance.kindHintDocumentDir' {
  switch (kind) {
    case 'managed_git_repo':
      return 'workspaceGovernance.kindHintManagedGitRepo';
    case 'authorized_project_copy':
      return 'workspaceGovernance.kindHintAuthorizedProjectCopy';
    case 'legacy_shared':
      return 'workspaceGovernance.kindHintLegacyShared';
    default:
      return 'workspaceGovernance.kindHintDocumentDir';
  }
}

export function CreateTeamBotModal() {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const formId = useId();
  const principal = state.authSession?.principal;
  const [draft, setDraft] = useState(blankDraft);
  const [templates, setTemplates] = useState<BotTemplateRecipe[]>([]);
  const [template, setTemplate] = useState<string | null>(null);
  const [templateError, setTemplateError] = useState(false);
  const [workspaces, setWorkspaces] = useState<ServerWorkspaceEntry[]>([]);
  const [workspaceError, setWorkspaceError] = useState(false);
  const [manualHandle, setManualHandle] = useState(false);
  const [color, setColor] = useState<string>(colors[0][1]);
  const [workspace, setWorkspace] = useState('');
  const [visibility, setVisibility] = useState<BotVisibility>('organization');
  const [mode, setMode] = useState<AgentMode>('execute');
  const [security, setSecurity] = useState<SecurityPreset>('auto_safe');
  const [departmentId, setDepartmentId] = useState('');
  const [jobCode, setJobCode] = useState('general');
  const [workspaceKind, setWorkspaceKind] = useState<WorkspaceKind>('document_dir');
  const [manualWorkspaceKind, setManualWorkspaceKind] = useState(false);
  const [defaultProjectId, setDefaultProjectId] = useState('');
  const [deptProjects, setDeptProjects] = useState<DepartmentProjectView[]>(EMPTY_PROJECTS);
  const [diagLoading, setDiagLoading] = useState(false);
  const [diagReport, setDiagReport] = useState<WorkspaceDiagnosticReport | null>(null);
  const [diagError, setDiagError] = useState<string | null>(null);
  const [useJobDefaultTools, setUseJobDefaultTools] = useState(true);
  const [customToolDraft, setCustomToolDraft] = useState<ToolPolicyDraft | null>(null);
  const templateSkillNames = useMemo(
    () => templates.find((entry) => entry.id === template)?.skill_names ?? EMPTY_TOOLS,
    [templates, template],
  );
  const [managers, setManagers] = useState<string[]>([]);
  const [query, setQuery] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [serverConflict, setServerConflict] = useState(false);

  useEffect(() => {
    let active = true;
    void runtime.mainRpc
      .listBotTemplates()
      .then((entries) => {
        if (active) setTemplates(entries);
      })
      .catch(() => {
        if (active) setTemplateError(true);
      });
    void runtime
      .listServerWorkspaces()
      .then((entries) => {
        if (active) setWorkspaces(entries.filter((entry) => entry.path));
      })
      .catch(() => {
        if (active) setWorkspaceError(true);
      });
    return () => {
      active = false;
    };
  }, [runtime]);

  useEffect(() => {
    if (!departmentId) {
      setDeptProjects(EMPTY_PROJECTS);
      setDefaultProjectId('');
      return;
    }
    let active = true;
    void runtime
      .listDepartmentProjects?.(departmentId)
      .then((list) => {
        if (!active) return;
        const rows = list ?? EMPTY_PROJECTS;
        setDeptProjects(rows);
        if (rows.length > 0 && !rows.some((p) => p.id === defaultProjectId)) {
          setDefaultProjectId(rows[0].id);
        }
      })
      .catch(() => {
        if (active) setDeptProjects(EMPTY_PROJECTS);
      });
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [departmentId, runtime]);

  if (!canCreateTeamBot(principal) || !principal) return null;
  const handle = draft.handle.trim().toLowerCase();
  const validHandle = /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(handle);
  const manageableDepartments = (state.departments ?? []).filter(
    (dept) => dept.can_manage && dept.status !== 'disabled',
  );
  const selectedDepartment = manageableDepartments.find((dept) => dept.id === departmentId) ?? null;
  const handleTaken =
    handle === 'boro' ||
    state.agents.some(
      (agent) => agent.kind === 'team_bot' && agent.handle.toLowerCase() === handle,
    );
  const people = state.principals.filter(
    (person) =>
      person.id !== principal.id &&
      [person.display_name, person.employee_id, person.email, person.department].some((value) =>
        value?.toLowerCase().includes(query.trim().toLowerCase()),
      ),
  );

  function update(key: keyof typeof draft, value: string) {
    setDraft((prev) => ({
      ...prev,
      [key]: value,
      ...(key === 'name' && !manualHandle ? { handle: teamBotHandle(value) } : {}),
    }));
    setError(null);
    if (key === 'handle' || key === 'name') setServerConflict(false);
  }

  function fill(recipe?: BotTemplateRecipe) {
    setTemplate(recipe?.id ?? null);
    setManualHandle(false);
    setError(null);
    setServerConflict(false);
    if (recipe?.role) {
      setJobCode(recipe.role);
      if (!manualWorkspaceKind) {
        setWorkspaceKind(defaultWorkspaceKindForJob(recipe.role));
      }
    }
    setDraft(
      recipe
        ? {
            name: recipe.name,
            handle: teamBotHandle(recipe.name),
            title: recipe.title ?? '',
            role: recipe.role ?? '',
            description: recipe.description,
            instructions: recipe.instructions,
            directives: recipe.memories.map((memory) => memory.content).join('\n'),
            prompts: recipe.suggested_prompts.join('\n'),
          }
        : blankDraft,
    );
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (
      saving ||
      !draft.name.trim() ||
      !draft.instructions.trim() ||
      !validHandle ||
      handleTaken ||
      serverConflict ||
      !principal
    )
      return;
    setSaving(true);
    setError(null);
    try {
      const recipe = templates.find((entry) => entry.id === template);
      await runtime.createTeamBot({
        name: draft.name.trim(),
        handle,
        title: draft.title.trim() || undefined,
        role: draft.role || undefined,
        description: draft.description.trim(),
        instructions: draft.instructions.trim(),
        initial_directives: lines(draft.directives),
        suggested_prompts: lines(draft.prompts),
        avatar_color: color,
        avatar_shape: 'circle',
        visibility,
        default_workspace_cwd: selectedDepartment ? null : workspace || null,
        default_mode: mode,
        default_security: security,
        managers: [principal.id, ...managers],
        setup_completed: true,
        published: true,
        skill_names: recipe?.skill_names,
        placement: selectedDepartment
          ? {
              department_id: selectedDepartment.id,
              expected_revision: selectedDepartment.revision,
              job_code: jobCode.trim() || 'general',
              workspace_policy: workspaceKind === 'legacy_shared' ? 'shared' : 'isolated',
              ...(manualWorkspaceKind || workspaceKind !== 'document_dir'
                ? { workspace_kind: workspaceKind }
                : {}),
              ...(workspaceKind === 'authorized_project_copy' && defaultProjectId
                ? { default_project_id: defaultProjectId }
                : {}),
            }
          : null,
        tool_binding:
          !useJobDefaultTools && customToolDraft
            ? {
                department_id: selectedDepartment?.id ?? null,
                job_code: selectedDepartment ? jobCode.trim() || 'general' : null,
                selection_mode: customToolDraft.selection_mode,
                allowed_tools: customToolDraft.allowed_tools,
                denied_tools: customToolDraft.denied_tools,
                change_reason: customToolDraft.change_reason || 'create_team_bot_custom',
              }
            : null,
      });
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (message.includes('already in use')) setServerConflict(true);
      else if (message.includes('ceiling') || message.includes('exceeds')) setError(message);
      else
        setError(
          t(
            message.includes('credential_like_directive')
              ? 'teamBotCreation.credentialError'
              : 'teamBotCreation.createError',
          ),
        );
    } finally {
      setSaving(false);
    }
  }

  const close = () => {
    if (!saving) runtime.openModal(null);
  };
  return (
    <CardDialog
      size="lg"
      title={t('teamBotCreation.title')}
      onClose={close}
      footer={
        <>
          <button type="button" className="sand-btn" disabled={saving} onClick={close}>
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            className="sand-btn"
            data-variant="primary"
            form={formId}
            disabled={
              saving ||
              !draft.name.trim() ||
              !draft.instructions.trim() ||
              !validHandle ||
              handleTaken ||
              serverConflict
            }
          >
            {t(saving ? 'teamBotCreation.creating' : 'teamBotCreation.submit')}
          </button>
        </>
      }
    >
      <form
        id={formId}
        className="sand-team-create"
        data-testid="create-team-bot-form"
        onSubmit={(event) => void submit(event)}
      >
        <fieldset disabled={saving} className="sand-team-create__section">
          <legend>{t('teamBotCreation.templatesTitle')}</legend>
          <div className="sand-team-create__templates">
            <button
              type="button"
              aria-pressed={!template}
              className="sand-team-create__template"
              onClick={() => fill()}
            >
              <Icon name="plus" size="sm" />
              <strong>{t('teamBotCreation.blank')}</strong>
            </button>
            {templates.map((recipe) => {
              const label = templateLabels[recipe.id as keyof typeof templateLabels];
              return (
                <button
                  key={recipe.id}
                  type="button"
                  aria-pressed={template === recipe.id}
                  className="sand-team-create__template"
                  onClick={() => fill(recipe)}
                  data-testid={`team-bot-template-${recipe.id}`}
                >
                  <strong>
                    {label ? t(`teamBotCreation.templates.${label}.name`) : recipe.name}
                  </strong>
                  <span>
                    {label
                      ? t(`teamBotCreation.templates.${label}.description`)
                      : recipe.description}
                  </span>
                </button>
              );
            })}
          </div>
          {templateError && <small role="status">{t('teamBotCreation.templatesError')}</small>}
        </fieldset>

        <fieldset disabled={saving} className="sand-team-create__section">
          <legend>{t('teamBotCreation.identity')}</legend>
          <div className="sand-row-2">
            <CardField label={t('tabs.overview.teamBotName')}>
              <input
                autoFocus
                data-testid="team-bot-create-name"
                required
                value={draft.name}
                onChange={(e) => update('name', e.target.value)}
              />
            </CardField>
            <CardField label={t('teamBotCreation.handle')}>
              <input
                required
                value={draft.handle}
                data-testid="team-bot-create-handle"
                spellCheck={false}
                autoCapitalize="none"
                aria-invalid={Boolean(handle && (!validHandle || handleTaken || serverConflict))}
                onChange={(e) => {
                  setManualHandle(true);
                  update('handle', e.target.value);
                }}
              />
            </CardField>
          </div>
          {handle && (handleTaken || serverConflict || !validHandle) && (
            <p className="sand-admin-error" role="alert">
              {handleTaken || serverConflict
                ? t('teamBotCreation.handleTaken', { handle })
                : t('teamBotCreation.handleFormat')}
            </p>
          )}
          <div className="sand-row-2">
            <CardField label={t('teamBotCreation.jobTitle')}>
              <input value={draft.title} onChange={(e) => update('title', e.target.value)} />
            </CardField>
            <fieldset className="sand-team-create__colors">
              <legend>{t('teamBotCreation.color')}</legend>
              {colors.map(([label, value]) => (
                <label
                  key={value}
                  style={{ '--swatch-color': value } as React.CSSProperties}
                  title={t(`teamBotCreation.colors.${label}`)}
                >
                  <input
                    type="radio"
                    name="team-bot-color"
                    aria-label={t(`teamBotCreation.colors.${label}`)}
                    checked={color === value}
                    onChange={() => setColor(value)}
                  />
                  <span aria-hidden="true" />
                </label>
              ))}
            </fieldset>
          </div>
          <CardField label={t('teamBotCreation.description')}>
            <input
              value={draft.description}
              onChange={(e) => update('description', e.target.value)}
            />
          </CardField>
          <CardField label={t('teamBotCreation.soul')} asTextarea>
            <textarea
              className="sand-field-textarea"
              required
              rows={4}
              value={draft.instructions}
              onChange={(e) => update('instructions', e.target.value)}
            />
          </CardField>
          <div className="sand-row-2">
            <CardField label={t('teamBotCreation.directives')} asTextarea>
              <textarea
                className="sand-field-textarea"
                rows={3}
                value={draft.directives}
                onChange={(e) => update('directives', e.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.overview.prompts')} asTextarea>
              <textarea
                className="sand-field-textarea"
                rows={3}
                value={draft.prompts}
                onChange={(e) => update('prompts', e.target.value)}
              />
            </CardField>
          </div>
        </fieldset>

        <fieldset disabled={saving} className="sand-team-create__section">
          <legend>{t('teamBotCreation.governance')}</legend>
          <div className="sand-row-2">
            <CardField label={t('teamBotCreation.visibility')}>
              <select
                value={visibility}
                onChange={(e) => setVisibility(e.target.value as BotVisibility)}
              >
                <option value="organization">{t('adminConsole.adminPublic')}</option>
                <option value="department">{t('adminConsole.adminDepartmentScope')}</option>
                <option value="restricted">{t('adminConsole.adminRestricted')}</option>
              </select>
            </CardField>
            <CardField
              label={t('teamBotQueue.workspace')}
              hint={
                selectedDepartment
                  ? t('teamBotCreation.departmentManagedWorkspaceHint')
                  : workspaceError
                    ? t('teamBotQueue.workspaceListError')
                    : undefined
              }
            >
              <select
                value={selectedDepartment ? '' : workspace}
                disabled={Boolean(selectedDepartment)}
                onChange={(e) => setWorkspace(e.target.value)}
              >
                <option value="">{t('teamBotCreation.managedWorkspace')}</option>
                {workspaces.map((entry) => (
                  <option key={entry.path} value={entry.path}>
                    {entry.path}
                  </option>
                ))}
              </select>
            </CardField>
            {manageableDepartments.length > 0 && (
              <>
                <CardField label={t('teamBotCreation.departmentSelect')}>
                  <select
                    data-testid="create-bot-department-select"
                    value={departmentId}
                    onChange={(e) => setDepartmentId(e.target.value)}
                  >
                    <option value="">{t('teamBotCreation.departmentNone')}</option>
                    {manageableDepartments.map((dept) => (
                      <option key={dept.id} value={dept.id}>
                        {dept.name}
                      </option>
                    ))}
                  </select>
                </CardField>
                {selectedDepartment && (
                  <>
                    <CardField label={t('teamBotCreation.jobCode')}>
                      <input
                        data-testid="create-bot-job-code"
                        value={jobCode}
                        onChange={(e) => {
                          const next = e.target.value;
                          setJobCode(next);
                          if (!manualWorkspaceKind) {
                            setWorkspaceKind(defaultWorkspaceKindForJob(next));
                          }
                        }}
                      />
                    </CardField>
                    <CardField
                      label={t('workspaceGovernance.workspaceKindLabel')}
                      hint={t(workspaceKindHintKey(workspaceKind))}
                    >
                      <select
                        data-testid="create-bot-workspace-kind"
                        value={workspaceKind}
                        onChange={(e) => {
                          setWorkspaceKind(e.target.value as WorkspaceKind);
                          setManualWorkspaceKind(true);
                          setDiagReport(null);
                        }}
                      >
                        <option value="managed_git_repo">
                          {t('workspaceGovernance.kindManagedGitRepo')}
                        </option>
                        <option value="document_dir">
                          {t('workspaceGovernance.kindDocumentDir')}
                        </option>
                        <option value="authorized_project_copy">
                          {t('workspaceGovernance.kindAuthorizedProjectCopy')}
                        </option>
                        <option value="legacy_shared">
                          {t('workspaceGovernance.kindLegacyShared')}
                        </option>
                      </select>
                    </CardField>
                    {workspaceKind === 'authorized_project_copy' && (
                      <CardField label={t('workspaceGovernance.defaultProjectLabel')}>
                        <select
                          data-testid="create-bot-project-select"
                          value={defaultProjectId}
                          onChange={(e) => setDefaultProjectId(e.target.value)}
                        >
                          <option value="">{t('workspaceGovernance.selectProjectPlaceholder')}</option>
                          {deptProjects.map((proj) => (
                            <option key={proj.id} value={proj.id}>
                              {proj.name}
                            </option>
                          ))}
                        </select>
                      </CardField>
                    )}
                  </>
                )}
              </>
            )}
            <CardField label={t('tabs.overview.defaultMode')}>
              <select value={mode} onChange={(e) => setMode(e.target.value as AgentMode)}>
                <option value="execute">{t('tabs.overview.execute')}</option>
                <option value="plan">{t('tabs.overview.plan')}</option>
              </select>
            </CardField>
            <CardField label={t('tabs.overview.defaultSecurity')}>
              <select
                value={security}
                onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
              >
                <option value="auto_safe">{t('tabs.overview.autoSafe')}</option>
                <option value="strict_ask">{t('tabs.overview.strictAsk')}</option>
                <option value="full_auto">{t('tabs.overview.fullAuto')}</option>
              </select>
            </CardField>
          </div>
          <div className="sand-team-create__tools" data-testid="create-bot-workspace-diag">
            <div className="sand-workspace-meta-row">
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-testid="create-bot-diagnose-btn"
                disabled={diagLoading}
                onClick={() => {
                  setDiagLoading(true);
                  setDiagError(null);
                  void runtime
                    .diagnoseWorkspace?.({
                      workspace_kind: workspaceKind,
                      job_code: jobCode.trim() || 'general',
                      mode,
                      probe_write: mode === 'execute',
                    })
                    .then((res) => setDiagReport(res))
                    .catch((err) => setDiagError(err instanceof Error ? err.message : String(err)))
                    .finally(() => setDiagLoading(false));
                }}
              >
                {diagLoading
                  ? t('workspaceGovernance.checkingEnvironment')
                  : t('workspaceGovernance.checkEnvironmentBtn')}
              </button>
              {diagReport && (
                <span className="sand-tool-pill" data-testid="create-bot-diag-status">
                  {t('workspaceGovernance.overallStatus', { status: diagReport.overall_status })} ·{' '}
                  {diagReport.git_initialized
                    ? t('workspaceGovernance.gitReadyLabel')
                    : t('workspaceGovernance.gitNoneLabel')}
                </span>
              )}
            </div>
            {diagError && (
              <p className="sand-admin-error" role="alert">
                {diagError}
              </p>
            )}
            {diagReport && (
              <div className="sand-diag-list" data-testid="create-bot-diag-checks">
                {diagReport.checks.map((chk) => (
                  <div key={chk.id} className="sand-diag-item" data-status={chk.status}>
                    <strong>
                      {chk.label} ({chk.status.toUpperCase()})
                    </strong>
                    <span>{chk.detail}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
          <div className="sand-team-create__tools" data-testid="create-bot-tools-section">
            <label className="sand-checkbox-row">
              <input
                type="checkbox"
                data-testid="create-bot-use-default-tools"
                checked={useJobDefaultTools}
                onChange={(e) => setUseJobDefaultTools(e.target.checked)}
              />
              <span>{t('teamBotCreation.useJobDefaultTools')}</span>
            </label>
            {!useJobDefaultTools && (
              <ToolPolicyEditor
                departmentId={selectedDepartment?.id ?? null}
                jobCode={selectedDepartment ? jobCode.trim() || 'general' : null}
                skillNames={templateSkillNames}
                allowInherit
                hideActionFooter
                initialSelectionMode="explicit"
                initialAllowedTools={EMPTY_TOOLS}
                testIdPrefix="create-bot-tool-policy"
                onDraftChange={setCustomToolDraft}
              />
            )}
          </div>
          <details className="sand-team-create__managers">
            <summary>{t('teamBotCreation.managers', { count: managers.length + 1 })}</summary>
            <SearchField
              label={t('teamBotCreation.searchManagers')}
              value={query}
              onChange={setQuery}
            />
            <div className="sand-team-create__people">
              <label className="sand-checkbox-row">
                <input type="checkbox" checked disabled />
                <span>
                  {principal.display_name} · {t('teamBotCreation.creator')}
                </span>
              </label>
              {people.map((person) => (
                <label key={person.id} className="sand-checkbox-row">
                  <input
                    type="checkbox"
                    checked={managers.includes(person.id)}
                    onChange={(e) =>
                      setManagers((prev) =>
                        e.target.checked
                          ? [...prev, person.id]
                          : prev.filter((id) => id !== person.id),
                      )
                    }
                  />
                  <span>
                    {person.display_name} · {person.employee_id || person.id}
                  </span>
                </label>
              ))}
            </div>
          </details>
        </fieldset>
        {error && (
          <p className="sand-admin-error" role="alert">
            {error}
          </p>
        )}
      </form>
    </CardDialog>
  );
}
