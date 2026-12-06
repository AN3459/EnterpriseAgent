import type { MessageKey, TranslateFn } from './index.js';

const connectorActions = new Map<string, MessageKey>([
  ['outlook__send_email', 'connectors.sendEmail'],
  ['outlook__reply_email', 'connectors.replyEmail'],
  ['outlook__create_event', 'connectors.createEvent'],
  ['gitea__create_or_update_file', 'connectors.commitFile'],
  ['gitea__create_issue', 'connectors.createIssue'],
  ['gitea__comment_issue', 'connectors.commentIssue'],
  ['gitea__create_pull_request', 'connectors.createPullRequest'],
  ['gitea__review_pull_request', 'connectors.reviewPullRequest'],
  ['git push', 'connectors.pushGit'],
]);

export function formatConnectorApproval(
  detail: string,
  fallback: string,
  t: TranslateFn,
): { title: string; detail: string } {
  const title = t('connectors.mcpApprovalTitle');
  try {
    const args = JSON.parse(detail);
    if (typeof args.tool === 'string' && typeof args.account === 'string') {
      const action = connectorActions.get(args.tool);
      const target = typeof args.target === 'string' ? args.target : undefined;
      return {
        title,
        detail: t(target ? 'connectors.mcpApprovalTarget' : 'connectors.mcpApprovalDetail', {
          tool: action ? t(action) : args.tool,
          account: args.account,
          ...(target ? { target } : {}),
        }),
      };
    }
  } catch {
    // A malformed event can still display the tool name supplied by the caller.
  }
  return { title, detail: fallback };
}
