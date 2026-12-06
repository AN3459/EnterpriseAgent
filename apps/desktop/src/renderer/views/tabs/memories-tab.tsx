import React, { useEffect, useState } from 'react';
import type { AgentProfile, MemoryScope, TeamReviewItem } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const MemoriesTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();

  const [scope, setScope] = useState<MemoryScope>('agent');
  const [memKey, setMemKey] = useState('');
  const [content, setContent] = useState('');
  const [promoteTargetId, setPromoteTargetId] = useState<string>(
    () => state.agents.find((a) => a.kind === 'team_bot' && a.id !== agent.id)?.id ?? '',
  );
  const [pendingReviews, setPendingReviews] = useState<TeamReviewItem[]>([]);
  const canReview = canManageTeamBot(agent, state.authSession?.principal ?? null);

  const refreshReviews = async () => {
    if (!canReview) return;
    try {
      setPendingReviews(
        await runtime.mainRpc.listAgentReviews({ agentId: agent.id, status: 'pending' }),
      );
    } catch {
      setPendingReviews([]);
    }
  };

  useEffect(() => {
    void refreshReviews();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent.id, canReview]);

  const teamBots = state.agents.filter((a) => a.kind === 'team_bot' && a.id !== agent.id);
  const activeSession = state.sessions.find((s) => s.session_id === state.selectedSessionId);

  const handleSaveMemory = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!memKey.trim() || !content.trim()) return;
    try {
      await runtime.upsertMemory({
        scope,
        agent_id: scope === 'agent' ? agent.id : null,
        workspace_cwd:
          scope === 'workspace' ? (activeSession?.cwd ?? state.defaultWorkspace) : null,
        key: memKey.trim(),
        content: content.trim(),
        tags: [],
      });
      setMemKey('');
      setContent('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      {canReview && pendingReviews.length > 0 && (
        <CardItems title={t('details.pendingReviews')}>
          {pendingReviews.map((item) => (
            <CardItem
              key={item.id}
              title={`${item.kind === 'memory' ? t('details.reviewMemory') : t('details.reviewSkill')} · ${item.key_or_name}`}
              description={item.summary || item.proposed_content.slice(0, 180)}
              trailing={
                <div style={{ display: 'flex', gap: '4px' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() =>
                      void runtime.mainRpc
                        .resolveAgentReview({
                          agentId: agent.id,
                          reviewId: item.id,
                          decision: 'approve',
                        })
                        .then(refreshReviews)
                    }
                  >
                    {t('details.approve')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() =>
                      void runtime.mainRpc
                        .resolveAgentReview({
                          agentId: agent.id,
                          reviewId: item.id,
                          decision: 'reject',
                        })
                        .then(refreshReviews)
                    }
                  >
                    {t('details.reject')}
                  </button>
                </div>
              }
            />
          ))}
        </CardItems>
      )}

      <CardItems title={t('tabs.memories.title')}>
        {state.memories.length === 0 ? (
          <CardItem
            title={t('tabs.memories.emptyTitle')}
            description={t('tabs.memories.emptyDesc')}
          />
        ) : (
          state.memories.map((mem) => (
            <CardItem
              key={mem.id}
              title={
                <span>
                  {mem.key}{' '}
                  <span style={{ fontSize: '11px', color: 'var(--sand-text-tertiary)' }}>
                    ({mem.scope})
                  </span>
                </span>
              }
              description={mem.content}
              trailing={
                <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
                  {agent.kind === 'personal' && teamBots.length > 0 && mem.scope !== 'global' && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() =>
                        void runtime.promoteMemoryToTeam(mem.id, promoteTargetId || teamBots[0].id)
                      }
                    >
                      {t('tabs.memories.promote')}
                    </button>
                  )}
                  <IconButton
                    icon="trash"
                    label={t('tabs.memories.delete', { key: mem.key })}
                    size="sm"
                    onClick={() => void runtime.deleteMemory(mem.id)}
                  />
                </div>
              }
            />
          ))
        )}
      </CardItems>

      {agent.kind === 'personal' && teamBots.length > 0 && state.memories.length > 0 && (
        <CardField label={t('tabs.memories.target')}>
          <select
            value={promoteTargetId || teamBots[0].id}
            onChange={(e) => setPromoteTargetId(e.target.value)}
          >
            {teamBots.map((tb) => (
              <option key={tb.id} value={tb.id}>
                {tb.name} (@{tb.handle})
              </option>
            ))}
          </select>
        </CardField>
      )}

      <form
        onSubmit={(e) => void handleSaveMemory(e)}
        style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
      >
        <div className="sand-row-2">
          <CardField label={t('tabs.memories.scope')}>
            <select value={scope} onChange={(e) => setScope(e.target.value as MemoryScope)}>
              <option value="agent">{t('tabs.memories.scopeAgent')}</option>
              <option value="workspace">{t('tabs.memories.scopeWorkspace')}</option>
              <option value="global">{t('tabs.memories.scopeGlobal')}</option>
            </select>
          </CardField>
          <CardField label={t('tabs.memories.key')}>
            <input
              placeholder={t('tabs.memories.keyPlaceholder')}
              value={memKey}
              onChange={(e) => setMemKey(e.target.value)}
            />
          </CardField>
        </div>
        <CardField label={t('tabs.memories.content')} asTextarea>
          <textarea
            className="sand-field-textarea"
            rows={3}
            placeholder={t('tabs.memories.contentPlaceholder')}
            value={content}
            onChange={(e) => setContent(e.target.value)}
          />
        </CardField>
        <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
          <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
            {t('tabs.memories.save')}
          </button>
        </div>
      </form>
    </div>
  );
};
