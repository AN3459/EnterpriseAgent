import React, { useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageSkills, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems } from '../../components/index.js';

export const SkillsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const currentPrincipal = state.authSession?.principal ?? null;
  const editable = canManageTeamBot(agent, currentPrincipal);
  const canCreateSkill = canManageSkills(currentPrincipal, state.agents);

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
    if (!canCreateSkill || !newName.trim() || !newBody.trim()) return;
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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      {!editable && (
        <div className="sand-standing-lock-badge">
          权限受限：普通员工无法修改或新增 Team Bot Skill，请联系 Team Bot 管理员。
        </div>
      )}

      <CardItems title="Assigned SKILL.md Playbooks">
        {state.skills.length === 0 ? (
          <CardItem
            title="No skills found"
            description={
              canCreateSkill
                ? 'Create a SKILL.md below to register one.'
                : 'No skills registered yet.'
            }
          />
        ) : (
          state.skills.map((skill) => {
            const attached = agent.skill_names.includes(skill.name);
            return (
              <CardItem
                key={skill.name}
                title={skill.name}
                description={skill.description || skill.scope}
                trailing={
                  <input
                    type="checkbox"
                    disabled={!editable}
                    checked={attached}
                    onChange={() => void toggleSkill(skill.name)}
                  />
                }
              />
            );
          })
        )}
      </CardItems>

      {canCreateSkill && (
        <form
          onSubmit={(e) => void handleCreateSkill(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <div className="sand-row-2">
            <CardField label="New Skill Name">
              <input
                placeholder="oss-cve-remediation"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
              />
            </CardField>
            <CardField label="Summary">
              <input
                placeholder="Short capability summary"
                value={newDesc}
                onChange={(e) => setNewDesc(e.target.value)}
              />
            </CardField>
          </div>
          <CardField label="Instructions (Markdown)" asTextarea>
            <textarea
              className="sand-field-textarea"
              rows={4}
              placeholder="Step-by-step SOP and verification commands…"
              value={newBody}
              onChange={(e) => setNewBody(e.target.value)}
            />
          </CardField>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              Save SKILL.md
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
