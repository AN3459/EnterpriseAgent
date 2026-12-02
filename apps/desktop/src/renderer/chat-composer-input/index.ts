/**
 * Grok Bot style composer measurement, global type-to-focus routing, and reply quote packaging.
 * Modeled on `grok-bot-client-source/src/renderer/chat-composer-input` & `chat-composer-delivery`.
 */
export interface ComposerFieldMetrics {
  textScrollHeightPx: number;
  charCount: number;
  hasNewline: boolean;
}

export interface ReplyTarget {
  id: string;
  author: 'user' | 'boro';
  quote: string;
}

/**
 * Mirrors Grok Bot's auto-expand hysteresis so multi-line or wrapped prompts grow smoothly
 * without layout jitter.
 */
export function composerShouldExpand(previous: boolean, text: ComposerFieldMetrics): boolean {
  return text.hasNewline || text.textScrollHeightPx >= 39 || (previous && text.charCount > 0);
}

export function composerContentHeight({
  textScrollHeightPx,
  maxPx = 140,
}: {
  textScrollHeightPx: number;
  maxPx?: number;
}): number {
  return Math.min(maxPx, Math.max(24, textScrollHeightPx));
}

/**
 * Determines whether a global printable keystroke should focus & flow directly into the chat
 * composer (matching Grok Bot's `typeIntoComposer` interaction).
 */
export function shouldCapturePrintableKeyForComposer(input: {
  key: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  defaultPrevented: boolean;
  isComposing?: boolean;
  activeTagName?: string | null;
  isContentEditable?: boolean;
  modalOpen: boolean;
}): boolean {
  if (
    input.modalOpen ||
    input.defaultPrevented ||
    input.isComposing ||
    input.metaKey ||
    input.ctrlKey ||
    input.altKey ||
    input.key.length !== 1
  ) {
    return false;
  }
  const tag = (input.activeTagName ?? '').toUpperCase();
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || input.isContentEditable) {
    return false;
  }
  return true;
}

/**
 * Attaches an optional quoted reply excerpt in a natural conversational format when sending.
 */
export function buildPromptWithReplyQuote(prompt: string, reply: ReplyTarget | null): string {
  const trimmed = prompt.trim();
  if (!trimmed || !reply || !reply.quote.trim()) {
    return trimmed;
  }
  const normalizedQuote = reply.quote.replace(/\s+/g, ' ').trim().slice(0, 180);
  const who = reply.author === 'boro' ? 'Boro' : '我';
  return `> 引用 ${who}：${normalizedQuote}\n\n${trimmed}`;
}
