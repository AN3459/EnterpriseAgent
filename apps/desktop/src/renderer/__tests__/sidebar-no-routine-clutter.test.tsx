import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';

test('sidebar no longer renders the legacy background routine log section', () => {
  const source = fs.readFileSync(
    new URL('../views/sidebar-pane.tsx', import.meta.url),
    'utf8',
  );
  assert.equal(source.includes('routineSessions'), false);
  assert.equal(source.includes('routineLogs'), false);
  assert.equal(source.includes('Background Routine Runs'), false);
  assert.ok(source.includes("!s.session_id.startsWith('rtw_')"));
});
