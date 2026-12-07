import { posix } from 'node:path';
import { inflateRawSync } from 'node:zlib';
import type {
  BulkImportRowFailure,
  BulkImportUserRow,
  EmployeeSheetError,
  ParsedEmployeeSheet,
  SystemRole,
} from '../shared/ea-types.js';

export const MAX_EMPLOYEE_SHEET_BYTES = 10 * 1024 * 1024;
const MAX_XLSX_PART_BYTES = 16 * 1024 * 1024;
const MAX_EMPLOYEE_ROWS = 2_000;
const MAX_COLUMNS = 16_384;

export class EmployeeSheetParseError extends Error {
  constructor(readonly code: EmployeeSheetError) {
    super(code);
  }
}

type RawRow = { number: number; cells: string[] };
type Column = Exclude<keyof BulkImportUserRow, 'row_number'>;

const aliases: Record<Column, string[]> = {
  employee_id: [
    '工号',
    '员工工号',
    '员工编号',
    'employee_id',
    'employeeid',
    'emp_id',
    'staff_id',
    '社員番号',
  ],
  display_name: ['姓名', '员工姓名', '名称', 'display_name', 'name', 'full_name', '氏名'],
  email: ['邮箱', '企业邮箱', '电子邮箱', 'email', 'work_email', 'mail', 'メールアドレス'],
  department: ['部门', '所属部门', 'department', 'dept', '部署'],
  role_title: ['职位', '岗位', '职务', '头衔', 'role_title', 'title', 'job_title', '役職'],
  location: ['办公地点', '地点', '城市', '职场', 'location', 'office', '勤務地'],
  manager_name: ['直属上级', '上级', '主管', '汇报对象', 'manager', 'manager_name', '上司'],
  system_role: ['系统角色', '角色', '权限角色', 'system_role', 'role', 'システムロール', '権限'],
  password: ['初始密码', '密码', '登录密码', 'password', 'initial_password', '初期パスワード'],
  id: ['账号id', 'principal_id', 'id', 'アカウントID'],
};

function normalizeHeader(value: string): string {
  return value
    .normalize('NFKC')
    .toLowerCase()
    .replace(/\([^)]*\)/g, '')
    .replace(/[\s_\-]/g, '');
}

const columnsByName = new Map(
  (Object.entries(aliases) as [Column, string[]][]).flatMap(([column, names]) =>
    names.map((name) => [normalizeHeader(name), column] as const),
  ),
);

const roles = new Map<string, SystemRole>([
  ...['system_admin', '系统管理员', '管理员', 'システム管理者'].map(
    (name) => [normalizeHeader(name), 'system_admin'] as const,
  ),
  ...['team_bot_admin', '虚拟员工管理员', '数字员工管理员', 'bot管理员', 'チームBot管理者'].map(
    (name) => [normalizeHeader(name), 'team_bot_admin'] as const,
  ),
  ...['member', '普通成员', '员工', '一般メンバー', '社員'].map(
    (name) => [normalizeHeader(name), 'member'] as const,
  ),
]);

function malformed(): never {
  throw new EmployeeSheetParseError('malformed_sheet');
}

function decodeDelimited(bytes: Uint8Array): string {
  try {
    if (bytes[0] === 0xff && bytes[1] === 0xfe)
      return new TextDecoder('utf-16le', { fatal: true }).decode(bytes);
    if (bytes[0] === 0xfe && bytes[1] === 0xff)
      return new TextDecoder('utf-16be', { fatal: true }).decode(bytes);
    if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
      return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    }
    try {
      return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      return new TextDecoder('gb18030', { fatal: true }).decode(bytes);
    }
  } catch {
    return malformed();
  }
}

function detectDelimiter(text: string): string {
  const counts = new Map([
    ['\t', 0],
    [',', 0],
    [';', 0],
  ]);
  let quoted = false;
  for (const char of text.trimStart()) {
    if (char === '"') quoted = !quoted;
    if (quoted) continue;
    if (char === '\n' || char === '\r') break;
    if (counts.has(char)) counts.set(char, counts.get(char)! + 1);
  }
  return [...counts].sort((a, b) => b[1] - a[1])[0][0];
}

function readDelimited(bytes: Uint8Array): RawRow[] {
  const text = decodeDelimited(bytes);
  const delimiter = detectDelimiter(text);
  if (text.includes('\0')) malformed();
  const rows: RawRow[] = [];
  let cells: string[] = [];
  let field = '';
  let quoted = false;
  let afterQuote = false;
  let line = 1;
  let rowNumber = 1;

  const finishField = () => {
    if (cells.length >= MAX_COLUMNS) malformed();
    cells.push(field);
    field = '';
    afterQuote = false;
  };
  const finishRow = () => {
    finishField();
    if (cells.some((cell) => cell.trim())) {
      rows.push({ number: rowNumber, cells });
      if (rows.length > MAX_EMPLOYEE_ROWS + 1) throw new EmployeeSheetParseError('too_many_rows');
    }
    cells = [];
    rowNumber = line;
  };

  for (let index = 0; index < text.length; index++) {
    const char = text[index];
    if (quoted) {
      if (char === '"' && text[index + 1] === '"') {
        field += '"';
        index++;
      } else if (char === '"') {
        quoted = false;
        afterQuote = true;
      } else {
        field += char;
        if (char === '\n' || (char === '\r' && text[index + 1] !== '\n')) line++;
      }
    } else if (char === delimiter) {
      finishField();
    } else if (char === '\r' || char === '\n') {
      if (char === '\r' && text[index + 1] === '\n') index++;
      line++;
      finishRow();
    } else if (char === '"' && field.length === 0 && !afterQuote) {
      quoted = true;
    } else {
      if (afterQuote || char === '"') malformed();
      field += char;
    }
  }
  if (quoted) malformed();
  finishRow();
  return rows;
}

function zipReader(bytes: Uint8Array) {
  const zip = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let end = zip.length - 22;
  const lowest = Math.max(0, end - 65_535);
  while (
    end >= lowest &&
    (zip.readUInt32LE(end) !== 0x06054b50 || end + 22 + zip.readUInt16LE(end + 20) !== zip.length)
  )
    end--;
  if (end < lowest || zip.readUInt16LE(end + 4) !== 0 || zip.readUInt16LE(end + 6) !== 0)
    malformed();
  const count = zip.readUInt16LE(end + 10);
  let cursor = zip.readUInt32LE(end + 16);
  const centralStart = cursor;
  const centralEnd = cursor + zip.readUInt32LE(end + 12);
  if (count > 4_096 || centralEnd > end || zip.readUInt16LE(end + 8) !== count) malformed();

  const entries = new Map<
    string,
    { offset: number; method: number; compressed: number; size: number; flags: number }
  >();
  for (let i = 0; i < count; i++) {
    if (cursor + 46 > centralEnd || zip.readUInt32LE(cursor) !== 0x02014b50) malformed();
    const nameEnd = cursor + 46 + zip.readUInt16LE(cursor + 28);
    const next = nameEnd + zip.readUInt16LE(cursor + 30) + zip.readUInt16LE(cursor + 32);
    if (next > centralEnd || zip.readUInt16LE(cursor + 34) !== 0) malformed();
    const name = zip.toString('utf8', cursor + 46, nameEnd);
    if (entries.has(name)) malformed();
    entries.set(name, {
      flags: zip.readUInt16LE(cursor + 8),
      method: zip.readUInt16LE(cursor + 10),
      compressed: zip.readUInt32LE(cursor + 20),
      size: zip.readUInt32LE(cursor + 24),
      offset: zip.readUInt32LE(cursor + 42),
    });
    cursor = next;
  }
  return {
    read(name: string): string | undefined {
      const entry = entries.get(name);
      if (!entry) return undefined;
      const { offset, method, compressed, size, flags } = entry;
      if (size > MAX_XLSX_PART_BYTES) throw new EmployeeSheetParseError('file_too_large');
      if (flags & 1 || offset + 30 > centralStart || zip.readUInt32LE(offset) !== 0x04034b50)
        malformed();
      const start = offset + 30 + zip.readUInt16LE(offset + 26) + zip.readUInt16LE(offset + 28);
      if (start + compressed > centralStart || (method !== 0 && method !== 8)) malformed();
      const input = zip.subarray(start, start + compressed);
      try {
        const buffer =
          method === 0 ? input : inflateRawSync(input, { maxOutputLength: Math.max(1, size) });
        if (buffer.length !== size) malformed();
        return new TextDecoder('utf-8', { fatal: true }).decode(buffer);
      } catch {
        return malformed();
      }
    },
  };
}

function xmlEntities(text: string): string {
  const named: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
  return text.replace(/&(amp|lt|gt|quot|apos|#x[\da-fA-F]+|#\d+);/g, (_match, entity: string) => {
    if (!entity.startsWith('#')) return named[entity];
    const radix = entity.startsWith('#x') ? 16 : 10;
    const value = Number.parseInt(entity.slice(radix === 16 ? 2 : 1), radix);
    if (value <= 0 || value > 0x10ffff || (value >= 0xd800 && value <= 0xdfff)) malformed();
    return String.fromCodePoint(value);
  });
}

function attributes(tag: string): Record<string, string> {
  return Object.fromEntries(
    [...tag.matchAll(/([\w:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)].map((match) => [
      match[1],
      xmlEntities(match[2] ?? match[3]),
    ]),
  );
}

function textNodes(xml: string): string {
  return [...xml.matchAll(/<(?:[\w]+:)?t\b[^>]*>([\s\S]*?)<\/(?:[\w]+:)?t>/g)]
    .map((match) => xmlEntities(match[1]))
    .join('');
}

function numericCell(value: string): string {
  const split = /^([+-]?)(\d+)(?:\.(\d+))?(?:e([+-]?\d+))?$/i.exec(value);
  if (!split) return value;
  const [, sign, whole, fraction = '', exponent = '0'] = split;
  const offset = Number(exponent);
  if (!Number.isInteger(offset) || Math.abs(offset) > 128) return value;
  const shift = whole.length + offset;
  const digits = whole + fraction;
  if (!fraction && !offset) return value;
  const expanded =
    shift <= 0
      ? `0.${'0'.repeat(-shift)}${digits}`
      : shift >= digits.length
        ? digits + '0'.repeat(shift - digits.length)
        : `${digits.slice(0, shift)}.${digits.slice(shift)}`;
  return (
    sign + (expanded.includes('.') ? expanded.replace(/0+$/, '').replace(/\.$/, '') : expanded)
  );
}

function columnIndex(address: string): number {
  const match = /^([A-Z]+)\d+$/i.exec(address);
  if (!match) return malformed();
  let index = 0;
  for (const char of match[1].toUpperCase()) {
    index = index * 26 + char.charCodeAt(0) - 64;
    if (index > MAX_COLUMNS) malformed();
  }
  return index - 1;
}

function readXlsx(bytes: Uint8Array): RawRow[] {
  const zip = zipReader(bytes);
  const workbook = zip.read('xl/workbook.xml') ?? '';
  const relationships = zip.read('xl/_rels/workbook.xml.rels') ?? '';
  const first = workbook.match(/<(?:[\w]+:)?sheet\b[^>]*>/);
  const relationshipId = first ? attributes(first[0])['r:id'] : undefined;
  const target = [...relationships.matchAll(/<(?:[\w]+:)?Relationship\b[^>]*>/g)]
    .map((match) => attributes(match[0]))
    .find(
      (relation) => relation.Id === relationshipId && relation.TargetMode !== 'External',
    )?.Target;
  const path =
    target && posix.normalize(target.startsWith('/') ? target.slice(1) : posix.join('xl', target));
  const sheet = zip.read(path?.startsWith('xl/') ? path : 'xl/worksheets/sheet1.xml');
  if (!sheet) malformed();
  const sharedXml = zip.read('xl/sharedStrings.xml') ?? '';
  const shared = [...sharedXml.matchAll(/<(?:[\w]+:)?si\b[^>]*>([\s\S]*?)<\/(?:[\w]+:)?si>/g)].map(
    (match) =>
      textNodes(match[1].replace(/<(?:[\w]+:)?rPh\b[^>]*>[\s\S]*?<\/(?:[\w]+:)?rPh>/g, '')),
  );
  const rows: RawRow[] = [];
  let previous = 0;

  for (const [, rowAttrs, data] of sheet.matchAll(
    /<(?:[\w]+:)?row\b([^>]*?)(?:\/>|>([\s\S]*?)<\/(?:[\w]+:)?row>)/g,
  )) {
    const number = Number(attributes(rowAttrs).r ?? previous + 1);
    if (!Number.isSafeInteger(number) || number <= 0) malformed();
    previous = number;
    if (!data) continue;
    const cells: string[] = [];
    let nextColumn = 0;
    for (const [, cellAttrs, body] of data.matchAll(
      /<(?:[\w]+:)?c\b([^>]*?)(?:\/>|>([\s\S]*?)<\/(?:[\w]+:)?c>)/g,
    )) {
      const { t, r } = attributes(cellAttrs);
      const column = r ? columnIndex(r) : nextColumn;
      if (column >= MAX_COLUMNS) malformed();
      nextColumn = column + 1;
      const value = xmlEntities(
        body?.match(/<(?:[\w]+:)?v\b[^>]*>([\s\S]*?)<\/(?:[\w]+:)?v>/)?.[1] ?? '',
      );
      if (t === 's' && !/^\d+$/.test(value)) {
        if (value) malformed();
        continue;
      }
      if (t === 's' && shared[Number(value)] === undefined) malformed();
      cells[column] =
        t === 's'
          ? shared[Number(value)]
          : t === 'inlineStr'
            ? textNodes(body ?? '')
            : t === 'str'
              ? value
              : numericCell(value);
    }
    if (cells.some((cell) => cell.trim())) {
      rows.push({ number, cells });
      if (rows.length > MAX_EMPLOYEE_ROWS + 1) throw new EmployeeSheetParseError('too_many_rows');
    }
  }
  return rows;
}

export function parseEmployeeSpreadsheet(filename: string, bytes: Uint8Array): ParsedEmployeeSheet {
  if (bytes.length > MAX_EMPLOYEE_SHEET_BYTES) throw new EmployeeSheetParseError('file_too_large');
  const extension = posix.extname(filename).toLowerCase();
  if (
    extension === '.xls' ||
    (bytes[0] === 0xd0 && bytes[1] === 0xcf && bytes[2] === 0x11 && bytes[3] === 0xe0)
  ) {
    throw new EmployeeSheetParseError('legacy_xls');
  }
  if (!['.xlsx', '.csv', '.tsv'].includes(extension))
    throw new EmployeeSheetParseError('unsupported_file');
  const [header, ...records] = extension === '.xlsx' ? readXlsx(bytes) : readDelimited(bytes);
  if (!header) throw new EmployeeSheetParseError('missing_headers');
  const mapping = new Map<Column, number>();
  header.cells.forEach((cell, index) => {
    const field = columnsByName.get(normalizeHeader(cell));
    if (field) {
      if (mapping.has(field)) throw new EmployeeSheetParseError('duplicate_headers');
      mapping.set(field, index);
    }
  });
  if (!mapping.has('employee_id') || !mapping.has('display_name'))
    throw new EmployeeSheetParseError('missing_headers');
  if (records.length === 0) throw new EmployeeSheetParseError('no_rows');

  const failures: BulkImportRowFailure[] = [];
  const seenEmployees = new Set<string>();
  const seenEmails = new Set<string>();
  const rows = records.map(({ number, cells }): BulkImportUserRow => {
    const get = (field: Column) => (cells[mapping.get(field) ?? -1] ?? '').trim();
    const employee_id = get('employee_id');
    const display_name = get('display_name');
    const email = get('email');
    const password = get('password');
    const roleText = get('system_role');
    const system_role = roles.get(normalizeHeader(roleText));
    const employeeKey = employee_id.toLowerCase();
    const emailKey = email.toLowerCase();
    const issue = !employee_id
      ? 'missing_employee_id'
      : !display_name
        ? 'missing_display_name'
        : seenEmployees.has(employeeKey)
          ? 'duplicate_employee_id'
          : email && seenEmails.has(emailKey)
            ? 'duplicate_email'
            : email && !/^[^\s@]+@[^\s@]+$/.test(email)
              ? 'invalid_email'
              : roleText && !system_role
                ? 'invalid_role'
                : password && ([...password].length < 6 || [...password].length > 128)
                  ? 'invalid_password'
                  : null;
    if (issue) failures.push({ row_number: number, employee_id, reason: issue });
    if (employee_id) seenEmployees.add(employeeKey);
    if (email) seenEmails.add(emailKey);
    return {
      row_number: number,
      employee_id,
      display_name,
      email,
      id: get('id') || undefined,
      department: get('department'),
      role_title: get('role_title'),
      location: get('location'),
      manager_name: get('manager_name'),
      system_role,
      ...(password && !issue ? { password } : {}),
    };
  });
  return { filename, rows, failures };
}
