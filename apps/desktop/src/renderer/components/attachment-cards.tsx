/**
 * Grok Bot attachment cards & composer attachment tray modeled on
 * `src/renderer/chat-attachment-cards/` and `sand-prompt-attachments`.
 */
import React, { useEffect, useState } from 'react';
import type {
  AttachmentPreviewPayload,
  AttachmentRef,
  StagedAttachment,
} from '../../shared/ea-types.js';
import {
  formatAttachmentBytes,
  formatAttachmentExtension,
} from '../chat-composer-draft-flow/attachments.js';
import { Icon, IconButton } from './icons.js';

function fileBadgeColor(kind: string, ext: string): string {
  if (kind === 'pdf' || ext === 'PDF') return '#e5484d';
  if (ext === 'JSON' || ext === 'TOML' || ext === 'YAML' || ext === 'YML') return '#d97706';
  if (ext === 'TS' || ext === 'TSX' || ext === 'JS' || ext === 'JSX' || ext === 'RS' || ext === 'PY') {
    return '#2563eb';
  }
  if (ext === 'MD' || ext === 'TXT' || ext === 'CSV') return '#0e9f5a';
  return '#6366f1';
}

export interface StagedAttachmentStripProps {
  items: readonly StagedAttachment[];
  onRemove: (localId: string) => void;
}

/**
 * Horizontal attachment strip inside `sand-prompt-shell` showing square image thumbnails
 * and file metadata chips with circular top-right remove buttons.
 */
export const StagedAttachmentStrip: React.FC<StagedAttachmentStripProps> = ({
  items,
  onRemove,
}) => {
  if (items.length === 0) return null;

  return (
    <div className="sand-prompt-attachments" role="list" aria-label="待发送附件">
      {items.map((item) => {
        const ext = formatAttachmentExtension(item.filename);
        const sizeLabel = formatAttachmentBytes(item.byteSize);
        if (item.kind === 'image' && item.previewDataUrl) {
          return (
            <div
              key={item.localId}
              role="listitem"
              className="sand-prompt-attachment sand-prompt-attachment--image"
              title={`${item.filename} (${sizeLabel})`}
            >
              <img
                src={item.previewDataUrl}
                alt={item.filename}
                className="sand-prompt-attachment__thumb"
              />
              <button
                type="button"
                className="sand-prompt-attachment__remove"
                aria-label={`移除 ${item.filename}`}
                onClick={() => onRemove(item.localId)}
              >
                <Icon name="close" size="xs" />
              </button>
            </div>
          );
        }

        return (
          <div
            key={item.localId}
            role="listitem"
            className="sand-prompt-attachment sand-attachment-chip"
            title={`${item.filename} (${sizeLabel})`}
          >
            <span
              className="sand-attachment-chip__badge"
              style={{ background: fileBadgeColor(item.kind, ext) }}
            >
              {ext}
            </span>
            <div className="sand-attachment-chip__body">
              <span className="sand-attachment-chip__name">{item.filename}</span>
              <span className="sand-attachment-chip__meta">
                {ext} · {sizeLabel}
              </span>
            </div>
            <button
              type="button"
              className="sand-prompt-attachment__remove"
              aria-label={`移除 ${item.filename}`}
              onClick={() => onRemove(item.localId)}
            >
              <Icon name="close" size="xs" />
            </button>
          </div>
        );
      })}
    </div>
  );
};

export interface MessageAttachmentGridProps {
  sessionId: string;
  attachments: readonly AttachmentRef[];
  align?: 'left' | 'right';
  loadPreview: (sessionId: string, attachmentId: string) => Promise<AttachmentPreviewPayload>;
  onOpenAttachment: (att: AttachmentRef, preview: AttachmentPreviewPayload | null) => void;
  onDownloadAttachment: (att: AttachmentRef) => void;
}

const AttachmentImageTile: React.FC<{
  sessionId: string;
  att: AttachmentRef;
  loadPreview: (sessionId: string, attachmentId: string) => Promise<AttachmentPreviewPayload>;
  onOpen: (att: AttachmentRef, preview: AttachmentPreviewPayload | null) => void;
}> = ({ sessionId, att, loadPreview, onOpen }) => {
  const [preview, setPreview] = useState<AttachmentPreviewPayload | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void loadPreview(sessionId, att.attachment_id)
      .then((res) => {
        if (!cancelled) setPreview(res);
      })
      .catch(() => {
        if (!cancelled) setFailed(true);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, att.attachment_id, loadPreview]);

  return (
    <button
      type="button"
      className="sand-attachment__image-button"
      onClick={() => onOpen(att, preview)}
      title={`查看图片 ${att.filename}`}
    >
      <div className="sand-attachment__image-frame">
        {preview?.data_url ? (
          <img
            src={preview.data_url}
            alt={att.filename}
            className="sand-attachment__image"
          />
        ) : failed ? (
          <div className="sand-attachment__image-error">
            <Icon name="image" size="md" />
            <span>{att.filename}</span>
          </div>
        ) : (
          <div className="sand-attachment__image-skeleton" />
        )}
      </div>
    </button>
  );
};

/**
 * Renders uploaded attachments attached to a transcript message using Grok Bot's
 * rounded image frames (`sand-attachment__image-frame`) and clickable file cards (`sand-file-card`).
 */
export const MessageAttachmentGrid: React.FC<MessageAttachmentGridProps> = ({
  sessionId,
  attachments,
  align = 'right',
  loadPreview,
  onOpenAttachment,
  onDownloadAttachment,
}) => {
  if (attachments.length === 0) return null;

  const images = attachments.filter((a) => a.kind === 'image');
  const files = attachments.filter((a) => a.kind !== 'image');

  return (
    <div className="sand-message-attachments" data-align={align}>
      {images.length > 0 && (
        <div className="sand-message-attachments__strip" data-count={images.length}>
          {images.map((img) => (
            <AttachmentImageTile
              key={img.attachment_id}
              sessionId={sessionId}
              att={img}
              loadPreview={loadPreview}
              onOpen={onOpenAttachment}
            />
          ))}
        </div>
      )}

      {files.length > 0 && (
        <div className="sand-attachment-group" data-align={align}>
          {files.map((file) => {
            const ext = formatAttachmentExtension(file.filename);
            const sizeLabel = formatAttachmentBytes(file.byte_size);
            return (
              <div key={file.attachment_id} className="sand-file-card">
                <button
                  type="button"
                  className="sand-file-card__main"
                  onClick={() => onOpenAttachment(file, null)}
                  title={`预览 ${file.filename}`}
                >
                  <span
                    className="sand-attachment-chip__badge"
                    style={{ background: fileBadgeColor(file.kind, ext) }}
                  >
                    {ext}
                  </span>
                  <span className="sand-file-card__text">
                    <span className="sand-file-card__name">{file.filename}</span>
                    <span className="sand-file-card__meta">
                      {ext} · {sizeLabel}
                    </span>
                  </span>
                </button>
                <IconButton
                  icon="download"
                  label={`下载 ${file.filename}`}
                  size="sm"
                  onClick={() => onDownloadAttachment(file)}
                />
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
};
