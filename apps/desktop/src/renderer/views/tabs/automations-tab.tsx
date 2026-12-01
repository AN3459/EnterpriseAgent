import React, { useState } from 'react';
import type { AgentProfile, RoutineTrigger } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canCreateAgentRoutine, canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

function formatTrigger(trigger: RoutineTrigger): string {
  switch (trigger.kind) {
    case 'cron':
      return `cron (${trigger.expr})`;
    case 'interval':
      return `every ${trigger.seconds}s`;
    case 'once':
      return `once @ ${new Date(trigger.run_at_ms).toLocaleString()}`;
    case 'webhook':
      return 'webhook trigger';
  }
}

export const AutomationsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const canCreate = canCreateAgentRoutine(agent, state.activePrincipalId);
  const canManage = canManageAgentProfile(agent, state.activePrincipalId);

  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [triggerKind, setTriggerKind] = useState<'interval' | 'cron' | 'webhook'>('cron');
  const [cronExpr, setCronExpr] = useState('0 0 9 * * *');
  const [intervalSec, setIntervalSec] = useState('3600');

  const agentRoutines = state.routines.filter((r) => r.agent_id === agent.id);
  const daemonUrl = state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800';

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canCreate || !name.trim() || !prompt.trim()) return;
    const trigger: RoutineTrigger =
      triggerKind === 'cron'
        ? { kind: 'cron', expr: cronExpr.trim() || '0 0 9 * * *' }
        : triggerKind === 'interval'
          ? { kind: 'interval', seconds: Math.max(10, Number(intervalSec) || 3600) }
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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox title="Scheduled & Webhook Routines">
        {agentRoutines.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            No routines configured for @{agent.handle}.
          </div>
        ) : (
          agentRoutines.map((routine) => (
            <div key={routine.id} className="card-row-item">
              <div
                style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
              >
                <div>
                  <strong>{routine.name}</strong>
                  <div style={{ fontSize: '11px', color: 'var(--text-faint)', marginTop: '2px' }}>
                    {formatTrigger(routine.trigger)} · {routine.mode}
                  </div>
                </div>
                <span className={routine.enabled ? 'badge badge-blue' : 'badge badge-neutral'}>
                  {routine.enabled ? 'Enabled' : 'Paused'}
                </span>
              </div>
              <div style={{ fontSize: '12px', color: 'var(--text-dim)', marginTop: '6px' }}>
                {routine.prompt}
              </div>
              {routine.trigger.kind === 'webhook' && (
                <pre
                  style={{
                    marginTop: '6px',
                    padding: '6px 8px',
                    borderRadius: '6px',
                    background: 'var(--bg-elevated)',
                    fontSize: '11px',
                    fontFamily: 'var(--font-mono)',
                    overflowX: 'auto',
                  }}
                >
                  {`curl -X POST ${daemonUrl}/api/hooks/${routine.webhook_secret}`}
                </pre>
              )}
              <div style={{ display: 'flex', gap: '6px', marginTop: '8px' }}>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => void runtime.runRoutineNow(routine)}
                >
                  Run Now
                </button>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => void runtime.toggleRoutineEnabled(routine)}
                >
                  {routine.enabled ? 'Pause' : 'Enable'}
                </button>
                {canManage && (
                  <button
                    type="button"
                    className="btn-danger-sm"
                    onClick={() => void runtime.deleteRoutine(routine)}
                  >
                    Delete
                  </button>
                )}
              </div>
            </div>
          ))
        )}
      </CardBox>

      <CardBox title="Create Automation">
        {!canCreate ? (
          <div className="readonly-banner">
            Collaborator routine creation is disabled by this Team Bot’s policy.
          </div>
        ) : (
          <form
            onSubmit={(e) => void handleCreate(e)}
            style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
          >
            <FieldRow label="Routine Name">
              <input
                className="input"
                placeholder="e.g. Daily CVE Lockfile Scan"
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </FieldRow>
            <div className="row-2">
              <FieldRow label="Trigger Type">
                <select
                  className="input"
                  value={triggerKind}
                  onChange={(e) =>
                    setTriggerKind(e.target.value as 'interval' | 'cron' | 'webhook')
                  }
                >
                  <option value="cron">Cron Schedule</option>
                  <option value="interval">Interval (Seconds)</option>
                  <option value="webhook">Incoming Webhook</option>
                </select>
              </FieldRow>
              {triggerKind === 'cron' && (
                <FieldRow label="Cron (6-field sec min hr…)">
                  <input
                    className="input"
                    value={cronExpr}
                    onChange={(e) => setCronExpr(e.target.value)}
                  />
                </FieldRow>
              )}
              {triggerKind === 'interval' && (
                <FieldRow label="Seconds">
                  <input
                    className="input"
                    type="number"
                    min={10}
                    value={intervalSec}
                    onChange={(e) => setIntervalSec(e.target.value)}
                  />
                </FieldRow>
              )}
            </div>
            <FieldRow label="Prompt">
              <textarea
                className="input"
                rows={3}
                placeholder="Prompt executed automatically in an isolated session…"
                value={prompt}
                onChange={(e) => setPrompt(e.target.value)}
              />
            </FieldRow>
            <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
              <button type="submit" className="btn-primary-sm">
                Create Routine
              </button>
            </div>
          </form>
        )}
      </CardBox>
    </div>
  );
};
