# Mail Grid

**Current version:** `0.4.5` · **Platforms:** macOS (Universal — Apple Silicon & Intel), Windows (64-bit), Linux (DEB & AppImage)

Mail Grid is a fast, local-first desktop email workspace for developers built with **Rust**, **Tauri v2**, and **SQLite**. Capture every outgoing email from your apps locally over **SMTP**, browse and test clients over **IMAP** and **POP3**, inspect rendered HTML with a built-in **Browser DevTools Inspector**, render local development assets safely, and connect AI coding agents through the native **Model Context Protocol (MCP)** server.

Mail Grid binds strictly to `127.0.0.1`. It has no external delivery route, no cloud inbox, and no account signup.

---

## Highlights in 0.4.x

- **Native Rust + Tauri v2 Architecture**: Lightweight native desktop shell backed by an embedded multi-crate Rust engine (`mailgrid-core`, `mailgrid-protocols`, `mailgrid-mcp`, `mailgrid-ipc`, `mailgrid-updater`) with persistent SQLite storage.
- **Built-in MCP Server for AI Agents**: Connect Claude Code, Cursor, Windsurf, Codex, or any MCP-compatible tool over **Stdio** (`mailgrid-mcp`) or optional token-protected **loopback HTTP**. Exposes 15 native tools (`list_messages`, `search_messages`, `get_message`, `extract_links`, `send_email`, `list_accounts`, `create_account`, and more) with configurable read-only or read-write permission scope.
- **Browser DevTools Inspect Element**: Right-click anywhere inside an email preview and choose **Inspect Element** to open an interactive DOM tree, live element highlight, attributes, and computed CSS styles — alongside HTML, plain text, full headers, raw MIME source, and attachments.
- **Safe Localhost Asset & `cid:` Rendering**: Emails referencing images on your local dev server (such as `http://localhost:8000/assets/logo.png` or `127.0.0.1`) and inline `cid:` attachments render reliably in preview while remote tracking pixels and scripts stay blocked.
- **Modern & Liquid Glass Themes**: Choose between refined **Modern** and translucent **Liquid Glass** themes, toggle **Light / Dark** directly from the header with smooth motion transitions, and pick from **6 accent colors** applied consistently across selects, controls, and notifications.
- **10 Copy-Ready Framework Configurations**: Copy ready-to-paste SMTP configuration for your selected account in one click with visual confirmation:
  - Laravel (`.env`), Node (Nodemailer), **PHPMailer**, Python (Django), Ruby on Rails, PHP (Symfony), Go (`net/smtp`), Rust (`lettre`), Spring Boot, and SMTP URL.
- **Bulk Actions & Permanent Deletion**: Instant search across sender, recipient, and subject; bulk select matching messages to mark read/unread, move to Trash, restore, or **permanently delete**.
- **23 Offline Interface Languages**: Complete bundled catalogs (including RTL layout support for Arabic, Hebrew, and Persian) that work 100% offline. Email contents and raw diagnostics remain untranslated.
- **Native OS Integration**: System notifications, unread Dock/taskbar badges, optional launch at system login, and background tray capture when the window is closed.
- **Verified, User-Controlled Updates**: Manual download by default (or optional Automatic download in Settings). Every update verifies Ed25519 signatures and dual SHA-256 / SHA-512 checksums, supports pause/resume across restarts, and never installs without your explicit approval.

---

## Default Connection Settings

| Setting | Default |
| --- | --- |
| Host | `127.0.0.1` |
| SMTP port | `1025` |
| IMAP port | `1143` |
| POP3 port | `1110` |
| Encryption | None (loopback only) |
| SMTP authentication | Optional |
| IMAP / POP3 authentication | Named local account & password |

Any message addressed to a named local account lands in its **Inbox**. Unknown recipients — including real-looking domains — are safely captured in **Catch-all** with the original recipients preserved in `X-MailGrid-Recipients`.

### Quick Laravel `.env` Example

```dotenv
MAIL_MAILER=smtp
MAIL_SCHEME=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=1025
MAIL_USERNAME=maya@mailgrid.test
MAIL_PASSWORD=your-local-password
MAIL_FROM_ADDRESS=maya@mailgrid.test
MAIL_FROM_NAME="${APP_NAME}"
```

### Quick PHPMailer Example

```php
use PHPMailer\PHPMailer\PHPMailer;

$mail = new PHPMailer(true);
$mail->isSMTP();
$mail->Host = '127.0.0.1';
$mail->Port = 1025;
$mail->SMTPAuth = true;
$mail->SMTPAutoTLS = false;
$mail->Username = 'maya@mailgrid.test';
$mail->Password = 'your-local-password';
$mail->setFrom('maya@mailgrid.test', 'Your App');
```

All 10 framework snippets can be copied directly inside the app's **Connection settings** dialog with your active account credentials prefilled.

---

## Connecting AI Agents via MCP

Mail Grid includes a native Model Context Protocol server binary (`mailgrid-mcp`) and an optional local HTTP MCP endpoint configurable under **Settings → MCP**.

```json
{
  "mcpServers": {
    "mail-grid": {
      "command": "mailgrid-mcp",
      "transport": "stdio"
    }
  }
}
```

Use MCP so coding agents can trigger local test sends, read captured OTP/magic-link emails, inspect HTML/links, and verify email flows automatically without leaving your machine.

---

## Workspace Architecture

```text
├── Cargo.toml                 Rust workspace manifest
├── crates/
│   ├── mailgrid-core/         SQLite mailbox store, accounts, bcrypt auth, MIME parser
│   ├── mailgrid-protocols/    Local SMTP, IMAP, and POP3 servers (127.0.0.1)
│   ├── mailgrid-mcp/          Model Context Protocol server (Stdio + loopback HTTP)
│   ├── mailgrid-ipc/          Typed bridge between UI and core engine
│   ├── mailgrid-updater/      Resumable downloader, Ed25519 signature & SHA-256/512 verifier
│   └── mailgrid-engine/       Standalone engine entry point
├── src-tauri/                 Tauri v2 native desktop shell, tray, notifications, local asset proxy
├── src/                       React + TypeScript desktop UI (Modern & Liquid Glass themes, DevTools inspector)
├── assets/                    App icons, 23 offline locale catalogs, Ed25519 public trust file
└── scripts/                   Locale builder, macOS universal packager, and release signing scripts
```

---

## Building from Source

Requires **Rust (stable)**, **Node.js 22+**, and platform native WebView/Tauri build dependencies.

```sh
npm ci
npm run locales:build
npm run typecheck
npm run build:ui
cargo test --workspace
```

### Packaging Installers

- **macOS (Universal DMG — Apple Silicon + Intel):**
  ```sh
  node scripts/package-macos-rust.mjs
  ```
- **Windows (x64 NSIS EXE):**
  ```sh
  npx @tauri-apps/cli build --bundles nsis
  ```
- **Linux (x64 DEB & AppImage):**
  ```sh
  npx @tauri-apps/cli build --bundles deb,appimage
  ```

---

## Storage, Privacy & Security

- All captured emails, attachments, accounts, and preferences stay strictly in your OS per-user application data directory.
- Account passwords are stored with bcrypt hashes; copyable local connection secrets use the OS keychain when available.
- HTML previews are sanitized and isolated from desktop privileges while permitting explicit localhost dev assets and inline `cid:` images.
- Update checks never upload mailbox contents, local credentials, or usage telemetry. Only your chosen update setting (**Manual** by default, or **Automatic**) controls downloads, and installation always requires your explicit approval.

---

## Release History Summary

- **`0.4.5`**: Updated default release endpoint binding, synced repository documentation, and refreshed signed universal macOS, Windows, and Linux release packaging.
- **`0.4.4`**: Added **PHPMailer** to the built-in 10-framework connection snippet selector and refreshed local packaging.
- **`0.4.3`**: Fixed custom checkbox states, native OS notifications, login startup behavior, chrome text selection protection, and right-click Browser DevTools Inspect Element.
- **`0.4.0 – 0.4.2`**: Full Rust + Tauri v2 rewrite, native 15-tool MCP server (Stdio & loopback HTTP), Modern & Liquid Glass themes with 6 accents and header Dark/Light toggle, localhost asset rendering, bulk permanent deletion, and verified resumable updates.
- **`0.3.2`**: Resumable verified update transfers, 23 offline interface languages, and first-launch setup.
