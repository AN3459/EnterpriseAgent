import test from 'node:test';
import assert from 'node:assert/strict';
import type { AttachmentRef, Event } from '../src/shared/ea-types.js';
import {
  MAX_FILE_ATTACHMENT_BYTES,
  MAX_IMAGE_ATTACHMENT_BYTES,
  MAX_STAGED_ATTACHMENTS_PER_TURN,
  admitPickedAttachments,
  buildDefaultGroupName,
  classifyAttachmentKind,
  formatAttachmentBytes,
} from '../src/renderer/chat-composer-draft-flow/attachments.js';
import {
  createEmptyTranscriptState,
  getConversationPreview,
  reduceSessionEvent,
} from '../src/renderer/transcript-store/index.js';

test('attachment classification, byte formatting, admission limits & group naming', () => {
  assert.equal(classifyAttachmentKind('screenshot.png'), 'image');
  assert.equal(classifyAttachmentKind('photo.jpeg', 'application/octet-stream'), 'image');
  assert.equal(classifyAttachmentKind('spec.pdf'), 'pdf');
  assert.equal(classifyAttachmentKind('notes.md'), 'text');
  assert.equal(classifyAttachmentKind('archive.zip'), 'file');

  assert.equal(formatAttachmentBytes(512), '512 B');
  assert.equal(formatAttachmentBytes(4096), '4.0 KB');
  assert.equal(formatAttachmentBytes(2 * 1024 * 1024), '2.0 MB');

  assert.equal(
    buildDefaultGroupName(['Boro', 'SecOps', 'Release'], 'zh-CN'),
    'Boro、SecOps、Release',
  );
  assert.equal(
    buildDefaultGroupName(['Boro', 'SecOps', 'Release', 'Perf'], 'zh-CN'),
    'Boro、SecOps 等 2 位（共 4 位）',
  );
  assert.equal(
    buildDefaultGroupName(['Boro', 'SecOps', 'Release', 'Perf'], 'en-US'),
    'Boro, SecOps and 2 more (4 total)',
  );

  // Oversized image & oversized file rejected gracefully while valid files admitted & deduped
  const { next, notice } = admitPickedAttachments(
    [],
    [
      {
        filename: 'huge.png',
        mimeType: 'image/png',
        byteSize: MAX_IMAGE_ATTACHMENT_BYTES + 1,
        kind: 'image',
        bytesBase64: 'AA==',
      },
      {
        filename: 'huge.bin',
        mimeType: 'application/octet-stream',
        byteSize: MAX_FILE_ATTACHMENT_BYTES + 1,
        kind: 'file',
        bytesBase64: 'AA==',
      },
      {
        filename: 'report.md',
        mimeType: 'text/markdown',
        byteSize: 120,
        kind: 'text',
        sourcePath: '/tmp/report.md',
        bytesBase64: 'SGVsbG8=',
      },
      {
        filename: 'report.md',
        mimeType: 'text/markdown',
        byteSize: 120,
        kind: 'text',
        sourcePath: '/tmp/report.md',
        bytesBase64: 'SGVsbG8=',
      },
    ],
    'zh-CN',
  );

  assert.equal(next.length, 1);
  assert.equal(next[0].filename, 'report.md');
  assert.ok(notice?.includes('超过'));

  // Max-10 cap enforcement
  const tenIncoming = Array.from({ length: 12 }, (_, idx) => ({
    filename: `f${idx}.txt`,
    mimeType: 'text/plain',
    byteSize: 10,
    kind: 'text' as const,
    bytesBase64: 'YQ==',
  }));
  const batch = admitPickedAttachments([], tenIncoming, 'zh-CN');
  assert.equal(batch.next.length, MAX_STAGED_ATTACHMENTS_PER_TURN);
  assert.ok(batch.notice?.includes(`${MAX_STAGED_ATTACHMENTS_PER_TURN}`));
});

test('transcript store preserves turn attachments, timestamps and conversation preview', () => {
  const att: AttachmentRef = {
    attachment_id: 'att_01',
    session_id: 'ses_1',
    filename: 'architecture.png',
    mime_type: 'image/png',
    byte_size: 2048,
    storage_path: '/tmp/architecture.png',
    workspace_rel_path: '.ea_attachments/att_01_architecture.png',
    kind: 'image',
    created_at_ms: 1700000000000,
  };

  let state = createEmptyTranscriptState('ses_1');
  const startEv: Event = {
    seq: 1,
    timestamp_ms: 1700000000100,
    session_id: 'ses_1',
    turn_id: 't1',
    msg: {
      type: 'turn_started',
      turn_id: 't1',
      user_prompt: '',
      mode: 'execute',
      attachments: [att],
    },
  };
  state = reduceSessionEvent(state, startEv);
  const firstUser = state.items[0];
  assert.equal(firstUser?.kind, 'user');
  if (firstUser?.kind === 'user') {
    assert.equal(firstUser.attachments?.length, 1);
    assert.equal(firstUser.attachments?.[0].filename, 'architecture.png');
    assert.equal(firstUser.timestampMs, 1700000000100);
  }

  // When assistant has no text yet, falls back cleanly or reports replying; preview shows attachment when only user turn exists
  const p0 = getConversationPreview(
    {
      ...state,
      items: [state.items[0]],
    },
    'zh-CN',
  );
  assert.equal(p0.preview, '[文件] architecture.png');
  assert.equal(p0.timestampMs, 1700000000100);

  state = reduceSessionEvent(state, {
    seq: 2,
    timestamp_ms: 1700000000500,
    session_id: 'ses_1',
    turn_id: 't1',
    msg: { type: 'text_delta', delta: 'Looks great! Clean architecture.' },
  });
  const p1 = getConversationPreview(state, 'zh-CN');
  assert.equal(p1.preview, 'Looks great! Clean architecture.');
});
