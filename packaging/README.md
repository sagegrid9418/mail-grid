# Mail Grid 0.4.3 installer builds (Rust + Tauri v2)

Build the current locales and frontend before packaging:

```sh
npm run locales:build
npm run build:ui
npm run release:key
node scripts/package-macos-rust.mjs
```

Requirements: Rust stable (`cargo`, `rustc`, plus `aarch64-apple-darwin` target for macOS Universal builds), Node 24, Python 3, and Xcode Command Line Tools on macOS.

## Generated packages

`out/installers/` contains:

- `Mail-Grid-0.4.3-macOS-Universal.dmg`: one native Intel (`x86_64`) + Apple Silicon (`arm64`) Tauri v2 / Rust installer bundling `Mail Grid` (in-process SMTP/IMAP/POP3/SQLite/MCP/local-asset proxy), `mailgrid-updater` (detached atomic-swap helper), and `mailgrid-mcp` (AI agent Stdio MCP binary). Signed with free local/ad-hoc signing and embeds `assets/update-trust.json`.
- `Mail-Grid-0.4.3-Windows-x64-Setup.exe`: Windows NSIS per-user installer (built natively on Windows via `.github/workflows/release.yml` or local Windows Rust + Tauri v2 toolchain).
- `mail-grid_0.4.3_amd64.deb`: Ubuntu/Debian AMD64 package (built natively on Linux via `.github/workflows/release.yml` or local Linux Rust + WebKitGTK + Tauri v2 toolchain).
- `SHA256SUMS` and `INSTALL.txt`.

## Free release verification and GitHub Releases CI

Paid Apple/Windows signing and notarization are optional. Free Ed25519 metadata verification and dual SHA-256/SHA-512 checksums remain mandatory. Only public keys go into `assets/update-trust.json` inside installers.

Pushing a release tag (`git tag v0.4.3 && git push origin v0.4.3`) triggers `.github/workflows/release.yml`, which compiles macOS Universal, Windows x64, and Linux x64 packages natively, signs `release-manifest.json` with `scripts/sign-github-release.mjs` using the `MAILGRID_RELEASE_PRIVATE_KEY` repository secret, and publishes the GitHub Release silently consumed by the desktop updater.

## Verification

```sh
cargo test --workspace
python3 tests/integration.py
hdiutil verify out/installers/Mail-Grid-0.4.3-macOS-Universal.dmg
```

Verify each bundled Mac Mach-O executable contains `x86_64 arm64` via `lipo -archs` and run `codesign --verify --deep --strict` on the app bundle. Run real clean-install/update/recovery tests on native target machines before claiming platform-native runtime verification.
