// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import type { DaemonEndpointProbe } from '../../shared/daemon-endpoint.js';
import { LoginPage } from '../views/login/login-page.js';

vi.mock('../views/login/boro-peek-head.js', () => ({ BoroPeekHead: () => null }));

it('opens the connection panel offline and unlocks remote sign-in after testing and saving', async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const container = document.createElement('div');
  document.body.append(container);
  const root = createRoot(container);
  const onProbe = vi.fn(async ({ daemonUrl, authToken }): Promise<DaemonEndpointProbe> =>
    daemonUrl === 'http://mac-mini.local:9800'
      ? authToken === 'configured-token'
        ? { reachable: true, authRequired: true, version: '0.1.0', latencyMs: 8 }
        : { reachable: true, authRequired: true, error: 'unauthorized', latencyMs: 8 }
      : { reachable: false, error: 'unreachable', latencyMs: 5 },
  );
  const onSave = vi.fn(async () => {});
  const onAuthenticate = vi.fn();
  try {
    await act(async () =>
      root.render(
        <LoginPage
          endpoint={{
            daemonUrl: 'http://old-server.test:9800',
            authToken: '',
            allowDemoAccounts: false,
          }}
          onProbeEndpoint={onProbe}
          onSaveEndpoint={onSave}
          onAuthenticate={onAuthenticate}
          onLoginComplete={() => {}}
        />,
      ),
    );
    const login = container.querySelector<HTMLButtonElement>(
      '.boro-login-form button[type="submit"]',
    )!;
    const form = container.querySelector<HTMLFormElement>('.boro-server-form')!;
    const address = form.querySelector<HTMLInputElement>('input[type="url"]')!;
    const token = form.querySelector<HTMLInputElement>('input[type="password"]')!;
    expect(login.disabled).toBe(true);
    expect(container.querySelector('.boro-help-toggle, .boro-sso-wrap')).toBeNull();
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    const type = (input: HTMLInputElement, value: string) => {
      setter.call(input, value);
      input.dispatchEvent(new Event('input', { bubbles: true }));
    };
    const submit = () =>
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await act(async () => type(address, 'http://mac-mini.local:9800'));
    await act(async () => {
      submit();
    });
    expect(onSave).not.toHaveBeenCalled();
    expect(login.disabled).toBe(true);
    await act(async () => type(token, 'configured-token'));
    await act(async () => {
      submit();
    });
    expect(onSave).toHaveBeenCalledWith({
      daemonUrl: 'http://mac-mini.local:9800',
      authToken: 'configured-token',
    });
    expect(container.querySelector('.boro-server-form')).toBeNull();
    expect(login.disabled).toBe(false);
    expect(onAuthenticate).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
