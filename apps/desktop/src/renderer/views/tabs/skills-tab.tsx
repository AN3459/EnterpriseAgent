import React, { useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageSkills, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const SkillsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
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
      {!editable && <div className="sand-standing-lock-badge">{t('tabs.skills.readOnly')}</div>}

      <CardItems title={t('tabs.skills.title')}>
        {state.skills.length === 0 ? (
          <CardItem
            title={t('tabs.skills.emptyTitle')}
            description={
              canCreateSkill ? t('tabs.skills.emptyDescCreate') : t('tabs.skills.emptyDesc')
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
            <CardField label={t('tabs.skills.newName')}>
              <input
                placeholder={t('tabs.skills.namePlaceholder')}
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.skills.summary')}>
              <input
                placeholder={t('tabs.skills.summaryPlaceholder')}
                value={newDesc}
                onChange={(e) => setNewDesc(e.target.value)}
              />
            </CardField>
          </div>
          <CardField label={t('tabs.skills.instructions')} asTextarea>
            <textarea
              className="sand-field-textarea"
              rows={4}
              placeholder={t('tabs.skills.instructionsPlaceholder')}
              value={newBody}
              onChange={(e) => setNewBody(e.target.value)}
            />
          </CardField>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              {t('tabs.skills.save')}
            </button>
          </div>
        </form>
      )}
    </div>
  );
};
