# squeal

A native (GPUI) database client for postgres and sqlite, with your own Neovim config embedded as the editor: a table explorer, an editable results grid, and `:Squeal` commands mixed into nvim's cmdline. It started as a spike asking whether a GPUI window running embedded Neovim could feel as snappy as nvim in Ghostty (it does: sub-ms paint, latency is vsync).

```sh
cargo run --release -- some_file.sql            # your normal nvim config
SQUEAL_HUD=1 cargo run --release -- file.sql # latency overlay
```

**Install.** `make install` builds `squeal.app` (ad-hoc signed) and copies it to `/Applications` (`make install APP_DIR=~/Applications` for elsewhere), so Spotlight, Raycast, Alfred and the Dock can launch it. `make install-bin` also links `squeal` into `~/.local/bin`, and `make uninstall` removes both. Started from the app, squeal takes `PATH` from your login shell (`$SHELL -l -i`) so nvim, LSPs and `ssh` are found, and starts in `$HOME`. The icon is a placeholder (Lucide's database glyph, ISC); `make icon` rebuilds `assets/squeal.icns` from `assets/icon.svg`.

| env | effect |
| --- | --- |
| `SQUEAL_FONT="JetBrainsMono NFM:h16"` | font; overrides config.lua `font` and `guifont`. Comma list allowed, first installed wins, a Nerd Font is auto-added as fallback |
| `SQUEAL_OPTION_AS_META=1` | Option sends `<M-x>` instead of macOS special characters |
| `SQUEAL_HUD=1` | p50/p95 latency overlay, top right |
| `SQUEAL_CMDLINE=center` | float the cmdline as a centered palette instead of docking it on the last row (overrides config.lua `ui.cmdline`) |
| `SQUEAL_DIR=~/.config/squeal` | scripts (`$SQUEAL_DIR/scripts`) and `config.lua` |
| `SQUEAL_CONFIG=path/config.lua` | config file override (`SQUEAL_SETTINGS` still works) |
| `SQUEAL_EXT=0` | turn off native cmdline/popupmenu/messages (nvim draws them in the grid) |
| `SQUEAL_MULTIGRID=0` | attach with one grid for the whole screen instead of one per window (fallback while multigrid is new) |
| `SQUEAL_NVIM=/path/to/nvim` | nvim binary |

## App commands

`:Squeal <sub>`: real nvim user commands, so history, mappings and `@:` work. The callback notifies the app over our channel, and the app pushes completion lists back.

| command | does |
| --- | --- |
| `:Squeal run` / `:'<,'>Squeal run` / `:%Squeal run` | run the statement under the cursor (string-, comment- and `$$`-aware), or each statement in the selection / buffer in order (stopping at the first error), on the active connection; results open in the grid under the editor. `⌘↵` runs the statement or selection, `⇧⌘↵` the whole buffer, from any pane (unless your config maps those keys) |
| `:Squeal select <table>` | show the table's rows in the grid: `select * from <table>`, run at once (rows load as you scroll) (table names completed from the live schema) |
| `:Squeal describe <table>` | the table's columns in the grid: type, nullability, default, key, and the indexes each is in |
| `:Squeal explorer` / `:Squeal explorer toggle`, `⌘B` | focus the table explorer (opens it if hidden) / show or hide it without moving focus |
| `:Squeal results` / `:Squeal results toggle`, `⌘J` | focus the results grid / show or hide it without moving focus |
| `:Squeal inspector` | show or hide the row inspector (like `K`) |
| `:Squeal explorer window` / `results window` / `inspector window` | pop the pane out into its own window, or dock it back (also "Pop out" / "Dock" on the pane's right-click menu, and the View menu) |
| `:Squeal save` | save the grid's pending edits (same as `⌘s` in the grid) |
| `:Squeal savequery [name]` | save the statement under the cursor (or the selected lines) as a named query for this connection's folder (asks before replacing one); without a name (`⌘⇧S`, "Save query…" on the editor's right-click menu) it opens the save form, where values can become `{variables}` |
| `:Squeal saved` / `:Squeal saved toggle`, `⌥⌘B` / `hide` | focus the saved queries pane (showing it) / show or hide it / hide it; View → Saved Queries too |
| `:Squeal copy <format>` | copy the selected rows (`V` in the grid), else all of them, as `tsv` `csv` `json` `insert` `markdown` (clipboard + `"` register). json/jsonb values nest as JSON; `insert` names the source table when it's known |
| `:Squeal log` | open the query log: every statement run, appended to `$SQUEAL_DIR/log.sql` under a `-- time · connection · ms · rows` comment (errors too, and saves) |
| `:Squeal open <script>` | open a saved script (fuzzy completion from the scripts dir) |
| `:Squeal new <name>` | create a script and open it |
| `:Squeal connect <name>` | switch the active connection (completion shows each connection's type/target) |
| `:Squeal reconnect [name]` | start a connection over (the active one by default): close its pool, read its 1Password/Keychain secrets again, and list its tables. Clicking the status bar does this when the connection failed |
| `:Squeal connect <uri>` | connect to `postgres://…`, `sqlite:///path` or a bare `*.db` path as an unsaved connection (`host/db` or the file name) |
| `:Squeal folder [work:prod]` | show only that folder's connections in this window (launcher, Connection menu, completion); no folder: all |
| `:Squeal connection save [name]` | save an unsaved connection: the form, pre-filled (default: the active one) |
| `:Squeal scratch [name]`, `⌘E` | open a connection's scratch pad (the active one's by default) |
| `:Squeal settings` | edit config.lua (created from a template if missing) |
| `:Squeal reload` | reload config.lua |

## Tabs

A tab bar over the editor shows nvim's listed buffers (help, quickfix and terminal buffers aside) in buffer number order, the order `:bnext`/`:bprevious` walk, so `:e`, `:bd`, `:ls` and your buffer plugins all work on it; nvim's own tabline is off in squeal (it's externalized, so `:tabnew` tab pages still work but aren't drawn). Each tab shows its connection's badge, from the buffer's `-- squeal: <name>` header; tabs on a production connection are tinted red with red names, and the current tab has an accent along its top. `●` means unsaved text (gray) or unsaved edits in that tab's grid (the warning color). When they don't all fit, the bar scrolls to keep the current tab in view, with `‹` / `›` at the edges. It hides when the only buffer is an empty `[No Name]`, and `ui = { tabs = false }` turns it off for good, if you get around with a buffer picker instead. Either way squeal marks a buffer's connection for pickers: with snacks.nvim its buffer picker shows each pad's connection after the flags (red for production, faded unless it's the one connected; `SquealConn`, `SquealConnIdle`, `SquealConnProd` and `SquealConnProdIdle` to restyle) and `● N edits` for unsaved grid edits, and names squeal's own files instead of showing their paths (a scratch pad as `scratch`, a saved query by its name and folder; typing still matches the path). `require('squeal.buffers').connection(buf)` gives `{ name, production, badge, connected }` (or nil) and `.edits(buf)` the unsaved grid edits, for your statusline or another picker.

**Each tab has its own results grid**: runs land in the tab they came from, even if you've moved on, and switching tabs swaps the grid, with its cursor, selection, inspector and pending edits. Closing a tab drops its grid (unsaved grid edits are discarded, with a warning). The status bar's rows and time are the showing tab's.

**Opening a table**: opening a table in the explorer (or `:Squeal select`) runs `select * from <table>` on the active connection and shows its rows in the current tab's grid, editable. Like any run, it replaces what the grid showed (unsaved grid edits are discarded, with a warning). For a query of your own, write it in a pad.

**Saved queries**: a query worth keeping for every connection in a folder (`work:local`, `work:staging`…) is saved with `:Squeal savequery <name>`: the statement under the cursor, or the selected lines, become `scripts/<folder>/<name>.sql` in `$SQUEAL_DIR` (so `:Squeal open` finds them too). The saved pane, at the top of the right column (over the row inspector when it shows; `⌥⌘B`, the View menu, `:Squeal saved toggle` or `<C-w>l` past nvim's last window get there), lists the active connection's folder's queries, then the folders' above it, then the top-level scripts, which are for every connection; each has a ▶ that runs it on the active connection into the current tab's grid (production still asks before changes). Clicking a name selects it and a second click opens it to edit. `?` (or `g?`) in any pane pops up its keys: in the saved pane `r` or `⌘↵` runs the query under the cursor and `↵` opens it. `R` in the pane renames one (a buffer showing it follows, and its remembered variable values move with it). The list follows the scripts folder, so queries added, renamed or deleted outside squeal (Finder, a shell, oil.nvim) show up too. Saving one opens the pane; whether it's showing is remembered with the window.

**Variables**: write `{name:type}` where a value goes, e.g. `where customer_id = {customer_id:int} and created_at > {since:date}`. Types are `text`, `int`, `number`, `date`, `timestamp`, `bool` and `uuid`; `{name}` alone is text, `{limit:int=50}` has a default, and a later `{name}` reuses the first one's type. Running a statement that has any (`⌘↵`, or a saved query's ▶) first opens a form asking for their values, with a preview of the SQL; each value is checked against its type and spliced in as a literal (numbers and bools bare, the rest quoted with `'` doubled), so the query log shows exactly what ran. The last values are remembered per connection and query (in `vars.json` in the state dir). `[[ … ]]` around a condition makes its variables optional: left blank (with no default), the whole block is left out, so `where c.server_id = {server} [[and c.name = {channel}]]` drops the channel condition when no channel is given (a variable that's also used outside a block is still needed, and `[[ ]]` with no variable in it, like postgres' `ARRAY[[1,2]]`, is plain SQL). `{else}` in a block picks one of two: `[[s.name = {server_name} {else} s.id = {@server_id}]]` is the part before it when everything there has a value, and the part after otherwise (whose values then have to be there). Blocks don't nest. A default may be written quoted (`{server='abc'}` is `abc`).

**Connection values**: a `vars` table on a connection or a folder in config.lua's `connections` (or at its top level, for every connection) gives values queries pick up by name. The most specific one wins: the connection's own, then its folder's, the folders above, the top level.

```lua
harmony = {
  vars = { server_id = 'VGdn5IC_COfHKdo' },
  prod = { type = 'postgres', …, vars = { channel_name = 'general' } },
},
```

`{server_id}` then gets the connection's value as its default: the form shows it, muted, with where it's from, and what's typed (or remembered from the last run) still wins over it, as it wins over the query's own `{name=default}`. A list is a choice: `server_id = { { 'VGdn5IC', 'main' }, { value = 'x9', description = 'test' }, 'abc' }` makes the variable's row a ▾ that opens nvim's picker (`vim.ui.select`, so your snacks/telescope one) on `↵`, `space` or a click, showing each description beside its value; the first is the default, and `c` still types any value. `{@server_id}` is filled from it without asking (a list is still asked, as a choice: the connection hasn't settled which): a statement with only those runs with no form, and one the connection has no value for doesn't run. Not in connections.lua: the connection form rewrites that file. `{` inside strings, comments and dollar quotes is left alone.

`⌘⇧S` saves the statement under the cursor (or the selection) through the save form: name it, then click a value in the statement (or `<Tab>` to it and `<Space>`) to turn it into a variable. Its name is guessed from the column it's compared with and its type from the value; on its row, edit the name, `t` cycles the type and `d` keeps the value as the default. `⌘↵` saves it to `scripts/<folder>/<name>.sql`.

| keys | does |
| --- | --- |
| `⌘1` … `⌘8` / `⌘9` | the n-th tab / the last one |
| `⇧⌘]` / `⇧⌘[`, `<C-Tab>` / `<C-S-Tab>` | the next / previous tab, wrapping around |
| `⌘W` / middle click on a tab | close the tab; the windows showing it stay open, on the next tab. Unsaved text asks first (save, don't save, cancel for a file; discard or cancel for a table tab or an unsaved connection's pad). `⌘W` on the last tab, or with none open, closes the window too (squeal, when it's the last one; anything else unsaved asks first); a middle click on the last tab leaves an empty window |
| click | show that tab (in the window that already shows it, if one does) |

They work from any pane, and your own mappings of the same keys win. The Lua side is `require('squeal.tabs')` (`go(n)`, `cycle(±1)`, `close()`, `list()`), if you'd rather map other keys.

## Panes

Explorer on the left (the active connection's tables), nvim on the right, results grid under it. A status bar along the bottom shows the active connection (a dot for connecting / connected / failed, its name (folders first, `acme:local`), badge and what it points at, or why it couldn't connect), unsaved grid edits (and how many are waiting in other buffers' grids), and the running query's time or the last result's rows and time; clicking it opens the launcher, or retries the connection when it failed (`:Squeal reconnect`). A failed connect is never cached, so picking the connection again or running a query also tries again, but only a reconnect reads its secrets again (they're read once per session otherwise, so a password fixed in 1Password needs one). The window title starts with the connection's name, on a colored titlebar squeal draws so its windows stand out from a terminal using the same colorscheme: red for a production connection, else the connection's `color`, else `ui = { accent = '…' }` (a Diagnostic name or `'#rrggbb'`), else your colorscheme's `Title`. The bar is tinted with that color, with the title in it and a line underneath; `ui = { titlebar = 'solid' }` fills it instead. squeal never connects on its own: the first time (or when there's no session to come back to) it starts in the **launcher**, a fuzzy finder over your connections with `default_connection` selected, so `<CR>` connects (and opens its scratch pad). Typing filters by name, folder, badge and what it points at (host, database, path; each word of the query has to match somewhere). Production connections (`production = true`) have red, underlined names. `:` closes it into nvim's cmdline, for when you came to edit a file or the settings; `<Esc>` closes it into the editor. `⌘O`, Connection → Show Connections and `:Squeal connect` with no name open it again. **It starts where you left off**: the window where it was, the tabs you had open, the explorer shown or hidden, panes that were popped out back in their windows where they were (the grid's once there are results), and the last active connection, which is the only one that connects at startup. A tab on another connection connects when you go to it. It's kept in `session.json` in the state dir (`$SQUEAL_STATE_DIR`, default `~/.local/state/squeal`), one entry per window; delete it to start fresh in the launcher. Files named on the command line replace the first window's saved tabs.

**More windows**: `⌘N` (squeal → New Window) opens another main window with its own nvim, so its own tabs, explorer, results and inspector (popped-out panes belong to the window they came from, and the menu bar follows the window in front). Settings, connections, the query log and secrets read from 1Password/Keychain are shared, so a second window doesn't ask again; each window opens its own database connections. Closing a window (its close button, or `:qa` in it) quits its nvim, asking about unsaved buffers first; the last one to close quits squeal, and `⌘Q` quits all of them. Every window that's open when you quit comes back next launch, where it was. Two windows can have the same file open (a scratch pad, say), just as two nvims in a terminal could, so write it from one at a time. **A window per folder**: folders are rows in the launcher (`⌘O`, after the connections, `▸ work:prod`; typing a folder's name puts it first): `↵` on one makes the window you're in show just it (the launcher reopens on its connections), and `⌘N` opens a new window for it. `⌘N` on a connection opens a new window connected to it (showing the same folder as this one). On the Connection menu each folder has Open in New Window too, for a window that shows just that folder's connections (and the folders in it): its launcher, Connection menu and `:Squeal connect` completion list only those (plus URIs you connect to there), and its title shows the folder until something's connected. `:Squeal folder work:prod` does the same to the window you're in, and `:Squeal folder` (or Connection → Show All Connections Here) shows everything again. A connection named outright (`:Squeal connect`, a pad's `-- squeal:` header) still connects. The folder is remembered with the window. The panes paint on nvim's cell grid with your colorscheme's UI groups (StatusLine/StatusLineNC show which pane has focus, CursorLine, Visual, LineNr, NonText for NULL, WinSeparator), and the editor gets `FocusLost`/`FocusGained` when a pane takes focus.

**Panes in their own windows**: the explorer, the results grid and the row inspector can each pop out into a window of their own and dock back (`:Squeal <pane> window`, "Pop out" / "Dock" on its right-click menu, or the View menu). A popped-out pane works as it does docked: its keys, clicks, wheel, column resizing, row selection and right-click menu, and a grid cell edits in its nvim field right there. Bringing its window forward focuses it, and the main window takes focus back. nvim's cmdline, its completion menu, messages and prompts (like `:w`'s confirm) show in the window you're typing in, and `:` leaves focus where it was, so after `:w` you're still in the grid, popped out or not. Anything that shows in another window brings that one forward: the launcher, a dialog, or opening a table from the explorer's window (the grid takes focus). Editing a value from the inspector's window edits it right there. Hiding a pane (its key, "Hide" on its menu, ⌘W or closing its window) closes its window, and showing it again docks it. The **View** menu shows or hides each pane (✓ when showing), which is the way back for a hidden one with the mouse, and pops each out or docks it.

**Right-click** opens a menu on whatever's under the pointer, with its cursor moved there first. Every pane's ends with pop out (dock, in its own window) and hide. The inspector: copy / edit the value. The grid: copy the cell / row (or the `V`-selected rows), copy as CSV / JSON / INSERT / Markdown, inspect, edit, set NULL, insert / delete a row, and undo / save when there are edits. The explorer: open, describe, expand, filter, connections. The editor: run the statement (or the selection), run the script, cut / copy / paste, select all, scratch pad; a right-click inside a visual selection keeps it. Each item shows its key, and picking it is the same as pressing that key. `j`/`k` and `<CR>` work while it's open; `<Esc>` or a click elsewhere closes it, and the wheel does nothing until it's closed.

| keys | where | does |
| --- | --- | --- |
| `⌘O` | anywhere | the connection launcher (again closes it); in the connection form ⌘O picks from 1Password instead |
| type, `<C-n>` `<C-p>` (`<Down>` `<Up>`), `<CR>` | launcher | filter, move, connect (`+ new connection` opens the form; a database url on the clipboard gets a row at the top) |
| `<C-e>` / `⇧⌘N` / `⌘N` / `<C-w>` `<C-u>` | launcher | edit the selected connection / a new one in its folder / the selected row in a new window (connected to it, or showing that folder) / delete a word / clear the query |
| `:` / `<Esc>` | launcher | close into nvim's cmdline / the editor |
| `⌘K` | anywhere | `:Squeal ` in nvim's cmdline (Tab completes with descriptions, `<Up>` recalls earlier `:Squeal` commands; a visual selection keeps its range) |
| `⇧⌘K` | anywhere | pick a `:Squeal` command, then its argument (table, connection, format), with `vim.ui.select`, so your picker if it replaces that (Snacks does) |
| `⌘v` / `⌘c` | editor | paste the system clipboard in any mode (insert, normal, visual, `:` cmdline, terminal) / copy the visual selection to it; mappings of your own win |
| `<C-w>h` `<C-w>j` (and `<C-w><C-h>` …) | editor | the next nvim window that way, or past the last one, the explorer / results grid; a `<C-w>` mapping of your own wins |
| `⌘↵` / `⇧⌘↵` | anywhere | run the statement under nvim's cursor (or the selection) / the whole buffer |
| `⌘B` / `⌘J` / `⌥⌘B` | anywhere | show or hide the explorer / results grid / saved queries (focus stays put) |
| `⇧⌘B` / `⇧⌘J` | anywhere | pop the explorer / results grid out into its own window, or dock it back |
| `<C-w>h/j/k/l/w` | panes | window motions between panes |
| `<C-w>T` | panes | pop the pane out into its own window, or dock it back (in the inspector's window: the inspector) |
| `<C-w><Space>` | editor, panes | jump to any nvim window or pane (popped-out ones too): a list in `vim.ui.select`, so your picker if it replaces that, the window you're on last; with `ui = { window_picker = 'labels' }`, a letter over each instead (type it to jump, any other key cancels) |
| `:` | panes | jump to nvim's cmdline |
| `j k gg G <C-d> <C-u>`, counts | both | move |
| `h l w b 0 $`, `<C-f> <C-b> H M L` | results | columns, pages, screen rows |
| `y` / `Y` | results | yank cell / row as TSV (clipboard + `"` register) |
| `V` | results | select rows; `y` yanks them as TSV, `d` marks them deleted, `:Squeal copy` uses them, `<Esc>` ends it |
| `K` | results | row inspector: the cursor's row as field/value pairs in a full-height column on the right of the window, following the grid's cursor (`h`/`l` pick the field; a click on one goes there, the wheel scrolls it). Long values wrap and JSON is pretty-printed; pending edits show in diff colors. **Editing in it**: a double-click on a value, "Edit value" on its right-click menu, or the grid's edit keys (`i`, `a`, `c`, `<CR>`…) typed in its own window open the nvim field over that value: it holds several lines, wraps at the panel's width, and grows and shrinks with what's in it (typing, a paste, your own formatting commands). JSON opens pretty-printed (`filetype=json`), as the inspector shows it, and goes back as it was stored: unchanged if it's the same JSON, compact if the original was, as typed if it isn't JSON any more. In it `<CR>` in insert mode is a new line and in normal mode keeps the value and goes to the next field; `<Up>`/`<Down>` move through the lines and then to the field above or below, `<Tab>`/`<S-Tab>` go to the next/previous field, `<Esc>` in normal mode keeps it and `<C-c>` cancels. Edits started in the grid stay in the grid, one line (`E` for the rest). It stays open for the next result and hides with the grid; `K` again closes it (its own window too, when popped out). Right-clicking it goes to that field and opens its menu: copy / edit the value, pop out (or dock), hide |
| `>` / `<` / `=`, counts | results | widen / narrow the column / back to its data width; or drag a header edge |
| `<CR>` | launcher | connect and open its scratch pad (`+ new connection` opens the form) |
| `<C-e>` / `⇧⌘N` / `<C-x>` | launcher | edit (the form for connections.lua entries, config.lua in nvim for yours, save for unsaved ones) / new connection (in the selected row's folder) / delete a connections.lua entry (`y` confirms), forget an unsaved one |
| `h` on a collapsed table, `-` | explorer | open the launcher |
| `<CR>` `o` / `K` | explorer | select from the table / describe it in the grid (on a column row too) |
| `l` `h` / `<Tab>` `za` `zo` `zc` `zM` | explorer | expand a table into its columns (type, `PK`) and indexes / collapse |
| `/` | explorer | filter (`<CR>` keeps it, `<Esc>` clears) |
| `r`, click the ▶ / `<CR>` `o`, second click / `d` / `a` | saved | run the query / open it to edit / delete it (asks first) / save the editor's statement under a name |
| `q`, `:bd` | panes | hide the pane (`:bd`, `:bw`, `:bun`, `:bp \| bd #` typed from a pane hide it instead of deleting the editor's buffer; so does a `<leader>` map of yours that runs one, like `<leader>d` → `:bp <Bar> bd #<CR>`. Other leader maps aren't run from a pane) |

### Editing the grid

A result is editable when it's a plain `select <*|columns> from <one table>` (where/order/limit are fine; joins, aliases, expressions, distinct, grouping and unions aren't) and the table's primary key is in the result. Otherwise the statusline says `read-only` and edit keys tell you why.

| keys | does |
| --- | --- |
| `I` / `i` `a` `A` `<CR>` / `c` `s`, double click | edit the cell in a one-line nvim field drawn over it (insert mode, cursor at start / end / empty). It's a real nvim buffer, so your mappings (`jk`), motions and undo work |
| in the field: `<Esc>` in normal mode keeps, `<CR>` keeps and goes down, `<Tab>` `<S-Tab>` `<Up>` `<Down>` keep and move, `⌘s` keeps and saves, `<C-c>` / `:q` cancel, `⌘v` pastes; in the connection form `⌘t` / `⌘↵` keep and test / save; other ⌘ keys are never typed into a field; clicking elsewhere keeps | |
| `E` | open the value in an nvim float (json filetype when it looks like json); `:w` writes it back to the cell. `<Esc>` in normal mode, a click anywhere outside it, or leaving its window closes it, keeping a changed value (`:q!` discards it). Read-only results open read-only |
| `x` | set NULL |
| `dd` | mark the row deleted (again to unmark; on a new row, remove it) |
| `o` | add a row (unset cells are `DEFAULT`) |
| `p` | paste the clipboard into the cell |
| `u` / `U` | undo the last change / discard all (`u` brings them back) |
| `⌘s` | save (if it deletes rows, the statusline asks `DELETE N ROWS? y/n` first): one transaction, each edit must hit exactly one row or nothing is saved; then the query re-runs and the cursor stays put |
| `:w` | save after a confirm dialog listing what it does (`3 changes to public.users: 2 updates, 1 delete`, then `Commit to database? [y/N]`: only `y` saves); `:write` and `:update` too. Only from the grid: `:` there marks the cmdline as the grid's, so `:w` in the editor still writes the buffer |

Pending changes are drawn like vimdiff: changed rows `DiffChange` with the cells `DiffText`, new rows `DiffAdd`, deleted rows `DiffDelete` and struck through, with `~`/`+`/`-` in the gutter. Typed values keep the original's kind when they parse (retyping `42` over `42` isn't a change); the database casts the rest. Running another query in the same tab with unsaved edits discards them, with a warning (other tabs keep theirs).

Clicks focus a pane and move its cursor (a second click opens a table, a click on its `▸` expands it); the wheel scrolls whichever pane is under the pointer, sideways too (columns in the grid). Dragging selects: text in the editor (nvim's visual mode), rows in the grid (then `y`/`d`). Drag the border between the explorer and the editor, between the editor and the grid, before the right column (saved queries and the row inspector), or between saved queries and the inspector, to resize; sizes are remembered across launches (`layout.json` next to config.lua). Double-click a border to go back to the default size.

## config.lua

Evaluated by the embedded nvim (`dofile`), so it can use `os.getenv`, `vim.fn.system`, `require`. Function values are called at load time. Saving it reloads, whether in squeal or in another editor: squeal watches config.lua and connections.lua (a libuv watcher in `nvim/lua/squeal/settings.lua`; changes settle for 200 ms, and a load that's already current is skipped). Modules config.lua `require`s aren't watched; `:Squeal reload` picks those up. See the doc comment at the top of `src/settings.rs` for the full shape.

**Folders**: nest connections in tables without a `type`, in config.lua or connections.lua: `connections = { work = { prod = { ['api'] = { type = 'postgres', … } }, ['api dev'] = { … } } }`. A connection's folders are part of its name, joined by `:`, so `api` above is `work:prod:api`, and `prod` can be a name in more than one folder. That full name is how you pick it everywhere (the launcher, `:Squeal connect`, the status bar, a pad's `-- squeal:` header); `default_connection` and an old header can also give its own name alone when only one connection has it. The Connection menu shows folders as submenus with each connection's own name. The form has a folder row (`work/prod`; empty is the top level), and its name row takes the connection's own name. A pad made before folders were part of names moves to the full name the first time it's opened.

**Scratch pads**: each connection has one, `<name>.sql` in `~/.local/state/squeal/scratch` (`$XDG_STATE_HOME/squeal/scratch`, or `scratch = { dir = '…' }` in config.lua; pads from the old spot next to config.lua move there on first launch), starting with `-- squeal: <name>`. Connecting opens it, unless you're in a file of your own (then only the connection changes); `⌘E` / `:Squeal scratch` opens it any time. Entering a buffer whose first line is `-- squeal: <name>` makes that connection active (after 150 ms, so flipping through buffers doesn't switch on each one), so the explorer, status bar and title always show what `⌘↵` will run against; any script can opt in with the same line, and buffers without it leave the connection alone. The name is in `b:squeal_connection` for your own statusline. Switching back to a connection shows its tables at once (they refresh in the background), and the explorer puts back the tables you had open there. Running in a header buffer always uses its connection. They're ordinary files saved with `:w`; `scratch = { autosave = true }` in config.lua writes them when you leave one, when squeal loses focus, and on quit.

**The connection form** (`+ new connection`, `<C-e>` in the launcher, ⇧⌘N: in the launcher's selected folder when it's open) is painted over the dimmed editor: a postgres/sqlite toggle, name, url (a pasted url shows its host, port, user and database; a `sqlite:` or `postgres://` url switches the type) or path, or with **separate fields** checked (the box after the type toggle, or `x` on the type or url rows) host, port, user and database in their own fields (saved as those keys, so each can be its own `op://`/`keychain:` reference; the url's password moves to the password row, and a url with `?options` stays a url), password, badge and color with a preview, and a production toggle. Its text fields are nvim fields, so your own keys edit them. Without a field open it's driven like normal mode: `j`/`k` rows, `i` `a` `<CR>` `c` edit, `h`/`l` the toggle and swatches, `⌘t` tests (server version, time, table count, or the error), `⌘↵` saves, `⇧⌘↵` (Connect) connects without saving, `<Esc>`/`q` cancels. **Connect** is for a new connection you only want this session, like `:Squeal connect <uri>` but with the whole form (ssh, separate fields): it needs no name (the file, `app.db @prod` over ssh, or `host/db` stands in), keeps a typed password in memory only, and shows as unsaved until `:Squeal connection save`. Problems (missing name, a name config.lua already has, a password in the url) are outlined in red and block saving. connections.lua never holds a password: if you type one, saving asks (a `vim.ui.select`) whether to store it in the **Keychain** (as `squeal: <name>`, written through Security.framework) or as a new **1Password** Database item (sent to `op item create` as JSON on stdin, never as an argument), and the file gets the reference. You can also type an `op://` or `keychain:<service>` reference yourself, or leave it empty for `~/.pgpass`/`PGPASSWORD`. `⌘O` picks the reference from 1Password (on the url / path row it picks the whole url or path instead, shown as "read from 1Password when connecting"): the form steps aside and two `vim.ui.select`s (your picker, if it replaces that) list your items (databases and servers first) and then the item's fields (passwords first). squeal runs `op item list` / `op item get`; only titles and field labels reach nvim, never values. Saving tests the connection first, then writes it to `connections.lua`, reloads and connects.

**Over SSH.** `ssh = { host = 'prod' }` on a connection (or the form's `ssh` row: a host from `~/.ssh/config`, or `user@host:port`) goes through your system `ssh`, so `~/.ssh/config` applies as in a terminal: aliases, `Include`s, `IdentityAgent` (the 1Password SSH agent, with its Touch ID prompt), `ProxyJump`, known_hosts. `user`, `port` and `key` are optional overrides. ssh never prompts (`BatchMode`), so a passphrase or unknown host key fails with ssh's own message (accept the host once in a terminal). Postgres goes through a local port forward to the url's host as the ssh host sees it (`localhost` is the ssh host itself); if ssh dies, the next query reconnects. SQLite runs `sqlite3` on the remote host (it needs to be installed there) with the path on that machine (`~` is its home); values keep their types, edits save in one transaction, and the file is never copied or mounted. Queries reuse one ssh connection (`ControlMaster`, sockets in `/tmp/squeal-$USER`).

**Through a SOCKS5 proxy.** `proxy = 'socks5://localhost:1055'` on a postgres connection (`socks5://user:pass@host:port` for a proxy with a password) connects through the proxy, which also resolves the database's hostname, so its DNS and routes apply rather than your machine's. That's how you reach a second tailnet without leaving your main one: run another `tailscaled --tun=userspace-networking --socks5-server=localhost:1055` with its own `--statedir` and `--socket`, and only connections with `proxy` go through it. Like ssh, sqlx connects to a local forwarding port, so `sslmode=verify-full` fails (the certificate names the real host); use `sslmode=require`. Not combined with `ssh`, and only set in config.lua (the form keeps one it finds).

**Unsaved connections.** `:Squeal connect postgres://me@host/db` (or a `sqlite:` url, or a `*.db` path) connects without saving anything: the connection is marked `unsaved` in the launcher and lives until squeal quits (settings reloads keep it). Its scratch pad is a buffer that's never written. Connecting to the same database again reuses it. A password in the url is used for the session only. `:Squeal connection save` (or `<C-e>` on it) opens the form pre-filled with the password moved to its row, and saving stores it in the Keychain or 1Password as usual; once saved, the unsaved entry goes away. If the clipboard holds a database url when the launcher opens, a `→ connect to … (clipboard)` row appears at the top (`<CR>` connects; typing hides it); squeal reads the clipboard only then.

`connections.lua` lives next to config.lua: plain data (`return { ['pg dev'] = { type = 'postgres', … } }`). squeal owns it and rewrites it whole when the form saves or deletes, so keep anything hand-written (comments, functions, `os.getenv`) in config.lua. Both files are loaded together and saving either reloads; if a name is in both, config.lua wins (with one warning). The launcher shows them all; `<C-e>` opens whichever file a connection comes from.

Menu bar: **squeal → Settings… (⌘,)**, and **Connection** with every connection (✓ on the active one), New Connection… (⇧⌘N), Edit Current Connection…, Show Connections (⌘O, the launcher) and Reload Settings. Folders are submenus.

**Keys.** `keys = { ['<C-f>'] = '<C-w>' }` remaps keys inside squeal only. In the explorer and the grid each entry makes one key act as another (so `<C-f>h` moves to the pane on the left, and `<C-f>` stops paging down in the grid; `<PageDown>` still does). In squeal's nvim, each becomes a normal-mode map that remaps (`<C-f>h` → `<C-w>h`, past the last window into the panes too), set while squeal runs and taken away on a reload without it; it wins over your config's map of the same key. Your terminal nvim never sees these. Pane remaps are one key to one key; nvim takes any lhs.

`colorscheme = 'gruvbox'` runs `:colorscheme` in squeal's nvim when settings load and when the name changes on reload (skipped if it's already active; an unknown name warns). Without it you get whatever your nvim config sets.

squeal can follow macOS light/dark, since nvim inside a GUI has no terminal to ask: `colorscheme = { dark = 'gruvbox', light = 'catppuccin-latte' }` switches scheme live when the system appearance flips, and sets `background` to match. `background = 'system'` (the default with a dark/light table) does the same for one scheme that reads `background` itself, like gruvbox; `'dark'`/`'light'` pin it. Without `background`, squeal leaves it to your nvim config (nvim's default is dark).

**Ligatures** are off by default; `font = { ligatures = true }` turns them on. Grid text is snapped to cells by glyph count, so this needs a font whose ligatures keep one glyph per character (Fira Code, JetBrains Mono, Cascadia Code, Iosevka). If text after a `->` or `=>` drifts out of its cells, your font merges ligatures into one glyph: use another font or turn ligatures off. The block cursor shows the plain character under it.

Connections can carry a badge, drawn next to their name in the pane statuslines: `label = 'PROD', color = 'error'` (`error` `warn` `ok` `info` `hint` use your colorscheme's Diagnostic colors, or `'#rrggbb'`).

**Transactions.** Running several statements (a selection, or the whole buffer with `⇧⌘↵`) holds one connection for all of them, so `begin; … commit;` is one transaction, and it stops at the first error. A transaction the script leaves open, because it failed inside one or never committed, is rolled back before that connection is used again, with a warning: nothing is half-applied, and nothing stays locked. A transaction can't stay open between runs, so `⌘↵` on a lone `begin` rolls it back and says to run the block together. SQLite over SSH runs the whole script in one `sqlite3`.

`production = true` (or the form's `prod` toggle) makes a connection ask before changes: running anything that may change data or schema (update, insert, delete, DDL, grants, `select … into`, a `with` that writes, `explain analyze`, anything unrecognised) opens a confirm dialog naming the connection and the statements, ending in `Run on production? [y/N]` (only `y` runs it). Reads, `show`, `set` and transaction control run straight away. Grid saves on it always get the `:w` dialog, `⌘s` included.

Credentials can stay in 1Password or the macOS Keychain: `password = squeal.op('op://Private/db/password')` or `password = squeal.keychain('squeal: pg prod')` (a generic password, looked up by service name; any of url, host, port, user, password, database, path). With several 1Password accounts signed in, a second argument picks one: `squeal.op('op://Work/db/password', 'work.1password.com')` (anything `op --account` takes: sign-in address, email or account id); the form keeps it when you edit that connection. Loading settings only records the reference; squeal reads it (`op read`, or Security.framework for the Keychain) the first time the connection is opened and keeps the value in memory for the session. It's never written to disk or the log. Keychain items squeal stored itself read without a prompt; others ask once (Always Allow keeps it quiet).

Results load a page at a time: the first 1000 rows show at once, and scrolling (or moving the cursor) near the end reads the next 1000, up to `max_rows` (default 100000; `0` turns the cap off). The statusline shows `1000+` while there are more. Until it's read to the end, the query keeps running on its own connection (at most two per connection; a third lets the oldest go), and it's stopped when its tab closes or its result is replaced, after 5 minutes without a page, or before anything that may change data runs on that connection (including a grid save). Stopping it closes the postgres connection, so the server doesn't keep sending rows. Only reads page: statements that may change data (`insert … returning`) and the statements of a script show their first 1000 rows.

In the centered palette, app commands and their arguments show descriptions in the menu column.

Tests: `cargo test --release`. Live tests run `nvim --clean`; `SQUEAL_LIVE_USER_CONFIG=1` runs them with your own config instead (useful when a plugin interacts with squeal). The Postgres driver test runs when `SQUEAL_TEST_PG=postgres://…` points at a scratch database (it creates and drops `squeal_t`/`squeal_k`).

`cmd-q` quits. Latency summaries are printed to stderr every 200 samples and on exit.

## SQL completion

Tables and columns complete from the connection itself, the way vim-dadbod-completion does it (no language server). When squeal lists a connection's tables it also loads every table's columns in one query, and lists them again after a `create`/`alter`/`drop` runs. Completion in a sql buffer uses the connection its `-- squeal:` header names, or the active one.

| At the cursor | Offers |
|---|---|
| `select \|`, `where \|`, `on \|`, `set \|`, `order by \|` … | columns of the statement's tables (every table's if it names none yet), its aliases, keywords |
| `u.\|`, `users.\|` | that table's columns (aliases resolved from the statement, even after the cursor) |
| `from \|`, `join \|`, `update \|`, `into \|` | tables and schemas |
| `audit.\|` | that schema's tables |
| `insert into t (\|` | t's columns |
| after a name or a value | keywords |

Names that need it are quoted (`"Name"` in postgres). Nothing is offered inside strings or comments.

It's the `omnifunc` of sql buffers (`<C-x><C-o>`) unless something else set one, and with **blink.cmp** a `squeal` source is added to `per_filetype.sql` inside squeal (next to whatever sql sources your config has).

## Asking for a query

⌘I opens a box: describe the query you want and press ↵. The request goes to an OpenAI-compatible chat endpoint (LocalAI, Ollama, OpenAI, …) with the buffer's connection schema (the same one completion uses) and the SQL dialect, and the SQL comes back into the buffer: below the cursor line, or on it if it's blank. With a selection, the selected query is sent along and replaced by the new one. `<S-CR>` adds a line in the box; `<Esc>`, `q` or `<C-c>` close it. Undo (`u`) takes the answer back out. While it runs, a spinner with the model and seconds so far sits where the answer will go (edits elsewhere in the buffer meanwhile are fine); `require('squeal.ask').cancel()` stops it.

```lua
ai = {
  url = 'https://localai.example/v1', -- /chat/completions is added
  model = 'qwen3.8-27b',
  api_key = function() return os.getenv('OPENAI_API_KEY') end, -- optional
  timeout = 120,      -- seconds
  max_schema = 60000, -- chars; past this only tables the request names keep their columns
},
```

`api_key` is read in Lua, so `squeal.op(…)` markers don't work there; use a function.

## Your nvim config

squeal runs your normal nvim config. Its own nvim side is a small plugin (`nvim/lua/squeal/` here) built into the binary; at startup it's written to `~/.cache/squeal/nvim` (or `$XDG_CACHE_HOME`), added to `runtimepath` and set up. It also adjusts other plugins so they fit squeal's UI, only inside squeal:

- **Cmdline completion as you type**, fuzzy matched (nvim 0.12's `wildtrigger()`, `wildoptions=pum,fuzzy`, `wildmode=noselect:lastused,full`); `<Tab>`/`<C-n>`/`<C-p>` pick. Options your config sets itself are kept.
- **blink.cmp**: its cmdline completion menu is turned off and its cmdline keys removed, so `:` completion uses nvim's own (`<Tab>`), which squeal draws natively by the cmdline. In insert mode it gets a `squeal` source for sql buffers (see [SQL completion](#sql-completion)); nothing else changes.

## How it works

- `rpc.rs`: `nvim --embed` over stdio. Everything we send is a notification, and a writer thread owns stdin.
- `grid.rs`: applies `ext_multigrid` redraw events on the reader thread. Rows are `Arc<Row>` (copy-on-write), so a `flush` snapshot only clones changed rows, and a full-width `grid_scroll` just rotates row pointers.
- `nvim/lua/squeal/field.lua` + `grid/multi.rs`: a field is an nvim window opened with `external = true`; nvim sends its grid separately (`Frame::field`) and the view paints it over the cell.
- `grid/multi.rs`: one grid per nvim window, composited into one screen at nvim's positions (grid 1, then splits, then floats by `compindex`). A screen row covered by one window row reuses its `Arc`. A live test checks the composite matches linegrid cell for cell.
- `render.rs`: one shaped line per row segment, with a `TextRun` per highlight and `force_width = cell_w` to snap glyphs to the grid. Repeat shaping is handled by GPUI's own frame-to-frame layout cache.
- `ext.rs`: state for `ext_cmdline`, `ext_popupmenu` and `ext_messages`, plus `hl_group_set` so we know which highlight is Pmenu, NormalFloat, etc.
- `overlay/`: native GPUI popovers for the cmdline (centered, with blocks and special chars), the completion menu (anchored to the grid, or under the cmdline for wildmenu), message toasts (fade after 4s, 8s for errors), `confirm` prompts (centered), `:messages` (until the next key) and showcmd/showmode/ruler. Colors come from your colorscheme.
- `commands.rs`: the `:Squeal` registry (subcommands, payload parsing, scripts dir).
- `plugin.rs` + `nvim/lua/squeal/`: squeal's nvim plugin (`:Squeal` command, keymaps, settings loader, cell float, `compat/` fixes for other plugins), embedded and installed at startup.
- `app.rs`: `App`, which owns settings, the active connection, its tables and the latest result; `app/commands.rs` dispatches `:Squeal` subcommands, `app/results.rs` takes the worker's results and writes the query log.
- `view.rs`: the window's root view: font, layout, key/mouse routing by focus, message fading.
- `layout.rs`: pane geometry on the cell grid and the draggable borders.
- `statusbar.rs`: the bottom bar (connection state, edits, query time) and the window title.
- `tabs.rs` + `nvim/lua/squeal/tabs.lua`: the tab bar. nvim owns the list (listed buffers, sent as JSON whenever it changes) and does the switching and closing; `tabs.rs` parses it, lays it out and paints it. Runs carry their buffer (`buf` in the `:Squeal` payload, through `Job::Execute`/`Script` to `ResultSet.tab`), and `workspace.rs` keeps every other tab's `ResultsView` in a stash keyed by buffer.
- `workspace.rs`: pane layout on the cell grid, focus, hit testing, and each tab's results grid.
- `panes/`: `results/` (grid: only visible cells are painted; `columns.rs` widths sampled from the first 2000 rows, capped at 40, resizable; `edits.rs` pending changes + undo + `EditInfo`; `editing.rs` nvim fields over cells, `E` round trips, save + delete confirm; `export.rs` copy formats; `paint.rs`), `explorer.rs` (table tree), and a cell `Painter` (statuslines with connection badges).
- `theme.rs`: pane colors from the colorscheme's UI highlight groups.
- `settings.rs`: config.lua + connections.lua parser and merge (the loader is `nvim/lua/squeal/settings.lua`).
- `context_menu.rs`: the right-click menu (items per pane, keys, painting); `workspace/menu.rs` opens it and runs picks.
- `form/`: the connection form (`mod.rs` model, keys, validation, URL splitting and joining; `paint.rs` drawing and geometry); `settings/write.rs` writes connections.lua; `workspace/form.rs` and `view/floats.rs` place and draw it.
- `menu.rs`: menu bar actions (Connection, View) and key bindings; `view/detached.rs`: panes in their own windows; `session.rs` + `view/session.rs`: starting where you left off; `app/connections.rs`: connect, save/delete connections, unsaved (uri) connections, open settings; `settings/uri.rs`: uri parsing; `settings/look.rs` + `app/look.rs`: colorscheme/background and macOS light/dark; `app/scratch.rs` + `nvim/lua/squeal/scratch.lua`: scratch pads and the `-- squeal:` header.
- `db/`: `Driver` trait with sqlite + postgres implementations (sqlx, typed cells, columns known even for zero rows, `raw_sql` fallback for unpreparable statements), plus a worker thread with a tokio runtime and one cached pool per connection (reopened when its settings change). `columns`/`indexes`/`describe`, and `apply(edits)`: grid edits (update/insert/delete keyed by primary key) run in one transaction, each must touch exactly one row or everything rolls back; postgres params are cast to the column's bare type. `db/edit.rs` builds the SQL. Postgres arrays (one-dimensional, of the scalar types above), intervals, inet/cidr and macaddr show in postgres's own text form, so editing them casts back; other types decode as `Cell::Unsupported` (shown as `<type>`, never written back).
- `log.rs`: the query log (`log.sql`).
- `secrets.rs`: `squeal.op(…)` / `squeal.keychain(…)` markers, reading them on first connect, and storing a typed password from the form.
- `sql.rs`: statement-under-cursor splitting, `simple_select` (which results can be edited), `changes_data` (what a production connection asks about) and `changes_schema` (what refreshes completion).
- `nvim/lua/squeal/ask.lua`: ⌘I, a query from a description (chat completion with the schema); `nvim/tests/ask_spec.lua` checks the prompt and reply cleanup.
- `nvim/lua/squeal/complete.lua` + `complete_blink.lua`: sql completion from the schema `Driver::schema` loads (`Job::Schema`, sent by `app/results.rs`); `nvim/tests/complete_spec.lua` has its cases, run by `cargo test`.
- `live_tests.rs`: drives a real `nvim --embed --clean` and checks our model against what nvim actually sends.
- `latency.rs`: tracks key→flush (nvim + IPC) and key→paint (+ wait for the frame + paint). It doesn't include GPU present, which adds at most one vsync.

## Known gaps (on purpose)

- No IME or dead keys.
- The first frame uses `guifont` until config.lua has loaded (a few ms), then switches to its `font`.
- Ligatures are disabled, because they break the 1 glyph = 1 cell snapping.
- Building needs the Metal toolchain (`xcodebuild -downloadComponent MetalToolchain`).
  Without it, add gpui's `runtime_shaders` feature to compile the shaders at launch instead.
