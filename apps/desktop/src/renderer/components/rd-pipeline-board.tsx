import React, { useEffect, useState } from 'react';
import type {
  AgentProfile,
  PinnedSharedSpecView,
  RdPipelineResult,
  RdPipelineRunView,
  SessionMeta,
  SharedReadResponse,
} from '../../shared/ea-types.js';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';

export interface RdPipelineBoardProps {
  activeAgent: AgentProfile;
  activeSession: SessionMeta | null;
  latestAssistantText?: string;
  departmentId?: string | null;
  isSystemAdmin: boolean;
  canManageDepartment: boolean;
  revisionTrigger: string;
  onPreviewShared?: (preview: SharedReadResponse) => void;
  onReloadPanels?: () => Promise<void>;
}

export function RdPipelineBoard({
  activeAgent,
  activeSession,
  latestAssistantText,
  departmentId,
  isSystemAdmin,
  canManageDepartment,
  revisionTrigger,
  onPreviewShared,
  onReloadPanels,
}: RdPipelineBoardProps) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const [result, setResult] = useState<RdPipelineResult | null>(null);
  const requestId = React.useRef(0);
  const status = result && !('error' in result) ? result : null;
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const [specSlug, setSpecSlug] = useState('');
  const [specDraft, setSpecDraft] = useState('');
  const [selectedSpecKey, setSelectedSpecKey] = useState<string>('');

  const [repo, setRepo] = useState('enterprise/core');
  const [branch, setBranch] = useState(
    activeSession?.task_branch || `bot/${activeAgent.handle || 'dev-engineer'}/delivery`,
  );
  const [prNumberRaw, setPrNumberRaw] = useState('');
  const [runDevStage, setRunDevStage] = useState(false);

  const [webhookSecret, setWebhookSecret] = useState('');
  const [giteaUrl, setGiteaUrl] = useState('');
  const [giteaToken, setGiteaToken] = useState('');

  useEffect(() => {
    if (activeSession?.task_branch) {
      setBranch(activeSession.task_branch);
    }
  }, [activeSession?.task_branch]);

  const refreshStatus = async () => {
    const id = ++requestId.current;
    try {
      const next = await runtime.getRdPipelineStatus({
        departmentId: departmentId ?? undefined,
        sessionId: activeSession?.session_id,
      });
      if (id !== requestId.current) return;
      setResult(next);
      if (!('error' in next) && next.pinned_specs.length > 0 && !selectedSpecKey) {
        const latest = next.pinned_specs[0];
        setSelectedSpecKey(`${latest.entry_id}@${latest.version}`);
      }
    } catch {
      if (id === requestId.current) setResult({ error: 'unavailable' });
    }
  };

  useEffect(() => {
    void refreshStatus();
    return () => { requestId.current++; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [departmentId, activeSession?.session_id, revisionTrigger]);

  const selectedSpec: PinnedSharedSpecView | undefined = status?.pinned_specs.find(
    (s) => `${s.entry_id}@${s.version}` === selectedSpecKey,
  ) ?? status?.pinned_specs[0];

  const sectionLabel = (sec: string) => {
    switch (sec) {
      case 'impact_map':
        return t('rdPipeline.sectionImpactMap');
      case 'exception_matrix':
        return t('rdPipeline.sectionExceptionMatrix');
      case 'acceptance_criteria':
        return t('rdPipeline.sectionAcceptance');
      default:
        return sec;
    }
  };

  const verdictLabel = (verdict: string) => {
    switch (verdict) {
      case 'ready_for_merge':
        return t('rdPipeline.verdictReadyForMerge');
      case 'changes_requested':
        return t('rdPipeline.verdictChangesRequested');
      case 'needs_review':
        return t('rdPipeline.verdictNeedsReview');
      case 'running':
        return t('rdPipeline.verdictRunning');
      case 'cancelled':
        return t('rdPipeline.verdictCancelled');
      case 'failed':
        return t('rdPipeline.verdictFailed');
      default:
        return verdict;
    }
  };

  const stageTitle = (stageId: string) => {
    switch (stageId) {
      case 'spec_pinned':
        return t('rdPipeline.stageSpecPinned');
      case 'dev_branch':
        return t('rdPipeline.stageDevBranch');
      case 'qa_gate':
        return t('rdPipeline.stageQaGate');
      case 'secops_gate':
        return t('rdPipeline.stageSecopsGate');
      case 'merge_verdict':
        return t('rdPipeline.stageMergeVerdict');
      default:
        return stageId;
    }
  };

  const stageStatusLabel = (st: string) => {
    switch (st) {
      case 'passed':
        return t('rdPipeline.stageStatusPassed');
      case 'blocked':
        return t('rdPipeline.stageStatusBlocked');
      case 'needs_review':
        return t('rdPipeline.stageStatusNeedsReview');
      case 'running':
        return t('rdPipeline.stageStatusRunning');
      case 'skipped':
        return t('rdPipeline.stageStatusSkipped');
      default:
        return t('rdPipeline.stageStatusPending');
    }
  };

  const handleBootstrap = async () => {
    if (busy || !status || status.ready || !canBootstrap) return;
    const id = ++requestId.current;
    setBusy(true);
    setNotice(null);
    try {
      const next = await runtime.bootstrapRdPipeline(departmentId ?? undefined);
      if (id !== requestId.current) return;
      setResult(next);
      if (!('error' in next)) await onReloadPanels?.();
    } catch {
      if (id === requestId.current) setResult({ error: 'initialization_failed' });
    } finally {
      setBusy(false);
    }
  };

  const handlePinSpec = async () => {
    if (!activeSession || !runtime.publishSessionRdSpec) return;
    setBusy(true);
    setNotice(null);
    try {
      const fallbackContent = specDraft.trim() || latestAssistantText?.trim() || undefined;
      const pinned = await runtime.publishSessionRdSpec({
        sessionId: activeSession.session_id,
        slug: specSlug.trim() || undefined,
        content: fallbackContent,
        department_id: status?.department_id ?? departmentId ?? undefined,
      });
      setSelectedSpecKey(`${pinned.entry_id}@${pinned.version}`);
      setSpecDraft('');
      setNotice(
        t('rdPipeline.specPinnedNotice', {
          path: pinned.path,
          version: String(pinned.version),
        }),
      );
      await refreshStatus();
      await onReloadPanels?.();
    } catch (err) {
      runtime.setError?.(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRunGate = async () => {
    const deptId = status?.department_id ?? departmentId;
    if (!deptId || !runtime.startRdPipelineRun) return;
    setBusy(true);
    setNotice(null);
    try {
      const parsedPr = prNumberRaw.trim() ? Number(prNumberRaw.trim()) : undefined;
      await runtime.startRdPipelineRun({
        departmentId: deptId,
        repo: repo.trim() || 'enterprise/core',
        branch: branch.trim() || 'bot/dev-engineer/delivery',
        session_id: activeSession?.session_id,
        pr_number: parsedPr && Number.isFinite(parsedPr) && parsedPr > 0 ? parsedPr : undefined,
        spec_entry_id: selectedSpec?.entry_id,
        spec_path: selectedSpec?.path,
        spec_version: selectedSpec?.version,
        run_dev_stage: runDevStage,
        trigger_source: 'branch_commit',
      });
      await refreshStatus();
      await onReloadPanels?.();
    } catch (err) {
      runtime.setError?.(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSaveWebhook = async () => {
    const deptId = status?.department_id ?? departmentId;
    if (!deptId || !runtime.configureRdWebhook) return;
    setBusy(true);
    setNotice(null);
    try {
      const res = await runtime.configureRdWebhook({
        departmentId: deptId,
        hmac_secret: webhookSecret.trim() || undefined,
        gitea_base_url: giteaUrl.trim() || undefined,
        gitea_access_token: giteaToken.trim() || undefined,
        auto_post_pr_review: true,
      });
      setWebhookSecret('');
      setGiteaToken('');
      setNotice(t('rdPipeline.webhookSavedNotice', { path: res.webhook_path }));
      await refreshStatus();
    } catch (err) {
      runtime.setError?.(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const canBootstrap = isSystemAdmin || (Boolean(departmentId) && canManageDepartment);
  if (!status) {
    const error = result && 'error' in result ? result.error : null;
    return (
      <section className="sand-collab-card sand-rd-board" data-testid="rd-pipeline-board">
        <strong>{t('rdPipeline.boardTitle')}</strong>
        <small role="status" className="sand-hint">
          {error ? t(`rdPipeline.${error}`) : t('rdPipeline.checking')}
        </small>
        {error && (
          <button
            type="button"
            className="sand-btn"
            data-size="sm"
            data-testid="rd-status-retry"
            onClick={() => { setResult(null); void refreshStatus(); }}
          >
            {t('rdPipeline.retryStatus')}
          </button>
        )}
      </section>
    );
  }
  const needsJobs = !status.ready && status.workflow_registered;
  const canAdminWebhook =
    isSystemAdmin || (Boolean(status?.department_id ?? departmentId) && canManageDepartment);
  const canPinFromSession =
    Boolean(activeSession) &&
    (Boolean(specDraft.trim()) || Boolean(latestAssistantText?.trim()) || activeSession !== null);

  return (
    <section className="sand-collab-card sand-rd-board" data-testid="rd-pipeline-board">
      <div className="sand-workspace-meta-row">
        <strong>{t('rdPipeline.boardTitle')}</strong>
        <span
          className="sand-tool-pill sand-rd-status-pill"
          data-ready={status?.ready ? 'true' : 'false'}
          data-testid="rd-pipeline-ready-pill"
        >
          {status?.ready
            ? t('rdPipeline.pipelineReadyBadge')
            : needsJobs
              ? t('rdPipeline.jobsMissingBadge')
              : t('rdPipeline.pipelineUnconfiguredBadge')}
        </span>
      </div>

      {needsJobs && <small className="sand-hint">{t('rdPipeline.jobsMissingHint')}</small>}
      {!status.ready && !needsJobs && canBootstrap && (
        <div className="sand-rd-bootstrap" data-testid="rd-bootstrap-box">
          <small className="sand-hint">{t(departmentId ? 'rdPipeline.registerHint' : 'rdPipeline.bootstrapHint')}</small>
          <button
            type="button"
            className="sand-btn"
            data-variant="primary"
            data-size="sm"
            data-testid="rd-bootstrap-btn"
            disabled={busy}
            onClick={() => void handleBootstrap()}
          >
            {busy ? t('rdPipeline.bootstrapping') : t('rdPipeline.bootstrapBtn')}
          </button>
        </div>
      )}

      <div className="sand-rd-section" data-testid="rd-specs-section">
        <div className="sand-workspace-meta-row">
          <span className="sand-rd-section-heading">{t('rdPipeline.specSectionTitle')}</span>
        </div>

        {activeSession && (
          <div className="sand-rd-pin-controls">
            <div className="sand-stagef-input-row">
              <input
                className="sand-input"
                data-testid="rd-spec-slug-input"
                placeholder={t('rdPipeline.specSlugPlaceholder')}
                value={specSlug}
                disabled={busy}
                onChange={(e) => setSpecSlug(e.target.value)}
              />
              <button
                type="button"
                className="sand-btn"
                data-variant="primary"
                data-size="sm"
                data-testid="rd-pin-spec-btn"
                disabled={busy || !canPinFromSession}
                onClick={() => void handlePinSpec()}
              >
                {busy ? t('rdPipeline.pinningSpec') : t('rdPipeline.pinSpecBtn')}
              </button>
            </div>
            <details className="sand-rd-details">
              <summary>{t('rdPipeline.specCustomToggle')}</summary>
              <textarea
                rows={4}
                className="sand-stagef-textarea"
                data-testid="rd-spec-content-input"
                placeholder={t('rdPipeline.specContentPlaceholder')}
                value={specDraft}
                disabled={busy}
                onChange={(e) => setSpecDraft(e.target.value)}
              />
            </details>
          </div>
        )}

        {!status || status.pinned_specs.length === 0 ? (
          <small className="sand-hint" data-testid="rd-specs-empty">
            {t('rdPipeline.noSpecsHint')}
          </small>
        ) : (
          <div className="sand-rd-spec-list" data-testid="rd-specs-list">
            {status.pinned_specs.slice(0, 5).map((spec) => {
              const key = `${spec.entry_id}@${spec.version}`;
              const isSelected = selectedSpec
                ? `${selectedSpec.entry_id}@${selectedSpec.version}` === key
                : false;
              return (
                <div
                  key={key}
                  className="sand-rd-spec-card"
                  data-selected={isSelected ? 'true' : 'false'}
                  data-testid={`rd-spec-item-${spec.entry_id}-v${spec.version}`}
                >
                  <div className="sand-workspace-meta-row">
                    <strong className="sand-rd-mono-path">
                      {spec.path} · v{spec.version}
                    </strong>
                    <code>{spec.digest.slice(0, 8)}</code>
                  </div>
                  <div className="sand-rd-tag-row">
                    {spec.sections.map((sec) => (
                      <span key={sec} className="sand-tool-pill">
                        {sectionLabel(sec)}
                      </span>
                    ))}
                    {spec.acceptance_criteria.length > 0 && (
                      <span className="sand-tool-pill">
                        {t('rdPipeline.acceptanceCountLabel', {
                          count: String(spec.acceptance_criteria.length),
                        })}
                      </span>
                    )}
                    {spec.task_id && (
                      <span className="sand-tool-pill" data-testid={`rd-spec-task-${spec.entry_id}`}>
                        {t('rdPipeline.linkedTaskLabel', { id: spec.task_id.slice(0, 10) })}
                      </span>
                    )}
                  </div>
                  <div className="sand-workspace-meta-row">
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`rd-select-spec-${spec.entry_id}-v${spec.version}`}
                      disabled={isSelected}
                      onClick={() => setSelectedSpecKey(key)}
                    >
                      {isSelected
                        ? t('rdPipeline.selectedForGateBadge')
                        : t('rdPipeline.selectForGateBtn')}
                    </button>
                    {onPreviewShared && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        data-testid={`rd-preview-spec-${spec.entry_id}-v${spec.version}`}
                        disabled={busy}
                        onClick={() => {
                          setBusy(true);
                          void runtime
                            .readSharedArtifactVersion?.(
                              spec.entry_id,
                              spec.version,
                              undefined,
                              activeSession?.session_id,
                            )
                            .then((res) => {
                              if (res) onPreviewShared(res);
                            })
                            .finally(() => setBusy(false));
                        }}
                      >
                        {t('botCollab.previewVersionBtn', { version: String(spec.version) })}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {status?.department_id && (
        <div className="sand-rd-section" data-testid="rd-gate-section">
          <div className="sand-workspace-meta-row">
            <span className="sand-rd-section-heading">{t('rdPipeline.gateSectionTitle')}</span>
            {status.webhook_configured && (
              <span className="sand-tool-pill" data-testid="rd-webhook-active-pill">
                {t('rdPipeline.webhookConfiguredBadge')}
              </span>
            )}
          </div>

          {status.ready && (
            <div className="sand-rd-trigger-box" data-testid="rd-gate-trigger-box">
              <div className="sand-stagef-input-row">
                <input
                  className="sand-input"
                  data-testid="rd-gate-repo-input"
                  placeholder={t('rdPipeline.repoPlaceholder')}
                  value={repo}
                  disabled={busy}
                  onChange={(e) => setRepo(e.target.value)}
                />
                <input
                  className="sand-input"
                  data-testid="rd-gate-pr-input"
                  placeholder={t('rdPipeline.prNumberPlaceholder')}
                  value={prNumberRaw}
                  disabled={busy}
                  onChange={(e) => setPrNumberRaw(e.target.value)}
                />
              </div>
              <div className="sand-stagef-input-row">
                <input
                  className="sand-input"
                  data-testid="rd-gate-branch-input"
                  placeholder={t('rdPipeline.branchPlaceholder')}
                  value={branch}
                  disabled={busy}
                  onChange={(e) => setBranch(e.target.value)}
                />
                <button
                  type="button"
                  className="sand-btn"
                  data-variant="primary"
                  data-size="sm"
                  data-testid="rd-run-gate-btn"
                  disabled={busy || !branch.trim()}
                  onClick={() => void handleRunGate()}
                >
                  {busy ? t('rdPipeline.runningGate') : t('rdPipeline.runGateBtn')}
                </button>
              </div>
              <label className="sand-collab-check">
                <input
                  type="checkbox"
                  data-testid="rd-include-dev-checkbox"
                  checked={runDevStage}
                  disabled={busy}
                  onChange={(e) => setRunDevStage(e.target.checked)}
                />
                <span>{t('rdPipeline.includeDevStageLabel')}</span>
              </label>
            </div>
          )}

          {canAdminWebhook && (
            <details className="sand-rd-details" data-testid="rd-webhook-details">
              <summary>{t('rdPipeline.webhookToggleTitle')}</summary>
              <div className="sand-rd-webhook-form">
                <input
                  type="password"
                  className="sand-input"
                  data-testid="rd-webhook-secret-input"
                  placeholder={t('rdPipeline.webhookSecretPlaceholder')}
                  value={webhookSecret}
                  disabled={busy}
                  onChange={(e) => setWebhookSecret(e.target.value)}
                />
                <input
                  className="sand-input"
                  data-testid="rd-gitea-url-input"
                  placeholder={t('rdPipeline.giteaUrlPlaceholder')}
                  value={giteaUrl}
                  disabled={busy}
                  onChange={(e) => setGiteaUrl(e.target.value)}
                />
                <input
                  type="password"
                  className="sand-input"
                  data-testid="rd-gitea-token-input"
                  placeholder={t('rdPipeline.giteaTokenPlaceholder')}
                  value={giteaToken}
                  disabled={busy}
                  onChange={(e) => setGiteaToken(e.target.value)}
                />
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="rd-save-webhook-btn"
                  disabled={busy || (!status.webhook_configured && webhookSecret.trim().length < 8)}
                  onClick={() => void handleSaveWebhook()}
                >
                  {t('rdPipeline.saveWebhookBtn')}
                </button>
              </div>
            </details>
          )}

          {notice && (
            <div className="sand-tool-status" role="status" data-testid="rd-pipeline-notice">
              {notice}
            </div>
          )}

          {status.recent_runs.length === 0 ? (
            <small className="sand-hint" data-testid="rd-runs-empty">
              {t('rdPipeline.runsEmptyHint')}
            </small>
          ) : (
            <div className="sand-rd-runs-list" data-testid="rd-runs-list">
              {status.recent_runs.slice(0, 5).map((run: RdPipelineRunView) => (
                <article
                  key={run.pipeline_id}
                  className="sand-rd-run-card"
                  data-verdict={run.verdict}
                  data-testid={`rd-pipeline-run-${run.pipeline_id}`}
                >
                  <div className="sand-workspace-meta-row">
                    <strong className="sand-rd-mono-path">
                      {run.repo} · {run.branch}
                    </strong>
                    <span
                      className="sand-rd-verdict-pill"
                      data-verdict={run.verdict}
                      data-testid={`rd-verdict-${run.pipeline_id}`}
                    >
                      {verdictLabel(run.verdict)}
                    </span>
                  </div>

                  <div className="sand-rd-tag-row">
                    <code>{run.target_commit_sha.slice(0, 8)}</code>
                    {run.pr_number != null && (
                      <span className="sand-tool-pill">
                        {t('rdPipeline.prRefLabel', { pr: String(run.pr_number) })}
                      </span>
                    )}
                    {run.pinned_spec && (
                      <span className="sand-tool-pill">
                        {run.pinned_spec.path}@v{run.pinned_spec.version}
                      </span>
                    )}
                    {run.gitea_review_event && (
                      <span
                        className="sand-tool-pill"
                        data-testid={`rd-gitea-review-${run.pipeline_id}`}
                      >
                        {t('rdPipeline.giteaSyncedBadge', { event: run.gitea_review_event })}
                      </span>
                    )}
                  </div>

                  <div className="sand-rd-stage-grid" data-testid={`rd-stages-${run.pipeline_id}`}>
                    {run.stages.map((stage) => (
                      <div
                        key={stage.stage_id}
                        className="sand-rd-stage-cell"
                        data-stage-status={stage.status}
                        data-testid={`rd-stage-${run.pipeline_id}-${stage.stage_id}`}
                      >
                        <div className="sand-rd-stage-head">
                          <span className="sand-rd-stage-dot" data-stage-status={stage.status} />
                          <strong>{stageTitle(stage.stage_id)}</strong>
                          <small>{stageStatusLabel(stage.status)}</small>
                        </div>
                        {stage.verified_evidence && (
                          <span className="sand-rd-verified-tag">
                            {t('rdPipeline.toolVerifiedBadge')}
                          </span>
                        )}
                        {stage.summary && (
                          <p className="sand-rd-stage-summary">{stage.summary}</p>
                        )}
                        {stage.findings.length > 0 && (
                          <ul className="sand-rd-findings">
                            {stage.findings.slice(0, 3).map((item, idx) => (
                              <li key={idx}>{sectionLabel(item)}</li>
                            ))}
                          </ul>
                        )}
                      </div>
                    ))}
                  </div>
                </article>
              ))}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
