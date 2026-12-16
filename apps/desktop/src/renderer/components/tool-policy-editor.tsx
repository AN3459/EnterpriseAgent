import React, { useEffect, useMemo, useRef, useState } from 'react';
import type {
  EffectiveToolItem,
  ToolCatalogEntry,
  ToolProfilePreviewResponse,
  ToolRiskLevel,
  ToolSelectionMode,
} from '../../shared/ea-types.js';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import type { MessageKey } from '../i18n/index.js';
import { SearchField } from './card-field.js';

export interface ToolPolicyDraft {
  selection_mode: ToolSelectionMode;
  allowed_tools: string[];
  denied_tools: string[];
  change_reason: string;
}

export interface ToolPolicyEditorProps {
  agentId?: string | null;
  departmentId?: string | null;
  jobCode?: string | null;
  skillNames?: string[];
  readOnly?: boolean;
  allowInherit?: boolean;
  initialSelectionMode: ToolSelectionMode;
  initialAllowedTools: string[];
  initialDeniedTools?: string[];
  initialRevision?: number;
  ceilingTools?: string[] | null;
  effectiveItems?: EffectiveToolItem[];
  sourceLabel?: string;
  showReasonInput?: boolean;
  hideActionFooter?: boolean;
  testIdPrefix?: string;
  onDraftChange?: (draft: ToolPolicyDraft) => void;
  onSave?: (draft: ToolPolicyDraft & { expected_revision?: number }) => Promise<void>;
  onRestoreInherited?: () => Promise<void>;
}

const RISK_LABEL_KEY: Record<ToolRiskLevel, MessageKey> = {
  read_only: 'toolsPolicy.riskReadOnly',
  network: 'toolsPolicy.riskNetwork',
  workspace_write: 'toolsPolicy.riskWorkspaceWrite',
  shell_exec: 'toolsPolicy.riskShellExec',
  external_action: 'toolsPolicy.riskExternalAction',
  governance: 'toolsPolicy.riskGovernance',
};

const GROUP_LABEL_KEY: Record<string, MessageKey> = {
  workspace_read: 'toolsPolicy.groupWorkspaceRead',
  workspace_write: 'toolsPolicy.groupWorkspaceWrite',
  execution: 'toolsPolicy.groupExecution',
  pty: 'toolsPolicy.groupPty',
  office: 'toolsPolicy.groupOffice',
  network_security: 'toolsPolicy.groupNetworkSecurity',
  memory_soul: 'toolsPolicy.groupMemorySoul',
  skills: 'toolsPolicy.groupSkills',
  automation_notify: 'toolsPolicy.groupAutomationNotify',
  orchestration: 'toolsPolicy.groupOrchestration',
  mcp: 'toolsPolicy.groupMcp',
  bot_collab: 'toolsPolicy.groupBotCollab',
  other: 'toolsPolicy.groupOther',
};

const EMPTY_STRINGS: string[] = [];
const EMPTY_ITEMS: EffectiveToolItem[] = [];

function formatDelta(val: number, unit: string): string {
  const sign = val > 0 ? '+' : '';
  return `${sign}${val} ${unit}`;
}

export const ToolPolicyEditor: React.FC<ToolPolicyEditorProps> = ({
  agentId = null,
  departmentId = null,
  jobCode = null,
  skillNames = EMPTY_STRINGS,
  readOnly = false,
  allowInherit = true,
  initialSelectionMode,
  initialAllowedTools,
  initialDeniedTools = EMPTY_STRINGS,
  initialRevision,
  ceilingTools = null,
  effectiveItems = EMPTY_ITEMS,
  sourceLabel,
  showReasonInput = true,
  hideActionFooter = false,
  testIdPrefix = 'tool-policy',
  onDraftChange,
  onSave,
  onRestoreInherited,
}) => {
  const runtime = useAppRuntime();
  const { t } = useI18n();

  const [catalog, setCatalog] = useState<ToolCatalogEntry[]>([]);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [selectionMode, setSelectionMode] = useState<ToolSelectionMode>(initialSelectionMode);
  const [allowedTools, setAllowedTools] = useState<string[]>(initialAllowedTools);
  const [deniedTools, setDeniedTools] = useState<string[]>(initialDeniedTools);
  const [changeReason, setChangeReason] = useState('');
  const [searchQuery, setSearchQuery] = useState('');
  const [groupFilter, setGroupFilter] = useState<string>('all');
  const [riskFilter, setRiskFilter] = useState<string>('all');
  const [selectionFilter, setSelectionFilter] = useState<'all' | 'selected' | 'unselected'>('all');
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [preview, setPreview] = useState<ToolProfilePreviewResponse | null>(null);
  const [saving, setSaving] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  const onDraftChangeRef = useRef(onDraftChange);
  onDraftChangeRef.current = onDraftChange;

  const initKey = JSON.stringify([
    agentId,
    departmentId,
    jobCode,
    initialRevision,
    initialSelectionMode,
    initialAllowedTools,
    initialDeniedTools,
  ]);
  const skillNamesKey = skillNames.join(',');

  useEffect(() => {
    setSelectionMode(initialSelectionMode);
    setAllowedTools(initialAllowedTools);
    setDeniedTools(initialDeniedTools);
    setStatusMsg(null);
    setErrorMsg(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initKey]);

  useEffect(() => {
    let cancelled = false;
    void runtime
      .getToolCatalog?.()
      .then((rows) => {
        if (!cancelled) {
          setCatalog(rows ?? []);
          setCatalogError(null);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setCatalogError(err instanceof Error ? err.message : String(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [runtime]);

  useEffect(() => {
    onDraftChangeRef.current?.({
      selection_mode: selectionMode,
      allowed_tools: allowedTools,
      denied_tools: deniedTools,
      change_reason: changeReason,
    });
  }, [selectionMode, allowedTools, deniedTools, changeReason]);

  const ceilingSet = useMemo(
    () => (ceilingTools ? new Set(ceilingTools) : null),
    [ceilingTools],
  );

  const effectiveByTool = useMemo(() => {
    const map = new Map<string, EffectiveToolItem>();
    for (const item of preview?.items ?? effectiveItems) {
      map.set(item.tool_id, item);
    }
    return map;
  }, [preview, effectiveItems]);

  const activeToolSet = useMemo(() => {
    if (selectionMode === 'inherit') {
      const base = ceilingTools ?? catalog.map((c) => c.id);
      const denied = new Set(deniedTools);
      return new Set(base.filter((id) => !denied.has(id)));
    }
    return new Set(allowedTools);
  }, [selectionMode, ceilingTools, catalog, deniedTools, allowedTools]);

  useEffect(() => {
    let cancelled = false;
    const handle = setTimeout(() => {
      if (!runtime.previewToolProfile) return;
      void runtime
        .previewToolProfile({
          agent_id: agentId,
          department_id: departmentId,
          job_code: jobCode,
          selection_mode: selectionMode,
          allowed_tools: allowedTools,
          denied_tools: deniedTools,
          skill_names: skillNames,
        })
        .then((res) => {
          if (!cancelled) setPreview(res);
        })
        .catch(() => {});
    }, 60);
    return () => {
      cancelled = true;
      clearTimeout(handle);
    };
  }, [runtime, agentId, departmentId, jobCode, selectionMode, allowedTools, deniedTools, skillNamesKey]);

  const dirty = useMemo(() => {
    if (selectionMode !== initialSelectionMode) return true;
    const a1 = [...allowedTools].sort().join(',');
    const a2 = [...initialAllowedTools].sort().join(',');
    const d1 = [...deniedTools].sort().join(',');
    const d2 = [...initialDeniedTools].sort().join(',');
    return a1 !== a2 || d1 !== d2;
  }, [selectionMode, allowedTools, deniedTools, initialSelectionMode, initialAllowedTools, initialDeniedTools]);

  const groupsList = useMemo(() => {
    const seen = new Set<string>();
    for (const entry of catalog) seen.add(entry.group_id);
    return Array.from(seen);
  }, [catalog]);

  const filteredByGroup = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const map = new Map<string, ToolCatalogEntry[]>();
    for (const entry of catalog) {
      if (groupFilter !== 'all' && entry.group_id !== groupFilter) continue;
      if (riskFilter !== 'all' && entry.risk !== riskFilter) continue;
      const isSelected = activeToolSet.has(entry.id);
      if (selectionFilter === 'selected' && !isSelected) continue;
      if (selectionFilter === 'unselected' && isSelected) continue;
      if (q) {
        const display = t(entry.label_key as MessageKey).toLowerCase();
        const desc = t(entry.description_key as MessageKey).toLowerCase();
        if (
          !entry.id.toLowerCase().includes(q) &&
          !display.includes(q) &&
          !desc.includes(q)
        ) {
          continue;
        }
      }
      const bucket = map.get(entry.group_id) ?? [];
      bucket.push(entry);
      map.set(entry.group_id, bucket);
    }
    return map;
  }, [catalog, groupFilter, riskFilter, selectionFilter, activeToolSet, searchQuery, t]);

  const toggleTool = (toolId: string) => {
    if (readOnly) return;
    if (ceilingSet && !ceilingSet.has(toolId)) return;
    setStatusMsg(null);
    setErrorMsg(null);
    if (selectionMode === 'inherit') {
      // Materialize resolved selection into explicit edits without silently dropping siblings.
      const nextSet = new Set(activeToolSet);
      if (nextSet.has(toolId)) nextSet.delete(toolId);
      else nextSet.add(toolId);
      setSelectionMode('explicit');
      setDeniedTools([]);
      setAllowedTools(Array.from(nextSet));
      return;
    }
    setAllowedTools((prev) =>
      prev.includes(toolId) ? prev.filter((id) => id !== toolId) : [...prev, toolId],
    );
  };

  const quickAddMissingTools = (missing: string[]) => {
    if (readOnly) return;
    const addable = missing.filter((id) => !ceilingSet || ceilingSet.has(id));
    if (addable.length === 0) return;
    const base = selectionMode === 'inherit' ? Array.from(activeToolSet) : [...allowedTools];
    const merged = Array.from(new Set([...base, ...addable]));
    setSelectionMode('explicit');
    setDeniedTools([]);
    setAllowedTools(merged);
  };

  const handleSave = async () => {
    if (!onSave || readOnly || saving) return;
    setSaving(true);
    setErrorMsg(null);
    setStatusMsg(null);
    try {
      await onSave({
        selection_mode: selectionMode,
        allowed_tools: allowedTools,
        denied_tools: deniedTools,
        change_reason: changeReason.trim() || t('toolsPolicy.defaultReason'),
        expected_revision: initialRevision,
      });
      setStatusMsg(t('toolsPolicy.savedSuccess'));
      setChangeReason('');
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRestore = async () => {
    if (readOnly || saving) return;
    setErrorMsg(null);
    setStatusMsg(null);
    if (onRestoreInherited) {
      setSaving(true);
      try {
        await onRestoreInherited();
        setSelectionMode('inherit');
        setAllowedTools([]);
        setDeniedTools([]);
        setStatusMsg(t('toolsPolicy.restoredInherited'));
      } catch (err) {
        setErrorMsg(err instanceof Error ? err.message : String(err));
      } finally {
        setSaving(false);
      }
      return;
    }
    setSelectionMode('inherit');
    setAllowedTools([]);
    setDeniedTools([]);
  };

  const blockedReasonLabel = (reason?: string | null) => {
    if (!reason) return null;
    if (reason === 'revoked_by_live_policy') return t('toolsPolicy.blockedRevokedLive');
    if (reason === 'disabled_by_policy') return t('toolsPolicy.blockedDisabled');
    if (reason === 'blocked_in_plan_mode') return t('toolsPolicy.blockedPlanMode');
    if (reason === 'no_mcp_server_connected') return t('toolsPolicy.blockedNoMcp');
    return reason;
  };

  return (
    <div className="sand-tool-policy-editor" data-testid={`${testIdPrefix}-editor`}>
      <div className="sand-tool-policy-header">
        <div className="sand-tool-policy-meta">
          {sourceLabel && (
            <span className="sand-tool-pill" data-testid={`${testIdPrefix}-source`}>
              {t('toolsPolicy.sourceLabel')}: {sourceLabel}
            </span>
          )}
          {allowInherit && (
            <div className="sand-tool-mode-switch" role="group" aria-label={t('toolsPolicy.modeLabel')}>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-variant={selectionMode === 'inherit' ? 'primary' : 'default'}
                data-testid={`${testIdPrefix}-mode-inherit`}
                disabled={readOnly || saving}
                onClick={() => {
                  setSelectionMode('inherit');
                  setAllowedTools([]);
                  setDeniedTools([]);
                }}
              >
                {t('toolsPolicy.modeInherit')}
              </button>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-variant={selectionMode === 'explicit' ? 'primary' : 'default'}
                data-testid={`${testIdPrefix}-mode-explicit`}
                disabled={readOnly || saving}
                onClick={() => {
                  if (selectionMode === 'inherit') {
                    setSelectionMode('explicit');
                    setAllowedTools(Array.from(activeToolSet));
                    setDeniedTools([]);
                  }
                }}
              >
                {t('toolsPolicy.modeExplicit')}
              </button>
            </div>
          )}
          {readOnly && (
            <span className="sand-tool-pill" data-testid={`${testIdPrefix}-readonly-badge`}>
              {t('toolsPolicy.readOnlyNotice')}
            </span>
          )}
        </div>

        {preview && (
          <div className="sand-tool-preview-card" data-testid={`${testIdPrefix}-preview`}>
            <div className="sand-tool-preview-row">
              <strong>
                {t('toolsPolicy.previewCount', {
                  proposed: String(preview.proposed_tool_count),
                  current: String(preview.current_tool_count),
                })}
              </strong>
              <span>
                {t('toolsPolicy.previewBytes', {
                  bytes: String(preview.proposed_schema_bytes),
                  delta: formatDelta(preview.delta_schema_bytes, 'B'),
                })}
              </span>
              <span>
                {t('toolsPolicy.previewTokens', {
                  tokens: String(preview.proposed_estimated_tokens),
                  delta: formatDelta(preview.delta_estimated_tokens, 'tok'),
                })}
              </span>
            </div>
            <small>
              <span data-testid="provider-estimate">{t('stageF.estimate', {
                provider: preview.provider_kind ?? '—', model: preview.model,
              })}</span><br />
              {t('toolsPolicy.previewBreakdown', {
                tools: String(preview.breakdown.tool_definitions_tokens),
                prompt: String(preview.breakdown.static_prompt_tokens),
                skills: String(preview.breakdown.skills_prompt_tokens),
                sessions: String(preview.affected_session_count),
              })}{' '}
              · {t(preview.effective_timing_note_key as MessageKey)}
            </small>
          </div>
        )}
      </div>

      {preview && preview.warnings.length > 0 && (
        <div className="sand-tool-warnings" data-testid={`${testIdPrefix}-warnings`} role="status">
          {preview.warnings.map((w, idx) => {
            const missingTools = w.missing_tools ?? [];
            const affectedSkills = w.affected_skills ?? [];
            const suggestList =
              w.suggested_add_tool === 'pty_exec_or_open'
                ? ['pty_exec_or_open', 'pty_send_input', 'pty_snapshot', 'pty_kill']
                : missingTools.filter((id) => catalog.some((c) => c.id === id));
            const addable = suggestList.some((id) => !ceilingSet || ceilingSet.has(id));
            return (
              <div key={`${w.code}-${affectedSkills.join(',')}-${idx}`} className="sand-tool-warning-row">
                <span>
                  {t(w.message_key as MessageKey, {
                    skills: affectedSkills.join(', '),
                    tools: missingTools.join(', '),
                  })}
                </span>
                {!readOnly && suggestList.length > 0 && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid={`${testIdPrefix}-quick-add-${idx}`}
                    disabled={!addable || saving}
                    onClick={() => quickAddMissingTools(suggestList)}
                  >
                    {t('toolsPolicy.quickAddTools')}
                  </button>
                )}
              </div>
            );
          })}
        </div>
      )}

      <div className="sand-tool-filters">
        <SearchField
          label={t('toolsPolicy.searchPlaceholder')}
          value={searchQuery}
          onChange={setSearchQuery}
        />
        <select
          aria-label={t('toolsPolicy.filterGroup')}
          data-testid={`${testIdPrefix}-filter-group`}
          value={groupFilter}
          onChange={(e) => setGroupFilter(e.target.value)}
        >
          <option value="all">{t('toolsPolicy.filterAllGroups')}</option>
          {groupsList.map((gid) => (
            <option key={gid} value={gid}>
              {GROUP_LABEL_KEY[gid] ? t(GROUP_LABEL_KEY[gid]) : gid}
            </option>
          ))}
        </select>
        <select
          aria-label={t('toolsPolicy.filterRisk')}
          data-testid={`${testIdPrefix}-filter-risk`}
          value={riskFilter}
          onChange={(e) => setRiskFilter(e.target.value)}
        >
          <option value="all">{t('toolsPolicy.filterAllRisks')}</option>
          <option value="read_only">{t('toolsPolicy.riskReadOnly')}</option>
          <option value="network">{t('toolsPolicy.riskNetwork')}</option>
          <option value="workspace_write">{t('toolsPolicy.riskWorkspaceWrite')}</option>
          <option value="shell_exec">{t('toolsPolicy.riskShellExec')}</option>
          <option value="external_action">{t('toolsPolicy.riskExternalAction')}</option>
          <option value="governance">{t('toolsPolicy.riskGovernance')}</option>
        </select>
        <select
          aria-label={t('toolsPolicy.filterSelection')}
          data-testid={`${testIdPrefix}-filter-selection`}
          value={selectionFilter}
          onChange={(e) => setSelectionFilter(e.target.value as 'all' | 'selected' | 'unselected')}
        >
          <option value="all">{t('toolsPolicy.filterAllSelection')}</option>
          <option value="selected">{t('toolsPolicy.filterSelectedOnly')}</option>
          <option value="unselected">{t('toolsPolicy.filterUnselectedOnly')}</option>
        </select>
      </div>

      {catalogError && (
        <p className="sand-admin-error" role="alert">
          {catalogError}
        </p>
      )}

      <div className="sand-tool-groups" data-testid={`${testIdPrefix}-groups`}>
        {Array.from(filteredByGroup.entries()).map(([gid, entries]) => {
          const isCollapsed = Boolean(collapsedGroups[gid]);
          const selectedCount = entries.filter((e) => activeToolSet.has(e.id)).length;
          return (
            <div key={gid} className="sand-tool-group-card">
              <button
                type="button"
                className="sand-tool-group-toggle"
                data-testid={`${testIdPrefix}-group-toggle-${gid}`}
                onClick={() =>
                  setCollapsedGroups((prev) => ({ ...prev, [gid]: !prev[gid] }))
                }
              >
                <strong>{GROUP_LABEL_KEY[gid] ? t(GROUP_LABEL_KEY[gid]) : gid}</strong>
                <span>
                  {selectedCount}/{entries.length} · {isCollapsed ? '+' : '-'}
                </span>
              </button>
              {!isCollapsed && (
                <div className="sand-tool-items">
                  {entries.map((entry) => {
                    const checked = activeToolSet.has(entry.id);
                    const outsideCeiling = Boolean(ceilingSet && !ceilingSet.has(entry.id));
                    const eff = effectiveByTool.get(entry.id);
                    const blocked = outsideCeiling
                      ? t('toolsPolicy.blockedOutsideCeiling')
                      : blockedReasonLabel(eff?.blocked_reason);
                    return (
                      <label
                        key={entry.id}
                        className="sand-tool-row"
                        data-testid={`${testIdPrefix}-tool-${entry.id}`}
                        data-disabled={readOnly || outsideCeiling}
                      >
                        <input
                          type="checkbox"
                          data-testid={`${testIdPrefix}-check-${entry.id}`}
                          checked={checked}
                          disabled={readOnly || outsideCeiling || saving}
                          onChange={() => toggleTool(entry.id)}
                        />
                        <div className="sand-tool-row-body">
                          <div className="sand-tool-row-title">
                            <strong>{t(entry.label_key as MessageKey)}</strong>
                            <code>{entry.id}</code>
                            <span className="sand-tool-pill" data-risk={entry.risk}>
                              {t(RISK_LABEL_KEY[entry.risk])}
                            </span>
                            {eff && (
                              <span
                                className="sand-tool-pill"
                                data-state={eff.callable_now ? 'callable' : 'blocked'}
                              >
                                {eff.callable_now
                                  ? t('toolsPolicy.badgeCallable')
                                  : eff.exposed_to_model
                                    ? t('toolsPolicy.badgeBlocked')
                                    : t('toolsPolicy.badgeHidden')}
                              </span>
                            )}
                            {entry.requires_approval_hint && entry.requires_approval_hint !== 'none' && (
                              <span className="sand-tool-pill">
                                {t('toolsPolicy.approvalLabel')}: {entry.requires_approval_hint}
                              </span>
                            )}
                            <small>
                              ~{entry.estimated_tokens} tok ({entry.schema_bytes} B)
                            </small>
                          </div>
                          <small className="sand-tool-row-desc">
                            {t(entry.description_key as MessageKey)}
                            {entry.paired_tools && entry.paired_tools.length > 0
                              ? ` · [${entry.paired_tools.join(', ')}]`
                              : ''}
                            {blocked ? ` · ${blocked}` : ''}
                          </small>
                        </div>
                      </label>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </div>

      {!readOnly && !hideActionFooter && (
        <div className="sand-tool-policy-footer">
          {showReasonInput && (
            <input
              className="sand-tool-reason-input"
              data-testid={`${testIdPrefix}-reason`}
              placeholder={t('toolsPolicy.reasonPlaceholder')}
              value={changeReason}
              disabled={saving}
              onChange={(e) => setChangeReason(e.target.value)}
            />
          )}
          <div className="sand-tool-footer-actions">
            {allowInherit && (
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                data-testid={`${testIdPrefix}-restore-inherit`}
                disabled={saving}
                onClick={() => void handleRestore()}
              >
                {t('toolsPolicy.restoreInherited')}
              </button>
            )}
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              data-testid={`${testIdPrefix}-clear-optional`}
              disabled={saving}
              onClick={() => {
                setSelectionMode('explicit');
                setAllowedTools([]);
                setDeniedTools([]);
              }}
            >
              {t('toolsPolicy.clearOptional')}
            </button>
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              data-testid={`${testIdPrefix}-discard`}
              disabled={!dirty || saving}
              onClick={() => {
                setSelectionMode(initialSelectionMode);
                setAllowedTools(initialAllowedTools);
                setDeniedTools(initialDeniedTools);
                setErrorMsg(null);
              }}
            >
              {t('toolsPolicy.discardChanges')}
            </button>
            {onSave && (
              <button
                type="button"
                className="sand-btn"
                data-variant="primary"
                data-size="sm"
                data-testid={`${testIdPrefix}-save`}
                disabled={saving}
                onClick={() => void handleSave()}
              >
                {saving ? t('common.saving') : t('toolsPolicy.savePolicy')}
              </button>
            )}
          </div>
          {errorMsg && (
            <p className="sand-admin-error" data-testid={`${testIdPrefix}-error`} role="alert">
              {errorMsg}
            </p>
          )}
          {statusMsg && (
            <p className="sand-tool-status" data-testid={`${testIdPrefix}-status`} role="status">
              {statusMsg}
            </p>
          )}
        </div>
      )}
    </div>
  );
};
