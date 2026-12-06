import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { fallbackMacOsNotification } from '../src/main/mac-notification-fallback.js';

test('macOS osascript fallback passes notification text through safe argv, never script interpolation', async () => {
  let captured: { file: string; args: string[]; timeout: number } | null = null;
  const ok = await fallbackMacOsNotification(
    '提醒 Title',
    '正文 with "quotes" and $(rm -rf /)',
    true,
    (file, args, options, callback) => {
      captured = { file, args, timeout: options.timeout };
      callback(null);
    },
  );
  assert.equal(ok, true);
  const c = captured as { file: string; args: string[]; timeout: number } | null;
  assert.ok(c);
  assert.equal(c.file, '/usr/bin/osascript');
  assert.equal(c.args[0], '-e');
  assert.ok(c.args[1].includes('display notification'));
  assert.equal(c.args[2], '提醒 Title');
  assert.ok(c.args[3].includes('$(rm -rf /)'));
  assert.equal(c.args[4], '1');
  assert.equal(c.timeout, 4000);
  // User-controlled values are argv entries, not concatenated into AppleScript source.
  assert.equal(c.args[1].includes('$(rm -rf /)'), false);
});

test('macOS fallback reports failure when osascript rejects', async () => {
  const ok = await fallbackMacOsNotification('t', 'b', false, (_f, _a, _o, callback) => {
    callback(new Error('denied'));
  });
  assert.equal(ok, false);
});

test('tray notification controller implements macOS 350ms fallback and Windows balloon fallback', () => {
  const source = fs.readFileSync(
    new URL('../src/main/tray-and-notifications.ts', import.meta.url),
    'utf8',
  );
  assert.ok(source.includes('await new Promise((resolve) => setTimeout(resolve, 350))'));
  assert.ok(source.includes('fallbackMacOsNotification'));
  assert.ok(source.includes('displayBalloon'));
  assert.ok(source.includes('shownByElectron'));
  assert.ok(source.includes("deliveredVia: 'win_balloon'"));
});
