# Velocity Desktop development setup

This is the local build environment for `apps/desktop/`.

## macOS prerequisites

Already expected on this machine:

- Xcode or Xcode Command Line Tools
- Rust stable, `rustfmt`, and `clippy`
- Node.js and npm

Windows later needs the Microsoft C++ Build Tools and WebView2. Linux later needs the Tauri WebKitGTK packages from the Tauri prerequisites page. Pairing on Linux also needs permission to open UDP 1006 and TCP 1004. If the signed-in user cannot bind those ports, Desktop asks for that permission when Pair starts.

## First run

```bash
cd apps/desktop
npm install
npm run desktop:dev
```

That starts Vite on `http://localhost:1420` and opens the Tauri window.

## Other commands

```bash
npm run build
npm run lint
npm run core:test
npm run desktop:build
```

`npm run core:test` runs the Rust core tests.

## NAS checkout

This repository often lives on a NAS share. Cargo builds are much faster if the target directory stays on the local disk:

```bash
export CARGO_TARGET_DIR="$HOME/.cache/velocity-desktop/target"
npm run desktop:dev
```

Do not commit `src-tauri/target/`, `node_modules/`, or `dist/`.

## Check the environment

```bash
../../scripts/desktop-env.sh
npm run lint
npm run build
npm run core:test
```

A debug macOS app bundle:

```bash
npx tauri build --debug --bundles app
```

A release installer, built on the local disk:

```bash
export CARGO_TARGET_DIR="$HOME/.cache/velocity-desktop/target"
../../scripts/package-desktop.sh
```

## Community GitHub Connect

Desktop ships the public VelocitySaves GitHub App Client ID and slug. Connect uses device flow; tokens stay in the OS keychain (`keyring` with platform backends). No client secret and no App private key on this machine. To point a build at a different App:

```bash
export VELOCITY_GITHUB_APP_CLIENT_ID=...
export VELOCITY_GITHUB_APP_SLUG=...
```

## What this foundation includes

- Tauri 2 window named Velocity
- Workspace navigation: Overview, Consoles, Accounts, Save Library, Backups, Activity, Settings
- SQLite settings, activity log, and console registry
- Native folder picker for library and backup folders
- Manual console add, local network scan, and Velocity presence checks
- Stock PlayStation search, Data Transfer pairing wait, account linking, and a saved local console profile

Save import, worker jobs, and backups stay on the console dashboard. Desktop still finds the manager by beacon and `/v1/status`. Linking a stock PlayStation does not move saves yet.
