import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';

const domSuites = [
  'chat-composer-ime.test.tsx',
  'connectors-and-easy-mcp.test.tsx',
  'new-conversation-group-humans.test.tsx',
  'login-server-connection.test.tsx',
  'routine-main-chat-os-notification.test.tsx',
  'notification-localization.test.tsx',
  'settings-and-permission-layout.test.tsx',
  'markdown-gfm-rendering.test.tsx',
  'media-lightbox.test.tsx',
  'office-stage-preview-and-delivery.test.tsx',
  'team-bot-queue-visibility.test.tsx',
  'team-bot-delete-and-chat-flow.test.tsx',
  'create-team-bot-import-and-password.test.tsx',
  'busy-delivery-capsules.test.tsx',
  'continuous-chat.test.tsx',
  'memory-receipts.test.tsx',
  'p7-departments-ops-proactive.test.tsx',
  'stage-a-admin-proactive.test.tsx',
  'stage-c-tool-skill-governance.test.tsx',
  'stage-d-managed-git-workspace.test.tsx',
  'stage-e-bot-collab-shared-artifacts.test.tsx',
  'stage-f-workflows-knowledge-ops.test.tsx',
  'desktop-controls.test.tsx',
  'user-question-card.test.tsx',
  'rd-pipeline-board.test.tsx',
];
const testFiles = [
  ...readdirSync('tests')
    .filter((name) => name.endsWith('.test.ts'))
    .map((name) => `tests/${name}`),
  ...readdirSync('src/renderer/__tests__')
    .filter((name) => name.endsWith('.test.tsx') && !domSuites.includes(name))
    .map((name) => `src/renderer/__tests__/${name}`),
];

const node = spawnSync(process.execPath, ['--import', 'tsx', '--test', ...testFiles], {
  stdio: 'inherit',
});
if (node.status !== 0) process.exit(node.status ?? 1);

const vitest = spawnSync(
  process.execPath,
  ['node_modules/vitest/vitest.mjs', 'run', ...domSuites],
  {
    stdio: 'inherit',
  },
);
process.exit(vitest.status ?? 1);
