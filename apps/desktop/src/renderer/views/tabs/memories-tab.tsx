import React, { useState } from 'react';
import type { AgentProfile, MemoryScope } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardField, CardItem, CardItems, IconButton } from '../../components/index.js';

export const MemoriesTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();

  const [scope, setScope] = useState<MemoryScope>('agent');
  const [memKey, setMemKey] = useState('');
  const [content, setContent] = useState('');
  const [promoteTargetId, setPromoteTargetId] = useState<string>(
    () => state.agents.find((a) => a.kind === 'team_bot' && a.id !== agent.id)?.id ?? '',
  );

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
      <CardItems title="Active Memory Entries">
        {state.memories.length === 0 ? (
          <CardItem
            title="No memories yet"
            description="Saved facts are injected into future runs."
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
                      Promote
                    </button>
                  )}
                  <IconButton
                    icon="trash"
                    label={`Delete ${mem.key}`}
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
        <CardField label="Promotion Target Team Bot">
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
          <CardField label="Scope">
            <select value={scope} onChange={(e) => setScope(e.target.value as MemoryScope)}>
              <option value="agent">Agent</option>
              <option value="workspace">Workspace</option>
              <option value="global">Global</option>
            </select>
          </CardField>
          <CardField label="Key">
            <input
              placeholder="repo-conventions"
              value={memKey}
              onChange={(e) => setMemKey(e.target.value)}
            />
          </CardField>
        </div>
        <CardField label="Memory Content" asTextarea>
          <textarea
            className="sand-field-textarea"
            rows={3}
            placeholder="Fact injected into future runs…"
            value={content}
            onChange={(e) => setContent(e.target.value)}
          />
        </CardField>
        <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
          <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
            Save Memory
          </button>
        </div>
      </form>
    </div>
  );
};
