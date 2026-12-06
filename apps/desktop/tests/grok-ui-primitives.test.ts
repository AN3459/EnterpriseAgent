import test from 'node:test';
import assert from 'node:assert/strict';
import {
  CAMERA_PRESETS,
  MOOD_OPTIONS,
  STAGE_PRESETS,
  getCameraPreset,
  getStagePreset,
  resolveBoroMoodFromActivity,
} from '../src/renderer/boro-3d/sceneConfig.js';
import { BOT_CONFIG_TABS } from '../src/renderer/bot-config-navigation/index.js';

test('Boro 3D scene config defines all 8 expressions, 5 camera angles, and dark/light stages', () => {
  assert.equal(MOOD_OPTIONS.length, 8);
  const moodIds = new Set(MOOD_OPTIONS.map((m) => m.id));
  for (const expected of [
    'smile',
    'happy',
    'love',
    'wink',
    'think',
    'listen',
    'surprised',
    'sleep',
  ] as const) {
    assert.ok(moodIds.has(expected), `missing Boro mood ${expected}`);
  }

  for (const preset of CAMERA_PRESETS) {
    assert.equal(getCameraPreset(preset.id).id, preset.id);
  }
  for (const stage of STAGE_PRESETS) {
    assert.equal(getStagePreset(stage.id).id, stage.id);
  }
  assert.equal(getStagePreset('grokbot-dark').isDark, true);
  assert.equal(getStagePreset('studio-light').isDark, false);

  assert.equal(resolveBoroMoodFromActivity({ turnActive: true, hasStreamingText: false }), 'think');
  assert.equal(resolveBoroMoodFromActivity({ turnActive: true, hasStreamingText: true }), 'listen');
  assert.equal(
    resolveBoroMoodFromActivity({
      turnActive: false,
      hasStreamingText: false,
      justCompleted: true,
    }),
    'happy',
  );
  assert.equal(
    resolveBoroMoodFromActivity({
      turnActive: false,
      hasStreamingText: false,
      overrideMood: 'love',
    }),
    'love',
  );
});

test('BOT_CONFIG_TABS preserves shared configuration keys', () => {
  assert.deepEqual(
    BOT_CONFIG_TABS.map((t) => t.id),
    ['overview', 'skills', 'memories', 'automations', 'connectors', 'secrets', 'access', 'checkpoints'],
  );
});
