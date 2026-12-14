import React, { useRef, useState } from 'react';
import type { AgentProfile, SkillDocument } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageSkills, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';
import { useI18n, type MessageKey } from '../../i18n/index.js';

const emptyDraft: SkillDocument = {
  name: '',
  title: '',
  description: '',
  instructions: '',
  version: '',
  allowed_job_codes: [],
  required_tools: [],
};
const maxUploadBytes = 256 * 1024;

function parseCsvList(raw: string): string[] {
  return raw
    .split(/[\s,]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

export const SkillsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const principal = state.authSession?.principal ?? null;
  const editable = canManageTeamBot(agent, principal);
  const manageCatalog = canManageSkills(principal, state.agents);

  const fileInput = useRef<HTMLInputElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const [draft, setDraft] = useState(emptyDraft);
  const [jobCodesInput, setJobCodesInput] = useState('');
  const [requiredToolsInput, setRequiredToolsInput] = useState('');
  const [pendingDelete, setPendingDelete] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<MessageKey>();

  function updateDraft(field: keyof SkillDocument, value: string) {
    setDraft((previous) => ({ ...previous, [field]: value }));
    setError(undefined);
  }

  async function run(action: () => Promise<unknown>, errorKey: MessageKey) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
    } catch {
      setError(errorKey);
    } finally {
      setBusy(false);
    }
  }

  async function toggleSkill(name: string) {
    if (!editable || busy) return;
    const skill_names = agent.skill_names.includes(name)
      ? agent.skill_names.filter((skill) => skill !== name)
      : [...agent.skill_names, name];
    await run(() => runtime.updateAgent(agent.id, { skill_names }), 'tabs.skills.toggleError');
  }

  async function importSkill(file?: File) {
    if (!manageCatalog || !file || busy) return;
    if (!/\.(md|markdown)$/i.test(file.name) || file.size > maxUploadBytes) {
      setError('tabs.skills.invalidFile');
      return;
    }
    await run(async () => {
      const document = await runtime.mainRpc.previewSkillDocument({
        filename: file.name,
        content: await file.text(),
      });
      setDraft(document);
      form.current?.scrollIntoView({ block: 'nearest' });
    }, 'tabs.skills.importError');
  }

  async function createSkill(event: React.FormEvent) {
    event.preventDefault();
    if (!manageCatalog || busy || !draft.name.trim() || !draft.instructions.trim()) return;
    await run(async () => {
      const parsedJobs = parseCsvList(jobCodesInput);
      const parsedTools = parseCsvList(requiredToolsInput);
      const payload: SkillDocument = {
        ...draft,
        name: draft.name.trim(),
      };
      if (draft.version?.trim()) payload.version = draft.version.trim();
      else delete payload.version;
      if (parsedJobs.length > 0) payload.allowed_job_codes = parsedJobs;
      else delete payload.allowed_job_codes;
      if (parsedTools.length > 0) payload.required_tools = parsedTools;
      else delete payload.required_tools;
      const result = await runtime.saveSkill(payload);
      if (result === 'conflict') {
        setError('tabs.skills.duplicate');
      } else {
        setDraft(emptyDraft);
        setJobCodesInput('');
        setRequiredToolsInput('');
      }
    }, 'tabs.skills.saveError');
  }

  async function deleteSkill(name: string) {
    if (!manageCatalog || busy || pendingDelete !== name) return;
    await run(async () => {
      await runtime.deleteSkill(name);
      setPendingDelete(undefined);
    }, 'tabs.skills.deleteError');
  }

  return (
    <div className="sand-skills-tab">
      {!editable && <div className="sand-standing-lock-badge">{t('tabs.skills.readOnly')}</div>}
      {error && (
        <p className="sand-skills-feedback" role="alert">
          {t(error)}
        </p>
      )}

      <CardItems
        title={t('tabs.skills.title')}
        action={
          manageCatalog && (
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              disabled={busy}
              onClick={() => fileInput.current?.click()}
            >
              {t('tabs.skills.upload')}
            </button>
          )
        }
      >
        {state.skills.length === 0 ? (
          <CardItem
            title={t('tabs.skills.emptyTitle')}
            description={t(manageCatalog ? 'tabs.skills.emptyDescCreate' : 'tabs.skills.emptyDesc')}
          />
        ) : (
          state.skills.map((skill) => {
            const label = skill.title || skill.name;
            const metaTags = [
              skill.version ? t('adminConsole.skillVersionLabel', { version: skill.version }) : null,
              skill.revoked ? t('adminConsole.skillRevokedBadge') : null,
              skill.allowed_job_codes && skill.allowed_job_codes.length > 0
                ? t('adminConsole.skillJobScopeLabel', { jobs: skill.allowed_job_codes.join(', ') })
                : null,
              skill.scope === 'workspace' ? t('tabs.skills.workspace') : null,
            ].filter(Boolean);
            return (
              <React.Fragment key={skill.name}>
                <CardItem
                  title={
                    <span className="sand-skill-title-row">
                      <span>{label}</span>
                      {skill.version && (
                        <span className="sand-lead-pill" data-testid={`skill-version-${skill.name}`}>
                          {t('adminConsole.skillVersionLabel', { version: skill.version })}
                        </span>
                      )}
                      {skill.revoked && (
                        <span className="sand-standing-lock-badge" data-testid={`skill-revoked-${skill.name}`}>
                          {t('adminConsole.skillRevokedBadge')}
                        </span>
                      )}
                    </span>
                  }
                  description={
                    metaTags.length > 0 ? (
                      <>
                        {skill.description && (
                          <>
                            {skill.description}
                            <br />
                          </>
                        )}
                        <span>{metaTags.join(' · ')}</span>
                      </>
                    ) : (
                      skill.description
                    )
                  }
                  trailing={
                    <span className="sand-skill-row-actions" data-manage-catalog={manageCatalog}>
                      <input
                        type="checkbox"
                        aria-label={t('tabs.skills.enable', { name: label })}
                        disabled={!editable || busy || Boolean(skill.revoked)}
                        checked={agent.skill_names.includes(skill.name)}
                        onChange={() => void toggleSkill(skill.name)}
                      />
                      {manageCatalog && skill.scope === 'global' && (
                        <>
                          <button
                            type="button"
                            className="sand-btn"
                            data-size="sm"
                            data-testid={
                              skill.revoked
                                ? `skill-restore-${skill.name}`
                                : `skill-revoke-${skill.name}`
                            }
                            disabled={busy}
                            onClick={() =>
                              void run(
                                () =>
                                  skill.revoked
                                    ? runtime.restoreSkill(skill.name)
                                    : runtime.revokeSkill(skill.name),
                                'tabs.skills.saveError',
                              )
                            }
                          >
                            {skill.revoked
                              ? t('adminConsole.skillRestoreAction')
                              : t('adminConsole.skillRevokeAction')}
                          </button>
                          <IconButton
                            icon="trash"
                            label={t('tabs.skills.delete', { name: label })}
                            size="sm"
                            disabled={busy}
                            onClick={() => {
                              setError(undefined);
                              setPendingDelete(skill.name);
                            }}
                          />
                        </>
                      )}
                    </span>
                  }
                />
                {manageCatalog && pendingDelete === skill.name && (
                  <div className="sand-card-inset sand-skill-confirm">
                    <p>{t('tabs.skills.deleteConfirm', { name: label })}</p>
                    <div className="sand-skill-actions">
                      <button
                        className="sand-btn"
                        data-size="sm"
                        type="button"
                        disabled={busy}
                        onClick={() => setPendingDelete(undefined)}
                      >
                        {t('common.cancel')}
                      </button>
                      <button
                        className="sand-btn"
                        data-variant="danger"
                        data-size="sm"
                        type="button"
                        disabled={busy}
                        onClick={() => void deleteSkill(skill.name)}
                      >
                        {t('tabs.skills.deleteAction')}
                      </button>
                    </div>
                  </div>
                )}
              </React.Fragment>
            );
          })
        )}
      </CardItems>

      {manageCatalog && (
        <form ref={form} className="sand-skills-form" onSubmit={(event) => void createSkill(event)}>
          <h3>{t('tabs.skills.create')}</h3>
          <input
            ref={fileInput}
            type="file"
            accept=".md,.markdown,text/markdown"
            hidden
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = '';
              void importSkill(file);
            }}
          />
          <div className="sand-row-2">
            <CardField label={t('tabs.skills.displayTitle')}>
              <input
                value={draft.title}
                onChange={(event) => updateDraft('title', event.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.skills.newName')}>
              <input
                required
                placeholder={t('tabs.skills.namePlaceholder')}
                value={draft.name}
                onChange={(event) => updateDraft('name', event.target.value)}
              />
            </CardField>
          </div>
          <CardField label={t('tabs.skills.summary')}>
            <input
              placeholder={t('tabs.skills.summaryPlaceholder')}
              value={draft.description}
              onChange={(event) => updateDraft('description', event.target.value)}
            />
          </CardField>
          <div className="sand-row-3">
            <CardField label={t('tabs.skills.versionLabel')}>
              <input
                data-testid="skill-version-input"
                placeholder="1.0.0"
                value={draft.version ?? ''}
                onChange={(event) => updateDraft('version', event.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.skills.jobCodesLabel')}>
              <input
                data-testid="skill-job-codes-input"
                placeholder="dev, qa"
                value={jobCodesInput}
                onChange={(event) => setJobCodesInput(event.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.skills.requiredToolsLabel')}>
              <input
                data-testid="skill-required-tools-input"
                placeholder="read_file, run_shell"
                value={requiredToolsInput}
                onChange={(event) => setRequiredToolsInput(event.target.value)}
              />
            </CardField>
          </div>
          <CardField label={t('tabs.skills.instructions')} asTextarea>
            <textarea
              required
              className="sand-field-textarea"
              rows={4}
              placeholder={t('tabs.skills.instructionsPlaceholder')}
              value={draft.instructions}
              onChange={(event) => updateDraft('instructions', event.target.value)}
            />
          </CardField>
          <div className="sand-skill-actions">
            <button
              type="submit"
              className="sand-btn"
              data-variant="primary"
              data-size="sm"
              disabled={busy || !draft.name.trim() || !draft.instructions.trim()}
            >
              {t('tabs.skills.save')}
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
