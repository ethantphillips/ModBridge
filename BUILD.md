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

For a server-specific build, set `MODBRIDGE_GAMEPLAY_HOST` to the hostname configured on the gameplay service, without a port. Use an environment variable for local builds or a GitHub Actions repository variable for Windows builds. The hostname is visible in both the installer and portable app. Leave it unset for builds that should not include a personal server.

The relay starts on by default when a server is configured. A saved setting takes precedence, including an explicit choice to turn it off. Opening ModBridge starts only the local listener. It does not request a server start.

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
