# Contributing to DBique

Thanks for helping out. This page covers setting up, the checks a change must pass, the rules the code follows, and how builds and releases work.

## Setup

You need:

- Rust stable (MSVC toolchain on Windows; on macOS the Xcode Command Line Tools: `xcode-select --install`)
- Node.js 22.18 or newer (`pnpm test` runs the TypeScript tests directly) and pnpm (`npm i -g pnpm`)
- Windows: WebView2 (built into Windows 11)
- Linux: Tauri's [system packages](https://v2.tauri.app/start/prerequisites/#linux) and `libdbus` for the keyring. On Debian/Ubuntu: `sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf libdbus-1-dev`. Saving passwords needs a running Secret Service (GNOME Keyring, KWallet)
- Docker for the test databases (on Windows, Docker inside WSL works too)

```sh
pnpm install
pnpm tauri dev
```

## Checks

Run the checks for the side you touched before you commit. CI runs all of them on Windows, macOS and Linux except the integration tests, which need the test databases: its Rust tests are `cargo test --lib --test history --test 'sqlite_*'` (the unit tests, and the history and SQLite tests, which need no database server).

| What                         | Command                                                                              |
| ---------------------------- | ------------------------------------------------------------------------------------ |
| Frontend check (tsc + Biome) | `pnpm check`                                                                         |
| Frontend format and fixes    | `pnpm format` (`biome check --write`: formatting, import order, safe lint fixes)     |
| Frontend tests               | `pnpm test`                                                                          |
| Rust format / lint           | `cargo fmt --all` / `cargo clippy --all-targets -- -D warnings` (in `src-tauri/`)    |
| Rust unit tests              | `cargo test` (in `src-tauri/`)                                                       |
| Integration tests            | start the test databases, then `DBIQUE_IT=1 cargo test --test '*'` (in `src-tauri/`) |

In PowerShell, set the variable first: `$env:DBIQUE_IT=1; cargo test --test '*'`. It stays set for the rest of that session.

## Test databases

[`dev/docker-compose.yml`](dev/docker-compose.yml) starts MySQL, MariaDB, PostgreSQL, MongoDB and Redis and loads sample data ([`dev/seed/`](dev/seed)) on first start.

```sh
docker compose -f dev/docker-compose.yml up -d
# Windows with Docker in WSL, from the repository root:
wsl docker compose -f dev/docker-compose.yml up -d
```

| Engine        | Address           | Login                 | Sample data                                                                                                                                                                                                                            |
| ------------- | ----------------- | --------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| MySQL 8.4     | `127.0.0.1:33306` | `root` / `dbique`     | DB `shop`: `users` (50), `products` (20), `orders` (300), `order_items`, `events` (5,000 rows, for the 1,000-row cap), `page_views` (100,000 rows, for paging and Count), `type_samples` (tricky types), view `v_order_summary`        |
| MariaDB 11.4  | `127.0.0.1:33309` | `root` / `dbique`     | The same as MySQL                                                                                                                                                                                                                      |
| PostgreSQL 17 | `127.0.0.1:35432` | `postgres` / `dbique` | DB `shop`: the MySQL tables (`users`, `products`, `orders`, `order_items`, `events` 5,000, `type_samples`), view `v_order_summary`, materialized view `mv_product_sales`, partitioned `page_views`, schema `analytics` (`daily_sales`) |
| MongoDB 8     | `127.0.0.1:37017` | `root` / `dbique`     | DB `shop`: `users` (UUID, Long, Decimal128, nested objects), `orders` (arrays), `cross_web_shop_receipts` (68), `events` (2,000, with Binary/Timestamp/Regex), `empty_collection`                                                      |
| Redis 8       | `127.0.0.1:36379` | password `dbique`     | DB 0: strings, hashes `user:*`, lists, sets, sorted sets, streams, JSON, 300 `cache:item:*` keys / DB 1: 2 keys                                                                                                                        |

- Data stays in named volumes. To reset to the sample data: `docker compose -f dev/docker-compose.yml down -v`, then `up -d` again.
- The containers use `restart: unless-stopped`, so they come back with Docker. WSL shuts its VM down when nothing is attached, so keep `wsl -e sleep infinity` running in another terminal while you test.
- Integration tests leave the sample data alone and work in their own databases: MySQL and MariaDB `dbique` and `it_*`, PostgreSQL `dbique`, MongoDB `dbique_it` and `dbique_it_conn`, and Redis DBs 2 to 15 (DB 0 and 1 hold the sample data). A new test that empties or flushes a Redis DB takes one no other test uses.
- Further services, started by the same `up -d`: `mysql-tls` (`127.0.0.1:33307`), `mongo-tls` (`127.0.0.1:37018`) and `redis-tls` (`127.0.0.1:36380`) and `postgres-tls` (`127.0.0.1:35433`) for the TLS tests, and MySQL 5.7 (`127.0.0.1:33308`) behind the `mysql57` profile (`docker compose -f dev/docker-compose.yml --profile mysql57 up -d`).
- An `sshd` (Alpine + OpenSSH) for SSH tunnel tests listens on `127.0.0.1:32222` (`docker compose -f dev/docker-compose.yml up -d sshd`). Log in as `dbique` / `dbique`, or with the keys the container writes to `dev/sshd-keys/` on first start (`id_ed25519`, and `id_ed25519_protected` with passphrase `dbique`). From there the databases are at `mysql:3306`, `postgres:5432`, `mongo:27017` and `redis:6379`. Its integration tests: `DBIQUE_IT=1 cargo test --test conn` (PowerShell: `$env:DBIQUE_IT=1; cargo test --test conn`).

Environment variables the integration tests read:

| Variable             | Effect                                                                                                                   |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `DBIQUE_IT=1`        | Runs the tests against the `dev/docker-compose.yml` databases; without it they return at once and show as passed         |
| `DBIQUE_MYSQL`       | `host:port` of another MySQL for the table sync tests (`mysql_sync`, `mysql_sync_apply`), e.g. `127.0.0.1:33308` for 5.7 |
| `DBIQUE_MARIADB`     | `host:port` of a MariaDB for `mariadb`, `audit_mysql` and `mysql_session`: `127.0.0.1:33309`                             |
| `DBIQUE_ACP_IT=1`    | Runs `acp` against a real AI agent (needs network, Node and a signed-in agent CLI)                                       |
| `DBIQUE_ACP_COMMAND` | The agent command for `acp` (default: the Claude Code ACP adapter)                                                       |

## How the code is laid out

The backend is Rust (`src-tauri/`), the frontend React + TypeScript (`src/`).

- **The frontend does no I/O.** Databases, AI APIs, files and secrets are reached only through Rust commands.
- **`invoke()` is called only in `src/lib/api.ts`**, and IPC types live in `src/lib/types.ts`. A change to a Rust type updates the TypeScript side in the same commit.
- **Commands stay thin.** `commands.rs` validates input and calls into `store`, `db` or `ai`; logic does not live in the command functions.
- **Database engines branch on an enum** (`Session::{MySql, Postgres, Mongo, Redis, Sqlite}`), not trait objects. A new engine is a new variant.
- **Errors are `AppError` (`thiserror`).** No `unwrap()` or `expect()` outside tests and app startup. Error messages never contain secrets.
- **Results are capped** (1,000 rows by default) and report `truncated` when the cap is hit. Nothing loads an unbounded result into memory.
- **Redis key listings use `SCAN`**, never `KEYS`.

## Security rules

- Passwords and API keys are stored only in the OS keyring (`secrets.rs`): never in JSON files, logs, error messages or frontend state (other than the input field being typed in). The one exception is the connection export file, which may carry database and SSH secrets only encrypted with a passphrase the user enters at export time (PBKDF2-HMAC-SHA256 + ChaCha20-Poly1305, `bundle_crypto.rs`). API keys are never exported.
- Never make a feature work by turning off TLS certificate or host name checks: behind an SSH tunnel, a proxy or a load balancer, the certificate is still checked against the real server name. The only way checks go off is the user's own "Skip certificate verification" in the connection dialog.
- Saved files are written atomically (write a temporary file, then rename).
- Queries the AI writes **never run on their own**: they go into the editor, or run only when the user approves each one (the Run card).
- The AI is sent schema metadata (names, types) only. Row data reaches it only as the capped result of a query the user approved, or as something the user attached.
- Queries run on a Production connection are never kept as a record (query history and the like): their literals carry real data, and such files are plain text. A new feature that keeps queries leaves Production connections out.
- Tauri capabilities stay minimal: the `fs`, `shell` and `http` plugins are not opened to the frontend.

## Code style

- Rust: edition 2024, `cargo fmt` defaults, no clippy warnings, `tokio` for async.
- TypeScript: strict mode, Biome defaults, function components and hooks only. State lives in React state and context; no state library until one is clearly needed.
- Code, comments and commit messages are in English.
- UI text is never written inline: it comes from `t("area.name")`, with English (`en`) and Korean (`ko`) side by side in `src/locales/<area>.ts`.
- Keep UI text and the manual short. Add a description only when the label alone does not tell the reader, and keep it to one line: no restating the label, no "DBique …" subject, no internals. Keep safety and privacy facts, compressed. The manual may be long for procedures and tables, not for narrating what the screen shows.
- Comments explain _why_, not _what_.
- Before adding a dependency, check whether an existing one or the standard library covers it. If you add one, say why in the commit body.

## Tests

- Pure logic gets unit tests: the store (folders, atomic writes), the Redis command tokenizer, value conversion, the AI prompt builder, and the like.
- Integration tests live in `src-tauri/tests/` and run against the `dev/docker-compose.yml` databases. They skip themselves unless `DBIQUE_IT=1`.
- Frontend tests run on Node with no browser or bundler. `pnpm test` first loads `src/test-setup.ts`, which resolves the app's extensionless imports and stubs `localStorage` and `document`, so a test imports app modules as usual (with the `.ts` extension on its own imports).

## User manual

[`docs/manual/`](docs/manual/01-start.md) (Korean) and [`docs/manual/en/`](docs/manual/en/01-start.md) (English) are built into the app's Help screen. When a change alters what users see or do, update both.

## Commits and pull requests

- [Conventional Commits](https://www.conventionalcommits.org/): `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `chore:`, with an optional scope (`feat(redis): …`).
- Keep commits small. Every commit builds and passes the checks.
- Never commit secrets, `.env` files or build output.
- `main` changes only through pull requests, and CI's `check` on Windows, macOS and Linux must pass first.
  - Branch: `<type>/<short-name>` (`fix/pg-dump-domain-check`). Pull request title in Conventional Commits form. One task per pull request.
  - Pull requests are merged with a merge commit (no squash or rebase), so your commits land as they are.
  - In the description (the template asks), say how you checked the change, especially what CI cannot run: integration tests against the test databases, and trying it in the app.

## Builds, CI and releases

`pnpm tauri build` writes installers for the OS you are on to `src-tauri/target/release/bundle/`: an NSIS `.exe` on Windows, `.app` and `.dmg` on macOS, `.AppImage`, `.deb` and `.rpm` on Linux. Other platforms' installers have to be built on those platforms. The build also signs the updater artifacts, so it needs the updater key in `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); without it, build with `pnpm tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'`.

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) runs on every push to `main` and every pull request. On Ubuntu 22.04, macOS and Windows it runs the frontend checks, `cargo fmt`, `cargo clippy` and the unit tests. Pull requests and version tags then also build the three platforms' bundles (macOS: arm64 + x86_64 universal, ad-hoc signed) and upload them as workflow artifacts.

To release, bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `package.json`, `README.md` and `README.ko.md`, build once so `src-tauri/Cargo.lock` picks it up, commit all six, then `git tag v0.3.0 && git push origin v0.3.0`. The same workflow attaches the installers, their updater `.sig` files and `latest.json` to a **draft release**, which is published by hand from GitHub's Releases page after a look. A tag with a `-` (`v0.3.0-rc.1`) is marked as a pre-release. Installed apps update from the latest published full release (`releases/latest/download/latest.json`), so drafts and pre-releases never reach them. The updater signing key lives only in the repository secrets `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`; its public half is `plugins.updater.pubkey` in `tauri.conf.json`. Losing the private key means installed apps can no longer update. Signing and notarizing with an Apple Developer ID would remove the macOS first-launch warning (not done yet).

## AI agent versions

The Codex, Claude and Grok cards run a version-pinned `npx -y <package>@<x.y.z>` command, and the running build always uses the pinned command, whatever older version a settings file holds; updating DBique updates these agents. The pin is written in three places that move together: `PRESETS` in `src-tauri/src/store.rs`, `AGENTS` in `src/components/ai/AgentLogo.tsx`, and the command table in the user manual (`docs/manual/09-ai.md` and `docs/manual/en/09-ai.md`). [Renovate](https://docs.renovatebot.com) (`renovate.json`, needs the Renovate GitHub app installed on the repository) bumps all of them at once. It checks every day before 6am (Asia/Seoul), waits until a release is 3 days old, and opens one `chore(ai): …` pull request per agent.

CI cannot run real agents (they need a sign-in), so before merging such a pull request, from `src-tauri/` with that agent signed in:

```bash
DBIQUE_ACP_IT=1 DBIQUE_ACP_COMMAND="<the new command>" cargo test --test acp
```

and try a chat in the app. A merged bump ships with the next release (or a patch release).

## Stack

| Layer    | Choice                                                                 |
| -------- | ---------------------------------------------------------------------- |
| Shell    | [Tauri 2](https://tauri.app)                                           |
| Backend  | Rust: `tokio`, `mysql_async`, `mongodb`, `redis`, `keyring`, `reqwest` |
| Frontend | React + TypeScript + Vite, Monaco Editor, Glide Data Grid              |
| Tools    | pnpm, Biome, `cargo fmt`, `cargo clippy`                               |
