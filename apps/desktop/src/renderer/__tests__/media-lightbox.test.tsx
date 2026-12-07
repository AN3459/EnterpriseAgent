// @vitest-environment happy-dom
import React, { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AttachmentPreviewPayload, AttachmentRef } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { MessageAttachmentGrid } from '../components/attachment-cards.js';
import { MediaLightboxModal } from '../components/attachment-viewers.js';
import { setActiveLocale } from '../i18n/index.js';

const first: AttachmentRef = {
  attachment_id: 'a1',
  session_id: 's1',
  filename: 'screenshot.png',
  mime_type: 'image/png',
  byte_size: 100,
  storage_path: 'screenshot.png',
  kind: 'image',
  created_at_ms: 1,
};
const second: AttachmentRef = { ...first, attachment_id: 'a2', filename: 'second.png' };
const images = [first, second];
const loadPreview = async (_session: string, id: string): Promise<AttachmentPreviewPayload> => ({
  attachment: id === first.attachment_id ? first : second,
  kind: 'image',
  data_url: 'data:image/png;base64,AA==',
  truncated: false,
});

let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const closed = vi.fn();
const download = vi.fn();

function ImageMessage() {
  const [active, setActive] = useState<AttachmentRef>();
  return (
    <>
      <MessageAttachmentGrid
        sessionId="s1"
        attachments={images}
        loadPreview={loadPreview}
        onOpenAttachment={setActive}
        onDownloadAttachment={download}
      />
      {active && (
        <MediaLightboxModal
          sessionId="s1"
          images={images}
          activeId={active.attachment_id}
          loadPreview={loadPreview}
          onDownload={download}
          onClose={() => {
            closed();
            setActive(undefined);
          }}
        />
      )}
    </>
  );
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  setActiveLocale('zh-CN');
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.clearAllMocks();
});

async function openPreview() {
  await act(async () => root.render(<ImageMessage />));
  const thumbnail = host.querySelector<HTMLButtonElement>('.sand-attachment__image-button')!;
  await act(async () => thumbnail.click());
  return host.querySelector<HTMLDialogElement>('dialog.sand-media-viewer[open]')!;
}

it.each(['.sand-media-viewer__stage', '.sand-media-viewer__image'])(
  'closes the preview when the user clicks %s',
  async (selector) => {
    const dialog = await openPreview();
    await act(async () => dialog.querySelector<HTMLElement>(selector)!.click());
    expect(closed).toHaveBeenCalledOnce();
    expect(host.querySelector('dialog')).toBeNull();
  },
);

it.each(['zh-CN', 'en-US', 'ja-JP'] as const)(
  'closes via the labeled button in %s',
  async (locale) => {
    setActiveLocale(locale);
    const dialog = await openPreview();
    const label = translate(locale, 'attachments.closePreview');
    const closeButton = dialog.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
    await act(async () =>
      closeButton.querySelector('svg')!.dispatchEvent(new MouseEvent('click', { bubbles: true })),
    );
    expect(closed).toHaveBeenCalledOnce();
    expect(host.querySelector('dialog')).toBeNull();
  },
);

it('handles the native Escape cancel event', async () => {
  const dialog = await openPreview();
  const cancel = new Event('cancel', { cancelable: true });
  await act(async () => dialog.dispatchEvent(cancel));
  expect(cancel.defaultPrevented).toBe(true);
  expect(closed).toHaveBeenCalledOnce();
  expect(host.querySelector('dialog')).toBeNull();
});

it('keeps the preview open when navigating or downloading', async () => {
  const dialog = await openPreview();
  const next = translate('zh-CN', 'attachments.next');
  await act(async () =>
    dialog.querySelector<HTMLButtonElement>(`button[aria-label="${next}"]`)!.click(),
  );
  expect(dialog.getAttribute('aria-label')).toBe(second.filename);
  expect(dialog.querySelector('img')?.alt).toBe(second.filename);
  const downloadImage = translate('zh-CN', 'attachments.downloadImage');
  await act(async () =>
    dialog.querySelector<HTMLButtonElement>(`button[aria-label="${downloadImage}"]`)!.click(),
  );
  expect(download).toHaveBeenCalledWith(second);

  await act(async () =>
    dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true })),
  );
  expect(dialog.getAttribute('aria-label')).toBe(first.filename);
  expect(closed).not.toHaveBeenCalled();
});
