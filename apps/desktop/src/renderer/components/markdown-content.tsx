/**
 * Safe pure-React Markdown renderer formatted cleanly with Grok Bot `.sand-prose`
 * and `.sand-code-block` with a copy button (zero `dangerouslySetInnerHTML`).
 */
import React, { useState } from 'react';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';

const CodeBlock: React.FC<{ lang?: string; code: string }> = ({ lang, code }) => {
  const { t } = useI18n();
  const [copied, setCopied] = useState(false);

  const handleCopy = () => {
    void navigator.clipboard.writeText(code).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1400);
    });
  };

  return (
    <div className="sand-code-block">
      <div className="sand-code-head">
        <span>{lang || 'text'}</span>
        <button
          type="button"
          className="sand-icon-btn"
          data-size="sm"
          title={t('markdown.copyTitle')}
          onClick={handleCopy}
          style={{ width: 'auto', padding: '0 6px', gap: '4px', fontSize: '11px' }}
        >
          <Icon name={copied ? 'check' : 'copy'} size="xs" />
          <span>{copied ? t('markdown.copied') : t('markdown.copy')}</span>
        </button>
      </div>
      <pre>
        <code>{code}</code>
      </pre>
    </div>
  );
};

function renderInlineNodes(
  line: string,
  onOpenExternal: (url: string) => void,
  keyPrefix: string,
): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  const tokenRegex = /(`[^`]+`|\*\*[^*]+\*\*|\[[^\]]+\]\(https?:\/\/[^)]+\))/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let idx = 0;

  while ((match = tokenRegex.exec(line)) !== null) {
    if (match.index > lastIndex) {
      nodes.push(line.slice(lastIndex, match.index));
    }
    const token = match[0];
    const key = `${keyPrefix}-${idx++}`;
    if (token.startsWith('`') && token.endsWith('`')) {
      nodes.push(<code key={key}>{token.slice(1, -1)}</code>);
    } else if (token.startsWith('**') && token.endsWith('**')) {
      nodes.push(<strong key={key}>{token.slice(2, -2)}</strong>);
    } else if (token.startsWith('[')) {
      const linkMatch = /^\[([^\]]+)\]\((https?:\/\/[^)]+)\)$/.exec(token);
      if (linkMatch) {
        const [, label, href] = linkMatch;
        nodes.push(
          <a
            key={key}
            href={href}
            onClick={(e) => {
              e.preventDefault();
              onOpenExternal(href);
            }}
          >
            {label}
          </a>,
        );
      } else {
        nodes.push(token);
      }
    }
    lastIndex = tokenRegex.lastIndex;
  }

  if (lastIndex < line.length) {
    nodes.push(line.slice(lastIndex));
  }
  return nodes;
}

export const MarkdownContent: React.FC<{ content: string }> = ({ content }) => {
  const runtime = useAppRuntime();
  const handleExternal = (url: string) => {
    void runtime.mainRpc.openExternal({ url });
  };

  if (!content) return null;

  const blocks: React.ReactNode[] = [];
  const lines = content.split('\n');
  let i = 0;
  let keyCounter = 0;

  while (i < lines.length) {
    const line = lines[i];

    if (line.startsWith('```')) {
      const lang = line.slice(3).trim();
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !lines[i].startsWith('```')) {
        codeLines.push(lines[i]);
        i += 1;
      }
      i += 1;
      blocks.push(<CodeBlock key={`b-${keyCounter++}`} lang={lang} code={codeLines.join('\n')} />);
      continue;
    }

    if (line.trim() === '') {
      i += 1;
      continue;
    }

    const heading = /^(#{1,3})\s+(.*)$/.exec(line);
    if (heading) {
      const level = heading[1].length;
      const text = heading[2];
      const key = `b-${keyCounter++}`;
      const rendered = renderInlineNodes(text, handleExternal, key);
      if (level === 1) blocks.push(<h1 key={key}>{rendered}</h1>);
      else if (level === 2) blocks.push(<h2 key={key}>{rendered}</h2>);
      else blocks.push(<h3 key={key}>{rendered}</h3>);
      i += 1;
      continue;
    }

    if (/^\s*[-*]\s+/.test(line)) {
      const items: React.ReactNode[] = [];
      const listKey = `b-${keyCounter++}`;
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i])) {
        const text = lines[i].replace(/^\s*[-*]\s+/, '');
        const itemKey = `${listKey}-${items.length}`;
        items.push(<li key={itemKey}>{renderInlineNodes(text, handleExternal, itemKey)}</li>);
        i += 1;
      }
      blocks.push(<ul key={listKey}>{items}</ul>);
      continue;
    }

    if (/^\s*\d+\.\s+/.test(line)) {
      const items: React.ReactNode[] = [];
      const listKey = `b-${keyCounter++}`;
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        const text = lines[i].replace(/^\s*\d+\.\s+/, '');
        const itemKey = `${listKey}-${items.length}`;
        items.push(<li key={itemKey}>{renderInlineNodes(text, handleExternal, itemKey)}</li>);
        i += 1;
      }
      blocks.push(<ol key={listKey}>{items}</ol>);
      continue;
    }

    const paraLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() !== '' &&
      !lines[i].startsWith('```') &&
      !/^(#{1,3})\s+/.test(lines[i]) &&
      !/^\s*([-*]|\d+\.)\s+/.test(lines[i])
    ) {
      paraLines.push(lines[i]);
      i += 1;
    }
    const pKey = `b-${keyCounter++}`;
    blocks.push(<p key={pKey}>{renderInlineNodes(paraLines.join(' '), handleExternal, pKey)}</p>);
  }

  return <div className="sand-prose">{blocks}</div>;
};
