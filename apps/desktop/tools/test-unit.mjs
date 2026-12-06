import { spawnSync } from 'node:child_process';
import { readdirSync } from 'node:fs';

const connectorSuite = 'connectors-and-easy-mcp.test.tsx';
const testFiles = [
  ...readdirSync('tests')
    .filter((name) => name.endsWith('.test.ts'))
    .map((name) => `tests/${name}`),
  ...readdirSync('src/renderer/__tests__')
    .filter((name) => name.endsWith('.test.tsx') && name !== connectorSuite)
    .map((name) => `src/renderer/__tests__/${name}`),
];

const node = spawnSync(process.execPath, ['--import', 'tsx', '--test', ...testFiles], {
  stdio: 'inherit',
});
if (node.status !== 0) process.exit(node.status ?? 1);

const vitest = spawnSync(
  process.execPath,
  ['node_modules/vitest/vitest.mjs', 'run', connectorSuite],
  {
    stdio: 'inherit',
  },
);
process.exit(vitest.status ?? 1);
