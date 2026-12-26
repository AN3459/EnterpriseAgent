import { formatConnectorApproval } from './connector-approval.js';
import type { TeamBotDuplicateTask } from '../ea-types.js';
import type { MessageKey, TranslateFn } from './index.js';

type NotificationCopy = { kind: string; title: string; body: string };

export function formatTeamBotDuplicateReply(task: TeamBotDuplicateTask, t: TranslateFn): string {
  const status = task.status === 'queued'
    ? t('teamBotQueue.duplicateQueued', { position: task.position })
    : t(task.status === 'waiting_approval'
      ? 'teamBotQueue.duplicateWaitingApproval'
      : 'teamBotQueue.duplicateRunning');
  const reply = t('teamBotQueue.duplicate', {
    name: task.caller_name,
    status,
    summary: task.prompt_summary || t('teamBotQueue.attachmentTask'),
  });
  return task.subscribed ? `${reply}\n\n${t('teamBotQueue.watching')}` : reply;
}

const roleLabels: ReadonlyMap<string, MessageKey> = new Map([
  ['系统管理员', 'roles.system_admin'],
  ['虚拟员工管理员', 'roles.team_bot_admin'],
  ['数字员工管理员', 'roles.team_bot_admin'],
  ['普通成员', 'roles.member'],
  ['system_admin', 'roles.system_admin'],
  ['system administrator', 'roles.system_admin'],
  ['system admin', 'roles.system_admin'],
  ['team_bot_admin', 'roles.team_bot_admin'],
  ['team bot administrator', 'roles.team_bot_admin'],
  ['team bot admin', 'roles.team_bot_admin'],
  ['member', 'roles.member'],
]);

function routineStatus(status: string, t: TranslateFn): string {
  if (status === 'completed') return t('notifications.routineStatusCompleted');
  if (status === 'interrupted') return t('notifications.routineStatusInterrupted');
  if (status === 'failed') return t('notifications.routineStatusFailed');
  if (status.startsWith('failed: ')) {
    return t('notifications.routineStatusFailedWithDetail', {
      detail: status.slice('failed: '.length),
    });
  }
  return status;
}

export function formatRoutineFinishedBody(body: string, t: TranslateFn): string {
  const result = /^Routine \*\*([\s\S]+)\*\* finished with status `([\s\S]+)`\.$/.exec(body);
  if (!result) return body;
  const [, name, status] = result;
  return t('notifications.routineFinishedBody', { name, status: routineStatus(status, t) });
}

/** Localizes known server-generated templates in both new and historical records. */
export function formatLocalizedNotification(
  notification: NotificationCopy,
  t: TranslateFn,
): { title: string; body: string } {
  const { kind, title, body } = notification;
  if (kind === 'bot_collab_needs_review' && title === 'Collaboration paused for review') {
    const reason = body.split(': ').at(-1);
    if (reason === 'spec_ambiguity' || reason === 'policy_block' ||
        reason === 'no_progress_ceremony_loop' || reason === 'approval_storm_throttled') {
      return { title: t('botCollab.pauseTitle'), body: t(('botCollab.' + reason) as MessageKey) };
    }
  }

  if (kind === 'proactive_action_required') {
    return {
      title: title || t('notifications.proactiveActionTitle'),
      body,
    };
  }

  if (kind === 'team_bot_task_status') {
    const titleKey = title === 'completed'
      ? 'teamBotQueue.watchedCompleted'
      : title === 'interrupted'
        ? 'teamBotQueue.watchedInterrupted'
        : 'teamBotQueue.watchedFailed';
    return { title: t(titleKey), body: body || t('teamBotQueue.attachmentTask') };
  }

  if (kind === 'system') {
    if (title === '账号权限已更新' || title === 'Account permissions updated') {
      const match =
        /^(?:系统管理员已将你的系统角色调整为：|A system administrator changed your system role to:\s*)(.+)$/i.exec(
          body,
        );
      const role = match?.[1]?.trim();
      const roleKey = role ? roleLabels.get(role.toLowerCase()) : undefined;
      return {
        title: t('notifications.systemRoleUpdatedTitle'),
        body: role
          ? t('notifications.systemRoleUpdatedBody', { role: roleKey ? t(roleKey) : role })
          : body,
      };
    }
    const adminAdded =
      /^已将你加入群聊「([\s\S]+)」$/.exec(title) ??
      /^(?:An administrator|A system administrator) added you to (?:the )?group [“"]([\s\S]+)[”"]$/i.exec(
        title,
      );
    if (adminAdded) {
      return {
        title: t('notifications.adminAddedToGroupTitle', { group: adminAdded[1] }),
        body: t('notifications.adminAddedToGroupBody'),
      };
    }
    const invitation =
      /^([\s\S]+?) 邀请你加入群聊「([\s\S]+)」$/.exec(title) ??
      /^([\s\S]+?) invited you to join (?:the )?group [“"]([\s\S]+)[”"]$/i.exec(title);
    if (invitation) {
      return {
        title: t('notifications.invitedToGroupTitle', {
          inviter: invitation[1],
          group: invitation[2],
        }),
        body,
      };
    }
    const added = /^(?:已加入群组：|Added to group:\s*)([\s\S]+)$/i.exec(title);
    if (added) {
      return {
        title: t('notifications.addedToGroupTitle', { group: added[1] }),
        body: t('notifications.addedToGroupBody'),
      };
    }
    if (
      title === 'EnterpriseAgent 通知已可用' ||
      title === 'EnterpriseAgent の通知が利用できます' ||
      title === 'EnterpriseAgent notifications are working'
    ) {
      return { title: t('notifications.testTitle'), body: t('notifications.testBody') };
    }
  }

  if (kind === 'approval_required' || kind === 'connector_approval_required') {
    const pending = /^Approval `(.+)` is waiting for your decision\.$/.exec(body);
    const waiting = pending ? t('notifications.approvalWaitingBody', { id: pending[1] }) : null;
    if (kind === 'connector_approval_required') {
      const connector = formatConnectorApproval(body, waiting ?? '', t);
      return { title: connector.title, body: connector.detail };
    }
    return {
      title: title.startsWith('Approval required: ')
        ? t('notifications.approvalTitle', { title: title.slice('Approval required: '.length) })
        : title,
      body: waiting ?? body,
    };
  }

  if (kind === 'reminder' && title === 'Task completed') {
    const seconds = body.match(/^Your request finished in (\d+) seconds\./)?.[1];
    return {
      title: t('notifications.taskCompleted'),
      body: seconds ? t('notifications.taskCompletedBody', { seconds }) : body,
    };
  }

  if (kind === 'reminder' || kind === 'routine_report') {
    const prefix = kind === 'reminder' ? 'Reminder: ' : 'Report: ';
    return {
      title: title.startsWith(prefix)
        ? t(kind === 'reminder' ? 'notifications.reminderTitle' : 'notifications.reportTitle', {
            name: title.slice(prefix.length),
          })
        : title,
      body: formatRoutineFinishedBody(body, t),
    };
  }

  return { title, body };
}
