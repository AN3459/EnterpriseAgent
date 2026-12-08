// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type {
  AttachmentRef,
  EventMsg,
  OfficePreview,
  PrincipalRecord,
  SessionMeta,
  SystemRole,
} from '../../shared/ea-types.js';
import { SUPPORTED_LOCALES, translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { classifyAttachmentKind } from '../chat-composer-draft-flow/attachments.js';
import { setActiveLocale } from '../i18n/index.js';
import { SettingsModal } from '../views/modals/settings-modal.js';
import { TranscriptStage } from '../views/transcript-stage.js';

const sessionId = 'office-session';
const workbook: AttachmentRef = {
  attachment_id: 'workbook',
  session_id: sessionId,
  filename: 'Quarter.xlsx',
  mime_type: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  byte_size: 3100,
  storage_path: '/daemon/Quarter.xlsx',
  kind: 'spreadsheet',
  office_count: 2,
  created_at_ms: 1,
};
const deck: AttachmentRef = {
  ...workbook,
  attachment_id: 'deck',
  filename: 'Briefing.pptx',
  kind: 'presentation',
  mime_type: 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
};
const excelPreview: OfficePreview = {
  kind: 'workbook',
  sheets: [
    {
      name: 'Summary',
      total_rows: 210,
      total_cols: 2,
      truncated: true,
      cells: [
        {
          cell: 'A1',
          row: 1,
          col: 1,
          value: 'Revenue',
          row_span: 1,
          col_span: 2,
          is_numeric: false,
        },
        {
          cell: 'B1',
          row: 1,
          col: 2,
          value: '',
          row_span: 1,
          col_span: 1,
          merged_into: 'A1',
          is_numeric: false,
        },
        {
          cell: 'B2',
          row: 2,
          col: 2,
          value: '120',
          formula: '=SUM(B3:B5)',
          row_span: 1,
          col_span: 1,
          is_numeric: true,
        },
      ],
    },
    {
      name: 'Details',
      total_rows: 1,
      total_cols: 1,
      truncated: false,
      cells: [
        {
          cell: 'A1',
          row: 1,
          col: 1,
          value: 'Underlying data',
          row_span: 1,
          col_span: 1,
          is_numeric: false,
        },
      ],
    },
  ],
};
const pptPreview: OfficePreview = {
  kind: 'presentation',
  images_available: true,
  deck: {
    aspect_ratio: 16 / 9,
    slides: ['Revenue grew', 'Next steps'].map((title, index) => ({
      page: index + 1,
      title,
      notes: index ? 'Discuss the next quarter.' : '',
      layout_warnings: [],
      shapes: [
        {
          shape_id: '2',
          placeholder_type: 'title',
          pt: 32,
          text: title,
          x_pct: 6,
          y_pct: 8,
          w_pct: 82,
          h_pct: 16,
        },
      ],
    })),
  },
};
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  Object.assign(window, { grokDesktop: { mainRpc: { getHostDaemonLogs: async () => [] } } });
  runtime = new AppRuntime();
  runtime.boot = async () => {};
  setActiveLocale('en-US');
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

function render(content: React.ReactNode) {
  return act(async () =>
    root.render(<AppRuntimeProvider runtime={runtime}>{content}</AppRuntimeProvider>),
  );
}

function find<T extends HTMLElement>(selector: string): T {
  const element = host.querySelector<T>(selector);
  if (!element) throw new Error(`Missing ${selector}`);
  return element;
}

async function showDeliveredFiles(withText = true) {
  const session: SessionMeta = {
    session_id: sessionId,
    title: 'Office',
    cwd: '/tmp/workspace',
    mode: 'execute',
    security: 'auto_safe',
    created_at_ms: 1,
    updated_at_ms: 1,
    last_seq: 0,
    provider: {
      kind: 'mock',
      base_url: '',
      model: 'mock',
      context_window: 100000,
      max_output_tokens: 1024,
    },
  };
  runtime.appStore.update((state) => ({
    ...state,
    sessions: [session],
    selectedSessionId: sessionId,
  }));
  vi.spyOn(runtime, 'getOfficePreview').mockImplementation(async (_session, id) =>
    id === 'workbook' ? excelPreview : pptPreview,
  );
  const loadSlide = vi
    .spyOn(runtime, 'getOfficeSlideImage')
    .mockImplementation(async (_session, _id, page) =>
      page === 1 ? null : 'data:image/png;base64,iVBORw0KGgo=',
    );
  const download = vi.spyOn(runtime, 'downloadAttachment').mockResolvedValue({ saved: true });
  await render(<TranscriptStage />);
  const events: EventMsg[] = [
    {
      type: 'turn_started',
      turn_id: 't1',
      mode: 'execute',
      user_prompt: 'Prepare the quarterly briefing',
    },
    ...(withText ? [{ type: 'text_delta' as const, delta: 'Both files are ready.' }] : []),
    { type: 'assistant_attachment_delivered', attachment: workbook, label: 'Updated workbook' },
    { type: 'assistant_attachment_delivered', attachment: deck },
    {
      type: 'turn_completed',
      turn_id: 't1',
      status: 'completed',
      usage: { prompt_tokens: 0, completion_tokens: 0, cached_tokens: 0, estimated_context_pct: 0 },
    },
  ];
  await act(async () =>
    events.forEach((msg, index) =>
      runtime.transcripts.applyEvent(sessionId, {
        seq: index + 1,
        timestamp_ms: 1,
        session_id: sessionId,
        turn_id: 't1',
        msg,
      }),
    ),
  );
  return { loadSlide, download };
}

it('shows both replayed attachments with the assistant reply and opens the merged Excel grid', async () => {
  const { download } = await showDeliveredFiles();
  const reply = find('.sand-author-run__column .sand-agent-bubble').parentElement!;
  expect(reply.textContent).toContain('Both files are ready.');
  expect(reply.querySelectorAll('.sand-file-card')).toHaveLength(2);
  expect(reply.textContent).toContain('2 sheets');
  expect(reply.textContent).toContain('Updated workbook');
  const open = find<HTMLButtonElement>(`[title="${translate('en-US', 'attachments.preview', { name: workbook.filename })}"]`);
  await act(async () => { open.focus(); open.click(); });
  expect(find('dialog[open]').getAttribute('aria-label')).toBe(workbook.filename);
  expect(find('td[colspan="2"]').textContent).toBe('Revenue');
  expect(find('[title="=SUM(B3:B5)"]').textContent).toBe('fx');
  expect(find('.sand-office-footer').textContent).toContain('Preview shows 200 rows × 2 columns');
  const numericCell = find<HTMLElement>('[data-row="2"][data-col="2"]');
  await act(async () => numericCell.focus());
  const formula = find('.sand-office-footer__formula');
  await act(async () => formula.focus());
  expect(document.activeElement).toBe(formula);
  expect(formula.textContent).toBe('=SUM(B3:B5)');
  expect(host.querySelector('.sand-office-grid__formula[tabindex]')).toBeNull();
  const tabs = host.querySelectorAll<HTMLButtonElement>('[role="tab"]');
  expect([...tabs].map((tab) => tab.textContent)).toEqual(['Summary', 'Details']);
  await act(async () =>
    tabs[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })),
  );
  expect(find('[role="tabpanel"]').textContent).toContain('Underlying data');
  await act(async () =>
    find<HTMLButtonElement>(
      `[aria-label="${translate('en-US', 'attachments.saveLocal')}"]`,
    ).click(),
  );
  expect(download).toHaveBeenCalledWith(sessionId, 'workbook', 'Quarter.xlsx');
  await act(async () => find<HTMLDialogElement>('dialog[open]').dispatchEvent(new Event('cancel', { cancelable: true })));
  expect(host.querySelector('dialog[open]')).toBeNull();
  expect(document.activeElement).toBe(open);
});

it('keeps a completed assistant reply visible when it contains only delivered files', async () => {
  await showDeliveredFiles(false);
  expect(host.querySelectorAll('.sand-author-run__column .sand-file-card')).toHaveLength(2);
  expect(host.textContent).toContain('Quarter.xlsx');
  expect(host.textContent).toContain('Briefing.pptx');
});

it('opens the presentation as a wireframe, then navigates to rendered slides and speaker notes', async () => {
  const { loadSlide } = await showDeliveredFiles();
  await act(async () =>
    find<HTMLButtonElement>(
      `[title="${translate('en-US', 'attachments.preview', { name: deck.filename })}"]`,
    ).click(),
  );
  expect(find('[role="tabpanel"] .sand-office-wireframe__shape').textContent).toBe('Revenue grew');
  expect(find('.sand-office-footer').textContent).toContain('Structure preview');
  const first = find<HTMLButtonElement>('[role="tab"][aria-label="Slide 1 · Revenue grew"]');
  await act(async () =>
    first.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true })),
  );
  expect(find('[role="tab"][aria-selected="true"]').getAttribute('aria-label')).toBe(
    'Slide 2 · Next steps',
  );
  expect(find<HTMLImageElement>('[role="tabpanel"] img').alt).toBe('Next steps');
  const notes = find<HTMLDetailsElement>('details.sand-office-notes');
  expect(notes.open).toBe(false);
  expect(notes.textContent).toContain('Discuss the next quarter.');
  await act(async () => notes.querySelector('summary')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowUp', bubbles: true })));
  expect(find('[role="tab"][aria-selected="true"]').getAttribute('aria-label')).toBe('Slide 2 · Next steps');
  await act(async () => first.click());
  expect(find('[role="tabpanel"] .sand-office-wireframe__shape').textContent).toBe('Revenue grew');
  expect(loadSlide).toHaveBeenCalledTimes(2);
});

it.each<SystemRole>(['system_admin', 'team_bot_admin', 'member'])(
  'gates the Office settings tab for %s',
  async (role) => {
    const principal: PrincipalRecord = {
      id: 'fixture',
      display_name: 'Fixture',
      employee_id: '42',
      email: '',
      department: '',
      role_title: '',
      location: '',
      system_role: role,
    };
    runtime.appStore.update((state) => ({
      ...state,
      authSession: {
        session_token: 'fixture',
        principal,
        capabilities: {
          can_configure_system: role === 'system_admin',
          can_manage_team_bots: role !== 'member',
          can_manage_skills: role !== 'member',
          managed_team_bot_ids: [],
        },
        remember_me: false,
        issued_at_ms: 1,
        expires_at_ms: 2,
        source: 'test',
      },
    }));
    const list = vi
      .spyOn(runtime, 'listOfficeTemplates')
      .mockResolvedValue([
        {
          id: 'corporate_cobalt',
          name: 'Corporate Cobalt',
          description: '',
          builtin: true,
          scope: 'global',
          layouts: [],
        },
      ]);
    await render(<SettingsModal initialSection="office" />);
    if (role === 'member') {
      expect(host.textContent).not.toContain('Office & PPT templates');
      expect(list).not.toHaveBeenCalled();
    } else {
      expect(host.textContent).toContain('Corporate Cobalt');
      expect(host.querySelector('input[type="file"][accept=".pptx"]')).not.toBeNull();
      expect(host.querySelector('[aria-label="Delete Corporate Cobalt"]')).toBeNull();
    }
  },
);

it('classifies Office formats and supplies matching locale placeholders without emoji', () => {
  expect(classifyAttachmentKind('Book.XLSM', 'application/octet-stream')).toBe('spreadsheet');
  expect(classifyAttachmentKind('Legacy.ppt')).toBe('presentation');
  for (const locale of SUPPORTED_LOCALES) {
    const footer = translate(locale, 'office.sheetSize', { rows: 41, cols: 7 });
    expect(footer).toContain('41');
    expect(footer).toContain('7');
    expect(footer).not.toMatch(/\p{Extended_Pictographic}/u);
    expect(translate(locale, 'office.confirmDelete', { name: 'Sample' })).toContain('Sample');
  }
});
