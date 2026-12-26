import React from 'react';
import type { AppRuntime } from '../../app-runtime/index.js';
import type { BotCollabPolicyView, PolicySnapshot } from '../../../shared/ea-types.js';
import { CardField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

const defaults = {
  source_job_code: 'dev', target_job_code: 'qa',
  allowed: true, allow_service_trigger: true,
  max_turns_per_task: 16, max_depth: 6, max_fanout: 4, max_tokens_per_task: 200000,
};
const numeric = [
  ['max_turns_per_task', 'turns', 'maxTurnsLabel', 1],
  ['max_depth', 'depth', 'maxDepthLabel', 0],
  ['max_fanout', 'fanout', 'policyFanout', 1],
  ['max_tokens_per_task', 'tokens', 'policyTokens', 1000],
] as const;

function selectRule(policies: BotCollabPolicyView[], source: string, target: string) {
  const selected = policies.find(p =>
    p.source_job_code === source.trim().toLowerCase() && p.target_job_code === target.trim().toLowerCase());
  const { allowed, allow_service_trigger, max_turns_per_task, max_depth, max_fanout, max_tokens_per_task } = selected ?? defaults;
  return { source_job_code: source, target_job_code: target,
    allowed, allow_service_trigger, max_turns_per_task, max_depth, max_fanout, max_tokens_per_task };
}

type Props = { departmentId: string; runtime: Pick<AppRuntime, 'listCollabPolicies' | 'updateCollabPolicies'> };

export function PolicyEditor({ departmentId: id, runtime }: Props) {
  const { t } = useI18n();
  const [snapshot, setSnapshot] = React.useState<PolicySnapshot | null>(null);
  const [draft, setDraft] = React.useState(defaults);
  const [status, setStatus] = React.useState<'loading' | 'ready' | 'saving' | 'saved' | 'failed' | 'conflict'>('loading');
  const generation = React.useRef(0);
  const read = React.useCallback(async (keepDraft = false) => {
    const ticket = ++generation.current;
    setStatus('loading');
    setSnapshot(null);
    try {
      const current = await runtime.listCollabPolicies(id);
      if (generation.current !== ticket) return;
      const policies = current.policies.filter(p => p.department_id === id);
      setSnapshot({ ...current, policies });
      if (!keepDraft) setDraft(selectRule(policies, 'dev', 'qa'));
      setStatus(keepDraft ? 'conflict' : 'ready');
    } catch {
      if (generation.current === ticket) setStatus('failed');
    }
  }, [id, runtime]);

  React.useEffect(() => {
    void read();
    const reload = () => void read();
    window.addEventListener('online', reload);
    return () => {
      generation.current++;
      window.removeEventListener('online', reload);
    };
  }, [read]);

  const policies = snapshot?.policies ?? [];
  const choose = (source: string, target: string) => {
    setDraft(selectRule(policies, source, target));
    setStatus('ready');
  };
  const valid = numeric.every(([field,,, min]) => Number.isSafeInteger(draft[field]) && draft[field] >= min);
  const busy = status === 'saving' || status === 'loading';
  const save = async () => {
    if (!snapshot?.etag || busy || !valid) return;
    const ticket = ++generation.current;
    setStatus('saving');
    try {
      const next = await runtime.updateCollabPolicies(id, [{
        ...draft, source_job_code: draft.source_job_code.trim(), target_job_code: draft.target_job_code.trim(),
      }], snapshot.etag);
      if (ticket !== generation.current) return;
      setSnapshot({ ...next, policies: next.policies.filter(p => p.department_id === id) });
      setStatus('saved');
    } catch (err) {
      if (ticket !== generation.current) return;
      if (/HTTP 412|stale_policy_revision/.test(String(err))) return read(true);
      setSnapshot(null);
      setDraft(defaults);
      setStatus('failed');
    }
  };

  return (
    <div className="sand-dept-projects-section sand-collab-policy" data-testid={`dept-collab-matrix-${id}`}>
      <h4>{t('botCollab.matrixSectionTitle')}</h4>
      {snapshot && <p className="sand-hint">{!snapshot.etag ? t('botCollab.policyLegacy')
        : snapshot.mode === 'enforce' ? t('botCollab.policyEnforce')
        : snapshot.mode === 'observe' ? t('botCollab.policyObserve') : t('botCollab.policyOff')}</p>}
      {snapshot && !policies.length && <p className="sand-hint">{t('botCollab.matrixEmpty')}</p>}
      <div className="sand-collab-list">
        {policies.map(rule => (
          <button type="button" key={JSON.stringify([rule.source_job_code, rule.target_job_code])}
            className="sand-collab-thread-row" disabled={busy}
            data-active={rule.source_job_code === draft.source_job_code.trim().toLowerCase() && rule.target_job_code === draft.target_job_code.trim().toLowerCase()}
            data-testid={`collab-policy-row-${rule.source_job_code}-${rule.target_job_code}`}
            onClick={() => choose(rule.source_job_code, rule.target_job_code)}>
            <span>
              <strong>{rule.source_job_code} → {rule.target_job_code}</strong>
              <small>{numeric.map(([field,, key]) => `${t(`botCollab.${key}`)} ${rule[field]}`).join(' · ')}</small>
            </span>
            <span className="sand-workspace-meta-row">
              <span className="sand-tool-pill">{rule.allowed ? t('botCollab.allowedLabel') : t('botCollab.policyBlocked')}</span>
              {rule.allow_service_trigger && <span className="sand-tool-pill">{t('botCollab.serviceTriggerLabel')}</span>}
            </span>
          </button>
        ))}
      </div>
      {snapshot?.etag && <>
        <div className="sand-collab-matrix-grid" onChange={() => { if (status === 'saved') setStatus('ready'); }}>
          <CardField label={t('botCollab.sourceJobLabel')}>
            <input disabled={busy} data-testid={`collab-src-input-${id}`} value={draft.source_job_code}
              onChange={e => choose(e.target.value, draft.target_job_code)} />
          </CardField>
          <CardField label={t('botCollab.targetJobLabel')}>
            <input disabled={busy} data-testid={`collab-dst-input-${id}`} value={draft.target_job_code}
              onChange={e => choose(draft.source_job_code, e.target.value)} />
          </CardField>
          {numeric.map(([field, slug, key, min]) => (
            <CardField key={field} label={t(`botCollab.${key}`)}>
              <input type="number" min={min} step={1} disabled={busy} data-testid={`collab-${slug}-input-${id}`}
                value={Number.isNaN(draft[field]) ? '' : draft[field]}
                onChange={e => setDraft({ ...draft, [field]: e.target.valueAsNumber })} />
            </CardField>
          ))}
        </div>
        <div className="sand-admin-card__actions" onChange={() => { if (status === 'saved') setStatus('ready'); }}>
          {([['allowed', 'allowed', 'allowedLabel'], ['allow_service_trigger', 'service', 'serviceTriggerLabel']] as const).map(([field, slug, key]) => (
            <label key={field} className="sand-collab-check">
              <input type="checkbox" disabled={busy} data-testid={`collab-${slug}-check-${id}`}
                checked={draft[field]} onChange={e => setDraft({ ...draft, [field]: e.target.checked })} />
              <span>{t(`botCollab.${key}`)}</span>
            </label>
          ))}
          <button type="button" className="sand-btn" data-size="sm" data-variant="primary"
            data-testid={`collab-policy-save-btn-${id}`}
            disabled={busy || !valid || !draft.source_job_code.trim() || !draft.target_job_code.trim()} onClick={() => void save()}>
            {status === 'saving' ? t('botCollab.savingPolicy') : t('botCollab.savePolicyBtn')}
          </button>
          {status === 'saved' && <span role="status" className="sand-tool-status" data-testid={`collab-policy-saved-${id}`}>{t('botCollab.policySaved')}</span>}
        </div>
        {!valid && <p role="alert">{t('botCollab.policyInvalid')}</p>}
        {status === 'conflict' && <p role="alert">{t('botCollab.policyConflict')}</p>}
      </>}
      {status === 'failed' && <div role="alert">
        {t('botCollab.policyFailed')}
        <button type="button" className="sand-btn" onClick={() => void read()}>{t('botCollab.policyReload')}</button>
      </div>}
    </div>
  );
}
