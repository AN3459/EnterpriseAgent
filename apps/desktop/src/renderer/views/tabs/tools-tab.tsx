import { RestrictedRules } from '../../components/desktop-controls.js';
import React, { useCallback, useEffect, useState } from 'react';
import type { AgentProfile, AgentToolBindingView } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';
import { ToolPolicyEditor } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const ToolsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const principal = state.authSession?.principal ?? null;
  const editable = canManageTeamBot(agent, principal);

  const [view, setView] = useState<AgentToolBindingView | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const data = await runtime.getAgentToolBinding(agent.id);
      setView(data);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, [agent.id, runtime]);

  useEffect(() => {
    void load();
  }, [load]);

  if (error) {
    return (
      <p className="sand-admin-error" data-testid="bot-tools-error" role="alert">
        {error}
      </p>
    );
  }

  if (!view) {
    return (
      <p className="sand-tool-loading" data-testid="bot-tools-loading">
        {t('toolsPolicy.loading')}
      </p>
    );
  }

  return (
    <div className="sand-tools-tab" data-testid="bot-tools-tab">
      {editable && view.department_id && <RestrictedRules key={agent.id} bot={agent.id} />}
      <ToolPolicyEditor
        agentId={agent.id}
        departmentId={view.department_id ?? null}
        jobCode={view.job_code ?? null}
        skillNames={agent.skill_names}
        readOnly={!editable}
        allowInherit
        initialSelectionMode={view.binding?.selection_mode ?? 'inherit'}
        initialAllowedTools={view.binding?.allowed_tools ?? []}
        initialDeniedTools={view.binding?.denied_tools ?? []}
        initialRevision={view.binding?.revision ?? 0}
        ceilingTools={view.ceiling_tools ?? null}
        effectiveItems={view.items}
        sourceLabel={view.source}
        testIdPrefix="bot-tool-policy"
        onSave={async (draft) => {
          await runtime.saveAgentToolBinding(agent.id, {
            department_id: view.department_id ?? null,
            job_code: view.job_code ?? null,
            profile_id: view.binding?.profile_id ?? null,
            expected_revision: draft.expected_revision ?? view.binding?.revision ?? 0,
            selection_mode: draft.selection_mode,
            allowed_tools: draft.allowed_tools,
            denied_tools: draft.denied_tools,
            change_reason: draft.change_reason,
          });
          await load();
        }}
        onRestoreInherited={async () => {
          await runtime.saveAgentToolBinding(agent.id, {
            department_id: view.department_id ?? null,
            job_code: view.job_code ?? null,
            profile_id: view.binding?.profile_id ?? null,
            expected_revision: view.binding?.revision ?? 0,
            selection_mode: 'inherit',
            allowed_tools: [],
            denied_tools: [],
            change_reason: t('toolsPolicy.restoreInheritedReason'),
          });
          await load();
        }}
      />
    </div>
  );
};
