# Building ModBridge

Instructions for building, running, and releasing the ModBridge launcher.

## 1. Quick Start (Development Mode)

Run the desktop application in development mode with live hot-reloading:

```bash
pnpm install
pnpm app:dev
```

## 2. Local Standalone Build

To compile the standalone production installer on your machine:

```bash
pnpm app:build
```

### ModBridge relay

For a public build, set `MODBRIDGE_GAMEPLAY_HOST_SHA256` to the lowercase hex SHA-256 digest of the server hostname in lowercase ASCII, without a trailing dot, port or newline. The Windows workflow pins this digest. The launcher checks the address locally and sends a matching hostname to the relay. A digest can be checked against guessed names. It does not authenticate a player. Private builds can instead specify `MODBRIDGE_GAMEPLAY_HOST` in plain text, which exposes that address in the binary.

The relay starts on by default when a server is configured. A saved setting takes precedence, including an explicit choice to turn it off. Opening ModBridge starts only the local listener. It does not request a server start.

### ModBridge service log reports

Run `modbridge-functions/migrations/001_log_reports.sql` once on a new database as its owner. Provision a login password for `modbridge_log_writer` and supply that role's connection string as `LOGS_DATABASE_URL` on the logs Function only. Deploy the `expire-modbridge-logs` schedule from `modbridge-functions/neon.ts` too. The launcher never needs database access.

A user sends a single log from the instance Logs screen. For support, look up the report ID in `modbridge.log_reports` using an authorized database connection. Treat the content as untrusted text that may include personal data. There is no public read endpoint. Reports expire after 14 days. The service deletes expired rows on each submission and during daily cleanup at 03:17 UTC.

### Build Artifact Locations
When compilation finishes, Tauri outputs binaries to:
- **Windows (NSIS Installer):** `apps/app/src-tauri/target/release/bundle/nsis/ModBridge_<version>_x64-setup.exe`
- **Linux (AppImage / DEB):** `target/release/bundle/appimage/` and `target/release/bundle/deb/`
- **macOS (DMG):** `target/universal-apple-darwin/release/bundle/dmg/`

## 3. Automated Builds via GitHub Actions

Every push to the `main` branch of `ethantphillips/ModBridge` triggers the **`ModBridge App build`** workflow.

- Builds across **Windows**, **macOS**, and **Linux** using standard GitHub-hosted runners.
- Output installer artifacts are uploaded to the GitHub Actions run summary for immediate download.

### Creating a Release

To publish pre-compiled release binaries to [GitHub Releases](https://github.com/ethantphillips/ModBridge/releases):

```bash
git tag v0.1.0
git push origin v0.1.0
```

GitHub Actions will build all platform bundles and automatically publish them to the release.
