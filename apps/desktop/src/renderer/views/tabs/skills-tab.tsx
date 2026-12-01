import React, { useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

export const SkillsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const editable = canManageAgentProfile(agent, state.activePrincipalId);

  const [newName, setNewName] = useState('');
  const [newDesc, setNewDesc] = useState('');
  const [newBody, setNewBody] = useState('');

  const toggleSkill = async (skillName: string) => {
    if (!editable) return;
    const has = agent.skill_names.includes(skillName);
    const next = has
      ? agent.skill_names.filter((s) => s !== skillName)
      : [...agent.skill_names, skillName];
    try {
      await runtime.updateAgent(agent.id, { skill_names: next });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCreateSkill = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim() || !newBody.trim()) return;
    try {
      await runtime.saveSkill(newName.trim(), newDesc.trim(), newBody);
      setNewName('');
      setNewDesc('');
      setNewBody('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox title="Assigned SKILL.md Playbooks">
        {state.skills.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            No SKILL.md files discovered yet.
          </div>
        ) : (
          state.skills.map((skill) => {
            const attached = agent.skill_names.includes(skill.name);
            return (
              <div key={skill.name} className="card-row-item">
                <div
                  style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}
                >
                  <label className="checkbox-row" style={{ fontWeight: 600 }}>
                    <input
                      type="checkbox"
                      disabled={!editable}
                      checked={attached}
                      onChange={() => void toggleSkill(skill.name)}
                    />
                    <span>{skill.name}</span>
                  </label>
                  <span className="badge badge-neutral">{skill.scope}</span>
                </div>
                {skill.description && (
                  <div style={{ fontSize: '12px', color: 'var(--text-dim)', marginTop: '4px' }}>
                    {skill.description}
                  </div>
                )}
              </div>
            );
          })
        )}
      </CardBox>

      <CardBox title="Create Reusable SKILL.md">
        <form
          onSubmit={(e) => void handleCreateSkill(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
        >
          <FieldRow label="Skill Name">
            <input
              className="input"
              placeholder="e.g. oss-cve-remediation"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
            />
          </FieldRow>
          <FieldRow label="Description">
            <input
              className="input"
              placeholder="Short capability summary"
              value={newDesc}
              onChange={(e) => setNewDesc(e.target.value)}
            />
          </FieldRow>
          <FieldRow label="Instructions (Markdown)">
            <textarea
              className="input"
              rows={4}
              placeholder="Step-by-step SOP and verification commands…"
              value={newBody}
              onChange={(e) => setNewBody(e.target.value)}
            />
          </FieldRow>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="btn-primary-sm">
              Save SKILL.md
            </button>
          </div>
        </form>
      </CardBox>
    </div>
  );
};
