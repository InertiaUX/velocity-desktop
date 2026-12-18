# Desktop core API

The React window calls these Tauri commands. They are local process commands, not HTTP routes.

## `core_status`

Returns app version, core API version, SQLite readiness, app data paths, current settings, console count, and whether a Velocity manager recently answered.

`workerAvailable` is `true` only when a registered console had a successful `/v1/status` probe in the last 45 seconds.

## `get_settings`

Returns:

```json
{
  "libraryPath": null,
  "backupPath": null,
  "pairingApiUrl": "https://api.vty.dev"
}
```

`pairingApiUrl` is the Velocity API used for pairing-key jobs and save jobs. The default is `https://api.vty.dev`, and that is the URL to keep. A custom HTTPS origin is accepted when someone is running a broker that speaks the same contract. Loopback HTTP is only for a broker on that computer. Desktop does not store a submit token. A pairing job returns a one-time read token that Desktop keeps in memory until that result is read.

## `update_settings`

Accepts the same object. A path must be an absolute existing folder. An empty string clears that setting. `null` or a missing field leaves the current value unchanged.

## `list_activity`

Returns recent local events, newest first. Optional `limit` is clamped to 1 through 200.

## `list_consoles`

Returns the visible local console registry. Host preview stays hidden. A manager that answers on a found PlayStation address is kept on that PlayStation record instead of a second console row.

## `add_console`

Accepts `address` and optional `port`. The address must be loopback, private, or link-local IPv4. Desktop saves the console even if the manager is not answering yet, then records the probe result.

## `discover_consoles`

Scans loopback and local private `/24` networks for `GET /v1/status` on port 8888, then rechecks saved consoles.

## `refresh_consoles`

Rechecks every saved console with `/v1/status`.

## `probe_console`

Rechecks one saved console by `id`.

## `discover_playstations`

Searches the local network with PlayStation device discovery and saves answering consoles.

## `add_playstation`

Adds a stock PlayStation by private IPv4 address and probes it.

## `list_accounts`

Returns PSN accounts saved on this computer. Each row has the decimal account ID, the 16-character hex ID, the PSN when it is known, and where it was found. The account ID is not written to the activity log.

## `check_accounts`

Reads users from each Velocity manager answering on the local network, and account IDs already saved with a paired PlayStation. New rows are kept. A later check fills in a PSN when a manager has the name. Host preview is skipped.

## `add_psn_account`

Saves an account from a PSN. Desktop asks a reachable manager first. If that manager does not know the name, Desktop asks the saved API URL and stores the decimal account ID and its 16-character hex form. A 16-character hex ID or a long decimal account ID is saved directly. When the lookup fails, the Accounts page explains how to paste an ID. The activity log records that an account was saved, not the ID or the PSN.

## `remove_account`

Removes one saved account by its 16-character hex ID.

## `find_usb_accounts`

Reads 16-hex account folder names from a PS4 USB backup path.

## `link_console`

Pairs a saved PlayStation with a decimal account ID, a 16-hex account ID, or a USB backup account. Desktop stores that account and a local approval prefix derived from it. The prefix and account ID stay off the console list.

## `start_pairing`

Starts the pairing network service for one saved PlayStation on macOS, Windows, or Linux. The service listens on the local pairing ports, advertises Velocity Pairing to that console, and waits for its search and command connection. After that console connects, Desktop runs the pairing handshake and keeps the popup on the wait step. Desktop asks Velocity for session keys and keeps polling until they arrive, or until the popup is closed. The popup says it is waiting on Velocity. It then reads the pairing identifier from the console's encrypted request. The console being paired can stay stock. Search, connect, or a handshake start does not save pairing. The popup marks the console paired only after a pairing identifier or PSN account is saved.

## `pairing_status`

Returns the current pairing network status: whether the service is active, whether the PS5 search or connection was seen, and whether a pairing identifier was saved. If the listener read an identifier from the Data Transfer connection, this call saves it to the console, sets the link method to `data-transfer`, and reports `paired`.

## `cancel_pairing`

Stops the pairing network service. An identifier read just before the cancel is still saved.

## `unpair_console`

Clears the saved pairing for one PlayStation. The console stays in the registry.

## `forget_console`

Removes one saved console by `id`.

## `start_console_backup`

Starts a Data Transfer download of every save on one paired PlayStation. The work runs on a background thread. The command returns as soon as that thread is running.

## `backup_status`

Returns the current backup phase, entry counts, output folder, and error. A missing command is an error the window shows once. It does not keep polling.

## `cancel_backup`

Stops the backup thread without waiting for it to finish. Optional `generation` ignores a cancel for an older job.

## `list_backup_runs`

Lists backup folders under the backup path, or the library path when no backup folder is set.

## `start_console_restore`

Serves one backup folder to a paired PlayStation. `path` must be a finished backup under the backup folder. The user opens Data Transfer on the console and selects Velocity. The work runs on a background thread.

## `restore_status`

Returns the current restore phase, entry counts, backup path, and error.

## `cancel_restore`

Stops the restore without waiting for the worker thread. Optional `generation` ignores a cancel for an older job.

## `start_save_job`

Starts one inspect, validate, decrypt, encrypt, resign, or reregion job for a library save. A Velocity manager on the local network runs it when one is answering. Otherwise Desktop uploads the save to the saved API URL and waits with that job's read token. No submit token is stored. One job runs at a time. While that API job is queued, the phase says Desktop is waiting for this user's turn. A claimed job says Velocity is working on the save. When the result names a file, Desktop keeps that file on the job.

## `list_save_jobs`

Returns recent save jobs started on this computer, newest first. `outputPath` is set when a finished file was kept.

## `save_job_result`

Copies that finished file into the library folder, next to the original save, and returns the new path. A job that only has a summary has nothing to copy.

## `cancel_save_job`

Asks the running save job to stop. It does not wait for the worker thread.

## `inspect_community_save`

Reads a dropped file or folder and returns game, title ID, size, whether it is a sealed image or a decrypted folder, whether an account ID is present, and whether the save is ready to share. A path that is not a PlayStation save is rejected. Encrypted saves are not ready to share until they are decrypted. This command, and the other Community commands, refuse work unless the Community module is installed.

## `prepare_community_share`

Writes a share folder with `velocity-community.json`. Accepts the save path, a game title, and a save description. If the save has no PPSA, the game title is required so Community search can find it. The description is required and can be 100%, Platinum, or what the save contains. Desktop copies the decrypted save, clears ACCOUNT_ID on that copy, then packs the copy. The original save is left as it is. Encrypted saves are rejected until they are decrypted. A save under GitHub's 2 GiB file limit is packed as one archive plus the manifest. A larger save keeps each file, and splits any file that is itself over the limit. The reply includes the GitHub repository name, release tag, title, description, and notes for the manual upload fallback.

## `github_account`, `start_github_connect`, `github_connect_status`, `disconnect_github`

GitHub App device-flow Connect for Community share. Tokens stay in the OS keychain. `start_github_connect` returns the user code and opens the device login path. `disconnect_github` clears the local tokens.

## `start_github_share`, `github_share_status`, `cancel_github_share`

After Connect, prepares the save and uploads it to that user's public `velocity-saves` repo as a draft release, then publishes it. Progress reports file count and bytes. Cancel stops the upload.

## `list_community_saves`

Returns community listings grouped later by the window. Desktop reads a public catalog file and GitHub issues titled as community saves, then checks each GitHub release. Locally listed saves stay on this computer.

## `verify_community_release`

Reads a public GitHub release link, checks that the files match the community manifest, and lists the save.

## `start_community_download`

Downloads every GitHub file for a listed save, checks each SHA-256, rebuilds the original save, and copies it into Save Library. Restore to a console stays a separate step.

## `community_download_status`

Returns file count, bytes, current file, and error for the community download.

## `cancel_community_download`

Stops the community download. A failed hash or a missing part leaves the save incomplete.

## `console_workspace`

Returns the jailbroken-console workspace: answering managers, console saves, USB presence, running Velocity Engine status, the payload folder, and payload files in that folder. Consoles uses this after a PlayStation is selected. Host preview can appear here as a development process. It is not a hardware result.

## `stop_console_payload`

Asks the selected Velocity manager to stop with `POST /v1/shutdown` and `X-Velocity-Confirm: shutdown`. A running job or a mounted save leaves the manager up.

## `engine_payload_status`

Returns the cached latest Velocity Engine payload, a newer Velocity Engine file from the payload folder if one exists, and the local PlayStations that can receive a send. It also reports whether loader port 9021 is answering. Host preview stays off this send list.

## `fetch_latest_engine_payload`

Downloads the latest public `velocity-engine.elf`, checks `SHA256SUMS`, and stores that copy in local app data.

## `send_engine_payload`

Sends the chosen Velocity Engine file to a local PlayStation after the caller has confirmed. Desktop checks the loader port, refuses port 8082, writes the ELF, and waits for a new manager `instance_id`. Desktop does not install a loader. A new manager start is not a hardware result.

## `modules_folder`

Creates the Velocity `modules` folder in app data if needed, then returns that path and the installed modules.

## `community_module_source`

Returns the Community module folder shipped with this Desktop build, or null if that folder is missing. Settings uses it to install the experimental Community module.

## `inspect_module_folder`

Reads a module folder, checks `velocity-module.json` and file hashes, and returns the name, author, permissions, and whether the author is a third party.

## `install_module_folder`

Copies a checked module folder into `modules/<id>/`. A third-party module is refused unless `acceptedThirdPartyWarning` is true. This Desktop build installs modules that use `panel` and `storage`.

## `uninstall_module`

Removes one installed module folder from the Velocity `modules` folder.
