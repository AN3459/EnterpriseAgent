/**
 * Full-screen Media Lightbox (`sand-media-viewer`) and File Stage Viewer (`sand-file-stage`)
 * modeled directly on `grok-bot-client-source/src/renderer/file-stage/` and `sand-media-viewer`.
 */
import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ExcelStageViewer, PptStageViewer } from './office-stage-viewers.js';
import type {
  AttachmentPreviewPayload,
  AttachmentRef,
  OfficePreview,
} from '../../shared/ea-types.js';
import {
  formatAttachmentBytes,
  formatAttachmentExtension,
} from '../chat-composer-draft-flow/attachments.js';
import { useI18n } from '../i18n/index.js';
import { Icon, IconButton } from './icons.js';

export interface MediaLightboxProps {
  sessionId: string;
  images: readonly AttachmentRef[];
  activeId: string;
  initialPreview?: AttachmentPreviewPayload | null;
  loadPreview: (sessionId: string, attachmentId: string) => Promise<AttachmentPreviewPayload>;
  onDownload: (att: AttachmentRef) => void;
  onClose: () => void;
}

export const MediaLightboxModal: React.FC<MediaLightboxProps> = ({
  sessionId,
  images,
  activeId,
  initialPreview,
  loadPreview,
  onDownload,
  onClose,
}) => {
  const { t } = useI18n();
  const [currentId, setCurrentId] = useState(activeId);
  const [preview, setPreview] = useState<AttachmentPreviewPayload | null>(initialPreview ?? null);
  const [loading, setLoading] = useState(!initialPreview?.data_url);
  const dialogRef = useRef<HTMLDialogElement>(null);

  const currentIdx = Math.max(
    0,
    images.findIndex((img) => img.attachment_id === currentId),
  );
  const current = images[currentIdx] ?? images[0];
  const hasImage = current !== undefined;

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!hasImage || !dialog) return;
    dialog.showModal();
    return () => dialog.close();
  }, [hasImage]);

  useEffect(() => {
    setCurrentId(activeId);
  }, [activeId]);

  useEffect(() => {
    if (!current) return;
    if (
      initialPreview &&
      initialPreview.attachment.attachment_id === current.attachment_id &&
      initialPreview.data_url
    ) {
      setPreview(initialPreview);
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    void loadPreview(sessionId, current.attachment_id)
      .then((res) => {
        if (!cancelled) {
          setPreview(res);
          setLoading(false);
        }
      })
      .catch(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, current, initialPreview, loadPreview]);

  if (!current) return null;

  const move = (offset: number) => {
    setCurrentId(images[(currentIdx + offset + images.length) % images.length].attachment_id);
  };

  return (
    <dialog
      ref={dialogRef}
      className="sand-media-viewer"
      aria-label={current.filename}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        event.stopPropagation();
        if (event.target instanceof Element && !event.target.closest('button')) onClose();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          // Keep the native cancel action while leaving any underlying app dialog alone.
          event.stopPropagation();
        } else if (images.length > 1 && (event.key === 'ArrowLeft' || event.key === 'ArrowRight')) {
          event.preventDefault();
          move(event.key === 'ArrowLeft' ? -1 : 1);
        }
      }}
    >
      <div className="sand-media-viewer__top-bar">
        <div className="sand-media-viewer__caption">
          <strong title={current.filename}>{current.filename}</strong>
          <span>
            {formatAttachmentExtension(current.filename)} ·{' '}
            {formatAttachmentBytes(current.byte_size)}
          </span>
        </div>
        <div className="sand-media-viewer__actions">
          <IconButton
            icon="download"
            label={t('attachments.downloadImage')}
            shape="circle"
            onClick={() => onDownload(current)}
          />
          <IconButton
            icon="close"
            label={t('attachments.closePreview')}
            shape="circle"
            onClick={onClose}
          />
        </div>
      </div>

      <div className="sand-media-viewer__stage">
        {images.length > 1 && (
          <IconButton
            icon="chevron-left"
            label={t('attachments.previous')}
            shape="circle"
            className="sand-media-viewer__nav"
            onClick={() => move(-1)}
          />
        )}
        {loading ? (
          <div className="sand-media-viewer__state">{t('attachments.loadingImage')}</div>
        ) : preview?.data_url ? (
          <img src={preview.data_url} alt={current.filename} className="sand-media-viewer__image" />
        ) : (
          <div className="sand-media-viewer__state">{t('attachments.unavailable')}</div>
        )}
        {images.length > 1 && (
          <IconButton
            icon="chevron-right"
            label={t('attachments.next')}
            shape="circle"
            className="sand-media-viewer__nav"
            onClick={() => move(1)}
          />
        )}
      </div>
    </dialog>
  );
};

function hasOfficePreview(filename: string): boolean {
  return /\.(xlsx|xlsm|csv|tsv|pptx)$/i.test(filename);
}

export interface FileStageModalProps {
  sessionId: string;
  attachment: AttachmentRef;
  loadPreview: (sessionId: string, attachmentId: string) => Promise<AttachmentPreviewPayload>;
  loadOfficePreview?: (sessionId: string, attachmentId: string) => Promise<OfficePreview>;
  loadSlideImage?: (
    sessionId: string,
    attachmentId: string,
    page: number,
  ) => Promise<string | null>;
  onDownload: (att: AttachmentRef) => void;
  onClose: () => void;
}

export const FileStageModal: React.FC<FileStageModalProps> = ({
  sessionId,
  attachment,
  loadPreview,
  loadOfficePreview,
  loadSlideImage,
  onDownload,
  onClose,
}) => {
  const { t } = useI18n();
  const [preview, setPreview] = useState<AttachmentPreviewPayload | null>(null);
  const [office, setOffice] = useState<OfficePreview | null>(null);
  const [loading, setLoading] = useState(true);
  const officeAttachment = hasOfficePreview(attachment.filename) && Boolean(loadOfficePreview);
  const slideImage = useCallback(
    (page: number) =>
      loadSlideImage?.(sessionId, attachment.attachment_id, page) ?? Promise.resolve(null),
    [sessionId, attachment.attachment_id, loadSlideImage],
  );
  const [copied, setCopied] = useState(false);
  const dialogRef = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setPreview(null);
    setOffice(null);
    const loadText = () =>
      loadPreview(sessionId, attachment.attachment_id).then((res) => {
        if (!cancelled) setPreview(res);
      });
    const request =
      officeAttachment && loadOfficePreview
        ? loadOfficePreview(sessionId, attachment.attachment_id)
            .then((res) => {
              if (!cancelled) setOffice(res);
            })
            .catch((error) => {
              if (!cancelled && /\.(csv|tsv)$/i.test(attachment.filename)) return loadText();
              throw error;
            })
        : loadText();
    void request
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    sessionId,
    attachment.attachment_id,
    attachment.filename,
    loadPreview,
    loadOfficePreview,
    officeAttachment,
  ]);

  useLayoutEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const trigger = document.activeElement;
    dialog.showModal();
    return () => {
      dialog.close();
      if (trigger instanceof HTMLElement && trigger.isConnected)
        trigger.focus({ preventScroll: true });
    };
  }, []);

  return (
    <dialog
      ref={dialogRef}
      className="sand-file-stage-dialog"
      aria-label={attachment.filename}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') event.stopPropagation();
      }}
    >
      <div className="sand-dialog-scrim" onClick={onClose}>
        <div
          className="sand-file-stage"
          data-office={officeAttachment || undefined}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="sand-file-stage__header">
            <div style={{ display: 'flex', alignItems: 'center', gap: '10px', minWidth: 0 }}>
              <Icon name="file-text" size="md" />
              <div style={{ display: 'flex', flexDirection: 'column', minWidth: 0 }}>
                <strong className="sand-file-stage__title">{attachment.filename}</strong>
                <span className="sand-file-stage__meta">
                  {formatAttachmentExtension(attachment.filename)} ·{' '}
                  {formatAttachmentBytes(attachment.byte_size)}
                  {attachment.workspace_rel_path ? ` · ${attachment.workspace_rel_path}` : ''}
                </span>
              </div>
            </div>

            <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
              {preview?.text_preview && (
                <IconButton
                  icon={copied ? 'check' : 'copy'}
                  label={t('attachments.copyContent')}
                  onClick={() => {
                    void navigator.clipboard?.writeText(preview.text_preview ?? '').catch(() => {});
                    setCopied(true);
                    window.setTimeout(() => setCopied(false), 1500);
                  }}
                />
              )}
              <IconButton
                icon="download"
                label={t('attachments.saveLocal')}
                onClick={() => onDownload(attachment)}
              />
              <IconButton icon="close" label={t('attachments.closePreview')} onClick={onClose} />
            </div>
          </div>

          <div className="sand-file-stage__body">
            {loading ? (
              <div className="sand-file-viewer__state">{t('attachments.loadingFile')}</div>
            ) : office?.kind === 'workbook' ? (
              <ExcelStageViewer sheets={office.sheets} />
            ) : office?.kind === 'presentation' ? (
              <PptStageViewer preview={office} loadImage={slideImage} />
            ) : preview?.text_preview !== undefined && preview.text_preview !== null ? (
              <>
                <pre className="sand-file-stage__code">{preview.text_preview}</pre>
                {preview.truncated && (
                  <div className="sand-file-stage__truncated">{t('attachments.truncated')}</div>
                )}
              </>
            ) : (
              <div className="sand-file-viewer__state">
                <Icon name="file-text" size="xl" />
                <span>
                  {t(officeAttachment ? 'office.previewUnavailable' : 'attachments.noTextPreview')}
                </span>
                <button
                  type="button"
                  className="sand-btn"
                  data-variant="primary"
                  onClick={() => onDownload(attachment)}
                >
                  <Icon name="download" size="sm" />
                  <span>{t('attachments.downloadNamed', { name: attachment.filename })}</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </div>
    </dialog>
  );
};
