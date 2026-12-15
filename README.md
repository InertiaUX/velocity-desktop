# Velocity Desktop

Private source for Velocity Desktop, the local control panel for PlayStation save management.

The computer becomes the place where consoles, the save library, processing jobs, and backups are organized. Save processing stays in Velocity Worker. The PS5 manager dashboard on port 8888 remains available.

This repository currently holds the desktop foundation plus console registry work: Tauri 2 shell, React navigation, Rust core, SQLite, settings, folder picking, manual console add, local network scan, Velocity presence checks, and stock PlayStation pairing.

## Run

```bash
npm install
npm run desktop:dev
```

If this checkout is on a NAS share, keep Cargo output on the local disk:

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
- Console work will use documented manager contracts, not manager internals.
- No accounts. No hidden save vault.

Hardware success is not claimed from this desktop build. A host preview on loopback is a development process, not a console result.
