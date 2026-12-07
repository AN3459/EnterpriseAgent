import React, { useState } from 'react';
import { createPortal } from 'react-dom';
import type {
  BulkImportRowFailure,
  BulkImportUserRow,
  BulkImportUsersResult,
  BulkUserConflictMode,
  EmployeeSheetError,
  EmployeeSheetResult,
  ParsedEmployeeSheet,
  PrincipalRecord,
} from '../../../shared/ea-types.js';
import type { MessageKey, TranslateFn } from '../../../shared/i18n/index.js';
import { useAppRuntime } from '../../app-runtime/index.js';
import { CardDialog, CardField, Icon, PasswordField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

const rowLabels: Record<string, MessageKey> = {
  missing_employee_id: 'employeeImport.issues.missingEmployee',
  missing_display_name: 'employeeImport.issues.missingName',
  duplicate_employee_id: 'employeeImport.issues.duplicateEmployee',
  duplicate_email: 'employeeImport.issues.duplicateEmail',
  invalid_email: 'employeeImport.issues.invalidEmail',
  email_in_use: 'employeeImport.issues.emailTaken',
  invalid_role: 'employeeImport.issues.invalidRole',
  invalid_password: 'employeeImport.issues.invalidPassword',
  invalid_id: 'employeeImport.issues.invalidId',
  identity_conflict: 'employeeImport.issues.identityConflict',
  duplicate_id: 'employeeImport.issues.duplicateId',
  last_system_admin: 'employeeImport.issues.lastAdmin',
};

function issueLabel(reason: string, t: TranslateFn): string {
  return t(rowLabels[reason] ?? 'employeeImport.issues.rejected');
}

function dataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error);
    reader.onload = () => resolve(String(reader.result).split(',', 2)[1] ?? '');
    reader.readAsDataURL(file);
  });
}

export function BulkUserImportDialog({
  principals,
  onClose,
  onImported,
}: {
  principals: PrincipalRecord[];
  onClose: () => void;
  onImported: () => Promise<void>;
}) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const [sheet, setSheet] = useState<ParsedEmployeeSheet | null>(null);
  const [parsing, setParsing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [onConflict, setOnConflict] = useState<BulkUserConflictMode>('skip');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<EmployeeSheetError | 'import_failed' | 'save_failed' | null>(
    null,
  );
  const [receipt, setReceipt] = useState<BulkImportUsersResult | null>(null);
  const [dragging, setDragging] = useState(false);
  const failures = new Map(sheet?.failures.map((row) => [row.row_number, row]));
  const validRows = sheet?.rows.filter((row) => !failures.has(row.row_number)) ?? [];
  const employeeIds = new Set(principals.map((p) => (p.employee_id ?? p.id).toLowerCase()));
  const principalIds = new Set(principals.map((p) => p.id));
  const exists = (row: BulkImportUserRow) =>
    employeeIds.has(row.employee_id.toLowerCase()) || Boolean(row.id && principalIds.has(row.id));
  const needsPassword = !receipt && validRows.some((row) => !row.password && !exists(row));
  const passwordLength = [...password.trim()].length;
  const validPassword = passwordLength >= 6 && passwordLength <= 128;
  const busy = parsing || saving;
  const canSubmit = validRows.length > 0 && (!needsPassword || validPassword) && !busy && !receipt;
  const close = () => {
    if (!busy) onClose();
  };

  function apply(result: EmployeeSheetResult | null) {
    if (!result) return;
    setPassword('');
    setReceipt(null);
    setSheet(result.ok ? result.sheet : null);
    setError(result.ok ? null : result.error);
  }

  async function openSheet() {
    setParsing(true);
    try {
      apply(await runtime.mainRpc.pickAndParseEmployeeSheet());
    } catch {
      apply({ ok: false, error: 'file_io' });
    } finally {
      setParsing(false);
    }
  }

  async function drop(event: React.DragEvent) {
    event.preventDefault();
    event.stopPropagation();
    setDragging(false);
    const file = event.dataTransfer.files[0];
    if (!file || busy) return;
    if (file.size > 10 * 1024 * 1024) {
      apply({ ok: false, error: 'file_too_large' });
      return;
    }
    setParsing(true);
    try {
      apply(
        await runtime.mainRpc.parseDroppedEmployeeSheet({
          filename: file.name,
          base64: await dataUrl(file),
        }),
      );
    } catch {
      apply({ ok: false, error: 'file_io' });
    } finally {
      setParsing(false);
    }
  }

  async function submit() {
    if (!canSubmit) return;
    setSaving(true);
    setError(null);
    const token = runtime.appStore.get().authSession?.session_token;
    try {
      const result = await runtime.mainRpc.bulkImportEnterprisePrincipals({
        rows: validRows,
        on_conflict: onConflict,
        default_password: needsPassword ? password.trim() : undefined,
      });
      if (runtime.appStore.get().authSession?.session_token !== token) return;
      setReceipt(result);
      setPassword('');
      setSheet(
        (current) =>
          current && {
            ...current,
            rows: current.rows.map(({ password: _password, ...row }) => row),
          },
      );
      await onImported().catch(() => {});
    } catch {
      setError('import_failed');
    } finally {
      setSaving(false);
    }
  }

  const columns = [
    'employeeImport.row',
    'adminConsole.adminEmployeeId',
    'adminConsole.adminDisplayName',
    'adminConsole.adminEmail',
    'adminConsole.adminDepartment',
    'adminConsole.adminRoleTitle',
    'employeeImport.systemRole',
    'employeeImport.rowStatus',
  ] as const;
  const renderFailures = (items: BulkImportRowFailure[]) => (
    <ul className="sand-import-failures">
      {items.map((item) => (
        <li key={item.row_number}>
          {t('employeeImport.rowIssue', {
            row: item.row_number,
            reason: issueLabel(item.reason, t),
          })}
        </li>
      ))}
    </ul>
  );

  return createPortal(
    <CardDialog
      size="lg"
      title={t('employeeImport.title')}
      onClose={close}
      footer={
        <>
          <button type="button" className="sand-btn" disabled={busy} onClick={close}>
            {t('common.closeDialog')}
          </button>
          {!receipt && (
            <button
              type="button"
              className="sand-btn"
              data-variant="primary"
              data-testid="admin-bulk-import-submit"
              disabled={!canSubmit}
              onClick={() => void submit()}
            >
              {saving
                ? t('employeeImport.importing')
                : t('employeeImport.import', { count: validRows.length })}
            </button>
          )}
        </>
      }
    >
      <div className="sand-import-dialog" data-testid="employee-import-dialog">
        <div
          className="sand-import-drop"
          data-dragging={dragging}
          onDragOver={(event) => {
            event.preventDefault();
            event.stopPropagation();
            if (!busy) setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(event) => void drop(event)}
        >
          <div className="sand-import-drop__actions">
            <button
              type="button"
              className="sand-btn"
              data-testid="employee-import-pick"
              disabled={busy}
              onClick={() => void openSheet()}
            >
              <Icon name="folder" size="sm" />
              {t(parsing ? 'employeeImport.reading' : 'employeeImport.pick')}
            </button>
            <button
              type="button"
              className="sand-btn"
              disabled={busy}
              onClick={() =>
                void runtime.mainRpc
                  .saveEmployeeImportTemplate()
                  .catch(() => setError('save_failed'))
              }
            >
              <Icon name="download" size="sm" />
              {t('employeeImport.downloadTemplate')}
            </button>
          </div>
          <span>{t('employeeImport.dropHint')}</span>
        </div>

        {error && (
          <p role="alert" className="sand-admin-error">
            {t(`employeeImport.errors.${error}`)}
          </p>
        )}
        {sheet && (
          <>
            <div className="sand-import-summary" aria-live="polite">
              <strong title={sheet.filename}>{sheet.filename}</strong>
              <span>
                {t('employeeImport.summary', {
                  total: sheet.rows.length,
                  valid: validRows.length,
                  invalid: sheet.failures.length,
                })}
              </span>
            </div>
            <div
              className="sand-import-table-wrap"
              role="region"
              tabIndex={0}
              aria-label={t('employeeImport.preview')}
            >
              <table>
                <thead>
                  <tr>
                    {columns.map((column) => (
                      <th key={column} scope="col">
                        {t(column)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {sheet.rows.slice(0, 50).map((row) => {
                    const failure = failures.get(row.row_number);
                    return (
                      <tr key={row.row_number} data-invalid={Boolean(failure)}>
                        <td>{row.row_number}</td>
                        <td>{row.employee_id}</td>
                        <td>{row.display_name}</td>
                        <td>{row.email}</td>
                        <td>{row.department}</td>
                        <td>{row.role_title}</td>
                        <td>{t(`roles.${row.system_role ?? 'member'}`)}</td>
                        <td>
                          {failure
                            ? issueLabel(failure.reason, t)
                            : t(
                                exists(row) && onConflict === 'skip'
                                  ? 'employeeImport.willSkip'
                                  : 'employeeImport.rowReady',
                              )}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            {sheet.rows.length > 50 && <small>{t('employeeImport.previewLimit')}</small>}
            {sheet.failures.length > 0 && renderFailures(sheet.failures)}
            {!receipt && (
              <div className="sand-row-2">
                <CardField label={t('employeeImport.conflictStrategy')}>
                  <select
                    value={onConflict}
                    disabled={busy}
                    onChange={(event) => setOnConflict(event.target.value as BulkUserConflictMode)}
                  >
                    <option value="skip">{t('employeeImport.skipExisting')}</option>
                    <option value="update">{t('employeeImport.updateExisting')}</option>
                  </select>
                </CardField>
                {needsPassword && (
                  <div className="sand-import-password">
                    <PasswordField
                      label={t('employeeImport.defaultPassword')}
                      autoComplete="new-password"
                      testId="employee-import-default-password"
                      value={password}
                      onChange={setPassword}
                      disabled={busy}
                    />
                    <small>{t('accountPassword.length')}</small>
                  </div>
                )}
              </div>
            )}
          </>
        )}
        {receipt && (
          <div className="sand-import-receipt" role="status" data-testid="employee-import-receipt">
            <strong>
              {t('employeeImport.receipt', {
                created: receipt.created_count,
                updated: receipt.updated_count,
                skipped: receipt.skipped_count,
                failed: receipt.failures.length + (sheet?.failures.length ?? 0),
              })}
            </strong>
            {receipt.failures.length > 0 && renderFailures(receipt.failures)}
          </div>
        )}
      </div>
    </CardDialog>,
    document.body,
  );
}
