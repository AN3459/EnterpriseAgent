import React, { useEffect, useId, useMemo, useState } from 'react';
import type {
  OfficePreview,
  OfficeShape,
  OfficeSheet,
  OfficeSlide,
} from '../../shared/ea-types.js';
import { useI18n } from '../i18n/index.js';

function columnName(column: number): string {
  let name = '';
  for (let index = column; index > 0; index = Math.floor((index - 1) / 26)) {
    name = String.fromCharCode(65 + ((index - 1) % 26)) + name;
  }
  return name;
}

function SheetGrid({
  sheet,
  onFormula,
}: {
  sheet: OfficeSheet;
  onFormula: (formula: string | null) => void;
}) {
  const { t } = useI18n();
  const cells = useMemo(() => new Map(sheet.cells.map((cell) => [cell.cell, cell])), [sheet.cells]);
  const cols = Array.from({ length: Math.min(30, sheet.total_cols) }, (_, i) => columnName(i + 1));
  const rows = Array.from({ length: Math.min(200, sheet.total_rows) }, (_, i) => i + 1);
  if (rows.length === 0 || cols.length === 0) {
    return <div className="sand-file-viewer__state">{t('office.emptySheet')}</div>;
  }
  return (
    <div
      className="sand-office-grid-scroll"
      tabIndex={0}
      aria-label={sheet.name}
      onKeyDown={(event) => {
        if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
        const directions: Record<string, readonly [number, number]> = {
          ArrowLeft: [0, -1],
          ArrowRight: [0, 1],
          ArrowUp: [-1, 0],
          ArrowDown: [1, 0],
        };
        const movement = directions[event.key];
        if (!movement) return;
        event.preventDefault();
        const scroller = event.currentTarget;
        const cell = (event.target as HTMLElement).closest<HTMLElement>('[data-office-cell]');
        if (!cell) {
          scroller.querySelector<HTMLElement>('[data-office-cell]')?.focus();
          return;
        }
        const [dy, dx] = movement;
        let row = Number(cell.dataset.row);
        let col = Number(cell.dataset.col);
        do {
          row += dy;
          col += dx;
          const next = scroller.querySelector<HTMLElement>(
            `[data-row="${row}"][data-col="${col}"]`,
          );
          if (next) {
            next.focus();
            return;
          }
        } while (row > 0 && row <= rows.length && col > 0 && col <= cols.length);
      }}
    >
      <table className="sand-office-grid" aria-label={sheet.name}>
        <thead>
          <tr>
            <td aria-hidden="true" />
            {cols.map((col) => (
              <th key={col} scope="col">
                {col}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row}>
              <th scope="row">{row}</th>
              {cols.map((col, columnIndex) => {
                const addr = `${col}${row}`;
                const cell = cells.get(addr);
                if (cell?.merged_into) return null;
                return (
                  <td
                    key={col}
                    tabIndex={-1}
                    data-office-cell=""
                    data-row={row}
                    data-col={columnIndex + 1}
                    onFocus={() => onFormula(cell?.formula ?? null)}
                    rowSpan={cell ? Math.min(cell.row_span, rows.length - row + 1) : 1}
                    colSpan={cell ? Math.min(cell.col_span, cols.length - columnIndex) : 1}
                    data-numeric={cell?.is_numeric || undefined}
                    title={cell?.formula ? undefined : cell?.value}
                  >
                    {cell?.value}
                    {cell?.formula && (
                      <span
                        className="sand-office-grid__formula"
                        title={cell.formula}
                        aria-label={cell.formula}
                      >
                        fx
                      </span>
                    )}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function ExcelStageViewer({ sheets }: { sheets: OfficeSheet[] }) {
  const { t, locale } = useI18n();
  const [index, setIndex] = useState(0);
  const [formula, setFormula] = useState<string | null>(null);
  const selectSheet = (next: number) => {
    setIndex(next);
    setFormula(null);
  };
  const id = useId();
  const sheet = sheets[index] ?? sheets[0];
  if (!sheet) return <div className="sand-file-viewer__state">{t('office.emptySheet')}</div>;
  const format = new Intl.NumberFormat(locale);
  return (
    <div className="sand-office-excel">
      <div className="sand-office-sheets" role="tablist" aria-label={t('office.sheets')}>
        {sheets.map((s, i) => (
          <button
            type="button"
            key={s.name}
            id={`${id}-sheet-${i}`}
            role="tab"
            aria-selected={i === index}
            aria-controls={`${id}-grid`}
            tabIndex={i === index ? 0 : -1}
            onClick={() => selectSheet(i)}
            onKeyDown={(event) => {
              const delta = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
              if (!delta) return;
              event.preventDefault();
              const next = (i + delta + sheets.length) % sheets.length;
              selectSheet(next);
              document.getElementById(`${id}-sheet-${next}`)?.focus();
            }}
          >
            {s.name}
          </button>
        ))}
      </div>
      <div
        className="sand-office-grid-panel"
        id={`${id}-grid`}
        role="tabpanel"
        aria-labelledby={`${id}-sheet-${index}`}
      >
        <SheetGrid key={sheet.name} sheet={sheet} onFormula={setFormula} />
      </div>
      <div className="sand-office-footer">
        {formula && (
          <span className="sand-office-footer__formula" tabIndex={0}>
            {formula}
          </span>
        )}
        <span>
          {t('office.sheetSize', {
            rows: format.format(sheet.total_rows),
            cols: format.format(sheet.total_cols),
          })}
        </span>
        {sheet.truncated && (
          <span>
            {t('office.sheetTruncated', {
              rows: Math.min(sheet.total_rows, 200),
              cols: Math.min(sheet.total_cols, 30),
            })}
          </span>
        )}
      </div>
    </div>
  );
}

function WireframeShape({ shape }: { shape: OfficeShape }) {
  const { t } = useI18n();
  const { x_pct: left, y_pct: top, w_pct: width, h_pct: height } = shape;
  if (width <= 0 || height <= 0) return null;
  const body =
    shape.text ||
    shape.chart_title ||
    (shape.placeholder_type === 'chart' ? t('office.chart') : '');
  if (!body && !shape.table?.length && shape.placeholder_type !== 'pic') return null;
  return (
    <div
      className="sand-office-wireframe__shape"
      data-kind={shape.placeholder_type}
      style={{
        left: `${left}%`,
        top: `${top}%`,
        width: `${width}%`,
        height: `${height}%`,
        fontSize: `${Math.max(0.8, Math.min(8, shape.pt / 9.6))}cqw`,
      }}
    >
      {shape.table?.length ? (
        <table>
          <tbody>
            {shape.table.map((row, i) => (
              <tr key={i}>
                {row.map((cell, j) => (
                  <td key={j}>{cell}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        body
      )}
    </div>
  );
}

function SlideCanvas({
  slide,
  ratio,
  image,
}: {
  slide: OfficeSlide;
  ratio: number;
  image?: string | null;
}) {
  return (
    <div
      className="sand-office-wireframe"
      style={{ aspectRatio: ratio, '--sand-office-slide-ratio': ratio } as React.CSSProperties}
    >
      {image ? (
        <img src={image} alt={slide.title} />
      ) : (
        slide.shapes.map((shape) => <WireframeShape key={shape.shape_id} shape={shape} />)
      )}
    </div>
  );
}

export function PptStageViewer({
  preview,
  loadImage,
}: {
  preview: Extract<OfficePreview, { kind: 'presentation' }>;
  loadImage?: (page: number) => Promise<string | null>;
}) {
  const { t } = useI18n();
  const { slides, aspect_ratio: ratio } = preview.deck;
  const [index, setIndex] = useState(0);
  const [images, setImages] = useState<Record<number, string | null>>({});
  const id = useId();
  const slide = slides[index];
  const page = slide?.page;
  const image = page !== undefined ? images[page] : undefined;
  const load = preview.images_available && loadImage && page !== undefined && image === undefined;
  useEffect(() => {
    if (!load || !loadImage || page === undefined) return;
    let stale = false;
    void loadImage(page)
      .catch(() => null)
      .then((value) => {
        if (!stale) setImages((prev) => ({ ...prev, [page]: value }));
      });
    return () => {
      stale = true;
    };
  }, [load, loadImage, page]);
  if (!slide) return <div className="sand-file-viewer__state">{t('office.emptyPresentation')}</div>;
  return (
    <div
      className="sand-office-ppt"
      onKeyDown={(event) => {
        if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
        const role = (event.target as HTMLElement).getAttribute('role');
        if (role !== 'tab' && role !== 'tabpanel') return;
        const delta = ['ArrowRight', 'ArrowDown'].includes(event.key)
          ? 1
          : ['ArrowLeft', 'ArrowUp'].includes(event.key)
            ? -1
            : 0;
        if (!delta) return;
        event.preventDefault();
        const next = Math.min(slides.length - 1, Math.max(0, index + delta));
        setIndex(next);
        if (role === 'tab') {
          document.getElementById(`${id}-page-${next}`)?.focus();
        }
      }}
    >
      <div
        className="sand-office-slide-nav"
        role="tablist"
        aria-label={t('office.slides')}
        aria-orientation="vertical"
      >
        {slides.map((s, i) => (
          <button
            type="button"
            key={s.page}
            role="tab"
            id={`${id}-page-${i}`}
            aria-selected={i === index}
            aria-controls={`${id}-canvas`}
            aria-label={
              s.title
                ? t('office.slideLabel', { number: s.page, title: s.title })
                : t('office.slideNumber', { number: s.page })
            }
            tabIndex={i === index ? 0 : -1}
            onClick={() => setIndex(i)}
          >
            <div className="sand-office-slide-nav__thumb" aria-hidden="true">
              <SlideCanvas slide={s} ratio={ratio} image={images[s.page]} />
            </div>
            <span className="sand-office-slide-nav__caption" title={s.title}>
              {s.page}
              {s.title && ` · ${s.title}`}
            </span>
          </button>
        ))}
      </div>
      <div
        className="sand-office-slide-panel"
        id={`${id}-canvas`}
        role="tabpanel"
        aria-labelledby={`${id}-page-${index}`}
        tabIndex={0}
      >
        <SlideCanvas slide={slide} ratio={ratio} image={image} />
        <div className="sand-office-footer" aria-live="polite">
          <span>{t('office.slideProgress', { number: index + 1, count: slides.length })}</span>
          {load && <span>{t('office.rendering')}</span>}
          {!load && !image && <span>{t('office.wireframe')}</span>}
        </div>
        {slide.notes && (
          <details className="sand-office-notes" key={slide.page}>
            <summary>{t('office.speakerNotes')}</summary>
            <div>{slide.notes}</div>
          </details>
        )}
      </div>
    </div>
  );
}
