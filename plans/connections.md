# Connections: chooser, wizard, URIs, scratch pads

Covers these todo.md items: start in a connection chooser (with + for new) when not connected; a window menu for getting to connection settings; editing connections from a wizard while settings.lua holds a connections table; connecting from a URI; a scratch pad per connection; editing settings; live-reloading settings.

## Where things stand
- Connections live only in settings.lua (`connections = { [name] = {...} }`), evaluated by nvim. Saving it inside squeal reloads it, and `:Squeal reload` does too.
- `default_connection` picks the startup connection. Without it nothing is active until `:Squeal connect <name>`, and the explorer is empty.
- Secrets: `squeal.op('op://…')` is read on first connect and kept in memory only.
- Per connection, `label`/`color` give a badge in the pane statuslines.

## The core question: a wizard and a hand-written settings.lua

settings.lua is code. It can use `os.getenv`, functions, `require` and comments. A program can't rewrite it safely, so the wizard never edits it.

**Recommendation: wizard-made connections go in a second file that squeal owns, `$SQUEAL_DIR/connections.lua`.**
- It's plain data, `return { ['pg dev'] = { type = 'postgres', … } }`, written by squeal and safe to rewrite. It's also fine to edit by hand.
- The settings loader reads both and merges the `connections` tables.
  - If both files have the same name, settings.lua wins and squeal shows one warning.
  - Each connection remembers which file it came from (`source = 'settings' | 'squeal'`).
- **Editing** a connection depends on where it came from:
  - From connections.lua: the wizard edits it in place.
  - From settings.lua: squeal opens settings.lua in nvim with the cursor on that connection's entry. Lua is the right editor for code.
- To take over a wizard-made connection by hand, move its entry from connections.lua to settings.lua.

Rejected:
- **Rewriting settings.lua:** this loses comments and turns functions and env lookups into fixed values.
- **Appending to settings.lua:** adding works, but editing or deleting later has the same problem as rewriting.
- **Moving connections into a database:** this goes against the earlier decision that settings.lua is the config.

**Secrets in the wizard** (decided 2026-11-30). The password field takes an `op://…` reference, saved as `squeal.op(…)`, or stays empty, in which case postgres falls back to `.pgpass` or `PGPASSWORD`. The wizard refuses a plain password and says to use `op://` instead. A plain password typed by hand into settings.lua keeps working as it does today. macOS Keychain storage comes later (`squeal.keychain('name')`, using the same marker mechanism as `op`), and then the wizard can offer "save to Keychain".

## The wizard: a native form (decided 2026-11-30)

Mockups: https://claude.ai/artifact/1UvWUL1KyK1Nb3Px5McMm9. The native form is painted on the cell grid as a float over the dimmed editor. It has a postgres/sqlite toggle, a URL field that splits a pasted URI into its parts, a `1Password…` picker, badge swatches with a statusline preview, inline warnings and errors, and a test result line. Its text fields are real nvim buffers (next section). The nvim-buffer version below was the option considered for comparison:

This matches squeal's concept: everything is nvim or painted on nvim's grid. A GPUI form would be the one non-vim surface in the app.
- `:Squeal connection new` (also in the chooser and the menu) opens `squeal://connection/new` in a float. It holds a commented Lua table template:
  ```lua
  -- :w saves to connections.lua (after a test connect); :q cancels
  return {
    name = '',
    type = 'postgres',   -- or 'sqlite'
    url = '',            -- or host/port/user/database; a pasted URI fills these
    password = nil,      -- squeal.op('op://vault/item/field')
    label = nil, color = nil,  -- e.g. 'PROD', 'error'
  }
  ```
- `:w` evaluates the table and checks it with the same `parse_connection` used for settings.lua. squeal then **tries to connect** (`select 1`, or opening the sqlite file).
  - If it fails, the error appears in the float as a diagnostic and nothing is saved.
  - If it works, squeal writes it to connections.lua, makes it the active connection and closes the float.
- `:Squeal connection edit <name>` opens the same float filled in, or jumps into settings.lua as described above. `:Squeal connection delete <name>` (connections.lua entries only) asks for confirmation.
- You get completion, validation and editing with your own keys, and there's no form UI to build.

## Text fields are real nvim buffers (multigrid)

Wanted (2026-11-30): every text field, in the form and in the grid's cell editor, is driven by your own vim setup. Your insert-mode `jk` gets you out, `<Esc>` does too, and so do your mappings and plugins.

**The approach: nvim's multigrid mode** (`ext_multigrid`, see `:h ui-multigrid`).
- In that mode each nvim window arrives as its own grid, and the GUI decides where to draw it ("display the window above another grid at the specified position… you have to manually ensure that the window fits").
- Editing a field opens a one-line float showing a scratch buffer (`squeal://field/<id>`, `buftype=nofile`), with the field's width and the value as its text. squeal draws that window's grid over the field, whether that's a form row or a results cell. Keys go to nvim and mouse events carry the field's grid id.
- Inside the field it's simply nvim: insert mode, `jk`, `ciw`, `.`, registers, undo, completion. The field's buffer has a few mappings of its own:
  - `<Esc>` in normal mode: done. The value goes back to squeal and the float closes.
  - `<CR>`: done, then move on. In the grid that means the next row; in the form, the next field.
  - `<Tab>` / `<S-Tab>`: done, then the next or previous field.
  - Text containing a newline is cut at the first line, with a warning. Multi-line values keep using `E`, the bigger float.
- **Form-level normal mode** (no field open): `j`/`k` move between rows; `i`/`a`/`<CR>` open the field; `h`/`l` change toggles and swatches; ⌘T tests, ⌘↵ saves and `<Esc>` cancels. Clicking a field opens it.
- The grid's inline cell editor (`panes/results/line.rs`) goes away in favour of the same kind of field.
  - ✓ Done for the grid (2026-11-30). The field is opened with `nvim_open_win(..., { external = true })`, not a float: nvim sends `win_external_pos` and leaves placement entirely to squeal, so the field's grid is kept out of the composited editor screen and arrives as `Frame::field`. The view paints it over the cell at the column's width (wider for long values, up to the pane edge). Keys and `⌘v` (`nvim_paste`) go to nvim while it's open; a click on it is sent to its grid, a click elsewhere or focus leaving the grid commits it. `vim.b.completion = false` keeps completion menus from opening in the editor. With `SQUEAL_MULTIGRID=0` it falls back to a plain float. Mappings changed from the old editor: `<CR>` now keeps and moves down, and `<Esc>` from insert goes to normal mode (a second `<Esc>` keeps).
  - Still to do: completion/popups anchored to the field instead of turned off; mouse drag inside the field.

**The cost:** the renderer moves from one big nvim grid to one grid per window.
- `grid.rs` keeps a map of grids, and `render.rs` paints the main window grid and then each float in nvim's order (`compindex`). Splits arrive with `win_pos`.
- Messages already use `ext_messages`, so there's no separate message grid to deal with.
- Spike it first: redraw exactly what squeal shows today in multigrid mode with no visible change, then add fields.
  - ✓ Spike done (2026-11-30): `grid/multi.rs` composites window grids back into one screen; squeal attaches with multigrid by default (`SQUEAL_MULTIGRID=0` falls back). A live test runs the same splits, tabline, floats and scrolling in both modes and requires identical cells and cursor. Mouse still sends grid 0 (nvim resolves the window), which stops being enough once a field is drawn somewhere nvim didn't put it: then hit-test grids and send the field's grid id.
- Bonus: squeal could later draw nvim's splits and floats its own way (scrollbars, a different font size per window).

**Rejected: a mini-vim inside squeal.** That would mean normal/insert modes, a handful of motions, and copying simple insert mappings such as `jk` → `<Esc>` from `nvim_get_keymap('i')`, timed with `timeoutlen`. It's cheap to start, but it never matches your config, and every missing motion feels like a bug.

## Connecting from a URI
- `:Squeal connect postgres://me@host:5432/db` (also `postgresql://`, `sqlite:///path` or `sqlite:path`, or a bare `*.db` path):
  - The URI becomes a **temporary connection** called `host/db` that isn't saved. It's marked as unsaved next to its badge.
  - `:Squeal connection save [name]` opens the wizard float pre-filled, so saving goes through the same test and write.
- In the wizard float, a pasted URI in `url` is enough. Splitting it into host, port and so on is optional.
- A password inside a URI is used for that session only. On save it's stripped, and you're asked for an `op://` reference instead.
- In the chooser, if the clipboard holds a database URI, a "connect to <uri>" row appears at the top. squeal reads the clipboard only when the chooser opens.

## The connection chooser = the explorer's top level

Instead of a separate screen, the explorer gets a level above tables.
- **Connections:** each name with its badge, type and host or path (never the password). The active one is marked. At the bottom is a `+ new connection` row.
- `l` / `<CR>` on a connection connects and shows its tables. `h` on a table list goes back up to the connections. `e` edits the connection and `dd` deletes it (connections.lua only).
- **Startup:** squeal never connects on its own (decided 2026-11-30). It starts focused on the explorer at the connections level with the cursor on `default_connection`, so `<CR>` connects. With no connections at all, the explorer shows only `+ new connection` plus a one-line hint about settings.lua.
- Choosing a connection, switching connections and adding a new one all happen in one place, and the menu just focuses it.

## Window menu
GPUI provides the macOS menu bar (`cx.set_menus`).
- **squeal → Settings… (⌘,)** opens settings.lua in nvim. This covers the "edit settings" todo. `:Squeal settings` already exists.
- **Connection →** one item per connection, with the active one checked, then New Connection… (⇧⌘N), Edit Current Connection…, Reload Settings, and Show Connections (focuses the explorer's connections level).
- The menu rebuilds whenever settings reload.

## Scratch pad per connection
- `$SQUEAL_DIR/scratch/<connection>.sql` (the name is sanitised) is a real file, saved with `:w` like any other. Autosaving is an option, off by default (decided 2026-11-30), since vim users don't expect a buffer to save itself: `scratch = { autosave = true }` in settings.lua writes it on `BufLeave`, `FocusLost` and `VimLeavePre`.
- Connecting from the chooser or the menu opens that connection's scratch pad, unless the current buffer is a file you opened yourself. In that case squeal only switches the connection. `:Squeal scratch` opens the scratch pad for the active connection.
- **Per-buffer connection.** A scratch buffer belongs to its connection (`b:squeal_connection`). ⌘↵ in it runs against that connection even if another one is active, and the statuslines show the connection the result came from (they already do). Regular scripts can opt in with a first-line comment like `-- squeal: pg dev`.
- Temporary URI connections get a scratch pad that isn't saved.

## Live reload when the file changes elsewhere
Saving inside squeal already reloads. To also pick up edits made in another editor, a `notify` crate watcher watches settings.lua, connections.lua and anything settings.lua `require`s if that's cheap to find (otherwise just the first two). It waits about 200 ms for changes to settle, then calls `squeal.settings.load()`. The watcher ignores squeal's own writes to connections.lua because the wizard reloads explicitly.

## Phase 3 status (2026-11-30)
Done: the form (toggle, name, url with its parts shown / path, password with `op://` or empty, badge + swatches + preview, inline problems, Test, Save = test then write), edit for connections.lua entries, `dd` delete with `y`, and `connections.lua` written by squeal (temp file + rename; refused while the file has a load error). A test opens postgres with one direct connection first, so a refused connection reports at once instead of after the pool's 10 s retry.
Not yet: the `1Password…` picker (needs `op item list` and a chooser; for now type the `op://` reference), `:Squeal connect <uri>` temporary connections and `connection save`, the clipboard row in the chooser.

## Phase 4 status (2026-11-30)
Done as planned, with one change: a pad's connection is its first line, `-- squeal: <name>` (written when the pad is created), instead of a `b:squeal_connection` variable. It survives reopening the file, it's visible, and pads and your own scripts use the same rule. `⌘E` opens the active connection's pad (todo.md). File names keep `[A-Za-z0-9._-]` and add a short hash when anything else was replaced, so `pg dev` and `pg_dev` get different pads. Temporary URI connections' unsaved pads wait for `:Squeal connect <uri>`.

## URI connections status (2026-11-30)
Done as planned: `:Squeal connect <uri>` (postgres/postgresql, `sqlite:`/`sqlite://`, bare `*.db`/`*.sqlite`/`*.sqlite3`/`*.db3` or an existing file path) adds a `Source::Temp` connection named `host/db` or after the file (` 2`, ` 3`… on a clash), reused for the same database. It's kept across reloads (renamed if a saved one takes its name, dropped once a saved one points at the same database, ignoring url passwords), marked `unsaved` in the explorer, and `dd` forgets it. Its pad is a `buftype=nofile` buffer. `:Squeal connection save [name]` and `e` open the form as a new connection, pre-filled, with a url password moved to the password row. The clipboard row shows only real URIs (never a bare path) that aren't already a connection, read when the list opens.

## Phase 5 status (2026-11-30)
Done in Lua instead of the `notify` crate: nvim already has libuv's `fs_event`, and the loader is where "what's loaded" is known. `settings.lua` (the plugin) watches both files' directories (and a symlink target's), debounces 200 ms, and reloads only if either file's mtime/size/inode differs from the last load, so squeal's own writes and `:w` inside squeal don't load twice. A buffer of either file open in squeal gets `checktime`. `require`d modules aren't watched.

## Phases
1. **The chooser (✓ 2026-11-30):** connections.lua merging (loader + `source`), the explorer's connections level, starting in the chooser, and the window menu with ⌘,.
   - Done as planned except: `dd` on a connection explains where to remove it (deleting needs squeal to rewrite connections.lua, which comes with the form in phase 3); `+ new connection` opens connections.lua until the form exists; gpui 0.2.2 menus have no checkmarks, so the active connection's title starts with ✓. The clipboard "connect to <uri>" row waits for phase 3's URI parsing.
2. **Multigrid spike (✓), then fields:** squeal renders through multigrid with nothing visibly changed, then fields drawn over grid cells (✓, replacing `line.rs`) and form rows (with phase 3).
3. **The wizard (✓ form, 2026-11-30):** the native form (toggle, URI splitting, 1Password picker, swatches, test connect, inline problems), plus edit and delete. Then `:Squeal connect <uri>` with temporary connections and `connection save`.
4. **Scratch pads (✓ 2026-11-30):** per-connection scratch pads, per-buffer connections and the first-line header.
5. **The watcher.** Then Keychain secrets, and SSH tunnels from the main plan (phase 6), which the wizard template would gain fields for.

Each phase comes with unit tests (merging, parsing URIs, sanitising scratch-pad names) and live tests (chooser keys, form save against sqlite and the throwaway postgres).

## Folders and the launcher (2026-12-01)
- **Folders are nested tables** in `connections` (either file): a table with no `type` whose values are all tables is a folder. Each `Connection` has `folder: Vec<String>`; names stay unique across folders (a second one warns and is dropped). connections.lua is written nested; a folder and a connection with the same name in the same place would be one Lua key, so that save is refused. The form's folder row takes `work/prod`.
- Folders show in the launcher (a folder column, matched on) and as submenus in the Connection menu.
- **The launcher** replaces "start focused on the explorer's connections". It's a modal fuzzy finder painted like the form, over the whole window: name (fully fuzzy, matched letters highlighted), badge, folder and summary (these need a nearly whole word: one piece per 3 letters). ↵ connects and closes into the editor; `:` closes into nvim's cmdline; `<Esc>` closes into the editor. It opens at startup, on ⌘P / Show Connections (a toggle) and `:Squeal connect` with no name. The explorer's connections level is gone (below).

## Decisions

2026-11-30: a native form whose text fields are nvim buffers drawn through multigrid; one scratch pad per connection; squeal never connects at startup, and the chooser opens with `default_connection` preselected; the wizard refuses plain passwords (hand-written ones in settings.lua still work); scratch autosave is an option, off by default.
2026-12-01: folders are nested tables (not a `folder =` field); the launcher opens at startup and on ⌘P / the menu; `<Esc>` in the launcher closes to the editor. Later the same day: the explorer's connections level was removed, since the launcher covers it. The explorer only shows tables; `-` (or `h` on a collapsed table) opens the launcher, and delete moved there as `<C-x>` (`y` confirms).

2026-12-01: the active connection follows the buffer. Entering a buffer with a `-- squeal: <name>` header switches to it (150 ms settle, BufEnter and BufWritePost, `b:squeal_connection`); buffers without one leave it alone, and an explicit connect still wins until the next buffer with a header. Each connection's table list is cached so switching back is instant (refreshed in the background, dropped on a failed listing or when the connection's settings change), and the explorer keeps expanded tables, cursor and filter per connection. Results tabs (when tabs come) keep their own connection, like the grid does now.
