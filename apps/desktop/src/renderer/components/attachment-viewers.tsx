/**
 * Full-screen Media Lightbox (`sand-media-viewer`) and File Stage Viewer (`sand-file-stage`)
 * modeled directly on `grok-bot-client-source/src/renderer/file-stage/` and `sand-media-viewer`.
 */
import React, { useEffect, useState } from 'react';
import type { AttachmentPreviewPayload, AttachmentRef } from '../../shared/ea-types.js';
import {
  formatAttachmentBytes,
  formatAttachmentExtension,
} from '../chat-composer-draft-flow/attachments.js';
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
  const [currentId, setCurrentId] = useState(activeId);
  const [preview, setPreview] = useState<AttachmentPreviewPayload | null>(
    initialPreview ?? null,
  );
  const [loading, setLoading] = useState(!initialPreview?.data_url);

  const currentIdx = Math.max(
    0,
    images.findIndex((img) => img.attachment_id === currentId),
  );
  const current = images[currentIdx] ?? images[0];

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

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      } else if (e.key === 'ArrowLeft' && images.length > 1) {
        const prev = images[(currentIdx - 1 + images.length) % images.length];
        if (prev) setCurrentId(prev.attachment_id);
      } else if (e.key === 'ArrowRight' && images.length > 1) {
        const next = images[(currentIdx + 1) % images.length];
        if (next) setCurrentId(next.attachment_id);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [currentIdx, images, onClose]);

  if (!current) return null;

  return (
    <div
      className="sand-media-viewer"
      role="dialog"
      aria-modal="true"
      aria-label={current.filename}
      onClick={onClose}
    >
      <div className="sand-media-viewer__top-bar" onClick={(e) => e.stopPropagation()}>
        <div className="sand-media-viewer__caption">
          <strong>{current.filename}</strong>
          <span>
            {formatAttachmentExtension(current.filename)} ·{' '}
            {formatAttachmentBytes(current.byte_size)}
          </span>
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
          <IconButton
            icon="download"
            label="下载图片"
            shape="circle"
            onClick={() => onDownload(current)}
          />
          <IconButton icon="close" label="关闭预览" shape="circle" onClick={onClose} />
        </div>
      </div>

      <div className="sand-media-viewer__stage" onClick={(e) => e.stopPropagation()}>
        {images.length > 1 && (
          <IconButton
            icon="chevron-left"
            label="上一张"
            shape="circle"
            className="sand-media-viewer__nav"
            onClick={() => {
              const prev = images[(currentIdx - 1 + images.length) % images.length];
              if (prev) setCurrentId(prev.attachment_id);
            }}
          />
        )}
        {loading ? (
          <div className="sand-media-viewer__state">正在加载原图…</div>
        ) : preview?.data_url ? (
          <img
            src={preview.data_url}
            alt={current.filename}
            className="sand-media-viewer__image"
          />
        ) : (
          <div className="sand-media-viewer__state">无法预览该图片</div>
        )}
        {images.length > 1 && (
          <IconButton
            icon="chevron-right"
            label="下一张"
            shape="circle"
            className="sand-media-viewer__nav"
            onClick={() => {
              const next = images[(currentIdx + 1) % images.length];
              if (next) setCurrentId(next.attachment_id);
            }}
          />
        )}
      </div>
    </div>
  );
};

export interface FileStageModalProps {
  sessionId: string;
  attachment: AttachmentRef;
  loadPreview: (sessionId: string, attachmentId: string) => Promise<AttachmentPreviewPayload>;
  onDownload: (att: AttachmentRef) => void;
  onClose: () => void;
}

export const FileStageModal: React.FC<FileStageModalProps> = ({
  sessionId,
  attachment,
  loadPreview,
  onDownload,
  onClose,
}) => {
  const [preview, setPreview] = useState<AttachmentPreviewPayload | null>(null);
  const [loading, setLoading] = useState(true);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    void loadPreview(sessionId, attachment.attachment_id)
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
  }, [sessionId, attachment.attachment_id, loadPreview]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  return (
    <div
      className="sand-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={attachment.filename}
      onClick={onClose}
    >
      <div className="sand-file-stage" onClick={(e) => e.stopPropagation()}>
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
                label="复制文件内容"
                onClick={() => {
                  void navigator.clipboard?.writeText(preview.text_preview ?? '').catch(() => {});
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1500);
                }}
              />
            )}
            <IconButton
              icon="download"
              label="保存到本地"
              onClick={() => onDownload(attachment)}
            />
            <IconButton icon="close" label="关闭预览" onClick={onClose} />
          </div>
        </div>

        <div className="sand-file-stage__body">
          {loading ? (
            <div className="sand-file-viewer__state">正在读取文件内容…</div>
          ) : preview?.text_preview !== undefined && preview.text_preview !== null ? (
            <>
              <pre className="sand-file-stage__code">{preview.text_preview}</pre>
              {preview.truncated && (
                <div className="sand-file-stage__truncated">
                  内容较大，仅展示前 128 KB，请下载查看完整文件。
                </div>
              )}
            </>
          ) : (
            <div className="sand-file-viewer__state">
              <Icon name="file-text" size="xl" />
              <span>该文件格式暂不支持纯文本预览，可点击右上角下载或让助手分析。</span>
              <button
                type="button"
                className="sand-btn"
                data-variant="primary"
                onClick={() => onDownload(attachment)}
              >
                <Icon name="download" size="sm" />
                <span>下载 {attachment.filename}</span>
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
};
