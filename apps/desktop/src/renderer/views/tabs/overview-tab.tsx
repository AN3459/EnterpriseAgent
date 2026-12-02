/**
 * Boro Assistant Persona & Instructions editor (`OverviewTab`).
 * Uses the unified Boro 3D avatar (no 2D shape/color pickers or Team Bot lifecycle controls).
 */
import React, { useEffect, useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { AgentAvatar, CardField } from '../../components/index.js';

export const OverviewTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();

  const [name, setName] = useState(agent.name);
  const [description, setDescription] = useState(agent.description);
  const [instructions, setInstructions] = useState(agent.instructions);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setName(agent.name);
    setDescription(agent.description);
    setInstructions(agent.instructions);
  }, [agent]);

  const handleSave = async () => {
    if (saving) return;
    setSaving(true);
    try {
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
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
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

      <CardField label="助手名称">
        <input value={name} onChange={(e) => setName(e.target.value)} />
      </CardField>

      <CardField label="简介">
        <input value={description} onChange={(e) => setDescription(e.target.value)} />
      </CardField>

      <CardField label="交流风格与长期人设要求" asTextarea>
        <textarea
          className="sand-field-textarea"
          rows={5}
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
        />
      </CardField>

      <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
        <button
          type="button"
          className="sand-btn"
          data-variant="primary"
          disabled={saving}
          onClick={() => void handleSave()}
        >
          {saving ? '保存中…' : '保存设定'}
        </button>
      </div>
    </div>
  );
};
