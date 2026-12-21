/**
 * Assistant-first transcript presentation helpers:
 * - Maps internal background tool activity into calm human-friendly ephemeral status labels
 *   (never showing raw tool schemas, diffs, or developer tokens in the conversation).
 * - Provides inline `⌘F` transcript search matching and `⌘K` Command Palette state helpers.
 */
import { translate } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';
import { getActiveLocale } from '../i18n/index.js';
import type { TranscriptItem } from '../transcript-store/index.js';

export type PaletteState = 'closed' | 'open';

export function isHomePaletteOpen(state: PaletteState): boolean {
  return state !== 'closed';
}

export function editPaletteQuery(
  value: string,
  setQuery: (next: string) => void,
  resetHighlight: () => void,
): void {
  setQuery(value);
  resetHighlight();
}

export function showPaletteNoMatches({
  hasResults,
  query,
}: {
  hasResults: boolean;
  query: string;
}): boolean {
  return !hasResults && query.trim().length > 0;
}

/**
 * Returns a calm, transient status string only while a turn is actively running.
 * Once completed (or while streaming reply text directly with no pending post-text tool),
 * returns `null` so the chat stays clean like talking with a person.
 */
export function resolveAssistantActivityLabel(
  turn: Extract<TranscriptItem, { kind: 'assistant-turn' }>,
  locale: Locale = getActiveLocale(),
): string | null {
  if (turn.status !== 'running') {
    return null;
  }
  const latestTool = turn.tools.at(-1);
  if (latestTool) {
    const name = latestTool.toolName.toLowerCase();
    if (name === 'ask_user_question') {
      return translate(locale, 'chat.userQuestion.waitingStatus');
    }
    if (name === 'read_file' || name === 'list_dir' || name === 'search_files' || name === 'code_graph_search') {
      return translate(locale, 'activity.reading');
    }
    if (name === 'memory_search' || name === 'memory_save') {
      return translate(locale, 'activity.memory');
    }
    if (name === 'schedule_routine' || name === 'list_routines') {
      return translate(locale, 'activity.scheduling');
    }
    if (name === 'web_fetch') {
      return translate(locale, 'activity.web');
    }
    if (name === 'edit_file' || name === 'apply_patch' || name === 'run_shell') {
      return translate(locale, 'activity.processing');
    }
    if (name === 'activate_skill' || name === 'save_skill') {
      return translate(locale, 'activity.skill');
    }
    return translate(locale, 'activity.connector');
  }
  if (turn.text.trim().length === 0) {
    return translate(locale, 'activity.thinking');
  }
  return null;
}

/**
 * Matches user prompts and Boro's Markdown replies for inline `⌘F` transcript search.
 */
export function findMatchingTranscriptIds(
  items: readonly TranscriptItem[],
  query: string,
): string[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const matches: string[] = [];
  for (const item of items) {
    if (item.kind === 'user' && item.prompt.toLowerCase().includes(needle)) {
      matches.push(item.id);
    } else if (item.kind === 'assistant-turn' && item.text.toLowerCase().includes(needle)) {
      matches.push(item.id);
    }
  }
  return matches;
}
