#!/usr/bin/env node
/**
 * Package Mail Grid 0.4.0+ (Rust + Tauri v2) into a macOS Universal (x86_64 + arm64) DMG.
 * Works cleanly with free ad-hoc signing (`codesign --sign -`) and mandatory Ed25519 update trust.
 */
import crypto from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');
const repoRoot = path.resolve(root, '..');
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const version = pkg.version;

const args = new Set(process.argv.slice(2));
const skipUi = args.has('--skip-ui');
const skipDmg = args.has('--skip-dmg');
const dmgOnly = args.has('--dmg-only');
const universal = !args.has('--host-only');
const cleanTarget = process.env.MAILGRID_CLEAN_TARGET === '1';

const trustPath = path.join(root, 'assets', 'update-trust.json');
const trust = JSON.parse(fs.readFileSync(trustPath, 'utf8'));
if (!Array.isArray(trust.publicKeys) || trust.publicKeys.length === 0) {
  throw new Error('assets/update-trust.json has no publicKeys. Run `npm run release:key` first.');
}

const cltBin = '/Library/Developer/CommandLineTools/usr/bin';
const sdkRoot = '/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk';
const cargoHomeBin = path.join(os.homedir(), '.cargo', 'bin');
const cargoBin = fs.existsSync(path.join(cargoHomeBin, 'cargo'))
  ? path.join(cargoHomeBin, 'cargo')
  : 'cargo';

const buildEnv = {
  ...process.env,
  DEVELOPER_DIR: '/Library/Developer/CommandLineTools',
  SDKROOT: sdkRoot,
  CC: `${cltBin}/clang`,
  CXX: `${cltBin}/clang++`,
  AR: `${cltBin}/ar`,
  CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER: `${cltBin}/clang`,
  CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER: `${cltBin}/clang`,
  CFLAGS_x86_64_apple_darwin: `-isysroot ${sdkRoot}`,
  CFLAGS_aarch64_apple_darwin: `-isysroot ${sdkRoot}`,
  MACOSX_DEPLOYMENT_TARGET: '13.0',
  PATH: `${cltBin}:${cargoHomeBin}:${process.env.PATH || ''}`,
};

function run(cmd, cmdArgs, extraEnv = {}) {
  console.log(`> ${cmd} ${cmdArgs.join(' ')}`);
  const res = spawnSync(cmd, cmdArgs, {
    cwd: root,
    stdio: 'inherit',
    env: { ...buildEnv, ...extraEnv },
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`Command failed (${res.status}): ${cmd} ${cmdArgs.join(' ')}`);
  }
}

if (!skipUi) {
  run(process.execPath, [path.join(root, 'scripts', 'build-locales.mjs')]);
  run('npm', ['run', 'build:ui']);
}

fs.mkdirSync(path.join(repoRoot, 'out'), { recursive: true });
const stageRoot = fs.mkdtempSync(path.join(repoRoot, 'out', '.macos-rust-stage-'));
const bins = [
  { pkg: 'mailgrid-desktop', bin: 'mailgrid-desktop', destName: 'Mail Grid' },
  { pkg: 'mailgrid-updater', bin: 'mailgrid-updater', destName: 'mailgrid-updater' },
  { pkg: 'mailgrid-mcp', bin: 'mailgrid-mcp', destName: 'mailgrid-mcp' },
];

function buildTarget(triple) {
  const outDir = path.join(stageRoot, triple);
  fs.mkdirSync(outDir, { recursive: true });
  const cargoArgs = [
    'build',
    '--release',
    '--offline',
    '--target',
    triple,
    '--features',
    'mailgrid-desktop/custom-protocol',
    '-j',
    '2',
    '-p',
    'mailgrid-desktop',
    '-p',
    'mailgrid-updater',
    '-p',
    'mailgrid-mcp',
    '--bin',
    'mailgrid-desktop',
    '--bin',
    'mailgrid-updater',
    '--bin',
    'mailgrid-mcp',
  ];
  run(cargoBin, cargoArgs);
  for (const item of bins) {
    const src = path.join(root, 'target', triple, 'release', item.bin);
    const dst = path.join(outDir, item.destName);
    fs.copyFileSync(src, dst);
    fs.chmodSync(dst, 0o755);
  }
  if (cleanTarget) {
    console.log(`Cleaning target/${triple} to preserve disk space...`);
    fs.rmSync(path.join(root, 'target', triple), { recursive: true, force: true });
  }
}

function sha256File(filePath) {
  const h = crypto.createHash('sha256');
  h.update(fs.readFileSync(filePath));
  return h.digest('hex');
}

try {
  const releaseOutDir = path.join(repoRoot, 'out', 'releases', version);
  const persistentAppDir = path.join(releaseOutDir, 'Mail Grid.app');

  if (!dmgOnly) {
    const triples = universal
      ? ['x86_64-apple-darwin', 'aarch64-apple-darwin']
      : [process.arch === 'arm64' ? 'aarch64-apple-darwin' : 'x86_64-apple-darwin'];

    for (const triple of triples) {
      buildTarget(triple);
    }

    // Assemble Mail Grid.app bundle directly into out/releases/<version>/Mail Grid.app
    fs.mkdirSync(releaseOutDir, { recursive: true });
    if (fs.existsSync(persistentAppDir)) {
      fs.rmSync(persistentAppDir, { recursive: true, force: true });
    }
    const appDir = persistentAppDir;
    const contentsDir = path.join(appDir, 'Contents');
    const macosDir = path.join(contentsDir, 'MacOS');
    const resourcesDir = path.join(contentsDir, 'Resources');
    const assetsDest = path.join(resourcesDir, 'assets');

    fs.mkdirSync(macosDir, { recursive: true });
    fs.mkdirSync(assetsDest, { recursive: true });

    // Merge or copy binaries
    const lipoBin = `${cltBin}/lipo`;
    for (const item of bins) {
      const finalPath =
        item.destName === 'Mail Grid'
          ? path.join(macosDir, item.destName)
          : path.join(resourcesDir, item.destName);
      if (triples.length === 2) {
        run(lipoBin, [
          '-create',
          path.join(stageRoot, triples[0], item.destName),
          path.join(stageRoot, triples[1], item.destName),
          '-output',
          finalPath,
        ]);
      } else {
        fs.copyFileSync(path.join(stageRoot, triples[0], item.destName), finalPath);
      }
      fs.chmodSync(finalPath, 0o755);
    }

    // Bundle icons and public runtime assets (never private keys or .env)
    fs.copyFileSync(path.join(root, 'assets', 'icon.icns'), path.join(resourcesDir, 'icon.icns'));
    fs.copyFileSync(trustPath, path.join(assetsDest, 'update-trust.json'));
    if (fs.existsSync(path.join(root, 'assets', 'tray.png'))) {
      fs.copyFileSync(path.join(root, 'assets', 'tray.png'), path.join(assetsDest, 'tray.png'));
    }
    fs.cpSync(path.join(root, 'assets', 'locales'), path.join(assetsDest, 'locales'), {
      recursive: true,
    });

    // Info.plist
    const infoPlist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>English</string>
  <key>CFBundleDisplayName</key>
  <string>Mail Grid</string>
  <key>CFBundleExecutable</key>
  <string>Mail Grid</string>
  <key>CFBundleIconFile</key>
  <string>icon.icns</string>
  <key>CFBundleIdentifier</key>
  <string>dev.mailgrid.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Mail Grid</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSUserNotificationAlertStyle</key>
  <string>banner</string>
</dict>
</plist>
`;
    fs.writeFileSync(path.join(contentsDir, 'Info.plist'), infoPlist);

    // Ad-hoc (or optional Developer ID) codesign
    const identity = process.env.APPLE_SIGN_IDENTITY || '-';
    run('/usr/bin/codesign', ['--force', '--deep', '--sign', identity, appDir]);
    run('/usr/bin/codesign', ['--verify', '--deep', '--strict', '--verbose=2', appDir]);

    // Verify architectures & embedded frontend assets (custom-protocol active)
    const desktopBinPath = path.join(macosDir, 'Mail Grid');
    const stringsOut = execFileSync(`${cltBin}/strings`, [desktopBinPath], {
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
    });
    if (!stringsOut.includes('/index.html') || !/\/assets\/index-[A-Za-z0-9_-]+\.js/.test(stringsOut)) {
      throw new Error('Release binary does not embed dist-ui/index.html and Vite JS bundle — check custom-protocol feature!');
    }
    console.log('Verified embedded frontend assets (custom-protocol active: /index.html + Vite bundle present).');

    for (const item of bins) {
      const p =
        item.destName === 'Mail Grid'
          ? path.join(macosDir, item.destName)
          : path.join(resourcesDir, item.destName);
      const archs = execFileSync(lipoBin, ['-archs', p], { encoding: 'utf8' }).trim();
      console.log(`Mach-O archs for ${item.destName}: ${archs}`);
    }
    console.log(`Assembled signed Universal app bundle: ${persistentAppDir}`);
  }

  if (skipDmg) {
    console.log('Skipping DMG creation (--skip-dmg). Run with --dmg-only to create the DMG.');
  } else {
    if (!fs.existsSync(persistentAppDir)) {
      throw new Error(`Missing assembled app bundle at ${persistentAppDir}`);
    }
    const dmgRoot = path.join(stageRoot, 'dmg-root');
    fs.mkdirSync(dmgRoot, { recursive: true });
    run('/usr/bin/ditto', [persistentAppDir, path.join(dmgRoot, 'Mail Grid.app')]);
    fs.symlinkSync('/Applications', path.join(dmgRoot, 'Applications'));

    const installersDir = path.join(repoRoot, 'out', 'installers');
    fs.mkdirSync(installersDir, { recursive: true });
    const dmgName = universal
      ? `Mail-Grid-${version}-macOS-Universal.dmg`
      : `Mail-Grid-${version}-macOS-${process.arch}.dmg`;
    const dmgPath = path.join(installersDir, dmgName);
    if (fs.existsSync(dmgPath)) fs.unlinkSync(dmgPath);

    run('/usr/bin/hdiutil', [
      'create',
      '-volname',
      `Mail Grid ${version}`,
      '-srcfolder',
      dmgRoot,
      '-ov',
      '-format',
      'UDZO',
      dmgPath,
    ]);
    run('/usr/bin/hdiutil', ['verify', dmgPath]);

    // Regenerate SHA256SUMS and INSTALL.txt
    const installerFiles = fs
      .readdirSync(installersDir)
      .filter((f) => f.includes(version) && /\.(dmg|exe|deb|AppImage)$/.test(f))
      .sort();
    const sums = installerFiles.map((f) => `${sha256File(path.join(installersDir, f))}  ${f}`);
    fs.writeFileSync(path.join(installersDir, 'SHA256SUMS'), sums.join('\n') + '\n');
    fs.copyFileSync(
      path.join(root, 'packaging', 'INSTALL.txt'),
      path.join(installersDir, 'INSTALL.txt')
    );

    console.log(`\nCreated verified macOS installer: ${dmgPath}`);
  }
} finally {
  if (!process.env.MAILGRID_KEEP_STAGING) {
    fs.rmSync(stageRoot, { recursive: true, force: true });
  }
}
