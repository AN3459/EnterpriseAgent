/** Safe macOS Notification Center fallback used when Electron banners are silently dropped. */
import { execFile } from 'node:child_process';

export const MAC_NOTIFY_APPLESCRIPT = [
  'on run argv',
  '  set notifTitle to item 1 of argv',
  '  set notifBody to item 2 of argv',
  '  set withSound to item 3 of argv',
  '  if withSound is "1" then',
  '    display notification notifBody with title "EnterpriseAgent" subtitle notifTitle sound name "Glass"',
  '  else',
  '    display notification notifBody with title "EnterpriseAgent" subtitle notifTitle',
  '  end if',
  'end run',
].join('\n');

export type OsascriptRunner = (
  file: string,
  args: string[],
  options: { timeout: number },
  callback: (error: Error | null) => void,
) => void;

export function fallbackMacOsNotification(
  title: string,
  body: string,
  sound: boolean,
  runner: OsascriptRunner = execFile as unknown as OsascriptRunner,
): Promise<boolean> {
  return new Promise((resolve) => {
    runner(
      '/usr/bin/osascript',
      [
        '-e',
        MAC_NOTIFY_APPLESCRIPT,
        title.slice(0, 120),
        body.slice(0, 300),
        sound ? '1' : '0',
      ],
      { timeout: 4000 },
      (err) => resolve(!err),
    );
  });
}
