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

`pairingApiUrl` is the Velocity API used for pairing-key jobs. The default is `https://api.vty.dev`. HTTPS is required, except loopback HTTP for a local broker. Desktop does not store a submit token. A pairing job returns a one-time read token that Desktop keeps in memory until that result is read.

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
