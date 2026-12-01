/**
 * Atomic JSON file persistence with corruption isolation modeled on `main/durable-file/`.
 */
import fs from 'node:fs/promises';
import path from 'node:path';

export async function readDurableJson<T>(filePath: string, fallback: T): Promise<T> {
  try {
    const raw = await fs.readFile(filePath, 'utf8');
    return JSON.parse(raw) as T;
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code === 'ENOENT') {
      return fallback;
    }
    try {
      const corruptPath = `${filePath}.corrupt-${Date.now()}`;
      await fs.rename(filePath, corruptPath);
    } catch {
      // Ignore rename error if file vanished concurrently
    }
    return fallback;
  }
}

export async function writeDurableJson(filePath: string, data: unknown): Promise<void> {
  await fs.mkdir(path.dirname(filePath), { recursive: true });
  const tmpPath = `${filePath}.tmp-${process.pid}-${Date.now()}`;
  const serialized = `${JSON.stringify(data, null, 2)}\n`;
  await fs.writeFile(tmpPath, serialized, { mode: 0o600 });
  await fs.rename(tmpPath, filePath);
}
