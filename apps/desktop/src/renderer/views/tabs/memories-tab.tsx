import React, { useState } from 'react';
import type { AgentProfile, MemoryScope } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox title="Active Memory Entries">
        {state.memories.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            No active memories recorded for this context.
          </div>
        ) : (
          state.memories.map((mem) => (
            <div key={mem.id} className="card-row-item">
              <div
                style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
                  <span className="badge badge-blue">{mem.scope}</span>
                  <strong>{mem.key}</strong>
                </div>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void runtime.deleteMemory(mem.id)}
                >
                  ×
                </button>
              </div>
              <div style={{ fontSize: '12px', color: 'var(--text-dim)', marginTop: '6px' }}>
                {mem.content}
              </div>
              {agent.kind === 'personal' && teamBots.length > 0 && mem.scope !== 'global' && (
                <div
                  style={{ display: 'flex', gap: '6px', marginTop: '8px', alignItems: 'center' }}
                >
                  <select
                    className="input"
                    style={{ fontSize: '11px', padding: '4px 6px' }}
                    value={promoteTargetId || teamBots[0].id}
                    onChange={(e) => setPromoteTargetId(e.target.value)}
                  >
                    {teamBots.map((tb) => (
                      <option key={tb.id} value={tb.id}>
                        Promote to @{tb.handle}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="btn-outline-sm"
                    onClick={() =>
                      void runtime.promoteMemoryToTeam(mem.id, promoteTargetId || teamBots[0].id)
                    }
                  >
                    Promote
                  </button>
                </div>
              )}
            </div>
          ))
        )}
      </CardBox>

      <CardBox title="Add Memory">
        <form
          onSubmit={(e) => void handleSaveMemory(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
        >
          <div className="row-2">
            <FieldRow label="Scope">
              <select
                className="input"
                value={scope}
                onChange={(e) => setScope(e.target.value as MemoryScope)}
              >
                <option value="agent">Agent</option>
                <option value="workspace">Workspace</option>
                <option value="global">Global</option>
              </select>
            </FieldRow>
            <FieldRow label="Key">
              <input
                className="input"
                placeholder="e.g. repo-conventions"
                value={memKey}
                onChange={(e) => setMemKey(e.target.value)}
              />
            </FieldRow>
          </div>
          <FieldRow label="Memory Fact">
            <textarea
              className="input"
              rows={3}
              placeholder="Concise fact injected into future system prompts…"
              value={content}
              onChange={(e) => setContent(e.target.value)}
            />
          </FieldRow>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="btn-primary-sm">
              Save Memory
            </button>
          </div>
        </form>
      </CardBox>
    </div>
  );
};
