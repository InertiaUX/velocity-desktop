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

## `find_usb_accounts`

Reads 16-hex account folder names from a PS4 USB backup path.

## `link_console`

Pairs a saved PlayStation with a decimal account ID, a 16-hex account ID, or a USB backup account. Desktop stores that account and a local approval prefix derived from it. The prefix and account ID stay off the console list.

## `start_pairing`

Starts the pairing network service for one saved PlayStation on macOS, Windows, or Linux. The service listens on the local pairing ports, advertises Velocity Pairing to that console, and waits for its search and command connection. After that console connects, Desktop runs the pairing handshake and keeps the popup on the wait step. Desktop first asks a LAN Velocity key helper when one is reachable, then submits a `pairing-keys` job to the Velocity API and keeps polling until an enrolled worker returns the session keys, or until the popup is closed. That helper or worker can be on another jailbroken PlayStation. It then reads the pairing identifier from the console's encrypted request. Search, connect, or a handshake start does not save pairing. The popup marks the console paired only after a pairing identifier or PSN account is saved.

## `pairing_status`

Returns the current pairing network status: whether the service is active, whether the PS5 search or connection was seen, and whether a pairing identifier was saved. If the listener read an identifier from the Data Transfer connection, this call saves it to the console, sets the link method to `data-transfer`, and reports `paired`.

## `cancel_pairing`

Stops the pairing network service. An identifier read just before the cancel is still saved.

## `unpair_console`

Clears the saved pairing for one PlayStation. The console stays in the registry.

## `forget_console`

Removes one saved console by `id`.
