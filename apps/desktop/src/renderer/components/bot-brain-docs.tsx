import React from 'react';
import type { MemoryCandidate, AgentProfile, BotMarkdownDocView } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState, useSessionTranscript } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { CardDialog } from './card-field.js';
import { Icon } from './icons.js';
import { MarkdownContent } from './markdown-content.js';
import { MemoryImportPanel } from '../views/modals/memory-import-panel.js';

type DocKind = 'soul' | 'memory';
type DocMode = 'preview' | 'edit' | 'source';

export const docFilename = (kind: DocKind) => (kind === 'soul' ? 'SOUL.md' : 'MEMORY.md');

export const brainSectionMeta = (
  kind: AgentProfile['kind'],
  t: ReturnType<typeof useI18n>['t'],
): { title: string; subtitle: string } => {
  if (kind === 'group') {
    return { title: t('brainDocs.brainGroupTitle'), subtitle: t('brainDocs.brainGroupSubtitle') };
  }
  if (kind === 'team_bot') {
    return { title: t('brainDocs.brainTeamTitle'), subtitle: t('brainDocs.brainTeamSubtitle') };
  }
  return {
    title: t('brainDocs.brainPersonalTitle'),
    subtitle: t('brainDocs.brainPersonalSubtitle'),
  };
};

export const brainGovernanceHint = (
  kind: AgentProfile['kind'],
  canEdit: boolean,
  t: ReturnType<typeof useI18n>['t'],
): string => {
  if (!canEdit) return t('brainDocs.brainGovernanceReadonly');
  if (kind === 'group') return t('brainDocs.brainGovernanceGroup');
  if (kind === 'team_bot') return t('brainDocs.brainGovernanceTeam');
  return t('brainDocs.brainGovernancePersonal');
};

export const brainMemorySubtitle = (
  kind: AgentProfile['kind'],
  t: ReturnType<typeof useI18n>['t'],
): string => {
  if (kind === 'group') return t('brainDocs.brainMemorySubtitleGroup');
  if (kind === 'team_bot') return t('brainDocs.brainMemorySubtitleTeam');
  return t('brainDocs.brainMemorySubtitlePersonal');
};

export const BotBrainDocsCards: React.FC<{
  agent: AgentProfile;
  refreshTrigger?: number | string;
  refreshKey?: number | string;
}> = ({ agent, refreshTrigger, refreshKey }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, locale } = useI18n();
  const transcript = useSessionTranscript(state.selectedSessionId);
  const [soulDoc, setSoulDoc] = React.useState<BotMarkdownDocView | null>(null);
  const [memoryDoc, setMemoryDoc] = React.useState<BotMarkdownDocView | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [loading, setLoading] = React.useState(true);
  const [nonce, setNonce] = React.useState(0);
  const previousTurnActive = React.useRef(Boolean(transcript?.turnActive));

  React.useEffect(() => {
    if (previousTurnActive.current && !transcript?.turnActive) {
      setNonce((n) => n + 1);
    }
    previousTurnActive.current = Boolean(transcript?.turnActive);
  }, [transcript?.turnActive]);

  React.useEffect(() => {
    const onBrainDocsChanged = (event: Event) => {
      const detail = (event as CustomEvent<{ agentId?: string }>).detail;
      if (detail?.agentId === agent.id) setNonce((n) => n + 1);
    };
    window.addEventListener('ea:brain-docs-changed', onBrainDocsChanged);
    return () => window.removeEventListener('ea:brain-docs-changed', onBrainDocsChanged);
  }, [agent.id]);

  React.useEffect(() => {
    setSoulDoc(null);
    setMemoryDoc(null);
    setLoading(true);
  }, [agent.id]);

  React.useEffect(() => {
    let cancelled = false;
    setError(null);
    void Promise.all([
      runtime.mainRpc.getBotSoulDoc({ agentId: agent.id }),
      runtime.mainRpc.getBotMemoryDoc({ agentId: agent.id }),
    ])
      .then(([soul, memory]) => {
        if (cancelled) return;
        setSoulDoc(soul);
        setMemoryDoc(memory);
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [agent.id, agent.updated_at_ms, refreshTrigger, refreshKey, nonce, runtime, state.stateRevisions.memories, state.stateRevisions.soul, state.stateRevisions.byAgent[agent.id]]);

  const meta = brainSectionMeta(agent.kind, t);
  const card = (
    kind: DocKind,
    doc: BotMarkdownDocView | null,
    icon: 'file-code' | 'brain',
  ) => (
    <button
      type="button"
      className="sand-brain-card sand-brain-doc-card"
      data-testid={`brain-card-${kind}`}
      onClick={() => runtime.openModal({ kind: 'brain-doc', agentId: agent.id, docKind: kind })}
      aria-label={`${docFilename(kind)} ${agent.handle}`}
    >
      <div className="sand-brain-card__head">
        <span className="sand-brain-card__icon">
          <Icon name={icon} size="sm" />
        </span>
        <code className="sand-brain-card__filename">{docFilename(kind)}</code>
        {kind === 'memory' && doc && (
          <span className="sand-brain-card__version sand-brain-doc-badge">
            {t('brainDocs.brainEntriesVersion', {
              count: String(doc.entry_count),
              version: String(doc.memory_version ?? 1),
            })}
          </span>
        )}
        <span className="sand-brain-card__access sand-brain-doc-badge" data-editable={doc?.can_edit ?? false}>
          {doc?.can_edit ? t('brainDocs.brainEditable') : t('brainDocs.brainReadonly')}
        </span>
      </div>
      <div className="sand-brain-card__subtitle">
        {kind === 'soul' ? t('brainDocs.brainSoulSubtitle') : brainMemorySubtitle(agent.kind, t)}
      </div>
      <p className="sand-brain-card__preview">
        {doc?.preview_excerpt || (loading ? t('brainDocs.brainLoading') : t('brainDocs.brainEmpty'))}
      </p>
      <div className="sand-brain-card__hint">
        {locale === 'zh-CN' && doc?.governance_hint
          ? doc.governance_hint
          : brainGovernanceHint(agent.kind, doc?.can_edit ?? false, t)}
      </div>
    </button>
  );

  return (
    <div className="sand-brain-docs" data-agent-kind={agent.kind}>
      <div className="sand-brain-docs__header">
        <div>
          <strong>{meta.title}</strong>
          <span>{meta.subtitle}</span>
        </div>
      </div>
      {error && (
        <div className="sand-brain-docs__error" role="alert">
          {t('brainDocs.brainLoadError', { error })}
        </div>
      )}
      <div className="sand-brain-cards sand-brain-docs-grid">
        {card('soul', soulDoc, 'file-code')}
        {card('memory', memoryDoc, 'brain')}
      </div>
    </div>
  );
};

export const SoulMemoryDocModal: React.FC<{
  agent: AgentProfile;
  kind: DocKind;
  initialDoc?: BotMarkdownDocView;
  onClose: () => void;
  onSaved?: (doc: BotMarkdownDocView) => void;
}> = ({ agent, kind, initialDoc, onClose, onSaved }) => {
  const runtime = useAppRuntime();
  const { t, locale, formatNumber } = useI18n();
  const [doc, setDoc] = React.useState(initialDoc ?? null);
  const [draft, setDraft] = React.useState(initialDoc?.markdown ?? '');
  const [mode, setMode] = React.useState<DocMode>('preview');
  const [saving, setSaving] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [saved, setSaved] = React.useState(false);
  const [copied, setCopied] = React.useState(false);
  const [dreaming, setDreaming] = React.useState(false);
  const [importOpen, setImportOpen] = React.useState(false);
  const [importNotice, setImportNotice] = React.useState<{ facts: number; skipped: number }>();
  const dirty = draft !== doc?.markdown;
  const editable = doc?.can_edit === true;
  const [reviewing,setReviewing]=React.useState(false);
  const [rows,setRows]=React.useState<MemoryCandidate[]>();
  const working = saving || dreaming || reviewing;
  async function review(row?:MemoryCandidate){
    if (!editable || dirty || working) return;
    setReviewing(true);
    setError(null);
    try {
      const next=await runtime.mainRpc.manageMemoryIsolation({
        agentId:agent.id, action:row ? row.isolated ? 'restore':'isolate':'preview',
        ...(row && {id:row.id,revision:row.revision}),
      });
      setRows(next);
      if(row){
        runtime.handleAgentStateChanged(agent.id,['memoryDoc','memoryFacts','teamSummary']);
        const fresh=await runtime.mainRpc.getBotMemoryDoc({agentId:agent.id});
        setDoc(fresh);
        setDraft(fresh.markdown);
      }
    } catch {
      setRows(undefined);
      setError(t('brainDocs.reviewError'));
    } finally {setReviewing(false);}
  }

  React.useEffect(() => {
    if (initialDoc) return;
    let cancelled = false;
    const fetchDoc = kind === 'soul' ? runtime.mainRpc.getBotSoulDoc : runtime.mainRpc.getBotMemoryDoc;
    void fetchDoc({ agentId: agent.id })
      .then((fresh) => {
        if (cancelled) return;
        setDoc(fresh);
        setDraft(fresh.markdown);
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [agent.id, kind, initialDoc, runtime]);

  // Never replace a draft with an incoming chat update. The store checks
  // the loaded version again when saving, including after a missed event.
  React.useEffect(() => {
    if (kind !== 'memory' || !doc || dirty || working || importOpen) return;
    let sequence = 0;
    const changed = (event: Event) => {
      const detail = (event as CustomEvent<{ agentId: string; families: string[] }>).detail;
      if (detail?.agentId !== agent.id || !detail.families?.some(f => ['memoryDoc', 'memoryFacts', 'teamSummary'].includes(f))) return;
      const request = ++sequence;
      void runtime.mainRpc.getBotMemoryDoc({ agentId: agent.id }).then(fresh => {
        if (request !== sequence) return;
        setDoc(fresh);
        setDraft(fresh.markdown);
      }).catch(() => { /* Keep the last loaded version until the next refresh. */ });
    };
    window.addEventListener('ea:brain-docs-changed', changed);
    return () => {
      sequence++;
      window.removeEventListener('ea:brain-docs-changed', changed);
    };
  }, [agent.id, kind, doc, dirty, working, importOpen, runtime]);

  const save = React.useCallback(async () => {
    if (!editable || working) return;
    setSaving(true);
    setError(null);
    setSaved(false);
    try {
      const savedDoc =
        kind === 'soul'
          ? await runtime.mainRpc.putBotSoulDoc({ agentId: agent.id, markdown: draft })
          : await runtime.mainRpc.putBotMemoryDoc({
              agentId: agent.id, markdown: draft, expectedVersion: doc?.memory_version ?? undefined,
            });
      setDoc(savedDoc);
      setDraft(savedDoc.markdown);
      setSaved(true);
      onSaved?.(savedDoc);
      runtime.handleAgentStateChanged(
        agent.id,
        kind === 'soul' ? ['soulProfile', 'soulDoc'] : ['memoryFacts', 'teamSummary', 'memoryDoc'],
      );
      if (kind === 'soul') void runtime.refreshRosterAndSessions().catch(() => {});
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message.includes('memory_version_conflict') ? t('brainDocs.memoryConflict')
        : message.includes('invalid_private_section') ? t('brainDocs.memoryFormat') : message);
    } finally {
      setSaving(false);
    }
  }, [agent.id, doc?.memory_version, draft, editable, kind, onSaved, runtime, t, working]);

  async function dream() {
    if (!editable || dirty || working) return;
    setDreaming(true);
    setError(null);
    setSaved(false);
    try {
      await runtime.dreamAgentMemory(agent.id);
      const fresh = await runtime.mainRpc.getBotMemoryDoc({ agentId: agent.id });
      setDoc(fresh);
      setDraft(fresh.markdown);
      setMode('preview');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setDreaming(false);
    }
  }

  const copySource = async () => {
    try {
      await navigator.clipboard.writeText(draft);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  };

  if (!doc) {
    return (
      <CardDialog size="lg" onClose={onClose} title={docFilename(kind)}>
        <p role={error ? 'alert' : 'status'}>
          {error ? t('brainDocs.brainLoadError', { error }) : t('brainDocs.brainLoading')}
        </p>
      </CardDialog>
    );
  }

  return (
    <CardDialog
      size="lg"
      onClose={onClose}
      title={
        <span className="sand-brain-modal-title" data-testid="brain-doc-modal">
          <span className="sand-brain-modal-badge">{doc.filename}</span>
          <span>@{agent.handle}</span>
          <span className="sand-brain-governance">
            {locale === 'zh-CN' && doc.governance_hint
              ? doc.governance_hint
              : brainGovernanceHint(agent.kind, doc.can_edit, t)}
          </span>
        </span>
      }
      footer={
        <div className="sand-brain-modal-footer">
          <div className="sand-brain-status">
            {error && <span className="sand-brain-error">{t('brainDocs.brainSaveError', { error })}</span>}
            {!error && dirty && <span>{t('brainDocs.brainUnsaved')}</span>}
            {!error && saved && <span className="sand-brain-saved">{t('brainDocs.brainSaved')}</span>}
          </div>
          <div className="sand-brain-footer-actions">
            <button type="button" className="sand-btn" onClick={onClose}>
              {t('brainDocs.brainClose')}
            </button>
            {editable && mode === 'edit' && !importOpen && (
              <button
                type="button"
                className="sand-btn"
                data-variant="primary"
                disabled={working || !dirty}
                onClick={() => void save()}
              >
                {saving ? t('brainDocs.brainSaving') : t('brainDocs.brainSave')}
              </button>
            )}
          </div>
        </div>
      }
    >
      <div className="sand-brain-modal-body">
        <div className="sand-brain-toolbar">
          <div className="sand-brain-mode-tabs">
          <button type="button" aria-pressed={mode === 'preview'} data-active={mode === 'preview'}
            disabled={importOpen} onClick={() => setMode('preview')}>
            {t('brainDocs.brainPreview')}
          </button>
          {editable ? (
            <button type="button" aria-pressed={mode === 'edit'} data-active={mode === 'edit'}
              disabled={working || importOpen} onClick={() => setMode('edit')}>
              {t('brainDocs.brainEdit')}
            </button>
          ) : (
            <button type="button" data-active={mode === 'source'} onClick={() => setMode('source')}>
              {t('brainDocs.brainSourceReadonly')}
            </button>
          )}
          {!editable && (
            <span className="sand-brain-locked">
              <Icon name="shield" size="sm" />
              {t('brainDocs.brainLocked')}
            </span>
          )}
          </div>
          {kind === 'memory' && (
            <div className="sand-brain-memory-actions">
              {doc.memory_version != null && (
                <span className="sand-brain-doc-badge">
                  {t('brainDocs.brainEntriesVersion', {
                    count: formatNumber(doc.entry_count),
                    version: formatNumber(doc.memory_version),
                  })}
                </span>
              )}
              {editable && agent.kind === 'team_bot' && (
                <button type="button" className="sand-btn" data-size="sm" disabled={working || dirty}
                  onClick={() => void dream()}>
                  {t(dreaming ? 'brainDocs.brainDreaming' : 'brainDocs.brainDream')}
                </button>
              )}
              {editable && agent.kind === 'personal' && (
                <button type="button" className="sand-btn" data-size="sm" disabled={working || dirty || importOpen}
                  onClick={() => {
                    setImportNotice(undefined);
                    setImportOpen(true);
                    setMode('preview');
                  }}>
                  {t('brainDocs.brainImport')}
                </button>
              )}
            </div>
          )}
        </div>

        {kind==='memory' && editable && agent.kind!=='group' && !importOpen && mode==='preview' && (
          <details className="sand-reliability" data-testid="memory-review">
            <summary>{t('brainDocs.review')}</summary>
            <p>{t('brainDocs.reviewHint')}</p>
            <button type="button" className="sand-btn" data-size="sm" disabled={working || dirty}
              onClick={()=>void review()}>{t('brainDocs.scan')}</button>
            {rows?.length===0 && <span>{t('brainDocs.noCandidates')}</span>}
            {rows?.map((row,index)=><div key={row.id} className="sand-review-row">
              <span>{t(row.reason==='legacy_flush'?'brainDocs.legacy':'brainDocs.summaryCandidate')} · {new Date(row.updated_at_ms).toLocaleString(locale)} · {formatNumber(index+1)}</span>
              <button type="button" className="sand-btn" data-size="sm" disabled={working || dirty}
                onClick={()=>void review(row)}>{t(row.isolated?'brainDocs.restore':'brainDocs.isolate')}</button>
            </div>)}
          </details>
        )}
        {importOpen && (
          <MemoryImportPanel agentId={agent.id} onCancel={() => setImportOpen(false)}
            onImported={({ doc: updated, imported_fact_count, skipped_credential_count }) => {
              setDoc(updated);
              setDraft(updated.markdown);
              setImportOpen(false);
              setImportNotice({ facts: imported_fact_count, skipped: skipped_credential_count });
            }}
          />
        )}
        {importNotice && (
          <div className="sand-brain-saved" role="status">
            {t('tabs.memories.miSuccess', {
              facts: formatNumber(importNotice.facts),
              skipped: formatNumber(importNotice.skipped),
            })}
          </div>
        )}

        {!editable && (
          <div className="sand-brain-readonly-hint">
            <Icon name="shield" size="sm" />
            {t('brainDocs.brainReadonlyHint')}
          </div>
        )}

        {mode === 'preview' && (
          <div className="sand-brain-preview" data-testid="brain-doc-preview">
            <MarkdownContent content={doc.markdown} />
          </div>
        )}

        {mode === 'edit' && editable && (
          <div className="sand-brain-editor">
            <div className="sand-brain-editor__label">{t('brainDocs.brainSource')}</div>
            <textarea
              className="sand-brain-editor__textarea sand-brain-doc-modal-editor"
              data-testid="brain-doc-editor"
              value={draft}
              spellCheck={false}
              disabled={working}
              onChange={(e) => {
                setDraft(e.target.value);
                setSaved(false);
              }}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
                  e.preventDefault();
                  void save();
                }
              }}
            />
          </div>
        )}

        {mode === 'source' && !editable && (
          <div className="sand-brain-editor">
            <div className="sand-brain-editor__label">
              {t('brainDocs.brainSource')}
              <button type="button" className="sand-btn" data-size="sm" onClick={() => void copySource()}>
                {copied ? t('brainDocs.brainCopied') : t('brainDocs.brainCopy')}
              </button>
            </div>
            <textarea
              className="sand-brain-editor__textarea sand-brain-doc-modal-editor"
              data-testid="brain-doc-source"
              value={doc.markdown}
              readOnly
              spellCheck={false}
            />
          </div>
        )}
      </div>
    </CardDialog>
  );
};
