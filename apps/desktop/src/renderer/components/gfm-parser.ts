export type GfmInline =
  | { kind: 'text' | 'code'; text: string }
  | { kind: 'break' }
  | { kind: 'strong' | 'em' | 'del'; children: GfmInline[] }
  | { kind: 'link'; href: string; children: GfmInline[] };

type Alignment = 'left' | 'center' | 'right' | null;
type ListItem = { checked?: boolean; blocks: GfmBlock[] };

export type GfmBlock =
  | { kind: 'paragraph'; text: string }
  | { kind: 'heading'; text: string; level: 1 | 2 | 3 | 4 | 5 | 6 }
  | { kind: 'code'; lang: string; text: string }
  | { kind: 'blockquote'; blocks: GfmBlock[] }
  | { kind: 'hr' }
  | { kind: 'list'; ordered: boolean; start: number; items: ListItem[] }
  | { kind: 'table'; headers: string[]; alignments: Alignment[]; rows: string[][] };

const MAX_NESTING = 32;
const FENCE = /^( {0,3})(`{3,}|~{3,})(.*)$/;
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*)|$)/;
const QUOTE = /^ {0,3}>[ \t]?(.*)$/;
const RULE = /^ {0,3}(?:(?:-[ \t]*){3,}|(?:\*[ \t]*){3,}|(?:_[ \t]*){3,})$/;
const LIST = /^( {0,3})([-*+]|\d{1,9}[.)])([ \t]+)(.*)$/;

function codeEnd(text: string, from: number, size: number): number {
  const runs = /`+/g;
  runs.lastIndex = from;
  for (let match = runs.exec(text); match; match = runs.exec(text)) {
    if (match[0].length === size) return match.index;
  }
  return -1;
}

function scanTableCells(line: string): { cells: string[]; separated: boolean } {
  const text = line.trim();
  const cells: string[] = [];
  let cell = '';
  let separated = false;
  let endsWithBoundary = false;
  for (let i = 0; i < text.length; i++) {
    const char = text[i];
    endsWithBoundary = false;
    if (char === '\\' && (text[i + 1] === '|' || text[i + 1] === '\\')) {
      cell += text[i + 1] === '|' ? '|' : '\\\\';
      i++;
    } else if (char === '`') {
      let end = i + 1;
      while (text[end] === '`') end++;
      const close = codeEnd(text, end, end - i);
      if (close >= 0) end = close + end - i;
      cell += text.slice(i, end).replace(/\\\|/g, '|');
      i = end - 1;
    } else if (char === '|') {
      separated = true;
      if (i !== 0) cells.push(cell.trim());
      cell = '';
      endsWithBoundary = true;
    } else {
      cell += char;
    }
  }
  if (!endsWithBoundary || cells.length === 0) cells.push(cell.trim());
  return { cells, separated };
}

export function splitTableCells(line: string): string[] {
  return scanTableCells(line).cells;
}

function tableAt(lines: readonly string[], offset: number) {
  const header = scanTableCells(lines[offset]);
  if (!header.separated || lines[offset + 1] === undefined) return null;
  const divider = scanTableCells(lines[offset + 1]);
  if (!divider.separated || header.cells.length !== divider.cells.length) return null;
  if (!divider.cells.every((cell) => /^:?-+:?$/.test(cell))) return null;
  const alignments = divider.cells.map((cell): Alignment => {
    if (cell.startsWith(':')) return cell.endsWith(':') ? 'center' : 'left';
    return cell.endsWith(':') ? 'right' : null;
  });
  return { headers: header.cells, alignments };
}

function fenceAt(line: string) {
  const match = FENCE.exec(line);
  return match && !(match[2].startsWith('`') && match[3].includes('`')) ? match : null;
}

function listAt(line: string) {
  const match = LIST.exec(line);
  if (!match || RULE.test(line)) return null;
  const [, spaces, marker, gap, text] = match;
  return {
    ordered: marker.length > 1,
    start: Number.parseInt(marker, 10),
    marker: marker.at(-1),
    indent: spaces.length,
    contentIndent: spaces.length + marker.length + Math.min(gap.length, 4),
    text,
  };
}

function startsBlock(lines: readonly string[], i: number): boolean {
  return Boolean(
    HEADING.test(lines[i]) ||
    QUOTE.test(lines[i]) ||
    RULE.test(lines[i]) ||
    fenceAt(lines[i]) ||
    listAt(lines[i]) ||
    tableAt(lines, i),
  );
}

function parseBlocks(lines: readonly string[], depth: number): GfmBlock[] {
  if (depth >= MAX_NESTING) return [{ kind: 'paragraph', text: lines.join('\n') }];
  const blocks: GfmBlock[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      i++;
      continue;
    }
    const fence = fenceAt(line);
    const heading = HEADING.exec(line);
    const table = tableAt(lines, i);
    const list = listAt(line);

    if (fence) {
      const [, indent, marker, info] = fence;
      const end = new RegExp('^ {0,3}' + marker[0] + '{' + marker.length + ',}[ \\t]*$');
      const body: string[] = [];
      i++;
      while (i < lines.length && !end.test(lines[i])) {
        const padding = /^ */.exec(lines[i])![0].length;
        body.push(lines[i++].slice(Math.min(indent.length, padding)));
      }
      if (i < lines.length) i++;
      blocks.push({ kind: 'code', lang: info.trim().split(/\s+/, 1)[0], text: body.join('\n') });
    } else if (heading) {
      const level = heading[1].length as 1 | 2 | 3 | 4 | 5 | 6;
      const text = (heading[2] ?? '').replace(/(?:^|[ \t]+)#+[ \t]*$/, '').trim();
      blocks.push({ kind: 'heading', level, text });
      i++;
    } else if (QUOTE.test(line)) {
      const quoted: string[] = [];
      while (i < lines.length) {
        const quote = QUOTE.exec(lines[i]);
        if (!quote) break;
        quoted.push(quote[1]);
        i++;
      }
      blocks.push({ kind: 'blockquote', blocks: parseBlocks(quoted, depth + 1) });
    } else if (table) {
      const rows: string[][] = [];
      i += 2;
      while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
        if (fenceAt(lines[i]) || HEADING.test(lines[i]) || QUOTE.test(lines[i]) || listAt(lines[i]))
          break;
        const row = splitTableCells(lines[i++]);
        rows.push(table.headers.map((_, index) => row[index] ?? ''));
      }
      blocks.push({ kind: 'table', ...table, rows });
    } else if (RULE.test(line)) {
      blocks.push({ kind: 'hr' });
      i++;
    } else if (list) {
      const items: ListItem[] = [];
      while (i < lines.length) {
        const item = listAt(lines[i]);
        if (!item || item.indent !== list.indent || item.marker !== list.marker) break;
        const task = /^\[([ xX])\](?:[ \t]+(.*)|$)/.exec(item.text);
        const body = [task ? (task[2] ?? '') : item.text];
        const nestedIndent = Math.min(item.contentIndent, item.indent + 4);
        i++;
        while (i < lines.length) {
          const padding = /^ */.exec(lines[i])![0].length;
          if (padding >= nestedIndent) {
            body.push(lines[i++].slice(nestedIndent));
          } else if (!lines[i].trim()) {
            const next = lines[i + 1];
            if (next === undefined || !next.trim() || /^ */.exec(next)![0].length < nestedIndent)
              break;
            body.push('');
            i++;
          } else {
            break;
          }
        }
        items.push({
          checked: task ? task[1] !== ' ' : undefined,
          blocks: parseBlocks(body, depth + 1),
        });
        if (!lines[i]?.trim() && listAt(lines[i + 1] ?? '')?.indent === list.indent) i++;
      }
      blocks.push({ kind: 'list', ordered: list.ordered, start: list.start, items });
    } else {
      const paragraph = [line.trim()];
      i++;
      while (i < lines.length && lines[i].trim() && !startsBlock(lines, i)) {
        paragraph.push(lines[i++].trim());
      }
      blocks.push({ kind: 'paragraph', text: paragraph.join('\n') });
    }
  }
  return blocks;
}

export function parseGfmBlocks(markdown: string): GfmBlock[] {
  return parseBlocks(markdown.replace(/\r\n?/g, '\n').split('\n'), 0);
}

type Frame = {
  marker: '*' | '_' | '~';
  size: number;
  runStart: number;
  children: GfmInline[];
};

const ESCAPABLE = /[!-/:-@\[-`{-~]/;

function matchingBracket(text: string, from: number, start: string, end: string): number {
  let balance = 1;
  for (let i = from; i < text.length; i++) {
    if (text[i] === '\\' && ESCAPABLE.test(text[i + 1] ?? '')) {
      i++;
    } else if (start === '[' && text[i] === '`') {
      let next = i + 1;
      while (text[next] === '`') next++;
      const close = codeEnd(text, next, next - i);
      i = close < 0 ? next - 1 : close + next - i - 1;
    } else if (text[i] === start) {
      if (++balance > MAX_NESTING) return -1;
    } else if (text[i] === end && --balance === 0) {
      return i;
    }
  }
  return -1;
}

function bareUrl(text: string): string {
  let url = text.match(/^https?:\/\/[^\s<>`"]+/i)?.[0] ?? '';
  url = url.replace(/[.,;:!?*_~]+$/, '');
  while (url.endsWith(')') && url.split(')').length > url.split('(').length) {
    url = url.slice(0, -1).replace(/[.,;:!?]+$/, '');
  }
  return url.replace(/[\]}]+$/, '');
}

function parseInlines(text: string, links: boolean): GfmInline[] {
  const nodes: GfmInline[] = [];
  const frames: Frame[] = [];
  let pending = '';
  const hasExplicitLink = links && text.includes('](');
  const destination = () => frames.at(-1)?.children ?? nodes;
  const flush = () => {
    if (pending) destination().push({ kind: 'text', text: pending });
    pending = '';
  };
  const flatten = () => {
    const frame = frames.pop()!;
    const parent = destination();
    parent.push({ kind: 'text', text: frame.marker.repeat(frame.size) });
    for (const child of frame.children) parent.push(child);
  };
  for (let i = 0; i < text.length;) {
    const char = text[i];
    if (char === '\\' && ESCAPABLE.test(text[i + 1] ?? '')) {
      pending += text[i + 1];
      i += 2;
      continue;
    }
    if (char === '\n') {
      flush();
      destination().push({ kind: 'break' });
      i++;
      continue;
    }
    if (char === '`') {
      let end = i + 1;
      while (text[end] === '`') end++;
      const close = codeEnd(text, end, end - i);
      if (close >= 0) {
        flush();
        let code = text.slice(end, close).replace(/\n/g, ' ');
        if (code.startsWith(' ') && code.endsWith(' ') && code.trim()) code = code.slice(1, -1);
        destination().push({ kind: 'code', text: code });
        i = close + end - i;
      } else {
        pending += text.slice(i, end);
        i = end;
      }
      continue;
    }
    if (hasExplicitLink && char === '[' && text[i - 1] !== '!') {
      const end = matchingBracket(text, i + 1, '[', ']');
      const close =
        end >= 0 && text[end + 1] === '(' ? matchingBracket(text, end + 2, '(', ')') : -1;
      if (close >= 0) {
        const href = text
          .slice(end + 2, close)
          .trim()
          .replace(/\\([()])/g, '$1');
        if (/^https?:\/\/[^\s<>"]+$/i.test(href)) {
          flush();
          destination().push({
            kind: 'link',
            href,
            children: parseInlines(text.slice(i + 1, end), false),
          });
          i = close + 1;
          continue;
        }
      }
    }
    if (links && /[hH]/.test(char) && !/[\p{L}\p{N}_]/u.test(text[i - 1] ?? '')) {
      const href = bareUrl(text.slice(i));
      if (href) {
        flush();
        destination().push({ kind: 'link', href, children: [{ kind: 'text', text: href }] });
        i += href.length;
        continue;
      }
    }
    if (char === '*' || char === '_' || char === '~') {
      let end = i + 1;
      while (text[end] === char) end++;
      let count = end - i;
      const before = text[i - 1] ?? ' ';
      const after = text[end] ?? ' ';
      const beforeSpace = /\s/.test(before);
      const afterSpace = /\s/.test(after);
      const beforePunctuation = /[\p{P}\p{S}]/u.test(before);
      const afterPunctuation = /[\p{P}\p{S}]/u.test(after);
      const left = !afterSpace && (!afterPunctuation || beforeSpace || beforePunctuation);
      const right = !beforeSpace && (!beforePunctuation || afterSpace || afterPunctuation);
      const canOpen = left && (char !== '_' || !right || beforePunctuation);
      const canClose = right && (char !== '_' || !left || afterPunctuation);

      // A triple opener can close its strong part before its emphasis part.
      const inner = frames.at(-1);
      const outer = frames.at(-2);
      if (
        canClose &&
        count === 2 &&
        inner?.marker === char &&
        inner.size === 1 &&
        outer?.size === 2 &&
        inner.runStart === outer.runStart
      ) {
        inner.size = 2;
        outer.size = 1;
      }
      while (canClose && count > 0) {
        const index = frames.findLastIndex((frame) => frame.marker === char && frame.size <= count);
        if (index < 0) break;
        flush();
        while (frames.length - 1 > index) flatten();
        const frame = frames.pop()!;
        const kind = char === '~' ? 'del' : frame.size === 2 ? 'strong' : 'em';
        destination().push({ kind, children: frame.children });
        count -= frame.size;
      }
      while (canOpen && count >= (char === '~' ? 2 : 1) && frames.length < MAX_NESTING) {
        flush();
        const size = Math.min(count, 2);
        frames.push({ marker: char, size, runStart: i, children: [] });
        count -= size;
      }
      pending += char.repeat(count);
      i = end;
      continue;
    }
    pending += char;
    i++;
  }
  flush();
  while (frames.length) flatten();
  return nodes;
}

export function parseGfmInlines(text: string): GfmInline[] {
  return parseInlines(text, true);
}
