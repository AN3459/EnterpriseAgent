/**
 * Attachment staging helpers modeled on `grok-bot-client-source/src/renderer/chat-composer-draft-flow/attachments.ts`
 * and `src/main/attachment-service/constants.ts`.
 */
import type {
  AttachmentKind,
  PickedAttachmentPayload,
  StagedAttachment,
} from '../../shared/ea-types.js';
import { LOCALE_META, translate } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';
import { getActiveLocale } from '../i18n/index.js';

export const MAX_IMAGE_ATTACHMENT_BYTES = 25 * 1024 * 1024;
export const MAX_FILE_ATTACHMENT_BYTES = 50 * 1024 * 1024;
export const MAX_STAGED_ATTACHMENTS_PER_TURN = 10;

const TEXT_EXTENSIONS = new Set([
  'txt',
  'md',
  'markdown',
  'json',
  'yaml',
  'yml',
  'toml',
  'csv',
  'tsv',
  'xml',
  'html',
  'htm',
  'css',
  'scss',
  'js',
  'jsx',
  'ts',
  'tsx',
  'mjs',
  'cjs',
  'py',
  'rs',
  'go',
  'java',
  'c',
  'cc',
  'cpp',
  'h',
  'hpp',
  'sh',
  'zsh',
  'bash',
  'sql',
  'log',
  'ini',
  'conf',
  'env',
  'gitignore',
  'dockerfile',
]);

const IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'ico']);

/** Infers canonical AttachmentKind (`image` | `text` | `pdf` | `file`) from filename and MIME hint. */
export function classifyAttachmentKind(filename: string, mimeType?: string): AttachmentKind {
  const ext = filename.split('.').pop()?.toLowerCase() ?? '';
  if (['xlsx', 'xlsm', 'xls'].includes(ext)) return 'spreadsheet';
  if (ext === 'pptx' || ext === 'ppt') return 'presentation';
  if (IMAGE_EXTENSIONS.has(ext) || mimeType?.startsWith('image/')) return 'image';
  if (ext === 'pdf' || mimeType === 'application/pdf') return 'pdf';
  if (
    TEXT_EXTENSIONS.has(ext) ||
    mimeType?.startsWith('text/') ||
    mimeType === 'application/json' ||
    mimeType === 'application/xml'
  ) {
    return 'text';
  }
  return 'file';
}

/** Formats human-readable byte size (`420 B`, `18.4 KB`, `3.2 MB`). */
export function formatAttachmentBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes >= 10 * 1024 ? 0 : 1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** Extracts lowercase uppercase file extension label for badge pills (e.g., `PDF`, `MD`, `JSON`). */
export function formatAttachmentExtension(
  filename: string,
  locale: Locale = getActiveLocale(),
): string {
  const idx = filename.lastIndexOf('.');
  if (idx <= 0 || idx === filename.length - 1) {
    return translate(locale, 'attachments.noExtension');
  }
  return filename.slice(idx + 1, idx + 7).toUpperCase();
}

/** Converts an ArrayBuffer / Uint8Array to base64 without overflowing call stack on large files. */
export function bytesToBase64(bytes: Uint8Array): string {
  const chunkSize = 0x8000;
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += chunkSize) {
    parts.push(String.fromCharCode(...bytes.subarray(i, i + chunkSize)));
  }
  return btoa(parts.join(''));
}

/**
 * Validates and admits newly picked/dropped/pasted attachment payloads into the current staged list,
 * enforcing per-file limits (25 MB image / 50 MB other) and max-10 count cap.
 */
export function admitPickedAttachments(
  existing: readonly StagedAttachment[],
  incoming: readonly PickedAttachmentPayload[],
  locale: Locale = getActiveLocale(),
): {
  next: StagedAttachment[];
  notice: string | null;
} {
  const next = [...existing];
  const notices: string[] = [];

  for (const item of incoming) {
    if (next.length >= MAX_STAGED_ATTACHMENTS_PER_TURN) {
      notices.push(
        translate(locale, 'attachments.maxCount', {
          count: MAX_STAGED_ATTACHMENTS_PER_TURN,
        }),
      );
      break;
    }
    const kind = item.kind || classifyAttachmentKind(item.filename, item.mimeType);
    const limit = kind === 'image' ? MAX_IMAGE_ATTACHMENT_BYTES : MAX_FILE_ATTACHMENT_BYTES;
    if (item.byteSize > limit) {
      notices.push(
        translate(locale, 'attachments.tooLarge', {
          name: item.filename,
          size: Math.round(limit / (1024 * 1024)),
        }),
      );
      continue;
    }
    // Avoid duplicate staging of the exact same local path/name+size in the same draft
    const duplicate = next.some(
      (cur) =>
        (item.sourcePath && cur.sourcePath === item.sourcePath) ||
        (!item.sourcePath && cur.filename === item.filename && cur.byteSize === item.byteSize),
    );
    if (duplicate) continue;

    next.push({
      ...item,
      kind,
      localId: `att_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`,
      status: 'ready',
    });
  }

  return {
    next,
    notice: notices.length > 0 ? notices[0] : null,
  };
}

/** Builds a clean auto-generated group chat title from selected member display names. */
export function buildDefaultGroupName(
  memberNames: readonly string[],
  locale: Locale = getActiveLocale(),
): string {
  const cleaned = memberNames.map((n) => n.trim()).filter(Boolean);
  if (cleaned.length === 0) return translate(locale, 'group.defaultName');
  const listFormat = new Intl.ListFormat(LOCALE_META[locale].intlTag, {
    style: 'narrow',
    type: 'conjunction',
  });
  if (cleaned.length <= 3) return listFormat.format(cleaned);
  return translate(locale, 'group.nameOverflow', {
    names: listFormat.format(cleaned.slice(0, 2)),
    count: cleaned.length,
    more: cleaned.length - 2,
  });
}

/** Reads browser `File` instances (from clipboard paste or `<input type="file">`) into `PickedAttachmentPayload[]`. */
export async function readBrowserFilesAsPayloads(
  files: readonly File[],
  resolvePath?: (file: File) => string,
  readLocalPath?: (filePath: string) => Promise<PickedAttachmentPayload | null>,
  locale: Locale = getActiveLocale(),
): Promise<PickedAttachmentPayload[]> {
  const results: PickedAttachmentPayload[] = [];
  for (const file of files) {
    const nativePath = resolvePath?.(file)?.trim() ?? '';
    if (nativePath && readLocalPath) {
      const localPayload = await readLocalPath(nativePath).catch(() => null);
      if (localPayload) {
        results.push(localPayload);
        continue;
      }
    }
    const kind = classifyAttachmentKind(file.name, file.type);
    const limit = kind === 'image' ? MAX_IMAGE_ATTACHMENT_BYTES : MAX_FILE_ATTACHMENT_BYTES;
    if (file.size > limit) {
      throw new Error(
        translate(locale, 'attachments.fileTooLarge', {
          name: file.name,
          size: Math.round(limit / (1024 * 1024)),
        }),
      );
    }
    const buf = new Uint8Array(await file.arrayBuffer());
    const bytesBase64 = bytesToBase64(buf);
    const mimeType =
      file.type && file.type !== 'application/octet-stream'
        ? file.type
        : kind === 'image'
          ? 'image/png'
          : kind === 'pdf'
            ? 'application/pdf'
            : kind === 'text'
              ? 'text/plain; charset=utf-8'
              : 'application/octet-stream';
    const previewDataUrl =
      kind === 'image' && buf.byteLength <= 8 * 1024 * 1024
        ? `data:${mimeType};base64,${bytesBase64}`
        : undefined;
    results.push({
      filename: file.name || `pasted-${Date.now()}.png`,
      mimeType,
      byteSize: file.size,
      kind,
      ...(nativePath ? { sourcePath: nativePath } : {}),
      bytesBase64,
      previewDataUrl,
    });
  }
  return results;
}
