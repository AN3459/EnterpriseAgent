/**
 * Manages the local `ea-daemon` sidecar process, health verification, and circular log diagnostics.
 * Automatically avoids spawning duplicate processes when pointed at a remote Mac mini daemon or
 * an already-healthy loopback instance.
 */
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { isLoopbackDaemonUrl, normalizeDaemonUrl } from '../../shared/daemon-endpoint.js';
import type { HealthStatus, HostDaemonDiagnostics } from '../../shared/ea-types.js';
import { FALLBACK_LOCALE, translate } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';

export interface DaemonSupervisorOptions {
  repoRoot: string;
  dataDirOverride?: string;
  authToken?: string;
  daemonUrl: string;
  /** Returns the currently selected UI locale so diagnostics are readable in-app. */
  getLocale?: () => Locale;
}

export class LocalDaemonSupervisor {
  readonly #repoRoot: string;
  #dataDirOverride?: string;
  #authToken: string;
  #daemonUrl: string;
  #proc: ChildProcess | null = null;
  #managedByApp = false;
  #binaryPath: string | null = null;
  #lastErrorKey: Parameters<typeof translate>[1] | null = null;
  #lastErrorParams: Parameters<typeof translate>[2];
  readonly #getLocale: () => Locale;
  readonly #logs: string[] = [];

  constructor(options: DaemonSupervisorOptions) {
    this.#repoRoot = options.repoRoot;
    this.#dataDirOverride = options.dataDirOverride;
    this.#authToken = options.authToken ?? '';
    this.#daemonUrl = options.daemonUrl;
    this.#getLocale = options.getLocale ?? (() => FALLBACK_LOCALE);
  }

  #setError(key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]): void {
    this.#lastErrorKey = key;
    this.#lastErrorParams = params;
  }

  #translateError(): string | null {
    if (!this.#lastErrorKey) return null;
    return translate(this.#getLocale(), this.#lastErrorKey, this.#lastErrorParams);
  }

  setEndpoint(daemonUrl: string, authToken: string): void {
    if (this.#daemonUrl !== daemonUrl || this.#authToken !== authToken) this.stop();
    this.#daemonUrl = daemonUrl;
    this.#authToken = authToken;
  }

  findBinary(): string | null {
    // Cargo emits `ea-daemon.exe` on Windows; keep the platform-neutral name for Unix hosts.
    const binaryName = process.platform === 'win32' ? 'ea-daemon.exe' : 'ea-daemon';
    // Validate the just-built workspace daemon even when a previous release is installed.
    if (process.argv.includes('--smoke-test')) {
      const debug = path.join(this.#repoRoot, 'target', 'debug', binaryName);
      if (fs.existsSync(debug)) return debug;
    }
    if (process.resourcesPath) {
      const bundled = path.join(process.resourcesPath, 'bin', binaryName);
      if (fs.existsSync(bundled)) return bundled;
    }
    const workspaceBins = [
      path.join(this.#repoRoot, 'target', 'release', binaryName),
      path.join(this.#repoRoot, 'target', 'debug', binaryName),
    ].filter((candidate) => fs.existsSync(candidate));
    if (workspaceBins.length === 0) return null;
    workspaceBins.sort((a, b) => {
      try {
        return fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs;
      } catch {
        return 0;
      }
    });
    return workspaceBins[0] ?? null;
  }

  async checkHealth(): Promise<HealthStatus | null> {
    try {
      const base = normalizeDaemonUrl(this.#daemonUrl);
      if (!base) return null;
      const headers: Record<string, string> = {};
      if (this.#authToken.trim()) {
        headers['Authorization'] = `Bearer ${this.#authToken.trim()}`;
      }
      const res = await fetch(`${base}/api/health`, {
        headers,
        redirect: 'error',
        signal: AbortSignal.timeout(1500),
      });
      if (!res.ok) return null;
      return (await res.json()) as HealthStatus;
    } catch {
      return null;
    }
  }

  /**
   * Development-loop guard: when a locally rebuilt `target/release/ea-daemon` is newer than the
   * running loopback process, terminate the stale process before spawning the new binary. This
   * prevents the renderer from running new code against an old daemon schema for hours.
   */
  async #restartIfNewerBinary(health: HealthStatus): Promise<boolean> {
    if (!isLoopbackDaemonUrl(this.#daemonUrl) || !health.binary_mtime_ms) return false;
    const bin = this.findBinary();
    if (!bin) return false;
    let binMtimeMs = 0;
    try {
      binMtimeMs = fs.statSync(bin).mtimeMs;
    } catch {
      return false;
    }
    if (binMtimeMs <= health.binary_mtime_ms + 750) return false;

    this.#appendLog(
      `newer ea-daemon binary detected (${Math.round(binMtimeMs)} > ${health.binary_mtime_ms}); restarting`,
    );
    if (this.#proc) {
      this.stop();
    } else if (health.pid) {
      try {
        process.kill(health.pid, 'SIGTERM');
      } catch {
        return false;
      }
    }
    for (let attempt = 0; attempt < 30; attempt += 1) {
      await new Promise((r) => setTimeout(r, 100));
      if (!(await this.checkHealth())) return true;
    }
    this.#appendLog('stale ea-daemon did not stop within 3 seconds; keeping existing process');
    return false;
  }

  async ensureStarted(): Promise<HostDaemonDiagnostics> {
    const existing = await this.checkHealth();
    if (existing) {
      if (!(await this.#restartIfNewerBinary(existing))) {
        this.#lastErrorKey = null;
        this.#lastErrorParams = undefined;
        return this.getDiagnostics(existing);
      }
      // The old loopback process has exited; fall through to spawn the fresh binary.
    }

    let parsed: URL;
    try {
      parsed = new URL(this.#daemonUrl);
    } catch {
      this.#setError('daemon.errors.invalidUrl', { url: this.#daemonUrl });
      return this.getDiagnostics(null);
    }

    if (!isLoopbackDaemonUrl(this.#daemonUrl)) {
      this.#setError('daemon.errors.remoteUnreachable', { url: this.#daemonUrl });
      return this.getDiagnostics(null);
    }

    const bin = this.findBinary();
    this.#binaryPath = bin;
    if (!bin) {
      this.#setError('daemon.errors.binaryMissing');
      return this.getDiagnostics(null);
    }

    const port = parsed.port || '9800';
    const args = ['serve', '--host', parsed.hostname.replace(/^\[|\]$/g, ''), '--port', port];
    if (this.#dataDirOverride) {
      args.push('--data-dir', this.#dataDirOverride);
    }

    const spawnedAtMs = Date.now();
    let firstOutputAtMs: number | null = null;
    let lastPhase = 'spawned';
    let procExited = false;
    let exitCode: number | null = null;
    let exitSignal: string | null = null;
    const recordStartupLine = (line: string) => {
      if (firstOutputAtMs === null) {
        firstOutputAtMs = Date.now();
        lastPhase = 'output_received';
      }
      const m = /\bphase=([a-z0-9_]+)/i.exec(line);
      if (m?.[1]) {
        lastPhase = m[1];
      }
    };

    this.#appendLog(`spawning ${bin} ${args.join(' ')}`);
    const proc = spawn(bin, args, {
      cwd: this.#repoRoot,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env, EA_AUTH_TOKEN: this.#authToken.trim() },
    });
    this.#proc = proc;
    this.#managedByApp = true;

    proc.stdout?.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split(/\r?\n/)) {
        if (line.trim()) {
          recordStartupLine(line);
          this.#appendLog(line);
        }
      }
    });
    proc.stderr?.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split(/\r?\n/)) {
        if (line.trim()) {
          recordStartupLine(line);
          this.#appendLog(`[stderr] ${line}`);
        }
      }
    });
    proc.on('exit', (code, signal) => {
      procExited = true;
      exitCode = code;
      exitSignal = signal;
      this.#appendLog(`ea-daemon exited (code=${String(code)}, signal=${String(signal)})`);
      if (this.#proc === proc) {
        this.#proc = null;
      }
    });

    for (let attempt = 0; attempt < 40; attempt += 1) {
      if (procExited) break;
      const health = await this.checkHealth();
      if (health) {
        const readyMs = Date.now() - spawnedAtMs;
        this.#appendLog(
          `daemon ready in ${readyMs}ms (attempts=${attempt + 1}, first_log_ms=${
            firstOutputAtMs !== null ? firstOutputAtMs - spawnedAtMs : -1
          }, last_phase=${lastPhase})`,
        );
        this.#lastErrorKey = null;
        this.#lastErrorParams = undefined;
        return this.getDiagnostics(health);
      }
      await new Promise((r) => setTimeout(r, 150));
    }

    const totalMs = Date.now() - spawnedAtMs;
    this.#appendLog(
      `daemon startup failed after ${totalMs}ms (last_phase=${lastPhase}, exited=${String(
        procExited,
      )}, code=${String(exitCode)}, signal=${String(exitSignal)})`,
    );
    this.#setError('daemon.errors.healthTimeout');
    return this.getDiagnostics(null);
  }

  async restart(): Promise<HostDaemonDiagnostics> {
    this.stop();
    await new Promise((r) => setTimeout(r, 250));
    return this.ensureStarted();
  }

  stop(): void {
    if (this.#proc && !this.#proc.killed) {
      this.#proc.kill('SIGTERM');
    }
    this.#proc = null;
    this.#managedByApp = false;
  }

  getLogs(): string[] {
    return [...this.#logs];
  }

  async diagnosticsSnapshot(): Promise<HostDaemonDiagnostics> {
    const health = await this.checkHealth();
    return this.getDiagnostics(health);
  }

  getDiagnostics(health: HealthStatus | null): HostDaemonDiagnostics {
    return {
      reachable: health !== null,
      daemonUrl: this.#daemonUrl,
      managedByApp: this.#managedByApp,
      pid: this.#proc?.pid ?? null,
      binaryPath: this.#binaryPath ?? this.findBinary(),
      lastError: this.#translateError(),
      health,
      logs: this.getLogs(),
    };
  }

  #appendLog(line: string): void {
    this.#logs.push(line);
    if (this.#logs.length > 200) {
      this.#logs.splice(0, this.#logs.length - 200);
    }
  }
}
