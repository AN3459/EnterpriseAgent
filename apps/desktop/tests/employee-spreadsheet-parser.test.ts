import assert from 'node:assert/strict';
import { test } from 'node:test';
import { crc32, deflateRawSync } from 'node:zlib';
import {
  EmployeeSheetParseError,
  parseEmployeeSpreadsheet,
} from '../src/main/employee-spreadsheet-parser.js';

function zip(files: Record<string, string>): Buffer {
  const local: Buffer[] = [];
  const central: Buffer[] = [];
  let offset = 0;
  let index = 0;
  for (const [path, contents] of Object.entries(files)) {
    const name = Buffer.from(path);
    const raw = Buffer.from(contents);
    const method = index++ % 2 === 0 ? 0 : 8;
    const packed = method === 8 ? deflateRawSync(raw) : raw;
    const crc = crc32(raw);
    const entry = Buffer.alloc(30);
    const record = Buffer.alloc(46);
    entry.writeUInt32LE(0x04034b50, 0);
    entry.writeUInt16LE(20, 4);
    entry.writeUInt16LE(method, 8);
    entry.writeUInt32LE(crc, 14);
    entry.writeUInt32LE(packed.length, 18);
    entry.writeUInt32LE(raw.length, 22);
    entry.writeUInt16LE(name.length, 26);
    record.writeUInt32LE(0x02014b50, 0);
    record.writeUInt16LE(20, 4);
    record.writeUInt16LE(20, 6);
    record.writeUInt16LE(method, 10);
    record.writeUInt32LE(crc, 16);
    record.writeUInt32LE(packed.length, 20);
    record.writeUInt32LE(raw.length, 24);
    record.writeUInt16LE(name.length, 28);
    record.writeUInt32LE(offset, 42);
    local.push(entry, name, packed);
    central.push(record, name);
    offset += entry.length + name.length + packed.length;
  }
  const directory = Buffer.concat(central);
  const trailer = Buffer.alloc(22);
  trailer.writeUInt32LE(0x06054b50, 0);
  trailer.writeUInt16LE(index, 8);
  trailer.writeUInt16LE(index, 10);
  trailer.writeUInt32LE(directory.length, 12);
  trailer.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, directory, trailer]);
}

test('XLSX follows the first sheet relationship and maps explicitly addressed sparse cells', () => {
  const bytes = zip({
    'xl/workbook.xml':
      '<workbook><sheets><sheet name="Directory" r:id="rId7"/><sheet r:id="rId1"/></sheets></workbook>',
    'xl/_rels/workbook.xml.rels':
      '<Relationships><Relationship Id="rId7" Target="worksheets/sheet3.xml"/><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>',
    'xl/sharedStrings.xml':
      '<sst><si><t>工号</t></si><si><t>姓名</t></si><si><r><t>欧</t></r><r><t>&#38451;&amp;佳</t></r></si></sst>',
    'xl/worksheets/sheet1.xml':
      '<worksheet><sheetData><row r="1"><c r="A1"><v>0</v></c></row></sheetData></worksheet>',
    'xl/worksheets/sheet3.xml': `<worksheet><sheetData>
      <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c>
      <c r="C1" t="inlineStr"><is><t>邮箱</t></is></c><c r="D1" t="inlineStr"><is><t>部门</t></is></c>
      <c r="E1" t="inlineStr"><is><t>岗位</t></is></c><c r="AA1" t="str"><v>勤務地</v></c></row>
      <row r="2"><c r="A2"><v>1.001E+03</v></c><c r="B2" t="s"><v>2</v></c>
      <c r="E2" t="inlineStr"><is><r><t>平台</t></r><r><t>工程师</t></r></is></c>
      <c r="AA2" t="str"><v>Tokyo</v></c></row>
      <row r="3"><c r="C3"/></row>
      <row r="4"><c r="A4" t="inlineStr"><is><t>007</t></is></c><c r="B4" t="inlineStr"><is><t>田中</t></is></c></row>
    </sheetData></worksheet>`,
  });
  const result = parseEmployeeSpreadsheet('Directory.XLSX', bytes);
  assert.deepEqual(result.failures, []);
  assert.equal(result.rows[0].employee_id, '1001');
  assert.equal(result.rows[0].display_name, '欧阳&佳');
  assert.equal(result.rows[0].email, '');
  assert.equal(result.rows[0].department, '');
  assert.equal(result.rows[0].role_title, '平台工程师');
  assert.equal(result.rows[0].location, 'Tokyo');
  assert.equal(result.rows[1].employee_id, '007');
  assert.equal(result.rows[1].row_number, 4);
});

test('CSV supports Windows Chinese encoding, BOM, quoted commas, newlines, and escaped quotes', () => {
  const gb18030 = Buffer.from(
    'b9a4bac52cd0d5c3fb2cb2bfc3c52ccfb5cdb3bdc7c9ab0d0a3030312cd5c5ceb02c22d1d0b7a22cc6bdcca8222cc6d5cda8b3c9d4b10d0a3030322cc0eebbaa2ccad0b3a12cd0e9c4e2d4b1b9a4b9dcc0edd4b10d0a',
    'hex',
  );
  const legacy = parseEmployeeSpreadsheet('directory.csv', gb18030);
  assert.deepEqual(legacy.failures, []);
  assert.deepEqual(
    legacy.rows.map((r) => [r.employee_id, r.display_name, r.department, r.system_role]),
    [
      ['001', '张伟', '研发,平台', 'member'],
      ['002', '李华', '市场', 'team_bot_admin'],
    ],
  );
  const bom = Buffer.from(
    '\uFEFF\r\n员工工号（必填）,员工姓名,部门,邮箱\r\n003,王琳,"研发,\n""平台""",test@example.test\n004,,销售,other@example.test',
    'utf8',
  );
  const sheet = parseEmployeeSpreadsheet('utf8.csv', bom);
  assert.equal(sheet.rows[0].row_number, 3);
  assert.equal(sheet.rows[0].department, '研发,\n"平台"');
  assert.equal(sheet.rows[1].row_number, 5);
  assert.deepEqual(sheet.failures, [
    { row_number: 5, employee_id: '004', reason: 'missing_display_name' },
  ]);
});

test('UTF-16 TSV, semicolon records, and duplicate emails retain original row numbers', () => {
  const sheet = parseEmployeeSpreadsheet(
    'employees.tsv',
    Buffer.from(
      '\uFEFF社員番号\t氏名\tメールアドレス\r\n080\t田中\tfirst@example.test\r\n081\t青木\tFIRST@example.test',
      'utf16le',
    ),
  );
  assert.deepEqual(
    sheet.rows.map((row) => row.display_name),
    ['田中', '青木'],
  );
  assert.deepEqual(sheet.failures, [
    { row_number: 3, employee_id: '081', reason: 'duplicate_email' },
  ]);
  assert.equal(
    parseEmployeeSpreadsheet(
      'employees.csv',
      Buffer.from('employee_id;name;department\n9;Jean;"R&D; Support"'),
    ).rows[0].department,
    'R&D; Support',
  );
});

test('reports binary XLS and malformed input without echoing cell contents', () => {
  assert.throws(
    () => parseEmployeeSpreadsheet('legacy.xls', Buffer.from('d0cf11e0', 'hex')),
    (error) => error instanceof EmployeeSheetParseError && error.code === 'legacy_xls',
  );
  assert.throws(
    () => parseEmployeeSpreadsheet('invalid.xlsx', Buffer.from('not a zip')),
    (error) => error instanceof EmployeeSheetParseError && error.code === 'malformed_sheet',
  );
  assert.throws(
    () =>
      parseEmployeeSpreadsheet('invalid.csv', Buffer.from('employee_id,name\n1,"private-value')),
    (error) => error instanceof EmployeeSheetParseError && error.message === 'malformed_sheet',
  );
});
