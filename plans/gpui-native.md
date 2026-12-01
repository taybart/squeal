# squeal native: GPUI + embedded Neovim

## Goal

A TablePlus-style database client that is native, fast, and fully under our control.

Requirements:
1. **Real Neovim editing**, using the user's own config (plugins, colorscheme, keymaps).
2. **Editable results grid**.
3. **Scratch pad** for raw queries, plus a query log.
4. **Table explorer**.
5. **Connections**: Postgres, local SQLite, and **SQLite over SSH**.

The bar for (1) is "as snappy as nvim in Ghostty". Once the editor layer is right, everything else is ordinary app work.

## What the spike proved (was `spike/nvim-gpui/`, now the repo root)

- `nvim --embed` + `ext_multigrid` over stdio (composited back to one screen in `grid/multi.rs`), rendered with gpui 0.2.2.
- Measured on a 60/70 Hz display: key→flush ~0.2–2 ms (that's nvim plus the user's config), paint < 1 ms. What's left is waiting for the next screen refresh, which Ghostty pays too.
- Design choices that held up:
  - Rows are `Arc<Row>` (copy-on-write), so a `flush` snapshot only clones changed rows and a full-width `grid_scroll` just rotates row pointers.
  - One shaped line per row segment, a `TextRun` per highlight, `force_width = cell_w`. GPUI's own frame-to-frame layout cache makes unchanged rows nearly free.
  - Everything we send to nvim is a notification, so there's no request bookkeeping. A writer thread owns stdin.
  - Font comes from `SQUEAL_FONT`, then `guifont`, then Menlo. The first *installed* family wins, and an installed Nerd Font is added as a fallback automatically.
- libghostty was rejected for the editor: it has no renderer and we'd lose the `ext_*` UI events. It might suit a future terminal pane (psql/ssh shell).

## Architecture

```
squeal (gpui app)
├── editor/      nvim process, rpc, grid model, renderer, keys     (from spike)
│   └── ext/     cmdline, popupmenu, messages as native popovers
├── db/          Driver trait + postgres / sqlite / remote-sqlite   (no UI deps)
├── ui/          shell, explorer, results grid, connection dialog, query log
└── store/       app sqlite: connections, scripts, app state        (from src-tauri/database.rs)
```

### Driver trait (db/)

The current code (`src-tauri/src/db/commands.rs`) opens a new pool on every call and guesses each value's type by trying `String`, then `i64`, then `f64`, then `bool`. The trait fixes both:

```rust
#[async_trait]
pub trait Driver: Send + Sync {
    async fn execute(&self, sql: &str) -> Result<QueryResult>;      // typed cells, timing
    async fn tables(&self) -> Result<Vec<TableRef>>;                 // schema-qualified
    async fn columns(&self, t: &TableRef) -> Result<Vec<ColumnInfo>>; // type, nullable, pk, default
    async fn indexes(&self, t: &TableRef) -> Result<Vec<IndexInfo>>;
    async fn apply(&self, t: &TableRef, edits: &[Edit]) -> Result<u64>; // one transaction, 1 row each
}

pub enum Edit { Update { key, set }, Insert { values }, Delete { key } } // key = original PK values
pub enum Cell { Null, Int(i64), Float(f64), Text(String), Bool(bool), Bytes(Vec<u8>), Other(String), Unsupported(String) }
pub struct QueryResult { columns: Vec<ColumnMeta>, rows: Vec<Vec<Cell>>, rows_affected: Option<u64>, elapsed: Duration }
pub enum RowEdit { Update { table, pk: Vec<(String, Cell)>, set: Vec<(String, Cell)> }, Insert {..}, Delete {..} }
```

Implementations:
- `PgDriver` (sqlx, one pool per connection). It can optionally run through an SSH local port forward (the system `ssh`, not `russh`: decided 2026-11-30, see plans/ssh-and-1password.md), which gives tunneled Postgres for free.
- `SqliteDriver` (sqlx, local file).
- `RemoteSqliteDriver`: keeps one SSH session open and talks to a process on the remote host.
  - v1: `sqlite3 -json` over stdin/stdout. Requires sqlite3 on the remote host and loses some types.
  - v2: a small static Rust helper binary, uploaded on first connect, that speaks length-prefixed msgpack and returns typed cells.
  - Never sshfs or copying the file over: SQLite locking isn't safe on network filesystems.

Queries run on a tokio runtime in a background thread, and results come back to GPUI over a channel. This is the same pattern the spike uses for nvim.

## Phases

### 1. Native nvim UI ext (in the spike)  ✓ done
- `ext_cmdline`: `:` / `/` / `?` in a floating native input with a prompt, firstc, highlighted content and cursor. Blocks are for multi-line input (e.g. `:lua <<`).
- `ext_popupmenu`: the completion menu anchored at the grid position, with selection, kind and menu columns. When `row = -1` it's cmdline completion, anchored to the cmdline popover.
- `ext_messages`: messages as stacked notices that fade; `return_prompt` / `confirm` as a modal; `showmode` / `showcmd` / `ruler` handled too.
- Exit: `:` looks native, completion looks native, and the bottom grid row is no longer used for the cmdline (`cmdheight=0` behaviour).

### 2. Pull the editor out as a module
- ✓ App command registry in the spike: `:Squeal <sub>` user commands that rpcnotify the app, app-pushed completion sources, descriptions in the centered palette (the default cmdline position, since the palette drives the app). `:Squeal run` finds the statement under the cursor (string-, comment- and `$$`-aware) or uses the selection; `open`/`new` for scripts.
- `editor::NvimView` becomes a reusable GPUI view that can be sized to a pane rather than the window.
- An API for the app: `buffer_text()`, `cursor()`, `statement_at_cursor()`, and `set_buffer(path)`. Use one request/response path (msgid map) for the few calls that need answers.
- Window title and colors are exposed so the app chrome can follow the nvim colorscheme (`Normal`, `NormalFloat`, `Visual`, `CursorLine`, `Pmenu*`).

### 2b. settings.lua  ✓ done (spike)
- `$SQUEAL_DIR/settings.lua` (or `SQUEAL_SETTINGS`), **evaluated by the embedded nvim** with `dofile`, so there's one Lua runtime and settings can use `os.getenv`, `vim.fn.system`, `require`. Function values are called at load time. Saving the file reloads it (BufWritePost), and `:Squeal reload` / `:Squeal settings` exist.
- Shape: `connections = { [name] = { type, path | url | host/port/user/password/database, ssh = {host,user,port,key} } }`, `default_connection`, `ui = { cmdline = 'center'|'bottom' }`. Bad entries become warnings and the rest still loads; passwords are never shown (urls are redacted in the palette).
- Open question: settings.lua as the only source of connections, or merged with ones saved from a future connection dialog (in squeal.db)? Leaning towards settings.lua as the source of truth, with the dialog writing a snippet you paste or appending to the file.

### 2c. Secrets via 1Password  ✓ done (Keychain still later)
- Same idea as the `op::read` helper in `rest`: credentials stay in 1Password and are never stored by squeal.
- settings.lua gets a helper, e.g. `password = squeal.op('op://Private/harmony-db/password')`. It returns a marker (`{ __op = 'op://…' }`), *not* the secret, so loading settings never triggers `op` or a Touch ID prompt.
- The app runs `op read <ref>` when a connection is first opened, caches the value in memory for the session only, and never writes or logs it. A failed or cancelled `op read` shows as a connect error.
- The same marker works for any string field (`url`, `user`, ssh key passphrase), so a whole url can live in 1Password.
- Later: a macOS Keychain backend behind the same marker (`squeal.keychain('service', 'account')`).

### 3. db/ crate + store  ← in progress (spike)
- ✓ `Driver` trait: `execute` + `tables` for sqlite and postgres (sqlx). Typed cells; columns come from the prepared statement, so they're known even with zero rows; postgres falls back to `raw_sql` for statements it can't prepare. A worker thread runs a tokio runtime with one cached pool per connection, reopened when its settings change.
- ✓ `:Squeal run` / `:Squeal select <table>` run on the active connection; table names are completed live; results go to a `squeal://results` split for now.
- ✓ `columns`/`indexes`/`describe` (`:Squeal describe <table>`) and `apply(edits)`: one transaction, each edit must hit exactly one row (else roll back with "matched no row (changed since loaded?)"), postgres params bound as text and cast to the column's bare type (no silent varchar(n) truncation). Tested against sqlite and PG 18.
- ✓ Unknown postgres types (arrays, interval, inet…) decode as `Cell::Unsupported("<type>")` instead of garbage from the binary format, and edits refuse them. Decoding arrays properly is a follow-up.
- ✓ Row cap: results stream and keep the first `max_rows` (settings.lua, default 1000, 0 = off); `truncated` shows as `N+` in the statusline. Postgres still drains the rest on the wire (sqlx has no portal row limit); a cursor-based fetch could avoid that later.
- Next: move to its own crate (with the workspace split in 2).
- Driver trait with the Postgres and SQLite implementations, plus tests against `test.db` and a throwaway Postgres instance.
- ~~Move squeal.db into `store/`~~ Decided 2026-11-30: the native app replaces the Tauri app outright. No migration; settings.lua holds connections, scripts stay plain files.
- Secrets: see 2c (1Password `op read`, Keychain later), never stored in squeal.db or connection strings.

### 4. App shell  ← started (spike)
- ✓ Layout on one cell grid: explorer | nvim over the results grid. Pane colors come from the colorscheme's UI groups, so panes read as nvim windows. Focus moves with `<C-w>` motions in panes and past nvim's last window, clicks, `:Squeal explorer`/`results`, and the editor gets FocusLost/FocusGained.
- ✓ Explorer: flat table list with vim motions and a `/` filter; `<CR>` selects, `K` describes.
- ✓ Explorer tree: `l`/`h` (and `za`/`zo`/`zc`/`zM`, click on `▸`) expand a table into columns (type, PK) and non-primary indexes, loaded on first expand and reloaded when the table list refreshes.
- ✓ Describe in the grid (`K`, `:Squeal describe`); the interim `squeal://results` buffer is gone.
- ✓ nvim plugin: squeal's Lua lives in `nvim/lua/squeal/` (embedded, written to the cache dir, put on rtp after startup since lazy.nvim resets rtp). `squeal.compat` adjusts other plugins inside squeal only; first: blink.cmp's cmdline menu off (it's pinned to the bottom; ours is native). `squeal.cmdline` brings back as-you-type completion natively (`wildtrigger()` + `wildoptions=fuzzy`), only for options the user's config didn't set. Next candidates: a blink source with the active connection's tables/columns; opt-outs in settings.lua if a fix is ever unwanted.
- ✓ Query log: `$SQUEAL_DIR/log.sql`, plain SQL under `-- time · conn · ms · rows` comments; `:Squeal log` opens it.
- ✓ Connection badges: `label`/`color` per connection, drawn next to the name in pane statuslines.
- ✓ Mouse: drag-select in the editor (forwarded to nvim) and rows in the grid; sideways wheel; drag pane borders to resize (double-click resets; session only).
- Layout: a details/row inspector panel that can be toggled.
- Tabs: one per script or table. A table tab opens `select * … limit N` with the grid in edit mode.
- ✓ ⌘↵ runs the statement under the cursor or the selected statements, ⇧⌘↵ the whole buffer (`Job::Script`: in order, stop at the first error). Next: run a script on one pooled connection so `begin … commit` holds.
- Query log: an append-only list of statements with timestamp, duration and row count.
- Explorer: tree that loads children on expand (tables, then columns and indexes), with a filter box.

### 5. Results grid  ← started (spike)
- ✓ Painted on the cell grid (only visible cells, so row count doesn't matter), sticky header, row numbers, column widths sampled and capped, NULL dim/italic, numbers right-aligned, vim motions with counts, `y`/`Y` yank, statusline with query/column/type/position/timing.
- ✓ Editing: editable only for a plain single-table select (`sql::simple_select`) whose table's primary key is in the result (`EditInfo`); cells edit in a one-line nvim field drawn over the cell (external window, see connections.md), `E` edits a value in an nvim float (`:w` writes back), `x` NULL, `dd` delete, `o` new row (DEFAULT cells), `p` paste, `u`/`U` undo/discard, `⌘s`/`:Squeal save` applies in one transaction then re-runs the query keeping the cursor. Pending changes drawn with the diff groups. End-to-end tested against real nvim + sqlite.
- ✓ Saving deletes asks `DELETE N ROWS? y/n` in the statusline first (also from `:Squeal save`, which focuses the grid).
- ✓ `V` row selection (`y` TSV, `d` delete); `:Squeal copy tsv|csv|json|insert|markdown`.
- ✓ Resizable columns: `>`/`<`/`=` and dragging a header edge; widths survive a re-run.
- Next: editing postgres join results via column origins. sqlx exposes `PgColumn::relation_id()`/`relation_attribute_no()`; needs per-column origin in `EditInfo`, updates grouped per table (inserts/deletes only for one-table results), and `Driver::apply` over several tables in one transaction. Views report the view's oid, so they'd still need a key.
- Virtualized rows and columns (`uniform_list` + a custom header), resizable columns, NULL/EMPTY shown distinctly.
- Editing: vim-style movement (`hjkl`, `gg`/`G`, `i`/`Enter` to edit, `dd` to mark a delete, `o` to add a row). Dirty cells are highlighted, ⌘S commits everything in one transaction, and Esc/`u` reverts.
- Read-only when there's no primary key or the result isn't a single-table select.
- Copy as TSV/CSV/JSON/INSERT; export.

### 6. Connections + SSH
- See [connections.md](connections.md) for the chooser, the native connection form (writes a squeal-owned `connections.lua`), URIs, scratch pads and the settings watcher. Done: chooser, form, scratch pads.
- Connection dialog: type, host/file, credentials, SSH host/user/key/agent, test button.
- `RemoteSqliteDriver` v1, then v2. SSH tunnel for Postgres.
- Color/label per connection (the LOCAL / PROD banner in TablePlus).

### 7. Retire Tauri  ✓ done 2026-11-30 (Tauri/Solid removed; the native app is the repo root)
- Done early at the user's call: the crate is `squeal` at the repo root.

## Open questions
- ~~Where the GPUI app lives~~ Decided 2026-11-30: the repo root is the app (the Tauri/Solid app was removed). Splitting into a Cargo workspace (`crates/editor`, `crates/db`, `crates/app`) is still an option later.
- gpui-component (Longbridge) for inputs/table/dialogs vs. hand-rolled widgets. Hand-rolled for the grid, since we need full control; maybe their inputs for the connection dialog.
- gpui is pre-1.0: pin the version and upgrade on purpose.
