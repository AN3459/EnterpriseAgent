import test from 'node:test';
import assert from 'node:assert/strict';
import {
  BCAP_RAY_ORIGIN,
  evalBCapSDF,
  evalVisorSurfacePoint,
  smin,
  traceBCapSurfacePoint,
} from '../src/renderer/boro-3d/boroGeometryMath.js';
import { computeExplodedOffsets } from '../src/renderer/boro-3d/sceneConfig.js';
import {
  buildPromptWithReplyQuote,
  composerShouldExpand,
  shouldCapturePrintableKeyForComposer,
} from '../src/renderer/chat-composer-input/index.js';
import {
  findMatchingTranscriptIds,
  resolveAssistantActivityLabel,
} from '../src/renderer/transcript-row-actions/index.js';

test('boroGeometryMath SDF cap rays converge cleanly and visor points stay symmetric', () => {
  assert.ok(smin(0.1, 0.12, 0.18) < 0.1);
  const dCenter = evalBCapSDF(BCAP_RAY_ORIGIN.x, BCAP_RAY_ORIGIN.y, BCAP_RAY_ORIGIN.z);
  assert.ok(dCenter < -0.14);

  const hit = traceBCapSurfacePoint(0, 1, 0);
  assert.ok(Math.abs(hit.residual) < 1e-3);

  const left = evalVisorSurfacePoint(1, Math.PI);
  const right = evalVisorSurfacePoint(1, 0);
  assert.ok(Math.abs(left.x + right.x) < 1e-6);

  const exploded = computeExplodedOffsets(1);
  assert.equal(exploded.leftEarX, -exploded.rightEarX);
});

test('resolveAssistantActivityLabel exposes calm transient labels only while running', () => {
  assert.equal(
    resolveAssistantActivityLabel(
      {
        id: 't1',
        kind: 'assistant-turn',
        turnId: 'turn_1',
        reasoning: '',
        text: '',
        tools: [],
        diffs: [],
        status: 'running',
      },
      'zh-CN',
    ),
    '正在思考…',
  );

  assert.equal(
    resolveAssistantActivityLabel(
      {
        id: 't2',
        kind: 'assistant-turn',
        turnId: 'turn_2',
        reasoning: '',
        text: '',
        tools: [
          {
            callId: 'c1',
            toolName: 'schedule_routine',
            argsSummary: '{"cron":"0 9 * * *"}',
            isMutating: false,
            output: '',
            stderr: '',
          },
        ],
        diffs: [],
        status: 'running',
      },
      'zh-CN',
    ),
    '正在安排定时任务…',
  );

  assert.equal(
    resolveAssistantActivityLabel({
      id: 't3',
      kind: 'assistant-turn',
      turnId: 'turn_3',
      reasoning: '',
      text: '已经帮你安排好了每天早上 9 点的提醒。',
      tools: [
        {
          callId: 'c1',
          toolName: 'schedule_routine',
          argsSummary: '{}',
          isMutating: false,
          output: 'ok',
          stderr: '',
        },
      ],
      diffs: [],
      status: 'completed',
    }),
    null,
  );
});

test('chat-composer-input and transcript search helpers behave like Grok Bot assistant UI', () => {
  assert.equal(
    composerShouldExpand(false, { textScrollHeightPx: 42, charCount: 20, hasNewline: false }),
    true,
  );
  assert.equal(
    shouldCapturePrintableKeyForComposer({
      key: 'h',
      metaKey: false,
      ctrlKey: false,
      altKey: false,
      defaultPrevented: false,
      activeTagName: 'BODY',
      modalOpen: false,
    }),
    true,
  );
  assert.equal(
    shouldCapturePrintableKeyForComposer({
      key: 'h',
      metaKey: false,
      ctrlKey: false,
      altKey: false,
      defaultPrevented: false,
      activeTagName: 'TEXTAREA',
      modalOpen: false,
    }),
    false,
  );

  const quoted = buildPromptWithReplyQuote(
    '收到，按这个来',
    {
      id: 'a1',
      author: 'boro',
      quote: '明天上午 9 点我会发给你工作简报',
    },
    'zh-CN',
  );
  assert.match(quoted, /^> 引用 Boro：/);
  assert.match(quoted, /收到，按这个来$/);

  const ids = findMatchingTranscriptIds(
    [
      { id: 'u1', kind: 'user', prompt: '你好 Boro', mode: 'execute' },
      {
        id: 'a1',
        kind: 'assistant-turn',
        turnId: '1',
        reasoning: '',
        text: '你好！需要我帮你整理日程吗？',
        tools: [],
        diffs: [],
        status: 'completed',
      },
    ],
    '日程',
  );
  assert.deepEqual(ids, ['a1']);
});
