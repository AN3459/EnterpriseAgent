/**
 * esbuild-based build pipeline for EnterpriseAgent Desktop.
 * Produces:
 *   - build/app/main/index.cjs      (Electron main process, CJS, electron external)
 *   - build/app/preload/index.cjs   (Context-isolated preload bridge, CJS, electron external)
 *   - build/app/renderer/assets/    (React 19 + TypeScript ESM bundle + CSS)
 *   - build/app/renderer/index.html
 */
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import esbuild from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
export const desktopRoot = path.resolve(here, '..');
export const buildAppRoot = path.join(desktopRoot, 'build', 'app');

const isWatch = process.argv.includes('--watch');

async function copyRendererHtml() {
  const srcHtml = path.join(desktopRoot, 'src', 'renderer', 'index.html');
  const destDir = path.join(buildAppRoot, 'renderer');
  await fs.mkdir(destDir, { recursive: true });
  await fs.copyFile(srcHtml, path.join(destDir, 'index.html'));
}

export async function runBuild() {
  await fs.mkdir(path.join(buildAppRoot, 'main'), { recursive: true });
  await fs.mkdir(path.join(buildAppRoot, 'preload'), { recursive: true });
  await fs.mkdir(path.join(buildAppRoot, 'renderer', 'assets'), { recursive: true });
  await copyRendererHtml();

  const mainCtx = await esbuild.context({
    entryPoints: [path.join(desktopRoot, 'src', 'main', 'index.ts')],
    outfile: path.join(buildAppRoot, 'main', 'index.cjs'),
    bundle: true,
    platform: 'node',
    format: 'cjs',
    target: 'node22',
    external: ['electron'],
    sourcemap: true,
    logLevel: 'info',
  });

  const preloadCtx = await esbuild.context({
    entryPoints: [path.join(desktopRoot, 'src', 'preload', 'index.ts')],
    outfile: path.join(buildAppRoot, 'preload', 'index.cjs'),
    bundle: true,
    platform: 'node',
    format: 'cjs',
    target: 'node22',
    external: ['electron'],
    sourcemap: true,
    logLevel: 'info',
  });

  const rendererCtx = await esbuild.context({
    entryPoints: [path.join(desktopRoot, 'src', 'renderer', 'main.tsx')],
    outfile: path.join(buildAppRoot, 'renderer', 'assets', 'app.js'),
    bundle: true,
    platform: 'browser',
    format: 'esm',
    target: 'chrome132',
    jsx: 'automatic',
    loader: { '.woff2': 'file', '.svg': 'dataurl' },
    publicPath: './',
    sourcemap: true,
    logLevel: 'info',
  });

  await Promise.all([mainCtx.rebuild(), preloadCtx.rebuild(), rendererCtx.rebuild()]);

  if (isWatch) {
    await Promise.all([mainCtx.watch(), preloadCtx.watch(), rendererCtx.watch()]);
    console.log('[build] Watching src/ for incremental rebuilds...');
    return { mainCtx, preloadCtx, rendererCtx };
  }

  await Promise.all([mainCtx.dispose(), preloadCtx.dispose(), rendererCtx.dispose()]);
  return null;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  runBuild().catch((error) => {
    console.error('[build] Failed:', error);
    process.exit(1);
  });
}
