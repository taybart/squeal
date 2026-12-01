# SSH connections and the 1Password picker

Covers todo.md "connection over ssh" and "one password function" (the
form's `1Password…` picker from plans/connections.md), and phase 6 of
plans/gpui-native.md.

## SSH: the system `ssh`, not russh (changes gpui-native.md's plan)

gpui-native.md planned `russh`. Running `/usr/bin/ssh` instead gets
everything in `~/.ssh/config` for free: `Include`s (orbstack, colima),
`IdentityAgent` (the 1Password SSH agent, so Touch ID approves keys),
`ProxyJump`, host aliases, known_hosts. russh would need each of those
reimplemented, and a host that works in your terminal would fail in squeal.

Every ssh runs with `-o BatchMode=yes` (never prompts on a tty squeal
doesn't have; agent approval dialogs like 1Password's still work) and
`-o ExitOnForwardFailure=yes`, and with `ConnectTimeout=10`. stderr is
kept for errors ("Host key verification failed", "Permission denied").

Settings stay as they are: `ssh = { host, user?, port?, key? }`, where
`host` can be an alias from `~/.ssh/config`; `user`/`port`/`key` become
`-l`/`-p`/`-i` only when given.

### Postgres through a tunnel
- `ssh -N -L 127.0.0.1:<free port>:<db host>:<db port> <ssh host>`, then
  the pool connects to `127.0.0.1:<free port>`. The db host is from the
  url/host (often `localhost`, i.e. the ssh host itself).
- squeal waits until the local port accepts (or ssh exits, with its stderr
  as the error), up to the connect timeout.
- One tunnel per connection, owned by its driver: dropped (ssh killed)
  when the driver is replaced or squeal quits. If ssh dies, the next query
  fails with its stderr and reopens.

### SQLite on the remote host (v1: sqlite3 over ssh)
- `ssh <host> sqlite3 -bail -json <path>` kept open; statements go to
  stdin, each followed by `.print <sentinel>` so squeal knows where a
  result ends; errors come on stderr.
- Needs `sqlite3` on the remote host (checked on connect, with a clear
  error). JSON loses some types (blobs, integer vs real): cells are typed
  from JSON values, columns from `pragma table_info` where it matters.
- Tables/describe use the same pragmas as the local driver. Saving edits
  works (plain SQL in one `begin`/`commit`).
- v2 (later): the typed helper binary from gpui-native.md.
- Never sshfs or copying the file: SQLite locking isn't safe over that.

### The form
An "over ssh" row: a toggle and an ssh host field (aliases complete from
`~/.ssh/config` `Host` lines, no wildcards). Test runs the full path
(ssh, then the database), so errors say which step failed.

## 1Password picker
- In the form's password row, `⌘O` (and a `1Password…` button) opens a
  picker: `op item list --format json` (titles, vaults), then the chosen
  item's fields (`op item get <id> --format json`, labels only, never
  values), and fills `op://<vault>/<item>/<field>`.
- The picker is `vim.ui.select` in nvim (your Snacks picker), the same way
  ⇧⌘K works: two steps, item then field. squeal runs `op` (it already
  does for `op read`); nvim only gets titles and labels.
- `op` not installed or not signed in: a one-line error in the form.

## Order
1. 1Password picker (small, self-contained).
2. Postgres over ssh (tunnel). Decided 2026-11-30: no automated tests
   against a real host (Taylor tries those by hand). Tests use a fake `ssh`
   (a script on `SQUEAL_SSH`, test-only) that runs the remote command
   locally and does `-L` forwarding itself, so the tunnel and the sqlite3
   pipe are exercised for real; plus unit tests for the command lines.
3. SQLite over ssh v1.
4. Form fields for ssh.

## Status (2026-11-30)
All four steps done. Differences from the above:
- SQLite over ssh runs one `sqlite3 -batch -bail -quote -header` per call
  over a multiplexed connection (`ControlMaster=auto`, `ControlPersist=120`,
  sockets in `/tmp/squeal-$USER`) instead of one long-lived sqlite3 with
  `.print` sentinels: piped stdout is block-buffered, so a long-lived
  process can hold a result back. `-quote` instead of `-json`: values
  arrive as SQL literals, so blobs and integer vs real survive (and JSON
  objects would lose column order). Edits: one script in `begin`/`commit`,
  each statement followed by a check that errors (a JSON path naming the
  edit) unless it changed one row; `-bail` stops before `commit`.
- A missing remote file is an error, not created (`test -f` first).
- A postgres driver whose tunnel died reports unhealthy and the worker
  reopens it.
- The form's ssh row is free text (`host`, `user@host:port`); no
  completion of `~/.ssh/config` hosts yet. An `ssh.key` from settings is
  kept when editing.
