/**
 * Launches EnterpriseAgent Desktop via Electron, optionally running esbuild in watch mode.
 */
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { runBuild } from './build.mjs';

const require = createRequire(import.meta.url);
const electronBin = require('electron');
const desktopRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const watch = process.argv.includes('--watch');

async function main() {
  const contexts = watch ? await runBuild() : null;
  const child = spawn(electronBin, [desktopRoot, ...process.argv.slice(2)], {
    cwd: desktopRoot,
    stdio: 'inherit',
    env: { ...process.env },
  });

  child.on('exit', async (code) => {
    if (contexts) {
      await Promise.all([
        contexts.mainCtx.dispose(),
        contexts.preloadCtx.dispose(),
        contexts.rendererCtx.dispose(),
      ]);
    }
    process.exit(code ?? 0);
  });
}

main().catch((error) => {
  console.error('[start] Failed:', error);
  process.exit(1);
});
