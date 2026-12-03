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

export const OverviewTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const currentPrincipal = state.authSession?.principal ?? null;
  const isTeamBot = agent.kind === 'team_bot';
  const editable = canManageTeamBot(agent, currentPrincipal);

  const [name, setName] = useState(agent.name);
  const [handle, setHandle] = useState(agent.handle);
  const [description, setDescription] = useState(agent.description);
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
      {!editable && (
        <div className="sand-standing-lock-badge">
          权限受限：仅 Team Bot 管理员或系统管理员可微调参数，当前为只读视图。
        </div>
      )}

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
            <strong style={{ fontSize: '15px' }}>Boro · 波拉桑 3D 形象已启用</strong>
            <span style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
              内置 Brother 钴蓝帽冠与 2800K 琥珀光学面罩，会根据对话思考、回复、完成态自动切换表情。
            </span>
          </div>
        </div>
      )}

      {isTeamBot ? (
        <div className="sand-row-2">
          <CardField label="Team Bot 名称">
            <input value={name} disabled={!editable} onChange={(e) => setName(e.target.value)} />
          </CardField>
          <CardField label="Handle (@标识)">
            <input value={handle} disabled={!editable} onChange={(e) => setHandle(e.target.value)} />
          </CardField>
        </div>
      ) : (
        <CardField label="助手名称">
          <input value={name} disabled={!editable} onChange={(e) => setName(e.target.value)} />
        </CardField>
      )}

      <CardField label="简介">
        <input
          value={description}
          disabled={!editable}
          onChange={(e) => setDescription(e.target.value)}
        />
      </CardField>

      {isTeamBot && (
        <>
          <div className="sand-row-2">
            <CardField label="默认执行模式">
              <select
                value={defaultMode}
                disabled={!editable}
                onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
              >
                <option value="execute">Execute（读写与修复）</option>
                <option value="plan">Plan（只读分析与审计）</option>
              </select>
            </CardField>
            <CardField label="默认 Sentinel 安全级别">
              <select
                value={defaultSecurity}
                disabled={!editable}
                onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
              >
                <option value="auto_safe">Auto Safe（默认 · 沙箱 Shell / PTY 免审批）</option>
                <option value="strict_ask">Strict Ask（每步人工确认）</option>
                <option value="full_auto">Full Auto（全自动沙箱执行）</option>
              </select>
            </CardField>
          </div>

          <div className="sand-row-2">
            <CardField label="MCP 工具继承策略">
              <select
                value={mcpMode}
                disabled={!editable}
                onChange={(e) =>
                  setMcpMode(e.target.value as 'all' | 'none' | 'named' | 'except')
                }
              >
                <option value="all">全部继承 (All)</option>
                <option value="none">完全隔离 (None)</option>
                <option value="named">仅指定白名单 (Named)</option>
                <option value="except">排除黑名单 (Except)</option>
              </select>
            </CardField>
            {(mcpMode === 'named' || mcpMode === 'except') && (
              <CardField label="MCP Server 名称列表（逗号分隔）">
                <input
                  value={mcpList}
                  disabled={!editable}
                  placeholder="github, osv-scanner"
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
            <span>启用独立 Git Worktree 沙箱隔离（避免多人并发冲突）</span>
          </label>

          <label className="sand-checkbox-row">
            <input
              type="checkbox"
              disabled={!editable}
              checked={allowCollab}
              onChange={(e) => setAllowCollab(e.target.checked)}
            />
            <span>允许通过 BotRouter 参与跨 Bot 协作与群聊委派</span>
          </label>
        </>
      )}

      <CardField label={isTeamBot ? 'System Instructions（数字员工 SOP 与提示词）' : '交流风格与长期人设要求'} asTextarea>
        <textarea
          className="sand-field-textarea"
          rows={5}
          disabled={!editable}
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
        />
      </CardField>

      {isTeamBot && (
        <CardField label="推荐快捷指令（每行一条）" asTextarea>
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
            {saving ? '保存中…' : isTeamBot ? '保存并应用 Team Bot 参数' : '保存设定'}
          </button>
        </div>
      )}
    </div>
  );
};
