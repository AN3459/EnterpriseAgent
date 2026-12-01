import test from 'node:test';
import assert from 'node:assert/strict';
import {
  GROK_AVATAR_COLORS,
  GROK_AVATAR_SHAPES,
  normalizeGrokColor,
  normalizeGrokShape,
  resolveAgentAvatarAppearance,
} from '../src/renderer/components/agent-avatar.js';
import { BOT_CONFIG_TABS } from '../src/renderer/bot-config-navigation/index.js';

test('Grok Bot mascot shape and palette normalization preserves legacy DB aliases and hashes defaults', () => {
  assert.ok(GROK_AVATAR_SHAPES.includes('blob'));
  assert.ok(GROK_AVATAR_COLORS.some((c) => c.id === 'blue' && c.value === '#1084FE'));
  assert.ok(GROK_AVATAR_COLORS.some((c) => c.id === 'violet' && c.value === '#9159FE'));

  assert.equal(normalizeGrokShape('sparkles', 'bot_1'), 'sparkle');
  assert.equal(normalizeGrokShape('orb', 'bot_1'), 'blob');
  assert.equal(normalizeGrokShape('diamond', 'bot_1'), 'gem');

  assert.deepEqual(normalizeGrokColor('purple', 'bot_1'), { id: 'violet', hex: '#9159FE' });
  assert.deepEqual(normalizeGrokColor('amber', 'bot_1'), { id: 'orange', hex: '#FF6700' });

  const a = resolveAgentAvatarAppearance({ id: 'bot_custom_alpha' });
  const b = resolveAgentAvatarAppearance({ id: 'bot_custom_alpha' });
  assert.deepEqual(a, b);
  assert.ok(GROK_AVATAR_SHAPES.includes(a.shape));
});

test('BOT_CONFIG_TABS includes expected configuration views', () => {
  assert.deepEqual(
    BOT_CONFIG_TABS.map((t) => t.id),
    ['overview', 'skills', 'memories', 'automations', 'secrets', 'access', 'checkpoints'],
  );
});
