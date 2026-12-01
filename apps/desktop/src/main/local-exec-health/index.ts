/**
 * Manages the local `ea-daemon` sidecar process, health verification, and circular log diagnostics.
 * Automatically avoids spawning duplicate processes when pointed at a remote Mac mini daemon or
 * an already-healthy loopback instance.
 */
import { spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import type { HealthStatus, HostDaemonDiagnostics } from '../../shared/ea-types.js';

export interface DaemonSupervisorOptions {
  repoRoot: string;
  dataDirOverride?: string;
  authToken?: string;
  daemonUrl: string;
}

export class LocalDaemonSupervisor {
  readonly #repoRoot: string;
  #dataDirOverride?: string;
  #authToken: string;
  #daemonUrl: string;
  #proc: ChildProcess | null = null;
  #managedByApp = false;
  #binaryPath: string | null = null;
  #lastError: string | null = null;
  readonly #logs: string[] = [];

  constructor(options: DaemonSupervisorOptions) {
    this.#repoRoot = options.repoRoot;
    this.#dataDirOverride = options.dataDirOverride;
    this.#authToken = options.authToken ?? '';
    this.#daemonUrl = options.daemonUrl;
  }

  setEndpoint(daemonUrl: string, authToken: string): void {
    this.#daemonUrl = daemonUrl;
    this.#authToken = authToken;
  }

  findBinary(): string | null {
    const candidates = [
      path.join(this.#repoRoot, 'target', 'release', 'ea-daemon'),
      path.join(this.#repoRoot, 'target', 'debug', 'ea-daemon'),
    ];
    for (const candidate of candidates) {
      if (fs.existsSync(candidate)) {
        return candidate;
      }
    }
    return null;
  }

  async checkHealth(): Promise<HealthStatus | null> {
    try {
      const base = this.#daemonUrl.replace(/\/+$/, '');
      const headers: Record<string, string> = {};
      if (this.#authToken.trim()) {
        headers['Authorization'] = `Bearer ${this.#authToken.trim()}`;
      }
      const res = await fetch(`${base}/api/health`, {
        headers,
        signal: AbortSignal.timeout(1500),
      });
      if (!res.ok) return null;
      return (await res.json()) as HealthStatus;
    } catch {
      return null;
    }
  }

  async ensureStarted(): Promise<HostDaemonDiagnostics> {
    const existing = await this.checkHealth();
    if (existing) {
      this.#lastError = null;
      return this.getDiagnostics(existing);
    }

    let parsed: URL;
    try {
      parsed = new URL(this.#daemonUrl);
    } catch {
      this.#lastError = `Invalid daemon URL: ${this.#daemonUrl}`;
      return this.getDiagnostics(null);
    }

    const isLoopback =
      parsed.hostname === '127.0.0.1' ||
      parsed.hostname === 'localhost' ||
      parsed.hostname === '::1';

    if (!isLoopback) {
      this.#lastError = `Remote daemon ${this.#daemonUrl} is unreachable`;
      return this.getDiagnostics(null);
    }

    const bin = this.findBinary();
    this.#binaryPath = bin;
    if (!bin) {
      this.#lastError = 'ea-daemon binary not built yet (run cargo build --release -p ea-daemon)';
      return this.getDiagnostics(null);
    }

    const port = parsed.port || '9800';
    const args = ['serve', '--host', parsed.hostname, '--port', port];
    if (this.#dataDirOverride) {
      args.push('--data-dir', this.#dataDirOverride);
    }
    if (this.#authToken.trim()) {
      args.push('--auth-token', this.#authToken.trim());
    }

    this.#appendLog(`spawning ${bin} ${args.join(' ')}`);
    const proc = spawn(bin, args, {
      cwd: this.#repoRoot,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env },
    });
    this.#proc = proc;
    this.#managedByApp = true;

    proc.stdout?.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split(/\r?\n/)) {
        if (line.trim()) this.#appendLog(line);
      }
    });
    proc.stderr?.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split(/\r?\n/)) {
        if (line.trim()) this.#appendLog(`[stderr] ${line}`);
      }
    });
    proc.on('exit', (code, signal) => {
      this.#appendLog(`ea-daemon exited (code=${String(code)}, signal=${String(signal)})`);
      if (this.#proc === proc) {
        this.#proc = null;
      }
    });

    for (let attempt = 0; attempt < 40; attempt += 1) {
      const health = await this.checkHealth();
      if (health) {
        this.#lastError = null;
        return this.getDiagnostics(health);
      }
      await new Promise((r) => setTimeout(r, 150));
    }

    this.#lastError = 'ea-daemon health check timed out after 6s';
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
      lastError: this.#lastError,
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
