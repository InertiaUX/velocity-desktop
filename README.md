# Velocity Desktop

Velocity Desktop is the computer app for Velocity, a local-first PlayStation save manager. It finds PlayStations on the local network, keeps a local console list, and gives you a place for the save library and backups.

There are no Velocity accounts. A PSN you save in Accounts stays in the local database. Save files stay on the console, USB, or a folder you choose.

This repository is the open-source Desktop tree under MIT. Prebuilt installers stay on [velocity-desktop-releases](https://github.com/InertiaUX/velocity-desktop-releases).

Velocity is not affiliated with PlayStation or SIE.

## Install

Version 0.1.1 is on [Releases](https://github.com/InertiaUX/velocity-desktop-releases/releases/tag/v0.1.1).

| Platform | File |
| --- | --- |
| macOS Apple Silicon | [Velocity-Desktop-0.1.1-macOS-arm64.dmg](https://github.com/InertiaUX/velocity-desktop-releases/releases/download/v0.1.1/Velocity-Desktop-0.1.1-macOS-arm64.dmg) |
| macOS Intel | [Velocity-Desktop-0.1.1-macOS-x86_64.dmg](https://github.com/InertiaUX/velocity-desktop-releases/releases/download/v0.1.1/Velocity-Desktop-0.1.1-macOS-x86_64.dmg) |
| Windows x64 | [Velocity-Desktop-0.1.1-windows-x64-setup.exe](https://github.com/InertiaUX/velocity-desktop-releases/releases/download/v0.1.1/Velocity-Desktop-0.1.1-windows-x64-setup.exe) |
| Linux x64 AppImage | [Velocity-Desktop-0.1.1-linux-x64.AppImage](https://github.com/InertiaUX/velocity-desktop-releases/releases/download/v0.1.1/Velocity-Desktop-0.1.1-linux-x64.AppImage) |
| Linux x64 deb | [Velocity-Desktop-0.1.1-linux-x64.deb](https://github.com/InertiaUX/velocity-desktop-releases/releases/download/v0.1.1/Velocity-Desktop-0.1.1-linux-x64.deb) |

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
- No Velocity accounts. A saved PSN stays on this computer. No hidden save vault.

## Notes

Pairing and Data Transfer use Velocity for session keys. The console you are pairing, backing up, or restoring can stay stock. Keep the popup open while Velocity is working.

Open source does not claim a recorded console, pairing, or backup result. A host preview on loopback is a development process, not a console result.
