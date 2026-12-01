import React, { useState } from 'react';
import type { AgentProfile, RoutineTrigger } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canCreateAgentRoutine, canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';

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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems title="Scheduled & Webhook Routines">
        {agentRoutines.length === 0 ? (
          <CardItem
            title="No routines configured"
            description={`Add an automated run for @${agent.handle}.`}
          />
        ) : (
          agentRoutines.map((routine) => (
            <div key={routine.id} style={{ display: 'flex', flexDirection: 'column' }}>
              <CardItem
                title={routine.name}
                description={`${formatTrigger(routine.trigger)} · ${routine.mode} · ${routine.enabled ? 'Enabled' : 'Paused'}`}
                trailing={
                  <div style={{ display: 'flex', alignItems: 'center', gap: '4px' }}>
                    <IconButton
                      icon="play"
                      label={`Run ${routine.name} now`}
                      size="sm"
                      onClick={() => void runtime.runRoutineNow(routine)}
                    />
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => void runtime.toggleRoutineEnabled(routine)}
                    >
                      {routine.enabled ? 'Pause' : 'Enable'}
                    </button>
                    {canManage && (
                      <IconButton
                        icon="trash"
                        label={`Delete ${routine.name}`}
                        size="sm"
                        onClick={() => void runtime.deleteRoutine(routine)}
                      />
                    )}
                  </div>
                }
              />
              {routine.trigger.kind === 'webhook' && (
                <div style={{ padding: '0 14px 10px' }}>
                  <pre className="sand-mono-box">
                    {`curl -X POST ${daemonUrl}/api/hooks/${routine.webhook_secret}`}
                  </pre>
                </div>
              )}
            </div>
          ))
        )}
      </CardItems>

      {!canCreate ? (
        <div className="sand-readonly-note">
          Collaborator routine creation is disabled by this Team Bot’s policy.
        </div>
      ) : (
        <form
          onSubmit={(e) => void handleCreate(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <CardField label="Routine Name">
            <input
              placeholder="Daily CVE Lockfile Scan"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </CardField>
          <div className="sand-row-2">
            <CardField label="Trigger Type">
              <select
                value={triggerKind}
                onChange={(e) => setTriggerKind(e.target.value as 'interval' | 'cron' | 'webhook')}
              >
                <option value="cron">Cron Schedule</option>
                <option value="interval">Interval (Seconds)</option>
                <option value="webhook">Incoming Webhook</option>
              </select>
            </CardField>
            {triggerKind === 'cron' && (
              <CardField label="Cron (6-field sec min hr…)">
                <input value={cronExpr} onChange={(e) => setCronExpr(e.target.value)} />
              </CardField>
            )}
            {triggerKind === 'interval' && (
              <CardField label="Interval (Seconds)">
                <input
                  type="number"
                  min={10}
                  value={intervalSec}
                  onChange={(e) => setIntervalSec(e.target.value)}
                />
              </CardField>
            )}
          </div>
          <CardField label="Automated Prompt" asTextarea>
            <textarea
              className="sand-field-textarea"
              rows={3}
              placeholder="Prompt executed automatically in an isolated session…"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
            />
          </CardField>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              Create Routine
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
