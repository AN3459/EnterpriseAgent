/**
 * Unified Overview / Parameter Tuning Tab:
 * - Personal Boro Assistant: Persona, Description & Instructions with Boro 3D preview.
 * - Team Bot Digital Employee: Full RBAC-gated parameter tuning (`default_mode`, `default_security`,
 *   `isolate_worktree`, `allow_bot_collaboration`, `mcp_inheritance`, instructions & suggested prompts).
 */
import React, { useEffect, useState } from 'react';
import type {
  AgentMode,
  AgentProfile,
  McpInheritance,
  SecurityPreset,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';
import { AgentAvatar, CardField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const OverviewTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const currentPrincipal = state.authSession?.principal ?? null;
  const isTeamBot = agent.kind === 'team_bot';
  const editable = canManageTeamBot(agent, currentPrincipal);

  const [name, setName] = useState(agent.name);
  const [handle, setHandle] = useState(agent.handle);
  const [description, setDescription] = useState(agent.description);
  const [title, setTitle] = useState(agent.title ?? '');
  const [role, setRole] = useState(agent.role ?? '');
  const [instructions, setInstructions] = useState(agent.instructions);
  const [defaultMode, setDefaultMode] = useState<AgentMode>(agent.default_mode);
  const [defaultSecurity, setDefaultSecurity] = useState<SecurityPreset>(agent.default_security);
  const [isolateWorktree, setIsolateWorktree] = useState(agent.isolate_worktree);
  const [allowCollab, setAllowCollab] = useState(agent.allow_bot_collaboration ?? true);
  const [mcpMode, setMcpMode] = useState<'all' | 'none' | 'named' | 'except'>(
    agent.mcp_inheritance?.mode ?? 'all',
  );
  const [mcpList, setMcpList] = useState(
    agent.mcp_inheritance && 'servers' in agent.mcp_inheritance
      ? agent.mcp_inheritance.servers.join(', ')
      : '',
  );
  const [promptsText, setPromptsText] = useState(agent.suggested_prompts.join('\n'));
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setName(agent.name);
    setHandle(agent.handle);
    setDescription(agent.description);
    setTitle(agent.title ?? '');
    setRole(agent.role ?? '');
    setInstructions(agent.instructions);
    setDefaultMode(agent.default_mode);
    setDefaultSecurity(agent.default_security);
    setIsolateWorktree(agent.isolate_worktree);
    setAllowCollab(agent.allow_bot_collaboration ?? true);
    setMcpMode(agent.mcp_inheritance?.mode ?? 'all');
    setMcpList(
      agent.mcp_inheritance && 'servers' in agent.mcp_inheritance
        ? agent.mcp_inheritance.servers.join(', ')
        : '',
    );
    setPromptsText(agent.suggested_prompts.join('\n'));
  }, [agent]);

  const buildMcpInheritance = (): McpInheritance => {
    const servers = mcpList
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    if (mcpMode === 'none') return { mode: 'none' };
    if (mcpMode === 'named') return { mode: 'named', servers };
    if (mcpMode === 'except') return { mode: 'except', servers };
    return { mode: 'all' };
  };

  const handleSave = async () => {
    if (saving || !editable) return;
    setSaving(true);
    try {
      if (isTeamBot) {
        await runtime.updateAgent(agent.id, {
          name: name.trim() || agent.name,
          handle: handle.trim() || agent.handle,
          description,
          instructions,
          title: title.trim() || null,
          role: role.trim() || null,
          default_mode: defaultMode,
          default_security: defaultSecurity,
          isolate_worktree: isolateWorktree,
          allow_bot_collaboration: allowCollab,
          mcp_inheritance: buildMcpInheritance(),
          suggested_prompts: promptsText
            .split('\n')
            .map((s) => s.trim())
            .filter(Boolean),
        });
      } else {
        await runtime.updateAgent(agent.id, {
          name: name.trim() || agent.name,
          description,
          instructions,
          title: title.trim() || null,
          role: role.trim() || null,
          avatar_shape: 'boro',
          avatar_color: 'cobalt',
          default_mode: 'execute',
          default_security: 'auto_safe',
          isolate_worktree: false,
        });
      }
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      {!editable && <div className="sand-standing-lock-badge">{t('tabs.overview.readOnly')}</div>}

      {!isTeamBot && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: '16px',
            padding: '4px 0',
          }}
        >
          <AgentAvatar size="xl" name={name} theme={state.theme} />
          <div style={{ display: 'flex', flexDirection: 'column', gap: '4px' }}>
            <strong style={{ fontSize: '15px' }}>{t('tabs.overview.boro3dTitle')}</strong>
            <span style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
              {t('tabs.overview.boro3dDesc')}
            </span>
          </div>
        </div>
      )}

      {isTeamBot ? (
        <div className="sand-row-2">
          <CardField label={t('tabs.overview.teamBotName')}>
            <input value={name} disabled={!editable} onChange={(e) => setName(e.target.value)} />
          </CardField>
          <CardField label={t('tabs.overview.handle')}>
            <input
              value={handle}
              disabled={!editable}
              onChange={(e) => setHandle(e.target.value)}
            />
          </CardField>
        </div>
      ) : (
        <CardField label={t('tabs.overview.assistantName')}>
          <input value={name} disabled={!editable} onChange={(e) => setName(e.target.value)} />
        </CardField>
      )}

      <CardField label={t('tabs.overview.description')}>
        <input
          value={description}
          disabled={!editable}
          onChange={(e) => setDescription(e.target.value)}
        />
      </CardField>

      <div className="sand-row-2">
        <CardField label={t('tabs.overview.title')}>
          <input
            value={title}
            disabled={!editable}
            placeholder={t('tabs.overview.titlePlaceholder')}
            onChange={(e) => setTitle(e.target.value)}
          />
        </CardField>
        <CardField label={t('tabs.overview.role')}>
          <input
            value={role}
            disabled={!editable}
            placeholder={t('tabs.overview.rolePlaceholder')}
            onChange={(e) => setRole(e.target.value)}
          />
        </CardField>
      </div>

      {agent.memory_migration_receipt && (
        <div className="sand-standing-lock-badge">
          {t('tabs.overview.migrationReceipt', {
            shared: String(agent.memory_migration_receipt.shared_count),
            private: String(agent.memory_migration_receipt.retained_private_count),
          })}
        </div>
      )}

      {isTeamBot && (
        <>
          <div className="sand-row-2">
            <CardField label={t('tabs.overview.defaultMode')}>
              <select
                value={defaultMode}
                disabled={!editable}
                onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
              >
                <option value="execute">{t('tabs.overview.execute')}</option>
                <option value="plan">{t('tabs.overview.plan')}</option>
              </select>
            </CardField>
            <CardField label={t('tabs.overview.defaultSecurity')}>
              <select
                value={defaultSecurity}
                disabled={!editable}
                onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
              >
                <option value="auto_safe">{t('tabs.overview.autoSafe')}</option>
                <option value="strict_ask">{t('tabs.overview.strictAsk')}</option>
                <option value="full_auto">{t('tabs.overview.fullAuto')}</option>
              </select>
            </CardField>
          </div>

          <div className="sand-row-2">
            <CardField label={t('tabs.overview.mcpInheritance')}>
              <select
                value={mcpMode}
                disabled={!editable}
                onChange={(e) => setMcpMode(e.target.value as 'all' | 'none' | 'named' | 'except')}
              >
                <option value="all">{t('tabs.overview.mcpAll')}</option>
                <option value="none">{t('tabs.overview.mcpNone')}</option>
                <option value="named">{t('tabs.overview.mcpNamed')}</option>
                <option value="except">{t('tabs.overview.mcpExcept')}</option>
              </select>
            </CardField>
            {(mcpMode === 'named' || mcpMode === 'except') && (
              <CardField label={t('tabs.overview.mcpList')}>
                <input
                  value={mcpList}
                  disabled={!editable}
                  placeholder={t('tabs.overview.mcpListPlaceholder')}
                  onChange={(e) => setMcpList(e.target.value)}
                />
              </CardField>
            )}
          </div>

          <label className="sand-checkbox-row">
            <input
              type="checkbox"
              disabled={!editable}
              checked={isolateWorktree}
              onChange={(e) => setIsolateWorktree(e.target.checked)}
            />
            <span>{t('tabs.overview.isolateWorktree')}</span>
          </label>

          <label className="sand-checkbox-row">
            <input
              type="checkbox"
              disabled={!editable}
              checked={allowCollab}
              onChange={(e) => setAllowCollab(e.target.checked)}
            />
            <span>{t('tabs.overview.allowCollab')}</span>
          </label>
        </>
      )}

      <CardField
        label={
          isTeamBot ? t('tabs.overview.instructionsTeam') : t('tabs.overview.instructionsPersonal')
        }
        asTextarea
      >
        <textarea
          className="sand-field-textarea"
          rows={5}
          disabled={!editable}
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
        />
      </CardField>

      {isTeamBot && (
        <CardField label={t('tabs.overview.prompts')} asTextarea>
          <textarea
            className="sand-field-textarea"
            rows={3}
            disabled={!editable}
            value={promptsText}
            onChange={(e) => setPromptsText(e.target.value)}
          />
        </CardField>
      )}

      {editable && (
        <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
          <button
            type="button"
            className="sand-btn"
            data-variant="primary"
            disabled={saving}
            onClick={() => void handleSave()}
          >
            {saving
              ? t('tabs.overview.saving')
              : isTeamBot
                ? t('tabs.overview.saveTeam')
                : t('tabs.overview.savePersonal')}
          </button>
        </div>
      )}

      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          gap: '12px',
          borderTop: '1px solid var(--sand-border-secondary-translucent)',
          paddingTop: '12px',
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: '2px' }}>
          <strong style={{ fontSize: '13px' }}>{t('tabs.overview.duplicate')}</strong>
          <span style={{ fontSize: '11px', color: 'var(--sand-text-tertiary)' }}>
            {t('tabs.overview.duplicateDesc')}
          </span>
        </div>
        <button
          type="button"
          className="sand-btn"
          data-size="sm"
          onClick={() =>
            void runtime
              .duplicateAgent(agent.id)
              .then(() => runtime.openModal(null))
              .catch((err) => runtime.setError(err instanceof Error ? err.message : String(err)))
          }
        >
          {t('tabs.overview.duplicate')}
        </button>
      </div>
    </div>
  );
};
