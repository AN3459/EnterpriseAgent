/**
 * Structured proactive user clarification card (`ask_user_question`),
 * supporting 1-4 questions, single-select & multi-select preset options
 * (with recommended option badges), custom freeform input / supplementary details,
 * "Use recommended defaults" skip action, and compact read-only resolved summary state.
 */
import React, { useMemo, useState } from 'react';
import type {
  UserQuestionAnswer,
  UserQuestionItem,
  UserQuestionResponse,
} from '../../shared/ea-types.js';
import { useI18n } from '../i18n/index.js';
import type { UserQuestionEntry } from '../transcript-store/index.js';
import { Icon } from './icons.js';

export interface UserQuestionCardProps {
  entry: UserQuestionEntry;
  submitting?: boolean;
  canRespond?: boolean;
  onRespond(response: UserQuestionResponse): void;
}

const RECOMMENDED_RE =
  /^\s*(?:\(Recommended\)|\[Recommended\]|（推荐）|\(推荐\)|（推奨）|\(推奨\))\s*|\s*(?:\(Recommended\)|\[Recommended\]|（推荐）|\(推荐\)|（推奨）|\(推奨\))\s*$/i;

function splitRecommendedBadge(rawLabel: string): { cleanLabel: string; isRecommended: boolean } {
  const isRecommended = RECOMMENDED_RE.test(rawLabel);
  if (!isRecommended) {
    return { cleanLabel: rawLabel, isRecommended: false };
  }
  const cleaned = rawLabel.replace(RECOMMENDED_RE, '').trim();
  return {
    cleanLabel: cleaned || rawLabel,
    isRecommended: true,
  };
}

export const UserQuestionCard: React.FC<UserQuestionCardProps> = ({
  entry,
  submitting = false,
  canRespond = true,
  onRespond,
}) => {
  const { t } = useI18n();
  const spec = entry.requestId.startsWith('spec_cr_');
  const optionText = (label: string) => {
    if (spec && label === 'Clarify and revise') return t('botCollab.specClarify');
    if (spec && label === 'Keep paused') return t('botCollab.specHold');
    return label;
  };
  const [selectedByQ, setSelectedByQ] = useState<Record<string, string[]>>(() => {
    const init: Record<string, string[]> = {};
    for (const q of entry.questions) {
      // Pre-select the first option if marked recommended in single-select mode for 1-click confirmation
      if (!q.multi_select && q.options.length > 0 && RECOMMENDED_RE.test(q.options[0].label)) {
        init[q.id] = [q.options[0].label];
      } else {
        init[q.id] = [];
      }
    }
    return init;
  });
  const [customByQ, setCustomByQ] = useState<Record<string, string>>({});

  const hasAnyInput = useMemo(() => {
    for (const q of entry.questions) {
      if ((selectedByQ[q.id]?.length ?? 0) > 0) return true;
      if ((customByQ[q.id]?.trim().length ?? 0) > 0) return true;
    }
    return false;
  }, [entry.questions, selectedByQ, customByQ]);

  const toggleOption = (q: UserQuestionItem, optionLabel: string) => {
    if (submitting || !canRespond) return;
    setSelectedByQ((prev) => {
      const current = prev[q.id] ?? [];
      if (q.multi_select) {
        const exists = current.includes(optionLabel);
        return {
          ...prev,
          [q.id]: exists ? current.filter((v) => v !== optionLabel) : [...current, optionLabel],
        };
      }
      const next = current.length === 1 && current[0] === optionLabel ? [] : [optionLabel];
      return { ...prev, [q.id]: next };
    });
  };

  const handleSubmit = (event: React.FormEvent) => {
    event.preventDefault();
    if (submitting || !canRespond || !hasAnyInput) return;
    const answers: Record<string, UserQuestionAnswer> = {};
    for (const q of entry.questions) {
      const selected = selectedByQ[q.id] ?? [];
      const custom = customByQ[q.id]?.trim() ?? '';
      if (selected.length > 0 || custom.length > 0) {
        answers[q.id] = {
          selected_labels: selected,
          ...(custom.length > 0 ? { custom_text: custom } : {}),
        };
      }
    }
    onRespond({ outcome: 'submitted', answers });
  };

  // --- Resolved Read-Only Summary Card ---
  if (entry.resolvedResponse !== null) {
    const res = entry.resolvedResponse;
    const statusLabel =
      res.outcome === 'submitted'
        ? t('chat.userQuestion.resolvedSubmitted')
        : res.outcome === 'skipped'
          ? t('chat.userQuestion.resolvedSkipped')
          : t('chat.userQuestion.resolvedSuperseded');

    return (
      <div
        className="sand-user-question-card sand-user-question-card--resolved sand-transcript-row"
        data-testid={`user-question-resolved-${entry.requestId}`}
      >
        <div className="sand-user-question-card__resolved-header">
          <div className="sand-user-question-card__title-row">
            <span className="sand-user-question-card__resolved-icon" aria-hidden="true">
              <Icon name="check" size="xs" />
            </span>
            <strong className="sand-user-question-card__resolved-title">{statusLabel}</strong>
            {entry.speaker?.kind === 'agent' && (
              <span className="sand-sender-handle">@{entry.speaker.handle}</span>
            )}
          </div>
          {entry.answeredBy?.kind === 'human' && (
            <span className="sand-user-question-card__answered-by">
              {t('chat.userQuestion.answeredBy', { name: entry.answeredBy.display_name })}
            </span>
          )}
        </div>

        {res.outcome === 'submitted' && (
          <div className="sand-user-question-card__resolved-list">
            {entry.questions.map((q) => {
              const ans = res.answers[q.id];
              const chosen = ans?.selected_labels ?? [];
              const custom = ans?.custom_text?.trim() ?? '';
              if (chosen.length === 0 && !custom) return null;
              return (
                <div key={q.id} className="sand-user-question-card__resolved-item">
                  <span className="sand-user-question-card__chip">{spec ? t('botCollab.specHeading') : q.header || q.id}</span>
                  <div className="sand-user-question-card__resolved-values">
                    {chosen.map((lbl) => (
                      <span key={lbl} className="sand-user-question-card__answer-pill">
                        {optionText(splitRecommendedBadge(lbl).cleanLabel)}
                      </span>
                    ))}
                    {custom && (
                      <span className="sand-user-question-card__custom-summary">{custom}</span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>
    );
  }

  // --- Active Interactive Clarification Card ---
  return (
    <form
      className="sand-user-question-card sand-transcript-row"
      data-testid={`user-question-card-${entry.requestId}`}
      onSubmit={handleSubmit}
    >
      <div className="sand-user-question-card__header">
        <div className="sand-user-question-card__title-row">
          <span className="sand-user-question-card__icon" aria-hidden="true">
            <Icon name="chat-bubble" size="sm" />
          </span>
          <strong className="sand-user-question-card__title">
            {t('chat.userQuestion.title')}
          </strong>
          {entry.questions.length > 1 && (
            <span className="sand-user-question-card__count">
              {t('chat.userQuestion.questionCount', { count: String(entry.questions.length) })}
            </span>
          )}
        </div>
        {entry.speaker?.kind === 'agent' && (
          <span className="sand-sender-handle">
            {t('chat.requester', { handle: entry.speaker.handle })}
          </span>
        )}
      </div>

      <div className="sand-user-question-card__questions">
        {entry.questions.map((q, qIdx) => {
          const question = spec ? [t('botCollab.specInstruction'), ...q.question.split('\n').slice(1)].join('\n') : q.question;
          const selected = selectedByQ[q.id] ?? [];
          const customValue = customByQ[q.id] ?? '';
          return (
            <div
              key={q.id}
              className="sand-user-question-card__section"
              data-testid={`user-question-section-${q.id}`}
            >
              <div className="sand-user-question-card__q-meta">
                {q.header && <span className="sand-user-question-card__chip">{spec ? t('botCollab.specHeading') : q.header}</span>}
                <span className="sand-user-question-card__mode-tag">
                  {q.multi_select
                    ? t('chat.userQuestion.multiSelect')
                    : t('chat.userQuestion.singleSelect')}
                </span>
              </div>
              <div className="sand-user-question-card__prompt">
                {entry.questions.length > 1 ? `${qIdx + 1}. ${q.question}` : question}
              </div>

              {q.options.length > 0 && (
                <div
                  className="sand-user-question-card__options"
                  role={q.multi_select ? 'group' : 'radiogroup'}
                  aria-label={question}
                >
                  {q.options.map((opt, optIdx) => {
                    const isChecked = selected.includes(opt.label);
                    const { cleanLabel, isRecommended } = splitRecommendedBadge(opt.label);
                    const showRec = isRecommended || (optIdx === 0 && RECOMMENDED_RE.test(opt.label));
                    return (
                      <button
                        key={opt.label}
                        type="button"
                        role={q.multi_select ? 'checkbox' : 'radio'}
                        aria-checked={isChecked}
                        disabled={submitting || !canRespond}
                        data-selected={isChecked}
                        data-testid={`user-question-opt-${q.id}-${optIdx}`}
                        className="sand-user-question-card__option"
                        onClick={() => toggleOption(q, opt.label)}
                      >
                        <span
                          className="sand-user-question-card__indicator"
                          data-multi={q.multi_select}
                          data-checked={isChecked}
                          aria-hidden="true"
                        >
                          {isChecked && <Icon name="check" size="xs" />}
                        </span>
                        <span className="sand-user-question-card__option-body">
                          <span className="sand-user-question-card__option-top">
                            <span className="sand-user-question-card__option-label">
                              {optionText(cleanLabel)}
                            </span>
                            {showRec && (
                              <span className="sand-user-question-card__rec-badge">
                                {t('chat.userQuestion.recommendedBadge')}
                              </span>
                            )}
                          </span>
                          {opt.description && (
                            <span className="sand-user-question-card__option-desc">
                              {opt.description}
                            </span>
                          )}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}

              <label className="sand-user-question-card__custom">
                <span className="sand-user-question-card__custom-label">
                  {t('chat.userQuestion.customLabel')}
                </span>
                <input
                  type="text"
                  className="sand-user-question-card__custom-input"
                  data-testid={`user-question-custom-${q.id}`}
                  disabled={submitting || !canRespond}
                  placeholder={t('chat.userQuestion.customPlaceholder')}
                  value={customValue}
                  onChange={(e) => {
                    const val = e.target.value;
                    setCustomByQ((prev) => ({ ...prev, [q.id]: val }));
                  }}
                />
              </label>
            </div>
          );
        })}
      </div>

      <div className="sand-user-question-card__footer">
        <span className="sand-user-question-card__hint">
          {t('chat.userQuestion.directReplyHint')}
        </span>
        {canRespond ? (
          <div className="sand-user-question-card__actions">
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              data-testid={`user-question-skip-${entry.requestId}`}
              disabled={submitting}
              onClick={() => onRespond({ outcome: 'skipped' })}
            >
              {t('chat.userQuestion.useRecommended')}
            </button>
            <button
              type="submit"
              className="sand-btn"
              data-variant="primary"
              data-size="sm"
              data-testid={`user-question-submit-${entry.requestId}`}
              disabled={submitting || !hasAnyInput}
            >
              {submitting ? t('chat.userQuestion.submitting') : t('chat.userQuestion.submit')}
            </button>
          </div>
        ) : (
          <span className="sand-user-question-card__readonly-note">
            {t('chat.userQuestion.readOnlyViewer')}
          </span>
        )}
      </div>
    </form>
  );
};
