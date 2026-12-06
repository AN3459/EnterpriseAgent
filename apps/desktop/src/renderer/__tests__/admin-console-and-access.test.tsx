import assert from 'node:assert/strict';
import test from 'node:test';
import {
  canConfigureSystem,
  canManageTeamBot,
} from '../bot-config-navigation/index.js';
import {
  roleLabel,
  visibilityLabel,
} from '../views/modals/admin-console-panel.js';
import { translate } from '../../shared/i18n/index.js';
import type { AgentProfile, PrincipalRecord } from '../../shared/ea-types.js';

const sysAdmin: Pick<PrincipalRecord, 'id' | 'system_role'> = {
  id: 'usr_alice',
  system_role: 'system_admin',
};
const botAdmin: Pick<PrincipalRecord, 'id' | 'system_role'> = {
  id: 'usr_carol',
  system_role: 'team_bot_admin',
};
const member: Pick<PrincipalRecord, 'id' | 'system_role'> = {
  id: 'usr_bob',
  system_role: 'member',
};
const foreignBot = {
  kind: 'team_bot',
  owner_id: 'usr_carol',
  managers: ['usr_carol'],
} as Pick<AgentProfile, 'kind' | 'owner_id' | 'managers'>;

test('SystemAdmin and TeamBotAdmin can edit a Team Bot they do not own', () => {
  assert.equal(canConfigureSystem(sysAdmin), true);
  assert.equal(canManageTeamBot(foreignBot, sysAdmin), true);
  assert.equal(canManageTeamBot(foreignBot, botAdmin), true);
  assert.equal(canManageTeamBot(foreignBot, member), false);
});

test('scoped manager can manage only the assigned Team Bot', () => {
  const scoped = { ...foreignBot, managers: ['usr_bob'] };
  assert.equal(canManageTeamBot(scoped, member), true);
  assert.equal(canManageTeamBot(foreignBot, member), false);
});

test('admin console role and visibility labels are localized in all locales', () => {
  for (const locale of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    const t = (key: string) => translate(locale, key as never);
    assert.notEqual(roleLabel('system_admin', t), 'system_admin');
    assert.notEqual(roleLabel('team_bot_admin', t), 'team_bot_admin');
    assert.notEqual(roleLabel('member', t), 'member');
    assert.notEqual(visibilityLabel('restricted', t), 'restricted');
    assert.notEqual(visibilityLabel('organization', t), 'organization');
  }
  assert.equal(translate('zh-CN', 'adminConsole.adminTitle'), '组织与虚拟员工权限中心');
});

test('admin console exposes required overview and assignment contracts', () => {
  const keys = [
    'adminConsole.adminTotalUsers',
    'adminConsole.adminManagedBots',
    'adminConsole.adminJoinedGroups',
    'adminConsole.adminManagedGroups',
    'adminConsole.adminApprovers',
    'adminConsole.adminSavePermissions',
  ] as const;
  for (const key of keys) {
    assert.notEqual(translate('zh-CN', key), key);
  }
});
