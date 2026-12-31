import crypto from 'node:crypto';
import fs from 'node:fs/promises';
import { createReadStream } from 'node:fs';
import path from 'node:path';

const artifactsDir = process.argv[2];
if (!artifactsDir) {
  console.error('Usage: node scripts/sign-github-release.mjs <artifacts-dir>');
  process.exit(2);
}

const appRoot = path.resolve(import.meta.dirname, '..');
const repoRoot = path.resolve(appRoot, '..');
const repo = process.env.GITHUB_REPOSITORY || process.env.MAILGRID_GITHUB_REPO || 'sagegrid9418/mail-grid';
const tag = process.env.RELEASE_TAG || `v${JSON.parse(await fs.readFile(path.join(appRoot, 'package.json'), 'utf8')).version}`;
const version = tag.replace(/^v/, '');
const privatePem =
  process.env.MAILGRID_RELEASE_PRIVATE_KEY ||
  (await fs.readFile(path.join(repoRoot, '.release-private/release-key.pem'), 'utf8').catch(() => '')) ||
  (await fs.readFile(path.join(appRoot, '.release-private/release-key.pem'), 'utf8').catch(() => ''));

if (!privatePem.trim()) {
  console.error('Missing MAILGRID_RELEASE_PRIVATE_KEY or .release-private/release-key.pem');
  process.exit(1);
}

const hashes = (filePath) =>
  new Promise((resolve, reject) => {
    const h256 = crypto.createHash('sha256');
    const h512 = crypto.createHash('sha512');
    let size = 0;
    createReadStream(filePath)
      .on('data', (chunk) => {
        size += chunk.length;
        h256.update(chunk);
        h512.update(chunk);
      })
      .on('error', reject)
      .on('end', () =>
        resolve({
          size,
          sha256: h256.digest('hex'),
          sha512: h512.digest('base64'),
        }),
      );
  });

const entries = (await fs.readdir(artifactsDir)).filter((name) => /\.(dmg|exe|deb|AppImage)$/i.test(name)).sort();
if (!entries.length) {
  console.error('No release installer artifacts found in', artifactsDir);
  process.exit(1);
}

const targets = [];
const shaLines = [];

for (const name of entries) {
  const full = path.join(artifactsDir, name);
  const { size, sha256, sha512 } = await hashes(full);
  shaLines.push(`${sha256}  ${name}`);

  let platform, arch, packageType, minimumSystemVersion;
  if (name.endsWith('.dmg')) {
    platform = 'darwin';
    arch = name.toLowerCase().includes('universal') ? 'universal' : name.toLowerCase().includes('arm64') ? 'arm64' : 'x64';
    packageType = 'mac';
    minimumSystemVersion = '13.0.0';
  } else if (name.endsWith('.exe')) {
    platform = 'win32';
    arch = 'x64';
    packageType = 'nsis';
    minimumSystemVersion = '10.0.0';
  } else if (name.endsWith('.deb')) {
    platform = 'linux';
    arch = 'x64';
    packageType = 'deb';
    minimumSystemVersion = '0.0.0';
  } else if (name.endsWith('.AppImage')) {
    platform = 'linux';
    arch = 'x64';
    packageType = 'appimage';
    minimumSystemVersion = '0.0.0';
  } else {
    continue;
  }

  targets.push({
    platform,
    arch,
    packageType,
    minimumSystemVersion,
    files: [
      {
        name,
        url: `https://github.com/${repo}/releases/download/${tag}/${name}`,
        size,
        sha256,
        sha512,
        roles: ['installer', 'update'],
      },
    ],
  });
}

const payloadObj = {
  schema: 2,
  version,
  title: `Mail Grid ${version}`,
  notes: `Mail Grid ${version} release.`,
  publishedAt: new Date().toISOString(),
  targets,
};

const payloadBytes = Buffer.from(JSON.stringify(payloadObj), 'utf8');
const privateKey = crypto.createPrivateKey(privatePem);
const publicKey = crypto.createPublicKey(privateKey);
const keyId = crypto
  .createHash('sha256')
  .update(publicKey.export({ type: 'spki', format: 'der' }))
  .digest('hex');
const signature = crypto.sign(null, payloadBytes, privateKey).toString('base64');

const envelope = {
  keyId,
  payload: payloadBytes.toString('base64'),
  signature,
};

await fs.writeFile(path.join(artifactsDir, 'release-manifest.json'), JSON.stringify({ release: envelope }, null, 2) + '\n');
await fs.writeFile(path.join(artifactsDir, 'SHA256SUMS'), shaLines.join('\n') + '\n');
console.log(`Signed release-manifest.json for ${version} (${targets.length} target(s), keyId=${keyId.slice(0, 12)}…)`);
