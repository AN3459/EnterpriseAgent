import React, { useEffect, useState } from 'react';
import type {
  AgentProfile,
  MemoryRecord,
  MemoryScope,
  MemoryTier,
  TeamContextSummaryView,
  TeamReviewItem,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const MemoriesTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();

  const [scope, setScope] = useState<MemoryScope>('agent');
  const [tier, setTier] = useState<MemoryTier>('log');
  const [memKey, setMemKey] = useState('');
  const [content, setContent] = useState('');
  const [summary, setSummary] = useState<TeamContextSummaryView | null>(null);
  const [agentMemories, setAgentMemories] = useState<MemoryRecord[]>([]);
  const [layerFilter, setLayerFilter] = useState<'all' | 'profile' | 'journal' | 'user'>('all');
  const [selectedFacts, setSelectedFacts] = useState<Set<string>>(new Set());
  const [batchNotice, setBatchNotice] = useState<string | null>(null);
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

  const refreshSummary = async () => {
    if (agent.kind !== 'team_bot') {
      setSummary(null);
      return;
    }
    try {
      setSummary(await runtime.getAgentMemorySummary(agent.id));
    } catch {
      setSummary(null);
    }
  };

  const refreshMemories = async () => {
    try {
      setAgentMemories(
        await runtime.mainRpc.listGrokBotMemories({
          agentId: agent.id,
          workspace_cwd: state.defaultWorkspace || undefined,
        }),
      );
    } catch {
      setAgentMemories([]);
    }
  };

  useEffect(() => {
    void refreshReviews();
    void refreshSummary();
    void refreshMemories();
    setSelectedFacts(new Set());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    agent.id,
    canReview,
    state.stateRevisions.memories,
    state.stateRevisions.reviews,
    state.stateRevisions.byAgent[agent.id],
  ]);

  const visibleMemories = (agentMemories.length > 0 ? agentMemories : state.memories).filter((mem) => {
    if (layerFilter === 'profile') return mem.tier === 'profile';
    if (layerFilter === 'journal') return mem.tier === 'journal' || mem.tier === 'log';
    if (layerFilter === 'user') return mem.scope === 'user';
    return true;
  });

  const teamBots = state.agents.filter((a) => a.kind === 'team_bot' && a.id !== agent.id);
  const activeSession = state.sessions.find((s) => s.session_id === state.selectedSessionId);

  const handleSaveMemory = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!memKey.trim() || !content.trim()) return;
    try {
      await runtime.upsertMemory({
        scope,
        agent_id: scope === 'agent' || scope === 'user' ? agent.id : null,
        workspace_cwd:
          scope === 'workspace' ? (activeSession?.cwd ?? state.defaultWorkspace) : null,
        key: memKey.trim(),
        content: content.trim(),
        tags: [],
        tier,
      });
      setMemKey('');
      setContent('');
      void refreshSummary();
      void refreshMemories();
      runtime.handleAgentStateChanged(agent.id, ['memoryFacts', 'teamSummary', 'memoryDoc']);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      {agent.kind === 'team_bot' && (
        <CardItems title={t('tabs.memories.miSummary')}>
          <CardItem
            title={`${t('tabs.memories.miVersion', { version: String(summary?.memory_version ?? 1) })} · ${summary?.summary_model ?? 'deterministic-v1'}`}
            description={
              summary?.prose?.trim()
                ? summary.prose
                : t('tabs.memories.miNoSummary')
            }
            trailing={
              canReview ? (
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    void runtime
                      .dreamAgentMemory(agent.id)
                      .then((next) => {
                        setSummary(next);
                        void runtime.refreshAgentInspectorData(agent.id);
                      })
                      .catch((err) =>
                        runtime.setError(err instanceof Error ? err.message : String(err)),
                      )
                  }
                >
                  {t('tabs.memories.miDream')}
                </button>
              ) : undefined
            }
          />
          {summary && (
            <div style={{ fontSize: '12px', color: 'var(--sand-text-secondary)' }}>
              {t('tabs.memories.miGenerated', {
                date: new Date(summary.generated_at_ms).toLocaleString(),
              })}{' '}
              · {t('tabs.memories.miApproved', { count: String(summary.approved_fact_count) })} ·{' '}
              {t('tabs.memories.miPending', { count: String(summary.pending_review_count) })}
            </div>
          )}
        </CardItems>
      )}

      {canReview && pendingReviews.length > 0 && (
        <CardItems title={t('details.pendingReviews')}>
          {pendingReviews.map((item) => (
            <CardItem
              key={item.id}
              title={`${item.kind === 'memory' ? t('details.reviewMemory') : item.kind === 'soul' ? t('tabs.memories.miReviewSoul') : t('details.reviewSkill')} · ${item.key_or_name}`}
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
        {visibleMemories.length === 0 ? (
          <CardItem
            title={t('tabs.memories.emptyTitle')}
            description={t('tabs.memories.emptyDesc')}
          />
        ) : (
          visibleMemories.map((mem) => (
            <CardItem
              key={mem.id}
              title={
                <span>
                  {agent.kind === 'personal' && (
                    <input
                      type="checkbox"
                      checked={selectedFacts.has(mem.id)}
                      aria-label={t('tabs.memories.miSelect')}
                      onChange={(e) => {
                        setSelectedFacts((prev) => {
                          const next = new Set(prev);
                          if (e.target.checked) next.add(mem.id);
                          else next.delete(mem.id);
                          return next;
                        });
                      }}
                    />
                  )}{' '}
                  {mem.key}{' '}
                  <span style={{ fontSize: '11px', color: 'var(--sand-text-tertiary)' }}>
                    ({mem.scope} · {mem.tier})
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
                    onClick={() => void runtime.deleteMemory(mem.id).then(refreshMemories)}
                  />
                </div>
              }
            />
          ))
        )}
      </CardItems>

      <div className="sand-row-2">
        <CardField label={t('tabs.memories.miFilter')}>
          <select
            value={layerFilter}
            onChange={(e) =>
              setLayerFilter(e.target.value as 'all' | 'profile' | 'journal' | 'user')
            }
          >
            <option value="all">{t('tabs.memories.miFilterAll')}</option>
            <option value="profile">{t('tabs.memories.miFilterProfile')}</option>
            <option value="journal">{t('tabs.memories.miFilterJournal')}</option>
            <option value="user">{t('tabs.memories.miFilterUser')}</option>
          </select>
        </CardField>
      </div>

      {agent.kind === 'personal' && selectedFacts.size > 0 && teamBots.length > 0 && (
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
          <button
            type="button"
            className="sand-btn"
            data-variant="primary"
            data-size="sm"
            onClick={() =>
              void runtime
                .promoteMemoriesBatch(
                  [...selectedFacts],
                  promoteTargetId || teamBots[0].id,
                )
                .then((result) => {
                  setBatchNotice(
                    t('tabs.memories.miBatchResult', {
                      created: String(result.created_count),
                      duplicate: String(result.already_shared_count),
                      private: String(result.kept_private_count),
                    }),
                  );
                  setSelectedFacts(new Set());
                  void refreshSummary();
                  void runtime.refreshAgentInspectorData(agent.id);
                })
                .catch((err) =>
                  runtime.setError(err instanceof Error ? err.message : String(err)),
                )
            }
          >
            {t('tabs.memories.miPromoteBatch')} ({selectedFacts.size})
          </button>
        </div>
      )}
      {batchNotice && <div className="sand-standing-lock-badge">{batchNotice}</div>}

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
              <option value="user">{t('tabs.memories.scopeUser')}</option>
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
          <CardField label={t('tabs.memories.tier')}>
            <select value={tier} onChange={(e) => setTier(e.target.value as MemoryTier)}>
              <option value="profile">{t('tabs.memories.tierProfile')}</option>
              <option value="log">{t('tabs.memories.tierLog')}</option>
              <option value="journal">{t('tabs.memories.tierJournal')}</option>
            </select>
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
