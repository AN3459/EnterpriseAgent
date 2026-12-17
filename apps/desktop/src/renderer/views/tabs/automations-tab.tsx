import React, { useEffect, useState } from 'react';
import type { AgentProfile, RoutineTrigger, WorkflowDefinitionRecord } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canCreateAgentRoutine, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';
import type { Locale } from '../../i18n/index.js';
import { translate } from '../../../shared/i18n/index.js';

function formatTrigger(trigger: RoutineTrigger, locale: Locale): string {
  switch (trigger.kind) {
    case 'cron':
      return `cron (${trigger.expr})`;
    case 'interval':
      return translate(locale, 'tabs.automations.everySeconds', {
        seconds: trigger.seconds,
      });
    case 'once':
      return translate(locale, 'tabs.automations.onceAt', {
        time: new Intl.DateTimeFormat(locale, {
          dateStyle: 'medium',
          timeStyle: 'short',
        }).format(trigger.run_at_ms),
      });
    case 'webhook':
      return translate(locale, 'tabs.automations.webhookTrigger');
  }
}

export const AutomationsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, locale } = useI18n();
  const canCreate = canCreateAgentRoutine(agent, state.activePrincipalId);
  const canManage = canManageTeamBot(agent, state.authSession?.principal ?? null);

  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [triggerKind, setTriggerKind] = useState<'interval' | 'cron' | 'once' | 'webhook'>('cron');
  const [cronExpr, setCronExpr] = useState('0 0 9 * * *');
  const [intervalSec, setIntervalSec] = useState('3600');
  const [onceDelay, setOnceDelay] = useState('600');
  const [runningIds, setRunningIds] = useState<Set<string>>(() => new Set());
  const [deptWorkflows, setDeptWorkflows] = useState<WorkflowDefinitionRecord[]>([]);
  const [workflowPicks, setWorkflowPicks] = useState<Record<string, string>>({});
  const [boundRoutineNotice, setBoundRoutineNotice] = useState<Record<string, string>>({});

  const botDepartmentId =
    agent.kind === 'team_bot'
      ? state.departments.find((d) =>
          d.bots.some((b) => b.agent_id === agent.id),
        )?.id ?? null
      : null;

  useEffect(() => {
    if (!botDepartmentId) {
      setDeptWorkflows([]);
      return;
    }
    let cancelled = false;
    void runtime
      .listDepartmentWorkflows?.(botDepartmentId)
      .then((defs) => {
        if (!cancelled) {
          setDeptWorkflows((defs ?? []).filter((d) => d.status === 'published'));
        }
      })
      .catch(() => {
        if (!cancelled) setDeptWorkflows([]);
      });
    return () => {
      cancelled = true;
    };
  }, [botDepartmentId, runtime, state.stateRevisions.routines]);

  const agentRoutines = state.routines.filter((r) =>
    agent.kind === 'personal'
      ? !r.agent_id || r.agent_id === agent.id
      : r.agent_id === agent.id,
  );

  useEffect(() => {
    void runtime.refreshAgentRoutines(agent.id).catch(() => {});
  }, [agent.id, state.stateRevisions.routines, runtime]);
  const daemonUrl = state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800';

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canCreate || !name.trim() || !prompt.trim()) return;
    const trigger: RoutineTrigger =
      triggerKind === 'cron'
        ? { kind: 'cron', expr: cronExpr.trim() || '0 0 9 * * *' }
        : triggerKind === 'interval'
          ? { kind: 'interval', seconds: Math.max(10, Number(intervalSec) || 3600) }
          : triggerKind === 'once'
            ? { kind: 'once', run_at_ms: Date.now() + Math.max(5, Number(onceDelay) || 600) * 1000 }
            : { kind: 'webhook' };

    try {
      await runtime.createRoutine({
        name: name.trim(),
        cwd: state.defaultWorkspace,
        prompt: prompt.trim(),
        mode: agent.default_mode,
        trigger,
        agentId: agent.id,
      });
      setName('');
      setPrompt('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems title={t('tabs.automations.title')}>
        {agentRoutines.length === 0 ? (
          <CardItem
            title={t('tabs.automations.emptyTitle')}
            description={t('tabs.automations.emptyDesc', { handle: agent.handle })}
          />
        ) : (
          agentRoutines.map((routine) => (
            <div key={routine.id} style={{ display: 'flex', flexDirection: 'column' }}>
              <CardItem
                title={routine.name}
                description={`${formatTrigger(routine.trigger, locale)} · ${routine.mode === 'execute' ? t('stageF.execute') : t('stageF.plan')} · ${
                  routine.enabled ? t('tabs.automations.enabled') : t('tabs.automations.paused')
                }`}
                trailing={
                  <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
                    <IconButton
                      icon="play"
                      label={
                        runningIds.has(routine.id)
                          ? t('tabs.automations.cooldown')
                          : t('tabs.automations.runNow', { name: routine.name })
                      }
                      size="sm"
                      disabled={runningIds.has(routine.id) || routine.viewer_can_trigger === false}
                      onClick={() => {
                        setRunningIds((prev) => new Set(prev).add(routine.id));
                        void runtime
                          .runRoutineNow(routine)
                          .finally(() =>
                            window.setTimeout(() => {
                              setRunningIds((prev) => {
                                const next = new Set(prev);
                                next.delete(routine.id);
                                return next;
                              });
                            }, 3000),
                          );
                      }}
                    />
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      disabled={routine.viewer_can_toggle === false}
                      onClick={() => void runtime.toggleRoutineEnabled(routine)}
                    >
                      {routine.enabled ? t('tabs.automations.pause') : t('tabs.automations.enable')}
                    </button>
                    {canManage && routine.viewer_can_delete !== false && (
                      <IconButton
                        icon="trash"
                        label={t('tabs.automations.delete', { name: routine.name })}
                        size="sm"
                        onClick={() => void runtime.deleteRoutine(routine)}
                      />
                    )}
                  </div>
                }
              />
              <div className="sand-plan">
                <span>{t('stageF.timezone', { zone: routine.timezone ?? '—' })}</span>
                <span>{t('stageF.budget', {
                  context: routine.budget?.context_tokens.toLocaleString(locale) ?? '—',
                  output: routine.budget?.output_tokens.toLocaleString(locale) ?? '—',
                })}</span>
                <span>{t(routine.dry_run?.workflow ? 'machine.boundRoutine' : 'machine.plainRoutine')}</span>
                <details data-testid={`dry-run-${routine.id}`}>
                  <summary>{t('stageF.preview')}</summary>
                  <div>{t('stageF.next', { date: routine.enabled && routine.next_run_ms
                    ? new Date(routine.next_run_ms).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'long' }) : '—' })}</div>
                  <div>{t('stageF.actor', { name: routine.run_as_display_name ?? '—' })}</div>
                  <div>{t('stageF.target', { name: routine.dry_run?.workflow ?? agent.name })}</div>
                  <div>{routine.dry_run?.draining ? t('stageF.drain') : routine.dry_run?.manual_allowed
                    ? t('stageF.manual') : t('stageF.blocked')}</div>
                  <div>{routine.notify_on_complete ? t('stageF.notify') : t('stageF.quiet')}</div>
                </details>
              </div>
              {routine.trigger.kind === 'webhook'  && (
                <div style={{ padding: '0 14px 10px' }}>
                  <pre className="sand-mono-box">
                    {`curl -X POST ${daemonUrl}/api/hooks/${routine.webhook_secret}`}
                  </pre>
                </div>
              )}
              {botDepartmentId && canManage && deptWorkflows.length > 0 && (
                <div
                  className="sand-stagef-row"
                  style={{ margin: '0 14px 10px' }}
                  data-testid={`routine-bind-workflow-${routine.id}`}
                >
                  <div>
                    <strong>{t('stageF.bindWorkflowLabel')}</strong>
                    {boundRoutineNotice[routine.id] && (
                      <small className="sand-tool-status">
                        {t('stageF.workflowBound', {
                          definition: boundRoutineNotice[routine.id],
                        })}
                      </small>
                    )}
                  </div>
                  <div className="sand-workspace-meta-row">
                    <select
                      className="sand-input"
                      data-testid={`routine-wf-select-${routine.id}`}
                      value={workflowPicks[routine.id] ?? ''}
                      onChange={(e) =>
                        setWorkflowPicks((prev) => ({
                          ...prev,
                          [routine.id]: e.target.value,
                        }))
                      }
                    >
                      <option value="">{t('stageF.noWorkflowOption')}</option>
                      {deptWorkflows.map((wf) => (
                        <option
                          key={`${wf.definition_id}@${wf.version}`}
                          value={`${wf.definition_id}@${wf.version}`}
                        >
                          {wf.name} (v{wf.version})
                        </option>
                      ))}
                    </select>
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`routine-wf-bind-btn-${routine.id}`}
                      disabled={!(workflowPicks[routine.id] ?? '')}
                      onClick={() => {
                        const raw = workflowPicks[routine.id] ?? '';
                        const [defId, verStr] = raw.split('@');
                        if (!defId || !verStr) return;
                        void runtime
                          .bindRoutineWorkflow?.({
                            routineId: routine.id,
                            department_id: botDepartmentId,
                            definition_id: defId,
                            definition_version: Number(verStr),
                            agent_id: agent.id,
                          })
                          .then(() =>
                            setBoundRoutineNotice((prev) => ({
                              ...prev,
                              [routine.id]: `${defId} v${verStr}`,
                            })),
                          )
                          .catch((err) =>
                            runtime.setError(err instanceof Error ? err.message : String(err)),
                          );
                      }}
                    >
                      {t('stageF.bindWorkflowBtn')}
                    </button>
                  </div>
                </div>
              )}
            </div>
          ))
        )}
      </CardItems>

      {!canCreate ? (
        <div className="sand-readonly-note">{t('tabs.automations.readonly')}</div>
      ) : (
        <form
          onSubmit={(e) => void handleCreate(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <CardField label={t('tabs.automations.routineName')}>
            <input
              placeholder={t('tabs.automations.namePlaceholder')}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </CardField>
          <div className="sand-row-2">
            <CardField label={t('tabs.automations.triggerType')}>
              <select
                value={triggerKind}
                onChange={(e) => setTriggerKind(e.target.value as 'interval' | 'cron' | 'once' | 'webhook')}
              >
                <option value="cron">{t('tabs.automations.cron')}</option>
                <option value="interval">{t('tabs.automations.interval')}</option>
                <option value="once">{t('tabs.automations.once')}</option>
                <option value="webhook">{t('tabs.automations.webhook')}</option>
              </select>
            </CardField>
            {triggerKind === 'cron' && (
              <CardField label={t('tabs.automations.cronLabel')}>
                <input value={cronExpr} onChange={(e) => setCronExpr(e.target.value)} />
              </CardField>
            )}
            {triggerKind === 'once' && (
              <CardField label={t('tabs.automations.onceDelayLabel')}>
                <input
                  value={onceDelay}
                  onChange={(e) => setOnceDelay(e.target.value)}
                  inputMode="numeric"
                />
              </CardField>
            )}
            {triggerKind === 'interval' && (
              <CardField label={t('tabs.automations.intervalLabel')}>
                <input
                  type="number"
                  min={10}
                  value={intervalSec}
                  onChange={(e) => setIntervalSec(e.target.value)}
                />
              </CardField>
            )}
          </div>
          <CardField label={t('tabs.automations.automatedPrompt')} asTextarea>
            <textarea
              className="sand-field-textarea"
              rows={3}
              placeholder={t('tabs.automations.promptPlaceholder')}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
            />
          </CardField>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              {t('tabs.automations.create')}
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
