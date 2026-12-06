/**
 * Modal dialog for assembling a composite multi-bot Group Chat Room (`AgentKind::Group`),
 * selecting at least 1 member bot, designating a Primary Lead (`primary_agent_id`),
 * and enrolling human Principals.
 */
import React, { useEffect, useId, useMemo, useState } from 'react';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardDialog, CardField, Icon, SearchField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const CreateGroupModal: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const formId = useId();

  const candidateBots = useMemo(
    () => state.agents.filter((a) => a.kind !== 'group'),
    [state.agents],
  );

  const [name, setName] = useState('');
  const [description, setDescription] = useState('');
  const [selectedIds, setSelectedIds] = useState<string[]>(() =>
    candidateBots.slice(0, Math.min(2, candidateBots.length)).map((b) => b.id),
  );
  const [primaryId, setPrimaryId] = useState<string>(() => candidateBots[0]?.id ?? '');
  const [humanIds, setHumanIds] = useState<string[]>(() =>
    state.activePrincipalId ? [state.activePrincipalId] : [],
  );
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [humanQuery, setHumanQuery] = useState('');

  useEffect(() => {
    void runtime.mainRpc
      .listEnterprisePrincipals()
      .then((principals) => {
        if (principals.length > 0) {
          runtime.appStore.update((prev) => ({ ...prev, principals }));
        }
      })
      .catch(() => {});
  }, [runtime]);

  const toggleBot = (botId: string) => {
    setSelectedIds((prev) => {
      const next = prev.includes(botId) ? prev.filter((id) => id !== botId) : [...prev, botId];
      if (!next.includes(primaryId)) {
        setPrimaryId(next[0] ?? '');
      }
      return next;
    });
  };

  const toggleHuman = (principalId: string) => {
    setHumanIds((prev) =>
      prev.includes(principalId) ? prev.filter((id) => id !== principalId) : [...prev, principalId],
    );
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError(t('groupModal.errorName'));
      return;
    }
    if (selectedIds.length < 1) {
      setError(t('groupModal.errorMembers'));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await runtime.createGroup({
        name: trimmed,
        description: description.trim() || undefined,
        member_agent_ids: selectedIds,
        primary_agent_id: selectedIds.includes(primaryId) ? primaryId : selectedIds[0],
        human_member_ids: humanIds,
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  return (
    <CardDialog
      size="md"
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '8px' }}>
          <Icon name="users" size="md" />
          <span>{t('groupModal.title')}</span>
        </span>
      }
      footer={
        <>
          <button
            type="button"
            className="sand-btn"
            disabled={submitting}
            onClick={() => runtime.openModal(null)}
          >
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            form={formId}
            className="sand-btn"
            data-variant="primary"
            disabled={submitting || selectedIds.length < 1 || !name.trim()}
          >
            {submitting ? t('groupModal.creating') : t('groupModal.create')}
          </button>
        </>
      }
      onClose={() => runtime.openModal(null)}
    >
      <form
        id={formId}
        onSubmit={(e) => void handleSubmit(e)}
        style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}
      >
        <CardField label={t('groupModal.name')}>
          <input
            autoFocus
            placeholder={t('groupModal.namePlaceholder')}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </CardField>

        <CardField label={t('groupModal.description')}>
          <input
            placeholder={t('groupModal.descriptionPlaceholder')}
            value={description}
            onChange={(e) => setDescription(e.target.value)}
          />
        </CardField>

        <div className="sand-group-picker-block">
          <div className="sand-group-picker-header">
            <span>{t('groupModal.memberPicker', { count: selectedIds.length })}</span>
          </div>
          <div className="sand-group-picker-list">
            {candidateBots.map((bot) => {
              const checked = selectedIds.includes(bot.id);
              const isLead = checked && primaryId === bot.id;
              return (
                <div
                  key={bot.id}
                  className="sand-group-picker-row"
                  data-selected={checked ? 'true' : 'false'}
                >
                  <label className="sand-group-picker-check">
                    <input type="checkbox" checked={checked} onChange={() => toggleBot(bot.id)} />
                    <span
                      className="sand-speaker-dot"
                      style={{ background: bot.avatar_color || '#6366f1' }}
                    >
                      {bot.name.slice(0, 1).toUpperCase()}
                    </span>
                    <span className="sand-group-picker-meta">
                      <strong>{bot.name}</strong>
                      <small>
                        @{bot.handle} ·{' '}
                        {bot.kind === 'personal'
                          ? t('groupModal.personalAssistant')
                          : t('groupModal.teamBot')}
                      </small>
                    </span>
                  </label>

                  {checked && (
                    <button
                      type="button"
                      className="sand-lead-toggle"
                      data-active={isLead ? 'true' : 'false'}
                      onClick={() => setPrimaryId(bot.id)}
                    >
                      {isLead ? t('groupModal.leadSelected') : t('groupModal.setLead')}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </div>

        {state.principals.length > 0 && (
          <div className="sand-group-picker-block">
            <div className="sand-group-picker-header">
              <span>{t('groupModal.humans')}</span>
            </div>
            <SearchField
              label={t('details.searchHumans')}
              value={humanQuery}
              onChange={setHumanQuery}
            />
            <div className="sand-group-human-chips">
              {state.principals
                .filter((p) => {
                  const q = humanQuery.trim().toLowerCase();
                  return (
                    !q ||
                    [p.display_name, p.employee_id, p.department, p.email]
                      .join(' ')
                      .toLowerCase()
                      .includes(q)
                  );
                })
                .map((p) => {
                  const active = humanIds.includes(p.id);
                  return (
                    <button
                      key={p.id}
                      type="button"
                      className="sand-chip-btn"
                      data-active={active ? 'true' : 'false'}
                      aria-pressed={active}
                      onClick={() => toggleHuman(p.id)}
                    >
                      {p.display_name} ({p.role_title})
                    </button>
                  );
                })}
            </div>
          </div>
        )}

        {error && (
          <div className="sand-form-error" role="alert">
            {error}
          </div>
        )}
      </form>
    </CardDialog>
  );
};
