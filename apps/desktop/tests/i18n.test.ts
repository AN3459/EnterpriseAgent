import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import {
  LOCALE_META,
  MESSAGES,
  SUPPORTED_LOCALES,
  collectMessageKeys,
  normalizeLocale,
  resolveLocaleFromLanguages,
  translate,
} from '../src/shared/i18n/index.js';
import type { Locale, MessageKey } from '../src/shared/i18n/index.js';
import { HostSettingsStore } from '../src/main/settings/index.js';

const ENGLISH_KEYS = collectMessageKeys(MESSAGES['en-US']).sort();

test('all shipped locales expose exactly the same message keys and non-empty copy', () => {
  assert.deepEqual([...SUPPORTED_LOCALES], ['zh-CN', 'ja-JP', 'en-US']);
  for (const locale of SUPPORTED_LOCALES) {
    const keys = collectMessageKeys(MESSAGES[locale]).sort();
    assert.deepEqual(keys, ENGLISH_KEYS, `${locale} catalogue diverges from en-US`);
    assert.ok(keys.length > 250, `${locale} catalogue unexpectedly small`);
    for (const key of keys) {
      const value = translate(locale, key as MessageKey);
      assert.equal(typeof value, 'string');
      assert.ok(value.trim().length > 0, `${locale}:${key} is empty`);
      assert.doesNotMatch(value, /\p{Extended_Pictographic}/u, `${locale}:${key} uses emoji`);
      assert.notEqual(value, key, `${locale}:${key} did not resolve`);
    }
    assert.equal(LOCALE_META[locale].code, locale);
    assert.ok(LOCALE_META[locale].nativeName.trim().length > 0);
  }
});

test('translation interpolates variables and selects CLDR plural forms per locale', () => {
  assert.equal(
    translate('en-US', 'chat.groupMembersLead', { count: 1, handle: 'boro' }),
    '1 member · Lead @boro',
  );
  assert.equal(
    translate('en-US', 'chat.groupMembersLead', { count: 3, handle: 'boro' }),
    '3 members · Lead @boro',
  );
  assert.equal(
    translate('zh-CN', 'chat.groupMembersLead', { count: 3, handle: 'boro' }),
    '3 位成员 · 主控 @boro',
  );
  assert.equal(
    translate('ja-JP', 'chat.groupMembersLead', { count: 3, handle: 'boro' }),
    '3 人のメンバー · リード @boro',
  );
  assert.equal(
    translate('en-US', 'attachments.maxCount', { count: 10 }),
    'You can attach at most 10 files per message',
  );
  assert.equal(
    translate('en-US', 'usage.tokens', { input: 1234, output: 567 }),
    '1,234 in / 567 out',
  );
  assert.equal(translate('de-DE' as Locale, 'settings.sections.language'), 'Language');
  assert.equal(
    translate('de-DE' as Locale, 'chat.groupMembersLead', { count: 2, handle: 'boro' }),
    '2 members · Lead @boro',
  );
});

test('locale resolution normalizes BCP 47 variants and falls back to English', () => {
  assert.equal(normalizeLocale('zh'), 'zh-CN');
  assert.equal(normalizeLocale('zh-Hant-TW'), 'zh-CN');
  assert.equal(normalizeLocale('ja_JP'), 'ja-JP');
  assert.equal(normalizeLocale('en-GB'), 'en-US');
  assert.equal(normalizeLocale('fr-FR'), null);
  assert.equal(normalizeLocale(''), null);

  assert.equal(resolveLocaleFromLanguages(['fr-FR', 'ja-JP', 'en-US']), 'ja-JP');
  assert.equal(resolveLocaleFromLanguages(['de-DE']), 'en-US');
  assert.equal(resolveLocaleFromLanguages(undefined, 'zh-CN'), 'zh-CN');
});

test('host settings detect the OS language and persist an explicit locale choice', async () => {
  const userDataDir = await fs.mkdtemp(path.join(os.tmpdir(), 'ea-i18n-settings-'));
  try {
    const first = await HostSettingsStore.load(userDataDir, 9800, {
      systemLanguages: ['ja-JP', 'en-US'],
    });
    assert.equal(first.get().locale, 'ja-JP');

    await first.update({ locale: 'zh-CN' });

    const second = await HostSettingsStore.load(userDataDir, 9800, {
      systemLanguages: ['ja-JP'],
    });
    assert.equal(second.get().locale, 'zh-CN');
  } finally {
    await fs.rm(userDataDir, { recursive: true, force: true });
  }
});

test('every translation preserves the placeholder contract of the English source', () => {
  const collectPlaceholders = (value: string): string[] => [
    ...new Set([...value.matchAll(/\{(\w+)\}/g)].map((match) => match[1])),
  ];

  const readLeaf = (catalog: unknown, key: string): string => {
    let current: unknown = catalog;
    for (const segment of key.split('.')) {
      current = (current as Record<string, unknown>)[segment];
    }
    if (typeof current === 'string') return current;
    const plural = current as { one: string; other: string };
    return `${plural.one} ${plural.other}`;
  };

  for (const key of ENGLISH_KEYS) {
    const expected = collectPlaceholders(readLeaf(MESSAGES['en-US'], key)).sort();
    for (const locale of SUPPORTED_LOCALES) {
      const actual = collectPlaceholders(readLeaf(MESSAGES[locale], key)).sort();
      assert.deepEqual(actual, expected, `${locale}:${key} placeholder mismatch`);
    }
  }
});
