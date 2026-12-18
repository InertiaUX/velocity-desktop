# Velocity Desktop architecture

Velocity Desktop is the computer control panel for PlayStation save management. The window is a React interface. The durable work lives in a Rust core.

## Responsibilities

| Layer | Owns |
| --- | --- |
| React UI | Navigation, console registry views, settings forms, later library and job views |
| Tauri commands | The only bridge from the window to the core |
| Rust core | App data paths, SQLite, settings, console discovery, later library, jobs, backups |
| Velocity Worker | Save processing |
| Console manager | On-console transfer, the dashboard on port 8888, and the UDP presence beacon on port 8798 |

The React window does not parse saves, talk to consoles, or run decrypt/encrypt/resign jobs.

## Local data

The core stores metadata in the app local data directory:

- `velocity.db` for settings, activity, and consoles
- later tables for library items, jobs, and backups

Save files themselves stay in folders the user chooses. See `docs/decisions/0002-local-save-folder.md`.

## Core commands

Version `0.8.0`:

- `core_status`
- `get_settings`
- `update_settings`
- `list_activity`
- `list_consoles`
- `add_console`
- `discover_consoles`
- `refresh_consoles`
- `probe_console`
- `discover_playstations`
- `add_playstation`
- `list_accounts`
- `check_accounts`
- `add_psn_account`
- `remove_account`
- `find_usb_accounts`
- `link_console`
- `start_pairing`
- `pairing_status`
- `cancel_pairing`
- `unpair_console`
- `forget_console`
- `start_console_backup`
- `backup_status`
- `cancel_backup`
- `list_backup_runs`
- `start_console_restore`
- `restore_status`
- `cancel_restore`
- `inspect_community_save`
- `prepare_community_share`
- `list_community_saves`
- `verify_community_release`
- `start_community_download`
- `community_download_status`
- `cancel_community_download`
- `modules_folder`
- `inspect_module_folder`
- `install_module_folder`
- `uninstall_module`

Unknown folders are rejected. Paths must be absolute existing directories. Console addresses must be loopback, private, or link-local IPv4.

## Console discovery

Desktop listens for the manager UDP beacon on port 8798, then confirms the source address with `GET /v1/status`. Manual add and a local HTTP scan cover networks that block broadcast.

A running host preview can be found on `127.0.0.1:8888`. That is not a hardware result. See `docs/decisions/0011-console-discovery.md`.

## Stock PlayStation linking

Desktop can also find a PlayStation with PlayStation device discovery, save that console, and pair it to a PSN account from the selected console. Saved PlayStations are checked again in the background so the Consoles page can keep showing whether they still answer. The account ID stays in the local database. The Accounts workspace lists those PSN names and account IDs, asks a local Velocity manager for users it already sees, and looks up any other public PSN through the saved API URL. See `docs/decisions/0013-stock-console-linking.md`.

Linking does not move saves. Pairing a PlayStation opens a one-step popup and starts the pairing network service only after Pair is clicked. The first pairing step is opening Data Transfer in PS5 Settings. The listener uses the same pairing ports on macOS, Windows, and Linux. If a Velocity manager also answers on that same PlayStation address, Desktop keeps one console row for the PlayStation. Search or TCP connect does not mark the console paired. The pairing popup stays on the wait step after the console connects. It shows that pairing is waiting on the Velocity API. Desktop then runs the Data Transfer handshake and tries to read the 32-byte pairing identifier from the console's encrypted request. That needs session keys from Velocity. Desktop submits a `pairing-keys` job to the saved API URL with no saved token, then keeps reading that job's result with the one-time read token from the reply until Velocity answers or the popup is closed. The console being paired can stay stock. The popup says it is waiting on Velocity. Without a worker result the identifier stays unread and the popup stays on Not saved. Saving the PSN account still finishes pairing on this computer and stores the same kind of identifier, derived from that account ID. The capture code lives in `src-tauri/src/core/pairing_dt.rs`. Hardware and Data Transfer success stay unclaimed. See `docs/decisions/0014-pairing-network-service.md` and `docs/decisions/0019-api-pairing-keys.md`.

## Jailbroken console workspace

When Velocity Engine is answering, Consoles is the jailbroken-console workspace. Select a saved PlayStation there for manager saves, USB presence, payload status, and job results. Open web dashboard stays as a fallback to `http://<console>:8888`. The Payloads page lists a local payload folder, can cache the latest public Velocity Engine payload, and can send it after a confirm when a payload loader is already running. Stop asks Velocity Engine to shut down after a confirm. The Modules page lists installed modules. Host preview on loopback is not a hardware result. A send that sees a new manager instance is not a hardware result either. See `docs/decisions/0027-jailbroken-console-desktop.md` and `docs/decisions/0028-payload-send.md`.

## Community saves

Desktop ships an offline PPSA/CUSA name map derived from [andshrew/PlayStation-Titles](https://github.com/andshrew/PlayStation-Titles) (MIT). Save Library and Community use it when a save has a title id and no better readable title. Settings credits that source. Refresh with `scripts/refresh-playstation-titles.sh`. Covers still come from save `icon0` when present. See `docs/decisions/0031-playstation-titles-catalog.md`.

Community is an experimental module. Settings installs `apps/desktop/modules/community`. The page shows while that module stays installed. The isolated Connect pane is still later, so this build uses the module as the switch for Community. The module repo is `InertiaUX/velocity-community`. Save files stay on the contributor's public GitHub Release. Preferred share uses GitHub Connect with a GitHub App device flow. After Connect, Desktop creates `velocity-saves`, uploads a draft release, publishes it, and lists the save. Paste-a-release-link and the manual GitHub workflow stay as a fallback. If Velocity does not find a PPSA, the uploader types the game title so Community search can find the save. Each share also needs a description such as 100%, Platinum, or what the save contains. Desktop copies a decrypted save, removes the account ID from that copy, then prepares files under GitHub's 2 GiB limit and writes `velocity-community.json`. The original save stays untouched. Encrypted saves stay blocked until they are decrypted. Desktop checks a pasted release against the manifest, then downloads, hashes, rebuilds, removes account info from a decrypted tree, and copies a PlayStation save into the local library. Listings are grouped by game and sorted by GitHub asset download counts. See `docs/decisions/0025-community-saves.md` and `docs/decisions/0030-community-github-connect.md`.

## Velocity Connect

Connect is a draft module registry. The unpublished tree is `releases/velocity-connect/`. Desktop creates a `modules` folder in app data. Settings can inspect a module folder, warn when it comes from a third party, and copy it there after the user confirms. Community is the first-party experimental module on that path. Running a module stays later: the isolated pane is not built yet. Modules will not get the main window Tauri commands. See `docs/decisions/0026-velocity-connect.md`.

## Later connections

- Library: import, inspect, organize, export, keep originals
- Processing: worker capability discovery and job submit/status
- Backups: Backup all downloads from a paired PlayStation. Restore serves a finished backup for that console to pull. Verification of a console restore stays unclaimed.
- Save transfer of a single picked save stays later
- Dashboard: open `http://<ps5-ip>:8888` after presence is known
- Optional Velocity API: remote help only, never required for local mode

Hardware and console success stay unclaimed until a recorded run.
