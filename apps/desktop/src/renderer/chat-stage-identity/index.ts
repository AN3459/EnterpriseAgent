/**
 * Pure identity helpers shared by the transcript stage and its unit tests.
 * Keeps human authorship, stable avatar colors and the group-vs-steer decision in one place.
 */
import type { MessageAuthor, SessionMeta } from '../../shared/ea-types.js';

export const HUMAN_AVATAR_PALETTE = [
  '#0ea5e9',
  '#10b981',
  '#f59e0b',
  '#ec4899',
  '#8b5cf6',
  '#14b8a6',
] as const;

export function humanAvatarColor(principalId: string): string {
  let hash = 0;
  for (let i = 0; i < principalId.length; i += 1) {
    hash = (hash * 31 + principalId.charCodeAt(i)) >>> 0;
  }
  return HUMAN_AVATAR_PALETTE[hash % HUMAN_AVATAR_PALETTE.length];
}

export function humanInitials(displayName: string): string {
  const parts = displayName
    .trim()
    .split(/\s+/)
    .filter(Boolean);
  if (parts.length === 0) return '?';
  if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
  return `${parts[0][0] ?? ''}${parts.at(-1)?.[0] ?? ''}`.toUpperCase();
}

export function humanAuthorOf(author: MessageAuthor | null | undefined) {
  return author?.kind === 'human' ? author : null;
}

/**
 * Self messages are drawn on the right. In 1:1 legacy turns without an author, the session
 * caller (or caller-less bare sessions) decides; in group rooms missing authorship is never self.
 */
export function isSelfHumanMessage(input: {
  author: MessageAuthor | null | undefined;
  viewerId: string;
  isGroupRoom: boolean;
  sessionCallerId?: string | null;
}): boolean {
  const human = humanAuthorOf(input.author);
  if (human) return human.principal_id === input.viewerId;
  if (input.isGroupRoom) return false;
  return !input.sessionCallerId || input.sessionCallerId === input.viewerId;
}

export function humanIdentityBadge(author: MessageAuthor | null | undefined): string {
  const human = humanAuthorOf(author);
  if (!human) return '';
  return [human.employee_id, human.role_title || human.department]
    .filter((part): part is string => Boolean(part && part.trim()))
    .join(' · ');
}

/** Group rooms must never downgrade a second human's message into an author-less Steer. */
export function shouldSendAsSteer(input: {
  isGroupChat: boolean;
  isTeamBot?: boolean;
  hasNewAttachments: boolean;
  turnActive: boolean;
}): boolean {
  return !input.isGroupChat && !input.isTeamBot && !input.hasNewAttachments && input.turnActive;
}

export function sessionIsGroup(session: SessionMeta | null | undefined): boolean {
  return session?.agent_kind === 'group';
}
