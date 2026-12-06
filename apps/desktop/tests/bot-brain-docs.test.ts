import assert from 'node:assert/strict';
import test from 'node:test';
import {
  brainGovernanceHint,
  brainMemorySubtitle,
  brainSectionMeta,
  docFilename,
} from '../src/renderer/components/bot-brain-docs.js';
import { translate } from '../src/shared/i18n/index.js';

test('brain docs cards expose SOUL.md and MEMORY.md filenames', () => {
  assert.equal(docFilename('soul'), 'SOUL.md');
  assert.equal(docFilename('memory'), 'MEMORY.md');
});

test('brain docs section titles and memory subtitles are localized for group, Team Bot and personal contexts', () => {
  const zh = (key: string) => translate('zh-CN', key as never);
  const en = (key: string) => translate('en-US', key as never);
  assert.deepEqual(brainSectionMeta('group', zh), {
    title: '群聊 Boro 核心档案',
    subtitle: '随群聊自动演进',
  });
  assert.deepEqual(brainSectionMeta('team_bot', en), {
    title: 'Core Docs',
    subtitle: 'Administrator-governed standards',
  });
  assert.equal(brainMemorySubtitle('group', zh), '群聊演进记忆');
  assert.equal(
    brainGovernanceHint('group', true, zh),
    '全员可见 · 仅系统管理员与群管理员可编辑',
  );
  assert.equal(brainGovernanceHint('team_bot', false, zh), '只读');
  assert.equal(brainMemorySubtitle('team_bot', zh), '受控长期记忆');
  assert.equal(brainMemorySubtitle('personal', zh), '私人长期记忆');
});

test('brain docs localization covers editing, read-only locking and save feedback in all locales', () => {
  for (const locale of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    for (const key of [
      'brainDocs.brainEditable',
      'brainDocs.brainReadonly',
      'brainDocs.brainPreview',
      'brainDocs.brainEdit',
      'brainDocs.brainSourceReadonly',
      'brainDocs.brainSave',
      'brainDocs.brainReadonlyHint',
      'brainDocs.brainEntriesVersion',
    ] as const) {
      assert.notEqual(translate(locale, key), key);
    }
  }
  assert.equal(translate('zh-CN', 'brainDocs.brainReadonlyHint').includes('普通成员'), true);
});
