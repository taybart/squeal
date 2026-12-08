# MCP server

Let an LLM client (Claude Code, etc.) use squeal's connections: run saved
queries, read schema, run read-only SQL, and, when you approve it in
squeal, write. The point is that connection setup (ssh, socks, 1Password,
keychain) is already solved in `config.lua`, so the agent gets a connection
by name and never sees how it's made.

## Architecture: the running app hosts it

`config.lua` is evaluated by the embedded nvim (`settings.rs`), so a
separate headless process would need its own nvim and its own 1Password
prompts. Instead the app is the server:

- The app listens on a unix socket, `$STATE_DIR/mcp.sock`, mode 0600. No TCP
  port: other users, and browsers (DNS rebinding), can't reach it.
- `squeal --mcp` is a stdio shim the client launches. It relays JSON-RPC to
  the socket, and answers every call with "squeal isn't running" if
  there's nothing on the other end. (`main.rs` passes args to nvim, so
  `--mcp` is checked first.)
- Calls become `db::worker` jobs on the same live connections, tunnels and
  resolved secrets the UI uses. MCP jobs are tagged so results go back to
  the socket, not into a tab's grid.
- Approvals are painted by squeal (below), not left to the client's own
  permission prompt, which an agent can be set up to skip.

## Opt-in per connection

```lua
['pg dev']  = { ..., mcp = 'write' },   -- false (default) | 'saved' | 'read' | 'write'
['pg prod'] = { ..., production = true, mcp = 'saved' },
mcp = { enabled = true, approve_connect = true, row_limit = 500 },  -- top level
```

A connection without `mcp` isn't listed. `production = true` connections
always confirm writes, whatever the level.

## Tools

| tool | needs | notes |
|---|---|---|
| `list_connections` | any level | name, kind, folder, label, production, level. Never url/host/user/password |
| `list_saved(conn)` | `saved` | name, variables and their types, first line of SQL |
| `run_saved(conn, name, vars)` | `saved` | typed `{name:type}` values bound as parameters, never spliced. A saved *write* still goes through approval |
| `describe(conn, table?)` | `read` | tables, or one table's columns/indexes (`describe_result`) |
| `query(conn, sql)` | `read` | read-only enforced by the db: pg `BEGIN READ ONLY` + `statement_timeout`; sqlite `PRAGMA query_only = ON`. Row cap, wide cells truncated |
| `execute(conn, sql)` | `write` | always shows the approval preview first |

Errors go through `redact_url`. Every call is appended to
`$STATE_DIR/mcp.log`: time, client, connection, SQL, vars, rows,
decision.

## Splash screen

A plain launch, with no file args and no restored tab on a connection,
lands here instead of an empty nvim buffer. It's also where you end up if
all you want squeal for is handing connections to an agent: open it, leave
it.

Concept: a quiet "front desk" with two choices. It's painted natively in
the editor rect, the way query apps take over the editor, in the
colorscheme's cell grid. A wordmark and two actions, nothing else until
MCP is on.

```
                          squeal

                 [ connect  c ]    [ mcp: off  m ]
```

With MCP on, the area under the buttons becomes its status:

```
                          squeal

                 [ connect  c ]    [ mcp: on   m ]

        listening   ~/.local/state/squeal/mcp.sock
        exposed     pg dev (write)  pg prod PROD (saved)  work:api dev (read)
        clients     claude-code  connected 14:02

        14:03  run_saved  orders_by_customer   pg prod   12 rows  0.2s
        14:04  query      select count(*) …    pg dev     1 row   0.1s
```

- **connect** drops to the regular view with the connection picker open.
  It's the launcher we already have, so no second connection list.
- **mcp** toggles the socket on and off. It starts from `mcp.enabled` in
  config.lua; the toggle overrides that for this session only and doesn't
  write config. Off means the socket isn't listening at all, so the shim
  says "squeal isn't running/mcp off". It doesn't mean "listening and
  refusing".
- With it on: socket path, exposed connections with their level (badges
  next to the name), connected clients from `initialize`'s `clientInfo`,
  and the log's tail.
- Pending approvals appear inline here, above the activity (below).
- MCP keeps running after you connect. The splash just goes away; status
  moves to the statusbar (`mcp ●`, which opens the approval window on
  click) and approvals move to the approval window. The toggle is also
  `:Squeal mcp on|off` and a menu item, so it's not splash-only.
- `e` or typing drops to a plain nvim buffer. The splash comes back on
  `:Squeal home`, or when the last connected tab closes.

## Approvals

Some requests block until you answer in squeal:

- **connect**: the first time a client touches a connection in this
  session (when `approve_connect`). "claude-code wants to use pg prod
  (saved)". Choices: allow for this session / deny.
- **write**: every `execute`, and any `run_saved` whose statement isn't a
  read.
- Anything at a level the connection doesn't have is denied outright, with
  no prompt.

Where it shows:

- On the splash, inline under the buttons, above the activity.
- Anywhere else, in a small approval window (a detached window like
  `view/detached.rs`'s). It comes to the front and stays on top while
  requests are pending, with a system notification if squeal isn't
  focused. One window, with requests queued in it.

The write preview:

```
 claude-code wants to run on  pg prod  PROD                  1 of 2
 ─────────────────────────────────────────────────────────────────
  update orders
     set status = 'refunded'
   where customer_id = 4812
     and created_at >= '2026-11-01'
 ─────────────────────────────────────────────────────────────────
  update · orders                          dry run: 37 rows
  vars  customer_id = 4812   since = 2026-11-01   (saved: refund_customer)

  y run   n deny   e open in a tab   d dry run
```

- The SQL is highlighted with the colorscheme, with vars shown filled in
  and listed separately so substitutions stand out. The production tint
  is the same red as tabs and the titlebar.
- Summary line: statement kind and target tables, taken from a light parse
  (`sql.rs`). It's for showing you what's coming, never for enforcing
  anything.
- `d` dry run (pg): run inside a transaction, report the row count, roll
  back. It's opt-in per request, because triggers/sequences/notify can
  still have effects. sqlite: `EXPLAIN QUERY PLAN` only.
- `e` opens the SQL in a normal tab on that connection and denies the
  request ("user took it to edit"). You run it yourself if you want it.
- Denials and timeouts (2 min) go back to the client as tool errors that
  say so plainly, so the agent doesn't retry in a loop.
- Several statements in one `execute` are previewed together and approved
  as one.

## Threat notes

- **Prompt injection through data**: rows can carry instructions, and a
  session with read and write can be talked into a write. That's why
  writes always need approval here, whatever the client allows.
- **Data leaves the machine**: results go into the model's context.
  `mcp = 'saved'` keeps PII-heavy connections to queries you chose.
- **Strongest guarantee**: point MCP connections at a read-only database
  role. Document this for prod. squeal's own checks are the second line.
- **The agent can edit config.lua.** A client with file access could
  raise a connection's `mcp` level itself. Phase 3 should confirm in
  squeal when a reload *raises* any connection's access, before it takes
  effect.
- `clientInfo` is self-reported: it's a label in the UI, not an identity.
  Anything that can open the 0600 socket is already you.

## Phases

1. **Done (first cut).** Socket + `--mcp` shim, `list_connections`,
   `list_saved`/`run_saved`, `describe`, read-only `query`, `execute`,
   `mcp = …` gating, `:Squeal mcp on|off`, calls in `log.sql`.
   Until approvals exist: production is capped at `'read'` (config warns
   on `'write'`), and `execute` on a `'write'` connection runs unattended.
2. **Done.** Splash screen (connect / mcp toggle, status + activity),
   statusbar `mcp ●`, `:Squeal home`. Not yet: the splash coming back
   when the last connected tab closes, and a menu item for the toggle.
3. **Done.** Approvals as a dialog over the window (not a separate
   window; squeal comes forward and posts a notification): connect
   (per client and connection, for the session; `mcp.approve_connect`),
   every write (`execute`, saved writes: `y` run, `n` deny, `e` open in a
   tab), and access raises checked against `<state dir>/mcp/access.json`.
   Production stays locked at read even with approvals.
4. **Done.** Dry run, `d` on a write waiting on you: `begin`, the
   statements, `rollback`, on postgres and sqlite (both undo schema
   changes too). Statements that end a transaction are refused for it.
   Not undone: sequences, and anything outside the database.

## Open questions

- Client grants: "allow for session" only, or also remember per
  connection in `vars.json`-style state? Starting session-only.
- Should the splash's activity list open a call's result in a tab
  (`↵` on a row)? Handy for seeing what the agent saw.
- Does the shim need to start squeal if it isn't running, or just say
  so? Starting with "just say so". An agent launching a GUI is surprising.
