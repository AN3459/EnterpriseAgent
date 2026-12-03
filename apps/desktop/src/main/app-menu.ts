/**
 * Localized native application menu.
 *
 * Electron's default menu follows the OS language, which can diverge from the in-app language
 * selected in Settings. Rebuilding the menu from the persisted locale keeps both surfaces aligned.
 */
import { Menu } from 'electron';
import type { MenuItemConstructorOptions } from 'electron';
import { translate } from '../shared/i18n/index.js';
import type { Locale } from '../shared/i18n/index.js';

const APP_NAME = 'EnterpriseAgent';

export function applyApplicationMenu(locale: Locale): void {
  const t = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) =>
    translate(locale, key, params);
  const isMac = process.platform === 'darwin';

  const template: MenuItemConstructorOptions[] = [];

  if (isMac) {
    template.push({
      label: APP_NAME,
      submenu: [
        { role: 'about', label: t('menu.about', { app: APP_NAME }) },
        { type: 'separator' },
        { role: 'services', label: t('menu.services') },
        { type: 'separator' },
        { role: 'hide', label: t('menu.hide', { app: APP_NAME }) },
        { role: 'hideOthers', label: t('menu.hideOthers') },
        { role: 'unhide', label: t('menu.showAll') },
        { type: 'separator' },
        { role: 'quit', label: t('menu.quit', { app: APP_NAME }) },
      ],
    });
  }

  template.push({
    label: t('menu.file'),
    submenu: [
      { role: 'close', label: t('menu.closeWindow') },
      ...(isMac
        ? []
        : [
            { type: 'separator' as const },
            { role: 'quit' as const, label: t('menu.quit', { app: APP_NAME }) },
          ]),
    ],
  });

  template.push({
    label: t('menu.edit'),
    submenu: [
      { role: 'undo', label: t('menu.undo') },
      { role: 'redo', label: t('menu.redo') },
      { type: 'separator' },
      { role: 'cut', label: t('menu.cut') },
      { role: 'copy', label: t('menu.copy') },
      { role: 'paste', label: t('menu.paste') },
      { role: 'selectAll', label: t('menu.selectAll') },
    ],
  });

  template.push({
    label: t('menu.view'),
    submenu: [
      { role: 'reload', label: t('menu.reload') },
      { role: 'forceReload', label: t('menu.forceReload') },
      { role: 'toggleDevTools', label: t('menu.toggleDevTools') },
      { type: 'separator' },
      { role: 'resetZoom', label: t('menu.resetZoom') },
      { role: 'zoomIn', label: t('menu.zoomIn') },
      { role: 'zoomOut', label: t('menu.zoomOut') },
      { type: 'separator' },
      { role: 'togglefullscreen', label: t('menu.toggleFullscreen') },
    ],
  });

  template.push({
    label: t('menu.window'),
    submenu: [
      { role: 'minimize', label: t('menu.minimize') },
      { role: 'zoom', label: t('menu.zoom') },
      ...(isMac
        ? [
            { type: 'separator' as const },
            { role: 'front' as const, label: t('menu.bringAllToFront') },
          ]
        : []),
    ],
  });

  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}
