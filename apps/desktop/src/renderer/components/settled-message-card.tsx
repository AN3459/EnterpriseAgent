import React, { useState } from 'react';
import type { TurnUsage } from '../../shared/ea-types.js';
import type { FileDiffEntry, ToolCallEntry } from '../transcript-store/index.js';

export const ToolStreamCard: React.FC<{ tool: ToolCallEntry }> = ({ tool }) => {
  const [expanded, setExpanded] = useState(tool.isMutating || Boolean(tool.stderr));
  const combinedOutput = [tool.output, tool.stderr].filter(Boolean).join('\n');

  return (
    <div className="tool-card">
      <div
        className="tool-head"
        onClick={() => setExpanded((prev) => !prev)}
        style={{ cursor: 'pointer' }}
        role="button"
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            setExpanded((prev) => !prev);
          }
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0 }}>
          <span className={tool.isMutating ? 'badge badge-amber' : 'badge badge-neutral'}>
            {tool.isMutating ? 'write' : 'read'}
          </span>
          <span className="tool-name">{tool.toolName}</span>
          {tool.argsSummary && (
            <span
              style={{
                fontSize: '12px',
                color: 'var(--text-dim)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {tool.argsSummary}
            </span>
          )}
        </div>
        <span style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
          {expanded ? 'Hide' : 'Output'}
        </span>
      </div>
      {expanded && combinedOutput && <pre className="tool-body">{combinedOutput}</pre>}
    </div>
  );
};

export const FileDiffCard: React.FC<{ diff: FileDiffEntry }> = ({ diff }) => {
  const [expanded, setExpanded] = useState(true);

  return (
    <div className="diff-card">
      <div
        className="diff-head"
        onClick={() => setExpanded((prev) => !prev)}
        style={{ cursor: 'pointer' }}
        role="button"
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            setExpanded((prev) => !prev);
          }
        }}
      >
        <span>Diff · {diff.path}</span>
        <span style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
          {expanded ? 'Collapse' : 'Expand'}
        </span>
      </div>
      {expanded && (
        <pre className="diff-body">
          {diff.unifiedDiff.split('\n').map((line, idx) => {
            const color = line.startsWith('+')
              ? 'var(--success)'
              : line.startsWith('-')
                ? 'var(--danger)'
                : line.startsWith('@@')
                  ? 'var(--accent)'
                  : undefined;
            return (
              <div key={idx} style={color ? { color } : undefined}>
                {line || ' '}
              </div>
            );
          })}
        </pre>
      )}
    </div>
  );
};

export const SettledMessageCard: React.FC<{
  status: 'running' | 'completed' | 'interrupted' | 'failed';
  usage?: TurnUsage;
  toolCount: number;
  diffCount: number;
}> = ({ status, usage, toolCount, diffCount }) => {
  if (status === 'running' || !usage) return null;

  return (
    <div className="settled-card">
      <span>
        {status === 'completed' ? 'Turn settled' : `Turn ${status}`} · {toolCount} tool call
        {toolCount === 1 ? '' : 's'}
        {diffCount > 0 ? ` · ${diffCount} file diff${diffCount === 1 ? '' : 's'}` : ''}
      </span>
      <span>
        {usage.prompt_tokens.toLocaleString()} in / {usage.completion_tokens.toLocaleString()} out ·
        ctx {usage.estimated_context_pct.toFixed(0)}%
      </span>
    </div>
  );
};
