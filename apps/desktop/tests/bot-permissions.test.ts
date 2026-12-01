import test from 'node:test';
import assert from 'node:assert/strict';
import {
  canApproveAgentAction,
  canCreateAgentRoutine,
  canManageAgentProfile,
} from '../src/renderer/bot-config-navigation/index.js';
import { formatAppRoute, parseAppRoute } from '../src/shared/link-registry/index.js';

test('Team Bot RBAC helpers enforce owner, manager, approver, and routine permissions', () => {
  const teamBot = {
    kind: 'team_bot' as const,
    owner_id: 'usr_alice',
    managers: ['usr_bob'],
    approver_ids: ['usr_sec'],
    allow_collaborator_routines: false,
  };

  assert.equal(canManageAgentProfile(teamBot, 'usr_alice'), true);
  assert.equal(canManageAgentProfile(teamBot, 'usr_bob'), true);
  assert.equal(canManageAgentProfile(teamBot, 'usr_carol'), false);

  assert.equal(canApproveAgentAction(teamBot, 'usr_sec'), true);
  assert.equal(canApproveAgentAction(teamBot, 'usr_alice'), true);
  assert.equal(canApproveAgentAction(teamBot, 'usr_carol'), false);

  assert.equal(canCreateAgentRoutine(teamBot, 'usr_carol'), false);
  assert.equal(
    canCreateAgentRoutine({ ...teamBot, allow_collaborator_routines: true }, 'usr_carol'),
    true,
  );

  const personal = {
    kind: 'personal' as const,
    owner_id: 'usr_alice',
    managers: [],
    approver_ids: [],
    allow_collaborator_routines: false,
  };
  assert.equal(canApproveAgentAction(personal, 'usr_alice'), true);
  assert.equal(canApproveAgentAction(personal, 'usr_bob'), false);
});

test('Deep-link route codec roundtrips enterprise-agent://v1 routes', () => {
  const route = {
    kind: 'agent' as const,
    agentId: 'agt_team_sec_fixer',
    sessionId: 'ses_123',
    tab: 'secrets' as const,
  };
  const url = formatAppRoute(route);
  assert.equal(url, 'enterprise-agent://v1/agent/agt_team_sec_fixer?sessionId=ses_123&tab=secrets');
  assert.deepEqual(parseAppRoute(url), route);
  assert.deepEqual(parseAppRoute('grokbot://v1/settings'), { kind: 'settings' });
  assert.equal(parseAppRoute('https://example.com/agent/foo'), null);
});
