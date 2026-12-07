/**
 * Safe pure-React Markdown renderer formatted cleanly with Grok Bot `.sand-prose`
 * and `.sand-code-block` with a copy button (zero `dangerouslySetInnerHTML`).
 */
import React, { useMemo, useState } from 'react';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';
import { parseGfmBlocks, parseGfmInlines } from './gfm-parser.js';
import type { GfmBlock, GfmInline } from './gfm-parser.js';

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
        <span>{lang || t('markdown.plainText')}</span>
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

function renderInlines(inlines: GfmInline[], openExternal: (url: string) => void): React.ReactNode {
  return inlines.map((node, key) => {
    switch (node.kind) {
      case 'text':
        return node.text;
      case 'break':
        return <br key={key} />;
      case 'code':
        return <code key={key}>{node.text}</code>;
      case 'strong':
      case 'em':
      case 'del':
        return <node.kind key={key}>{renderInlines(node.children, openExternal)}</node.kind>;
      case 'link':
        return (
          <a
            key={key}
            href={node.href}
            onClick={(event) => {
              event.preventDefault();
              openExternal(node.href);
            }}
          >
            {renderInlines(node.children, openExternal)}
          </a>
        );
    }
  });
}

export const MarkdownContent: React.FC<{ content: string }> = ({ content }) => {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const blocks = useMemo(() => parseGfmBlocks(content), [content]);
  const inlines = (text: string) =>
    renderInlines(parseGfmInlines(text), (url) => {
      void runtime.mainRpc.openExternal({ url });
    });

  const renderBlocks = (items: GfmBlock[]): React.ReactNode =>
    items.map((block, key) => {
      switch (block.kind) {
        case 'paragraph':
          return <p key={key}>{inlines(block.text)}</p>;
        case 'heading': {
          const Heading = `h${block.level}` as const;
          return <Heading key={key}>{inlines(block.text)}</Heading>;
        }
        case 'hr':
          return <hr key={key} />;
        case 'code':
          return <CodeBlock key={key} lang={block.lang} code={block.text} />;
        case 'blockquote':
          return <blockquote key={key}>{renderBlocks(block.blocks)}</blockquote>;
        case 'list': {
          const List = block.ordered ? 'ol' : 'ul';
          return (
            <List key={key} start={block.ordered ? block.start : undefined}>
              {block.items.map((item, index) => (
                <li
                  key={index}
                  className={item.checked === undefined ? undefined : 'sand-task-list-item'}
                >
                  {item.checked !== undefined && (
                    <input
                      className="sand-task-checkbox"
                      type="checkbox"
                      checked={item.checked}
                      disabled
                      aria-label={t(
                        item.checked ? 'markdown.taskCompleted' : 'markdown.taskIncomplete',
                      )}
                    />
                  )}
                  {renderBlocks(item.blocks)}
                </li>
              ))}
            </List>
          );
        }
        case 'table':
          return (
            <div
              className="sand-table-wrap"
              key={key}
              tabIndex={0}
              role="region"
              aria-label={t('markdown.table')}
            >
              <table className="sand-table">
                <thead>
                  <tr>
                    {block.headers.map((cell, index) => (
                      <th
                        key={index}
                        scope="col"
                        style={{ textAlign: block.alignments[index] ?? undefined }}
                      >
                        {inlines(cell)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {block.rows.map((row, index) => (
                    <tr key={index}>
                      {row.map((cell, column) => (
                        <td
                          key={column}
                          style={{ textAlign: block.alignments[column] ?? undefined }}
                        >
                          {inlines(cell)}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          );
      }
    });

  return blocks.length ? <div className="sand-prose">{renderBlocks(blocks)}</div> : null;
};
