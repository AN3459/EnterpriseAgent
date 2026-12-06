import type { AgentProfile } from '../shared/ea-types.js';

/**
 * Mirrors the server's resolve_import_target ordering: primary Boro/personal Bot, then the
 * explicitly selected Bot, then the most recently active writable Bot.
 */
export function resolveMemoryImportTarget(
  agents: readonly AgentProfile[],
  selectedAgentId?: string | null,
): AgentProfile | null {
  const visible = agents.filter((a) => a.kind !== 'group');
  const boro = visible.find(
    (a) => a.kind === 'personal' && (a.handle === 'boro' || a.handle.startsWith('boro')),
  );
  if (boro) return boro;
  if (selectedAgentId) {
    const selected = visible.find((a) => a.id === selectedAgentId);
    if (selected) return selected;
  }
  return [...visible].sort((a, b) => b.updated_at_ms - a.updated_at_ms)[0] ?? null;
}
