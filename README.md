# Velocity Desktop

Velocity Desktop is the computer app for Velocity, a local-first PlayStation save manager. It finds PlayStations on the local network, keeps a local console list, and gives you a place for the save library, processing, and backups.

There are no Velocity accounts. Save files stay on the console, USB, or a folder you choose.

This repository is the open-source Desktop tree under MIT. Prebuilt installers stay on [velocity-desktop-releases](https://github.com/InertiaUX/velocity-desktop-releases).

Velocity is not affiliated with PlayStation or SIE.

## Install

Download a build for your computer from [Releases](https://github.com/InertiaUX/velocity-desktop-releases/releases/latest).

## Develop

```bash
npm install
npm run desktop:dev
```

If this checkout is on a network share, keep Cargo output on the local disk:

```bash
export CARGO_TARGET_DIR="$HOME/.cache/velocity-desktop/target"
```

See `docs/development-setup.md` for the rest of the commands.

## Layout

- `src/`: React interface
- `src-tauri/`: Tauri shell and Rust core
- `docs/`: desktop architecture and setup notes

## Boundaries

- The window talks to the core through Tauri commands.
- The core owns the local database and filesystem settings.
- Worker jobs use the existing Velocity Worker contract.
- Console work uses documented manager contracts, not manager internals.
- No accounts. No hidden save vault.

## Notes

Pairing and Data Transfer use the Velocity API for session keys. An enrolled velocity-engine worker may answer those jobs. The console you are pairing can stay stock.

Open source does not claim a recorded console, pairing, or backup result. A host preview on loopback is a development process, not a console result.
