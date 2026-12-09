import React, { useEffect, useRef, useState } from 'react';
import type { AgentMode, AgentProfile, SecurityPreset, ServerWorkspaceEntry } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

function runtimeFields(agent: AgentProfile) {
  return {
    name: agent.name,
    default_mode: agent.default_mode,
    default_security: agent.default_security,
    isolate_worktree: agent.isolate_worktree,
    default_workspace_cwd: agent.default_workspace_cwd ?? '',
    allow_bot_collaboration: agent.allow_bot_collaboration ?? true,
    prompts: agent.suggested_prompts.join('\n'),
  };
}

export function OverviewTab({ agent }: { agent: AgentProfile }) {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const editable = canManageTeamBot(agent, state.authSession?.principal);
  const [draft, setDraft] = useState(() => runtimeFields(agent));
  const [saving, setSaving] = useState(false);
  const canDelete = agent.kind === 'team_bot' && canConfigureSystem(state.authSession?.principal);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteFailed, setDeleteFailed] = useState(false);
  const deleteButton = useRef<HTMLButtonElement>(null);
  const cancelDeleteButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (confirmDelete) cancelDeleteButton.current?.focus();
  }, [confirmDelete]);

  async function deleteBot() {
    if (!canDelete || deleting || !confirmDelete) return;
    setDeleting(true);
    setDeleteFailed(false);
    try {
      await runtime.deleteAgent(agent.id);
    } catch {
      setDeleteFailed(true);
    } finally {
      setDeleting(false);
    }
  }

  const [workspaces, setWorkspaces] = useState<ServerWorkspaceEntry[]>([]);
  const [workspaceListError, setWorkspaceListError] = useState(false);

  useEffect(() => {
    if (!editable) return;
    let disposed = false;
    void runtime.listServerWorkspaces().then((entries) => {
      if (!disposed) setWorkspaces(entries.filter((entry) => entry.path));
    }).catch(() => {
      if (!disposed) setWorkspaceListError(true);
    });
    return () => { disposed = true; };
  }, [runtime, editable]);

  useEffect(() => setDraft(runtimeFields(agent)), [agent]);

  function update<K extends keyof typeof draft>(key: K, value: (typeof draft)[K]) {
    setDraft((prev) => ({ ...prev, [key]: value }));
  }

  async function save(event: React.FormEvent) {
    event.preventDefault();
    if (saving || !editable) return;
    setSaving(true);
    try {
      const { prompts, name, ...policy } = draft;
      await runtime.updateAgent(agent.id, {
        ...policy,
        default_workspace_cwd: policy.default_workspace_cwd || null,
        name: name.trim(),
        suggested_prompts: prompts
          .split('\n')
          .map((line) => line.trim())
          .filter(Boolean),
      });
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form className="sand-runtime-settings" onSubmit={(event) => void save(event)}>
      {!editable && <div className="sand-standing-lock-badge">{t('tabs.overview.readOnly')}</div>}
      <div className="sand-runtime-identity">
        <CardField label={t('tabs.overview.teamBotName')}>
          <input
            required
            value={draft.name}
            disabled={!editable}
            onChange={(e) => update('name', e.target.value)}
          />
        </CardField>
        <span className="sand-runtime-handle">@{agent.handle}</span>
        <button
          type="button"
          className="sand-btn"
          onClick={() =>
            runtime.openModal({ kind: 'brain-doc', agentId: agent.id, docKind: 'soul' })
          }
        >
          {t('tabs.overview.openSoul')}
        </button>
      </div>

      <div className="sand-row-2">
        <CardField label={t('tabs.overview.defaultMode')}>
          <select
            value={draft.default_mode}
            disabled={!editable}
            onChange={(e) => update('default_mode', e.target.value as AgentMode)}
          >
            <option value="execute">{t('tabs.overview.execute')}</option>
            <option value="plan">{t('tabs.overview.plan')}</option>
          </select>
        </CardField>
        <CardField label={t('tabs.overview.defaultSecurity')}>
          <select
            value={draft.default_security}
            disabled={!editable}
            onChange={(e) => update('default_security', e.target.value as SecurityPreset)}
          >
            <option value="auto_safe">{t('tabs.overview.autoSafe')}</option>
            <option value="strict_ask">{t('tabs.overview.strictAsk')}</option>
            <option value="full_auto">{t('tabs.overview.fullAuto')}</option>
          </select>
        </CardField>
      </div>

      <CardField label={t('teamBotQueue.workspace')}>
        <select
          value={draft.default_workspace_cwd}
          title={draft.default_workspace_cwd || undefined}
          disabled={!editable}
          onChange={(e) => update('default_workspace_cwd', e.target.value)}
        >
          <option value="">{t('teamBotQueue.managedWorkspace', { id: agent.id })}</option>
          {draft.default_workspace_cwd && !workspaces.some((entry) => entry.path === draft.default_workspace_cwd) && (
            <option value={draft.default_workspace_cwd}>{draft.default_workspace_cwd}</option>
          )}
          {workspaces.map((entry) => (
            <option key={entry.path} value={entry.path}>{entry.path}</option>
          ))}
        </select>
        {editable && workspaceListError && (
          <small role="status" className="sand-team-queue__muted">{t('teamBotQueue.workspaceListError')}</small>
        )}
      </CardField>

      <label className="sand-checkbox-row">
        <input
          type="checkbox"
          disabled={!editable}
          checked={draft.isolate_worktree}
          onChange={(e) => update('isolate_worktree', e.target.checked)}
        />
        <span>{t('tabs.overview.isolateWorktree')}</span>
      </label>
      <label className="sand-checkbox-row">
        <input
          type="checkbox"
          disabled={!editable}
          checked={draft.allow_bot_collaboration}
          onChange={(e) => update('allow_bot_collaboration', e.target.checked)}
        />
        <span>{t('tabs.overview.allowCollab')}</span>
      </label>

      <CardField label={t('tabs.overview.prompts')} asTextarea>
        <textarea
          className="sand-field-textarea"
          rows={3}
          disabled={!editable}
          value={draft.prompts}
          onChange={(e) => update('prompts', e.target.value)}
        />
      </CardField>

      {editable && (
        <div className="sand-card-actions">
          <button
            type="submit"
            className="sand-btn"
            data-variant="primary"
            disabled={saving || !draft.name.trim()}
          >
            {t(saving ? 'tabs.overview.saving' : 'tabs.overview.saveTeam')}
          </button>
        </div>
      )}

      <div className="sand-runtime-duplicate">
        <span>{t('tabs.overview.duplicateDesc')}</span>
        <button
          type="button"
          className="sand-btn"
          data-size="sm"
          onClick={() => {
            void runtime
              .duplicateAgent(agent.id)
              .then(() => runtime.openModal(null))
              .catch((err) => runtime.setError(err instanceof Error ? err.message : String(err)));
          }}
        >
          {t('tabs.overview.duplicate')}
        </button>
      </div>
      {canDelete && (
        <div className="sand-runtime-delete">
          {confirmDelete ? (
            <>
              <p>{t('tabs.overview.deleteTeamPrompt', { name: agent.name })}</p>
              <div className="sand-card-actions">
                <button
                  type="button"
                  className="sand-btn"
                  ref={cancelDeleteButton}
                  disabled={deleting}
                  onClick={() => {
                    setConfirmDelete(false);
                    setDeleteFailed(false);
                    requestAnimationFrame(() => deleteButton.current?.focus());
                  }}
                >
                  {t('common.cancel')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-variant="danger"
                  disabled={deleting}
                  onClick={() => void deleteBot()}
                >
                  {t(deleting ? 'tabs.overview.deletingTeam' : 'tabs.overview.confirmDeleteTeam')}
                </button>
              </div>
              {deleteFailed && (
                <div className="sand-error-strip" role="alert">
                  {t('tabs.overview.deleteTeamError')}
                </div>
              )}
            </>
          ) : (
            <button
              type="button"
              className="sand-btn"
              data-variant="danger"
              ref={deleteButton}
              disabled={saving}
              onClick={() => setConfirmDelete(true)}
            >
              {t('tabs.overview.deleteTeam')}
            </button>
          )}
        </div>
      )}
    </form>
  );
}
