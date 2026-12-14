import { pinyin } from 'pinyin-pro';
import React, { useEffect, useId, useMemo, useState } from 'react';
import type {
  AgentMode,
  BotTemplateRecipe,
  BotVisibility,
  SecurityPreset,
  ServerWorkspaceEntry,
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
  secops_guardian: 'secops',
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
  const [workspacePolicy, setWorkspacePolicy] = useState<'isolated' | 'shared'>('isolated');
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
              workspace_policy: workspacePolicy,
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
                        onChange={(e) => setJobCode(e.target.value)}
                      />
                    </CardField>
                    <CardField label={t('teamBotCreation.workspacePolicy')}>
                      <select
                        data-testid="create-bot-workspace-policy"
                        value={workspacePolicy}
                        onChange={(e) =>
                          setWorkspacePolicy(e.target.value as 'isolated' | 'shared')
                        }
                      >
                        <option value="isolated">{t('teamBotCreation.workspaceIsolated')}</option>
                        <option value="shared">{t('teamBotCreation.workspaceShared')}</option>
                      </select>
                    </CardField>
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
