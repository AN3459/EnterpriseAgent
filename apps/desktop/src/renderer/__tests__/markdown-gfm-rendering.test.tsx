// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { parseGfmBlocks, parseGfmInlines, splitTableCells } from '../components/gfm-parser.js';
import { MarkdownContent } from '../components/markdown-content.js';

const openExternal = vi.fn(async () => {});
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, { grokDesktop: { mainRpc: { openExternal } } });
  runtime = new AppRuntime();
  runtime.boot = async () => {};
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  openExternal.mockClear();
});

async function render(content: string) {
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <MarkdownContent content={content} />
      </AppRuntimeProvider>,
    );
  });
}

it('renders column alignment and escaped and code pipes inside three cells', async () => {
  await render(
    [
      '| **Field** | Example | Notes |',
      '| :--- | :---: | ---: |',
      '| A \\| B | `string | number` | ``a` | b`` |',
    ].join('\n'),
  );
  const table = host.querySelector('.sand-table-wrap > table.sand-table')!;
  expect(
    [...table.querySelectorAll('thead th')].map((th) => (th as HTMLElement).style.textAlign),
  ).toEqual(['left', 'center', 'right']);
  expect([...table.querySelectorAll('tbody td')].map((td) => td.textContent)).toEqual([
    'A | B',
    'string | number',
    'a` | b',
  ]);
  expect(table.querySelector('th strong')?.textContent).toBe('Field');
  expect(table.querySelector('td code')?.textContent).toBe('string | number');
  expect((table.querySelector('td:last-child') as HTMLElement).style.textAlign).toBe('right');
  expect(splitTableCells(' | a | b \\| c | `x | y` | ')).toEqual(['a', 'b | c', '`x | y`']);
});

it('updates the same streaming table when rows have missing and surplus cells', async () => {
  const header = 'A | B | C\n--- | --- | ---\n';
  await render(header + 'one | two');
  const table = host.querySelector('table');
  expect(table).not.toBeNull();
  expect([...table!.querySelectorAll('td')].map((cell) => cell.textContent)).toEqual([
    'one',
    'two',
    '',
  ]);
  await render(header + 'one | two | three\n| four | five | six | seven');
  expect(host.querySelector('table')).toBe(table);
  expect([...table!.querySelectorAll('td')].map((cell) => cell.textContent)).toEqual([
    'one',
    'two',
    'three',
    'four',
    'five',
    'six',
  ]);
  expect(parseGfmBlocks('| single |\n| --- |\n| value')).toMatchObject([
    { kind: 'table', rows: [['value']] },
  ]);
});

it('renders blockquotes, lower headings, task lists and nested formatting as React nodes', async () => {
  await render(
    [
      '#### Four',
      '##### Five',
      '###### Six',
      '---',
      '> **Bold with `code`**',
      '> > Nested',
      '> - [x] done',
      '>   - [ ] child',
      '',
      '3) ordered',
      '   + nested bullet',
      '',
      '***both*** and ~~*struck italic*~~ or **bold *with emphasis***',
      'snake_case_identifier',
    ].join('\n'),
  );
  expect([...host.querySelectorAll('h4,h5,h6')].map((node) => node.textContent)).toEqual([
    'Four',
    'Five',
    'Six',
  ]);
  expect(host.querySelector('hr')).not.toBeNull();
  expect(host.querySelector('blockquote strong code')?.textContent).toBe('code');
  expect(host.querySelector('blockquote blockquote')?.textContent).toBe('Nested');
  expect(
    [...host.querySelectorAll<HTMLInputElement>('blockquote ul input')].map((input) => [
      input.checked,
      input.disabled,
    ]),
  ).toEqual([
    [true, true],
    [false, true],
  ]);
  expect(host.querySelector('ol[start="3"] li ul li')?.textContent).toBe('nested bullet');
  expect(host.querySelector('strong em')?.textContent).toBe('both');
  expect(host.querySelector('del em')?.textContent).toBe('struck italic');
  expect(host.querySelector('p strong:last-of-type em')?.textContent).toBe('with emphasis');
  expect(host.querySelector('.sand-prose > p br')?.nextSibling?.textContent).toBe(
    'snake_case_identifier',
  );
});

it('retains fenced content, including a shorter internal fence and an unfinished tilde fence', async () => {
  await render('  ````md\n  ```ts\n  example\n  ```\n  ````\n\n~~~txt\nstill streaming');
  expect([...host.querySelectorAll('pre code')].map((node) => node.textContent)).toEqual([
    '```ts\nexample\n```',
    'still streaming',
  ]);
});

it('opens only HTTP(S) links with balanced parentheses and treats raw HTML as text', async () => {
  await render(
    [
      '[**See** `spec`](https://example.org/docs/A_(B))',
      'Also (https://example.org/wiki/(reference)).',
      '[unsafe](javascript:alert(1))',
      '<img src=x onerror=alert(1)>',
    ].join('\n'),
  );
  const links = [...host.querySelectorAll('a')];
  expect(links.map((link) => link.getAttribute('href'))).toEqual([
    'https://example.org/docs/A_(B)',
    'https://example.org/wiki/(reference)',
  ]);
  expect(links[0].querySelector('strong')?.textContent).toBe('See');
  await act(async () => links[0].click());
  expect(openExternal).toHaveBeenCalledWith({ url: 'https://example.org/docs/A_(B)' });
  expect(host.querySelector('img')).toBeNull();
  expect(host.textContent).toContain('<img src=x onerror=alert(1)>');
  expect(parseGfmInlines('snake_case_identifier')).toEqual([
    { kind: 'text', text: 'snake_case_identifier' },
  ]);
});

it('preserves nested delimiters in either order and accepts a task marker with no label yet', async () => {
  await render(
    [
      '***strong** and italic* and **https://example.org**',
      '[`array[index`](https://example.org/js)',
      '',
      '- [x]',
      '',
      '| Type |',
      '| --- |',
      '| `a\\|b` |',
    ].join('\n'),
  );
  expect(host.querySelector('em strong')?.textContent).toBe('strong');
  expect(host.querySelector('strong a')?.textContent).toBe('https://example.org');
  expect(host.querySelector('a code')?.textContent).toBe('array[index');
  expect(host.querySelector<HTMLInputElement>('li .sand-task-checkbox')?.checked).toBe(true);
  expect(host.querySelector('td code')?.textContent).toBe('a|b');
});
