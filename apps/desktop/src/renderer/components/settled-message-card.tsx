import React, { useState } from 'react';
import type { TurnUsage } from '../../shared/ea-types.js';
import type { FileDiffEntry, ToolCallEntry } from '../transcript-store/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';

export const ToolStreamCard: React.FC<{ tool: ToolCallEntry }> = ({ tool }) => {
  const [expanded, setExpanded] = useState(tool.isMutating || Boolean(tool.stderr));
  const combinedOutput = [tool.output, tool.stderr].filter(Boolean).join('\n');

  return (
    <div className="sand-tool-pill">
      <button
        type="button"
        className="sand-tool-trigger"
        onClick={() => setExpanded((prev) => !prev)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '8px', minWidth: 0 }}>
          <Icon name={tool.isMutating ? 'file-code' : 'terminal'} size="sm" />
          <span style={{ fontSize: '13px', fontWeight: 500, color: 'var(--sand-text-primary)' }}>
            {tool.toolName}
          </span>
          {tool.argsSummary && (
            <span
              style={{
                fontSize: '12px',
                color: 'var(--sand-text-tertiary)',
                fontFamily: 'var(--sand-font-mono)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {tool.argsSummary}
            </span>
          )}
        </span>
        <span style={{ color: 'var(--sand-icon-tertiary)' }}>
          <Icon name={expanded ? 'chevron-down' : 'chevron-right'} size="sm" />
        </span>
      </button>
      {expanded && combinedOutput && <pre className="sand-tool-body">{combinedOutput}</pre>}
    </div>
  );
};

export const FileDiffCard: React.FC<{ diff: FileDiffEntry }> = ({ diff }) => {
  const [expanded, setExpanded] = useState(true);

  return (
    <div className="sand-tool-pill">
      <button
        type="button"
        className="sand-tool-trigger"
        onClick={() => setExpanded((prev) => !prev)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '8px', minWidth: 0 }}>
          <Icon name="git-branch" size="sm" />
          <span
            style={{
              fontSize: '12px',
              fontFamily: 'var(--sand-font-mono)',
              color: 'var(--sand-text-primary)',
            }}
          >
            {diff.path}
          </span>
        </span>
        <span style={{ color: 'var(--sand-icon-tertiary)' }}>
          <Icon name={expanded ? 'chevron-down' : 'chevron-right'} size="sm" />
        </span>
      </button>
      {expanded && (
        <pre className="sand-tool-body" style={{ maxHeight: '280px' }}>
          {diff.unifiedDiff.split('\n').map((line, idx) => {
            const color = line.startsWith('+')
              ? 'var(--sand-success-bright)'
              : line.startsWith('-')
                ? 'var(--sand-danger-bright)'
                : line.startsWith('@@')
                  ? 'var(--sand-accent-bright)'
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
  const { t, formatNumber } = useI18n();
  if (status === 'running' || !usage) return null;

  return (
    <div className="sand-settled-card">
      <span className="sand-status-dot" data-tone={status === 'completed' ? 'success' : 'warn'} />
      <span>
        {status === 'completed' ? t('usage.completed') : t(`usage.${status}`)}
        {toolCount > 0 ? ` · ${t('usage.tools', { count: toolCount })}` : ''}
        {diffCount > 0 ? ` · ${t('usage.diffs', { count: diffCount })}` : ''}
      </span>
      <span style={{ color: usage.missing_usage_calls ? 'var(--sand-text-secondary)' : 'var(--sand-text-quaternary)' }}>
        {usage.missing_usage_calls ? t('usage.incomplete', {
          count: usage.missing_usage_calls,
          input: formatNumber(usage.prompt_tokens),
          output: formatNumber(usage.completion_tokens),
        }) : t('usage.tokens', {
          input: formatNumber(usage.prompt_tokens),
          output: formatNumber(usage.completion_tokens),
        })}
      </span>
    </div>
  );
};
