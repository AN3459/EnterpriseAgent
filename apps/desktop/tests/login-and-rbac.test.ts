import test from 'node:test';
import assert from 'node:assert/strict';
import type { AgentProfile, PrincipalRecord } from '../src/shared/ea-types.js';
import {
  canConfigureSystem,
  canManageSkills,
  canManageTeamBot,
  getSystemRoleLabel,
} from '../src/renderer/bot-config-navigation/index.js';
import {
  computeBoroPeekState,
  validateEmployeeLogin,
} from '../src/renderer/views/login/login-auth.js';

const sysAdmin: PrincipalRecord = {
  id: 'usr_alice',
  employee_id: 'E1001',
  display_name: 'Alice Chen',
  email: 'alice@enterprise.local',
  role_title: 'SecOps Lead',
  department: 'SecOps & AI Platform',
  system_role: 'system_admin',
};

const botAdmin: PrincipalRecord = {
  id: 'usr_carol',
  employee_id: 'E1002',
  display_name: 'Carol Lin',
  email: 'carol@enterprise.local',
  role_title: 'SRE Manager',
  department: 'SRE & Reliability',
  system_role: 'team_bot_admin',
};

const member: PrincipalRecord = {
  id: 'usr_bob',
  employee_id: 'E1003',
  display_name: 'Bob Wu',
  email: 'bob@enterprise.local',
  role_title: 'Senior Backend Engineer',
  department: 'Backend Engineering',
  system_role: 'member',
};

const secFixerBot: AgentProfile = {
  id: 'agt_team_sec_fixer',
  kind: 'team_bot',
  name: 'OSS Vuln & Dependency Fixer',
  handle: 'sec-fixer',
  description: 'Security bot',
  instructions: 'Fix CVEs',
  avatar_shape: 'shield',
  avatar_color: 'purple',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Chen',
  managers: ['usr_alice', 'usr_carol'],
  published: true,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: true,
  skill_names: ['oss-vuln-remediation'],
  mcp_server_ids: [],
  allow_collaborator_routines: true,
  approver_ids: ['usr_alice', 'usr_carol'],
  suggested_prompts: [],
  created_at_ms: 1,
  updated_at_ms: 1,
};

test('validateEmployeeLogin enforces employee ID / email & password length', () => {
  assert.equal(validateEmployeeLogin('', '123456', 'zh-CN').valid, false);
  assert.equal(validateEmployeeLogin('E1', '123456', 'zh-CN').valid, false);
  assert.equal(validateEmployeeLogin('bad@domain', '123456', 'zh-CN').valid, false);
  assert.equal(validateEmployeeLogin('E1003', '123', 'zh-CN').valid, false);
  assert.equal(validateEmployeeLogin('E1003', '123456', 'zh-CN').valid, true);
  assert.equal(validateEmployeeLogin('bob@enterprise.local', '123456', 'zh-CN').valid, true);
});

test('computeBoroPeekState transitions expression, gaze, and printer LED cleanly', () => {
  const hiddenPw = computeBoroPeekState({
    focusedField: 'password',
    showPassword: false,
    accountLength: 5,
    authPhase: 'idle',
    patActive: false,
  });
  assert.equal(hiddenPw.mood, 'sleep');
  assert.equal(hiddenPw.ledTone, 'amber');

  const revealedPw = computeBoroPeekState({
    focusedField: 'password',
    showPassword: true,
    accountLength: 5,
    authPhase: 'idle',
    patActive: false,
  });
  assert.equal(revealedPw.mood, 'wink');
  assert.equal(revealedPw.ledTone, 'blue');

  const tearing = computeBoroPeekState({
    focusedField: 'none',
    showPassword: false,
    accountLength: 5,
    authPhase: 'tearing',
    patActive: false,
  });
  assert.equal(tearing.mood, 'happy');
  assert.equal(tearing.ledTone, 'emerald');
});

test('Enterprise 3-tier RBAC enforces system config, Team Bot tuning, and Skill permissions', () => {
  assert.equal(getSystemRoleLabel(sysAdmin, 'zh-CN'), '系统管理员');
  assert.equal(getSystemRoleLabel(botAdmin, 'zh-CN'), 'Team Bot 管理员');
  assert.equal(getSystemRoleLabel(member, 'zh-CN'), '普通员工');
  assert.equal(getSystemRoleLabel(sysAdmin, 'en-US'), 'System Admin');
  assert.equal(getSystemRoleLabel(botAdmin, 'ja-JP'), 'Team Bot 管理者');

  assert.equal(canConfigureSystem(sysAdmin), true);
  assert.equal(canConfigureSystem(botAdmin), false);
  assert.equal(canConfigureSystem(member), false);

  assert.equal(canManageTeamBot(secFixerBot, sysAdmin), true);
  assert.equal(canManageTeamBot(secFixerBot, botAdmin), true);
  assert.equal(canManageTeamBot(secFixerBot, member), false);

  assert.equal(canManageSkills(sysAdmin, [secFixerBot]), true);
  assert.equal(canManageSkills(botAdmin, [secFixerBot]), true);
  assert.equal(canManageSkills(member, [secFixerBot]), false);
});
