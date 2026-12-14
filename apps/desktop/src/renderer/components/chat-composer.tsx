/**
 * Shared Grok Bot Prompt Composer (`sand-chat-input-dock` / `sand-prompt-shell`)
 * reused by both active TranscriptStage (1:1 & Group Chat) and NewConversationStage.
 * Supports `+` native file picker, clipboard image/file paste, attachment preview tray,
 * `@mention` popover, reply quote pill, Model selector chip, and Stop/Send CTA.
 */
import React, { useEffect, useRef } from 'react';
import type { AgentProfile, StagedAttachment } from '../../shared/ea-types.js';
import type { ReplyTarget } from '../chat-composer-input/index.js';
import { composerContentHeight } from '../chat-composer-input/index.js';
import { useI18n } from '../i18n/index.js';
import { StagedAttachmentStrip } from './attachment-cards.js';
import { Icon, IconButton } from './icons.js';

export interface MentionMatchState {
  startIndex: number;
  endIndex: number;
  query: string;
}

export interface ChatComposerProps {
  draft: string;
  onDraftChange: (next: string, cursorPos: number | null) => void;
  stagedAttachments: readonly StagedAttachment[];
  onRemoveAttachment: (localId: string) => void;
  onPickFiles: () => void;
  onBrowserFilesSelected: (files: File[]) => void;
  attachmentNotice?: string | null;
  onSend: () => void;
  onInterrupt?: () => void;
  isRunning?: boolean;
  disabled?: boolean;
  busy?: boolean;
  placeholder: string;
  isGroupRoom?: boolean;
  primaryLeadHandle?: string;
  mentionSuggestions?: readonly AgentProfile[];
  mentionCursor?: number;
  onMentionCursorChange?: (updater: (prev: number) => number) => void;
  onApplyMention?: (member: AgentProfile) => void;
  onDismissMention?: () => void;
  replyTarget?: ReplyTarget | null;
  onClearReply?: () => void;
  onJumpToReply?: (rowId: string) => void;
  activeModelLabel: string;
  canConfigureModels: boolean;
  onOpenModelSettings: () => void;
  onInsertMentionChar?: () => void;
  textareaRef?: React.RefObject<HTMLTextAreaElement | null>;
}

export const ChatComposer: React.FC<ChatComposerProps> = ({
  draft,
  onDraftChange,
  stagedAttachments,
  onRemoveAttachment,
  onPickFiles,
  onBrowserFilesSelected,
  attachmentNotice,
  onSend,
  onInterrupt,
  isRunning = false,
  disabled = false,
  busy = false,
  placeholder,
  isGroupRoom = false,
  primaryLeadHandle,
  mentionSuggestions = [],
  mentionCursor = 0,
  onMentionCursorChange,
  onApplyMention,
  onDismissMention,
  replyTarget,
  onClearReply,
  onJumpToReply,
  activeModelLabel,
  canConfigureModels,
  onOpenModelSettings,
  onInsertMentionChar,
  textareaRef: externalTextareaRef,
}) => {
  const { t } = useI18n();
  const internalTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const textareaRef = externalTextareaRef ?? internalTextareaRef;
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const ta = textareaRef.current;
    if (!ta) return;
    ta.style.height = 'auto';
    ta.style.height = `${composerContentHeight({ textScrollHeightPx: ta.scrollHeight })}px`;
  }, [draft, textareaRef]);

  const hasPayload = draft.trim().length > 0 || stagedAttachments.length > 0;
  const showStop = isRunning && Boolean(onInterrupt);

  return (
    <div className="sand-chat-input-dock">
      <div className="sand-composer-inner">
        <div
          className="sand-prompt-shell"
          onPasteCapture={(e) => {
            const items = e.clipboardData?.items;
            if (!items || items.length === 0) return;
            const pastedFiles: File[] = [];
            for (const item of Array.from(items)) {
              if (item.kind === 'file') {
                const file = item.getAsFile();
                if (file) pastedFiles.push(file);
              }
            }
            if (pastedFiles.length > 0) {
              e.preventDefault();
              onBrowserFilesSelected(pastedFiles);
            }
          }}
        >
          {isGroupRoom && mentionSuggestions.length > 0 && onApplyMention && (
            <div
              className="sand-mention-popover"
              role="listbox"
              aria-label={t('composer.mentionAria')}
            >
              {mentionSuggestions.map((member, idx) => (
                <button
                  key={member.id}
                  type="button"
                  role="option"
                  aria-selected={idx === mentionCursor % mentionSuggestions.length}
                  className="sand-mention-option"
                  data-active={idx === mentionCursor % mentionSuggestions.length}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    onApplyMention(member);
                  }}
                >
                  <span
                    className="sand-speaker-dot"
                    style={{ background: member.avatar_color || '#6366f1' }}
                  >
                    {member.name.slice(0, 1).toUpperCase()}
                  </span>
                  <span className="sand-mention-option-meta">
                    <strong>{member.name}</strong>
                    <small>@{member.handle}</small>
                  </span>
                  {primaryLeadHandle === member.handle && (
                    <span className="sand-lead-pill">{t('common.lead')}</span>
                  )}
                </button>
              ))}
            </div>
          )}

          {attachmentNotice && (
            <div className="sand-prompt-attachment-notice" role="status" aria-live="polite">
              {attachmentNotice}
            </div>
          )}

          {replyTarget && (
            <div className="sand-reply-preview">
              <button
                type="button"
                className="sand-reply-preview-jump"
                onClick={() => onJumpToReply?.(replyTarget.id)}
              >
                <Icon name="reply" size="xs" />
                <span>
                  {t('composer.replyTo', {
                    who:
                      replyTarget.author === 'boro'
                        ? t('chat.quoteWhoBoro')
                        : replyTarget.author === 'user'
                          ? t('chat.quoteWhoSelf')
                          : replyTarget.author,
                  })}
                  {replyTarget.quote.replace(/\s+/g, ' ').slice(0, 72)}
                </span>
              </button>
              <IconButton
                icon="close"
                label={t('composer.cancelQuote')}
                size="sm"
                onClick={onClearReply}
              />
            </div>
          )}

          <StagedAttachmentStrip items={stagedAttachments} onRemove={onRemoveAttachment} />

          <textarea
            ref={textareaRef}
            rows={1}
            className="sand-prompt-textarea sand-prompt-field"
            placeholder={placeholder}
            value={draft}
            disabled={disabled}
            onChange={(e) => onDraftChange(e.target.value, e.target.selectionStart)}
            onClick={(e) => onDraftChange(e.currentTarget.value, e.currentTarget.selectionStart)}
            onKeyDown={(e) => {
              // The confirming key can arrive after compositionend with the IME key code still set.
              const { isComposing, keyCode } = e.nativeEvent;
              if (isComposing || keyCode === 229) return;

              if (
                isGroupRoom &&
                mentionSuggestions.length > 0 &&
                onMentionCursorChange &&
                onApplyMention
              ) {
                if (e.key === 'ArrowDown') {
                  e.preventDefault();
                  onMentionCursorChange((c) => (c + 1) % mentionSuggestions.length);
                  return;
                }
                if (e.key === 'ArrowUp') {
                  e.preventDefault();
                  onMentionCursorChange(
                    (c) => (c - 1 + mentionSuggestions.length) % mentionSuggestions.length,
                  );
                  return;
                }
                if (e.key === 'Enter' || e.key === 'Tab') {
                  e.preventDefault();
                  const picked = mentionSuggestions[mentionCursor % mentionSuggestions.length];
                  if (picked) onApplyMention(picked);
                  return;
                }
                if (e.key === 'Escape') {
                  e.preventDefault();
                  onDismissMention?.();
                  return;
                }
              }
              if (e.key === 'Enter' && !e.shiftKey) {
                e.preventDefault();
                onSend();
              }
            }}
          />

          <input
            ref={fileInputRef}
            type="file"
            multiple
            tabIndex={-1}
            aria-hidden="true"
            className="sand-prompt-file-input"
            onChange={(e) => {
              const picked = e.target.files ? Array.from(e.target.files) : [];
              e.target.value = '';
              if (picked.length > 0) onBrowserFilesSelected(picked);
            }}
          />

          <div className="sand-prompt-actions-row">
            <div className="sand-composer-chips">
              <button
                type="button"
                className="sand-prompt-attach"
                aria-label={t('composer.addFile')}
                title={t('composer.addFile')}
                disabled={disabled}
                onClick={onPickFiles}
              >
                <Icon name="plus" size="sm" />
              </button>

              {canConfigureModels ? (
                <button
                  type="button"
                  className="sand-composer-chip"
                  title={t('composer.switchModel')}
                  onClick={onOpenModelSettings}
                >
                  <Icon name="sparkles" size="xs" />
                  <span className="sand-composer-chip-text">{activeModelLabel}</span>
                </button>
              ) : (
                <span
                  className="sand-composer-chip"
                  data-readonly="true"
                  title={t('composer.modelLocked')}
                >
                  <Icon name="sparkles" size="xs" />
                  <span className="sand-composer-chip-text">{activeModelLabel}</span>
                </span>
              )}

              {isGroupRoom && onInsertMentionChar && (
                <button
                  type="button"
                  className="sand-composer-chip"
                  title={t('composer.insertMention')}
                  onClick={onInsertMentionChar}
                >
                  <span className="sand-composer-chip-text">{t('composer.mentionChip')}</span>
                </button>
              )}
            </div>

            <div className="sand-composer-submit-group">
              {showStop && (
                <button
                  type="button"
                  className="sand-prompt-stop"
                  aria-label={t('composer.stopGenerating')}
                  title={t('composer.stopTitle')}
                  onClick={onInterrupt}
                >
                  <Icon name="stop" size="sm" />
                </button>
              )}
              {(hasPayload || !showStop) && (
                <button
                  type="button"
                  className="sand-prompt-send"
                  aria-label={t('composer.send')}
                  title={t('composer.send')}
                  disabled={disabled || !hasPayload}
                  onClick={onSend}
                >
                  <Icon name="arrow-up" size="md" />
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
