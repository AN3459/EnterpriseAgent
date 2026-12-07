import assert from 'node:assert/strict';
import test from 'node:test';
import { createTranslator, SUPPORTED_LOCALES } from '../src/shared/i18n/index.js';
import { formatLocalizedNotification } from '../src/shared/i18n/notification-copy.js';

for (const locale of SUPPORTED_LOCALES) {
  test(`system notification templates use the ${locale} catalogue and preserve user data`, () => {
    const t = createTranslator(locale);
    const system = (title: string, body: string) =>
      formatLocalizedNotification({ kind: 'system', title, body }, t);
    const group = 'Release 「Phase 2」';
    for (const [title, body, role] of [
      [
        '账号权限已更新',
        '系统管理员已将你的系统角色调整为：虚拟员工管理员',
        'roles.team_bot_admin',
      ],
      [
        'Account permissions updated',
        'A system administrator changed your system role to: system_admin',
        'roles.system_admin',
      ],
      ['账号权限已更新', '系统管理员已将你的系统角色调整为：普通成员', 'roles.member'],
    ] as const) {
      assert.deepEqual(system(title, body), {
        title: t('notifications.systemRoleUpdatedTitle'),
        body: t('notifications.systemRoleUpdatedBody', { role: t(role) }),
      });
    }
    assert.deepEqual(system(`已将你加入群聊「${group}」`, '旧提示'), {
      title: t('notifications.adminAddedToGroupTitle', { group }),
      body: t('notifications.adminAddedToGroupBody'),
    });
    assert.deepEqual(system(`Alice 邀请你加入群聊「${group}」`, 'Business description'), {
      title: t('notifications.invitedToGroupTitle', { inviter: 'Alice', group }),
      body: 'Business description',
    });
    assert.deepEqual(system(`已加入群组：${group}`, '旧提示'), {
      title: t('notifications.addedToGroupTitle', { group }),
      body: t('notifications.addedToGroupBody'),
    });
    assert.deepEqual(system('EnterpriseAgent notifications are working', 'Test message'), {
      title: t('notifications.testTitle'),
      body: t('notifications.testBody'),
    });
    assert.deepEqual(system('Project alert', 'Agent-supplied text'), {
      title: 'Project alert',
      body: 'Agent-supplied text',
    });
  });

  test(`routine and approval fallbacks are localized in ${locale}`, () => {
    const t = createTranslator(locale);
    const format = (kind: string, title: string, body: string) =>
      formatLocalizedNotification({ kind, title, body }, t);
    const name = 'Build & release';
    const body = 'Routine **Build & release** finished with status `failed: network timeout`.';
    assert.deepEqual(format('reminder', `Reminder: ${name}`, body), {
      title: t('notifications.reminderTitle', { name }),
      body: t('notifications.routineFinishedBody', {
        name,
        status: t('notifications.routineStatusFailedWithDetail', { detail: 'network timeout' }),
      }),
    });
    assert.deepEqual(format('routine_report', `Report: ${name}`, 'Analysis from Boro'), {
      title: t('notifications.reportTitle', { name }),
      body: 'Analysis from Boro',
    });
    assert.deepEqual(
      format(
        'approval_required',
        'Approval required: Publish',
        'Approval `apr_42` is waiting for your decision.',
      ),
      {
        title: t('notifications.approvalTitle', { title: 'Publish' }),
        body: t('notifications.approvalWaitingBody', { id: 'apr_42' }),
      },
    );
    assert.deepEqual(
      format(
        'reminder',
        'Task completed',
        'Your request finished in 12 seconds. Open the conversation to review the result.',
      ),
      {
        title: t('notifications.taskCompleted'),
        body: t('notifications.taskCompletedBody', { seconds: 12 }),
      },
    );
    assert.deepEqual(
      format('connector_approval_required', 'Request', '{"unrecognized":"raw-detail"}'),
      {
        title: t('connectors.mcpApprovalTitle'),
        body: '',
      },
    );
  });
}
