import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const binDir = path.join(root, 'engine', 'bin');
mkdirSync(binDir, { recursive: true });

const cargoBin =
  process.env.MAILGRID_CARGO ||
  (existsSync(path.join(os.homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'cargo.exe' : 'cargo'))
    ? path.join(os.homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'cargo.exe' : 'cargo')
    : 'cargo');

const release = process.env.MAILGRID_DEBUG_ENGINE !== '1';
const args = ['build', '--bin', 'mailgrid-engine', ...(release ? ['--release'] : [])];

const result = spawnSync(cargoBin, args, { cwd: root, stdio: 'inherit' });
if (result.error) {
  console.error('Rust cargo is required to build the mail engine:', result.error.message);
  process.exit(1);
}
if (result.status !== 0) {
  process.exit(result.status ?? 1);
}

const exeName = process.platform === 'win32' ? 'mailgrid-engine.exe' : 'mailgrid-engine';
const built = path.join(root, 'target', release ? 'release' : 'debug', exeName);
const dest = path.join(binDir, exeName);
copyFileSync(built, dest);
console.log(`Copied Rust mailgrid-engine -> ${dest}`);
