import { spawnSync } from 'node:child_process';
import { chmodSync } from 'node:fs';
import { resolve } from 'node:path';

const isWindows = process.platform === 'win32';
const script = resolve(process.cwd(), isWindows ? 'gradlew.bat' : 'gradlew');

if (!isWindows) {
  try {
    chmodSync(script, 0o755);
  } catch {
    // Ignore permission errors on read-only filesystems.
  }
}

const result = spawnSync(script, process.argv.slice(2), {
  stdio: 'inherit',
  shell: isWindows,
});

if (result.error) {
  console.error(result.error);
  process.exit(1);
}

process.exit(result.status ?? 1);
