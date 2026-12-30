<p align="center">
  <img src="src-tauri/icons/128x128.png" width="96" alt="DBique icon">
</p>

<h1 align="center">DBique</h1>

<p align="center">
  <em>An antique compass for modern databases.</em><br>
  A lightweight desktop client for <b>MySQL</b>, <b>MariaDB</b>, <b>PostgreSQL</b>, <b>SQLite</b>, <b>MongoDB</b>, and <b>Redis</b>. The AI assistant drafts queries; you decide what runs.
</p>

<p align="center">
  <a href="https://github.com/antiquelooper/DBique/releases"><img src="https://img.shields.io/github/v/release/antiquelooper/DBique?include_prereleases&label=release" alt="Latest release"></a>
  <a href="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml"><img src="https://github.com/antiquelooper/DBique/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-555" alt="Windows, macOS, Linux">
</p>

<p align="center"><b>English</b> · <a href="README.ko.md">한국어</a></p>

![DBique: connection tree, MySQL query and results, and the AI panel with Claude](docs/images/screenshot.png)

> **Beta (0.5.11).** Under active development, so expect rough edges. Please [report what you find](https://github.com/antiquelooper/DBique/issues).

## Install

Download the file for your OS from [Releases](https://github.com/antiquelooper/DBique/releases). The installers are not code-signed yet, so the OS warns once on first launch. After that, DBique checks Releases on launch and every hour and tells you when a newer version is out; it downloads only when you click, then updates with a restart.

| OS                               | File                        | First launch                                                                                                                                                                                                                                |
| -------------------------------- | --------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Windows 10/11 (64-bit)           | `…_x64-setup.exe`           | If SmartScreen blocks it, choose **More info › Run anyway**. If Windows 10 shows a blank window, install the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)                                                   |
| macOS 11+ (Apple Silicon, Intel) | `…_universal.dmg`           | Move the app to Applications and open it; on the "unidentified developer" warning, go to **System Settings › Privacy & Security** and click **Open Anyway** at the bottom. Or run `xattr -dr com.apple.quarantine /Applications/DBique.app` |
| Linux (x86_64, glibc 2.35+)      | `.AppImage`, `.deb`, `.rpm` | For the AppImage, `chmod +x DBique_*.AppImage` and run it. Saving passwords needs a running Secret Service (GNOME Keyring, KWallet)                                                                                                         |

> The macOS and Linux builds pass CI builds and unit tests but have not been tried on real machines yet (experimental). Please report problems as [issues](https://github.com/antiquelooper/DBique/issues).

## Features

- **Connections**: nested folders, SSH tunnels, TLS with your own CA, a production guard that confirms every write, encrypted export and import, live status dots
- **MySQL and MariaDB**: SQL editor with autocomplete, paged result grid with in-place editing, dump and restore, schema compare and sync, table tools
- **PostgreSQL**: same SQL editor and paged result grid with in-place editing, table tools, export and CSV import, schema compare and sync, dump and restore, roles, LISTEN/NOTIFY, extensions
- **SQLite**: open or create a database file, same SQL editor and paged result grid with in-place editing, table tools, export and CSV import, integrity check, vacuum and backup
- **MongoDB**: `db.users.find({})`-style statements (JSON command documents work too), document view, schema view, export and import
- **Redis**: CLI console, key tree grouped by `:` and built with `SCAN` (never `KEYS`), key tabs for every type, bulk operations by pattern
- **AI assistant**: turns plain language into queries through a local coding agent (Codex, Claude, Grok, OMP, or any ACP command; no API key) or an OpenAI-compatible API (OpenAI, Ollama, LM Studio, OpenRouter). Nothing runs on its own: you insert a query into the editor or approve each Run
- **Secrets stay in the OS keyring** (Windows Credential Manager, macOS Keychain, Secret Service), never in plain files
- Query history, per-panel fonts and colors, light and dark themes, English and Korean UI, built-in Help

## Documentation

- [User manual](docs/manual/en/01-start.md) ([한국어](docs/manual/01-start.md)), also in the app under **Help**
- [Contributing](CONTRIBUTING.md): setup, checks, code rules, test databases, builds and releases

## Development

Built with Tauri 2: a Rust backend and a React + TypeScript frontend. You need Rust stable, Node.js LTS, and pnpm (platform prerequisites and checks are in [CONTRIBUTING.md](CONTRIBUTING.md)).

```sh
pnpm install
pnpm tauri dev
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in DBique by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

The DBique name and logo are not covered by this license.
