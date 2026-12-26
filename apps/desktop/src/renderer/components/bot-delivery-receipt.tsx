import React from 'react';
import type { BotDeliveryReceiptView } from '../../shared/ea-types.js';
import { useI18n, type TranslateFn } from '../i18n/index.js';

const labels = {
  unknown: 'botCollab.receipt_unknown',
  accepted: 'botCollab.receipt_accepted',
  queued: 'botCollab.receipt_queued',
  processing: 'botCollab.receipt_processing',
  delivered: 'botCollab.receipt_delivered',
  completed: 'botCollab.receipt_completed',
  failed: 'botCollab.receipt_failed',
  dead_letter: 'botCollab.receipt_dead_letter',
  expired: 'botCollab.receipt_expired',
  cancelled: 'botCollab.receipt_cancelled',
  running: 'botCollab.receipt_running',
  waiting_approval: 'botCollab.receipt_waiting_approval',
  waiting_input: 'botCollab.receipt_waiting_input',
  waiting_child: 'botCollab.receipt_waiting_child',
  verifying: 'botCollab.receipt_verifying',
  needs_review: 'botCollab.receipt_needs_review',
  needs_human_review: 'botCollab.receipt_needs_human_review',
  partially_completed: 'botCollab.receipt_partially_completed',
  recovery_required: 'botCollab.receipt_recovery_required',
  interrupted: 'botCollab.receipt_interrupted',
  budget_exceeded: 'botCollab.receipt_budget_exceeded',
  pending: 'botCollab.receipt_pending',
  passed: 'botCollab.receipt_passed',
  not_required: 'botCollab.receipt_not_required',
  spec_ambiguity: 'botCollab.spec_ambiguity',
  policy_block: 'botCollab.policy_block',
  no_progress_ceremony_loop: 'botCollab.no_progress_ceremony_loop',
  approval_storm_throttled: 'botCollab.approval_storm_throttled',
  evidence_mismatch: 'botCollab.evidence_mismatch',
  missing_verification: 'botCollab.receipt_missing_verification',
  tool_error: 'botCollab.receipt_tool_error',
  turn_failed: 'botCollab.receipt_turn_failed',
  output_truncated: 'botCollab.receipt_output_truncated',
  binding_conflict: 'botCollab.receipt_binding_conflict',
  target_bot_archived: 'botCollab.receipt_target_bot_archived',
  target_bot_missing: 'botCollab.receipt_target_bot_missing',
  transport_failed: 'botCollab.receipt_transport_failed',
  notice: 'botCollab.receipt_notice',
  question: 'botCollab.receipt_question',
  reply: 'botCollab.receipt_reply',
  result: 'botCollab.receipt_result',
  delegation: 'botCollab.receipt_delegation',
} as const;

export function receiptLabel(t: TranslateFn, code?: string) {
  const key = code && Object.hasOwn(labels, code) ? labels[code as keyof typeof labels] : labels.unknown;
  return t(key);
}

export function BotDeliveryReceipt({ receipt, busy, onRetry }: {
  receipt: BotDeliveryReceiptView;
  busy: boolean;
  onRetry: (id: string) => void;
}) {
  const { t } = useI18n();
  const d = receipt;
  return (
    <div className="sand-collab-receipt" data-testid={`bot-collab-delivery-${d.delivery_id}`}>
      <div className="sand-collab-facts">
        <div><strong>{d.target_job_code}</strong> · {t('botCollab.attemptsLabel', {
          attempts: String(d.attempts), max: String(d.max_attempts),
        })}</div>
        <span>{t('botCollab.deliveryStatusLabel', { status: receiptLabel(t, d.status) })}</span>
        <span>{t('botCollab.receipt_executionLabel', { status: receiptLabel(t, d.run_state) })}</span>
        <span>{t('botCollab.receipt_verificationLabel', { status: receiptLabel(t, d.verification_status) })}</span>
        {d.reason_code && <strong>{receiptLabel(t, d.reason_code)}</strong>}
      </div>
      {d.can_retry === true && (
        <button
          type="button"
          className="sand-btn"
          data-size="sm"
          data-testid={`bot-collab-retry-${d.delivery_id}`}
          disabled={busy}
          onClick={() => onRetry(d.delivery_id)}
        >
          {t('botCollab.retryDeliveryBtn')}
        </button>
      )}
    </div>
  );
}
