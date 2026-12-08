# inital list
- [x] mouse move window size
- [x] mouse drag selection
- [x] edit settings
- [x] live reload settings (saving in squeal or another editor reloads config.lua and connections.lua)
- [x] shortcut for running :Squeal commands (⌘K: `:Squeal ` cmdline, ⇧⌘K: picker; ⌘h/j/k/l focus removed, <C-w> moves)
- [x] table schemas
- [x] mouse side scroll for results table
- [x] cmd + enter to :Squeal run (statement under cursor)
- [x] window menu for getting to connection settings
- [x] figure out how to edit connections table from a wizard while having a settigns.lua with connections table
- [x] connection from uri (:Squeal connect <uri>, unsaved until :Squeal connection save; clipboard row in the chooser)
- [x] connection over ssh (system ssh: postgres tunnel, sqlite3 on the remote host; form row)
- [x] one password function (squeal.op('name'))
    - [x] a "save to 1Password" option in the form (typed password → new Database item)
    - [x] 1password… picker in the form, instead of typing op:// references
    - [x] optional account: squeal.op(ref, 'work.1password.com') → op read --account
- [x] keychain secrets (squeal.keychain('service'))
    - [x] a "save to Keychain" option in the form (saving a typed password asks Keychain or 1Password)
- [x] scratch pad per connection
- [x] start app in connection chooser (with + for new) when not connected
- [x] connection form (new / edit / delete, test before save, saves to connections.lua)
- [x] jk -> escape in other windows
- [x] normal mode edit a cell in results table (after using 
- [x] support config.lua.colorscheme
- [x] follow macOS light/dark (background = 'system', colorscheme = { dark, light })
- [x] cmd + e for opening connection scratch pad

# Ops
- [x] scripts on one connection, so a begin … commit block run with ⇧⌘↵ is a single transaction (left-open transactions roll back; a lone begin can't stay open)
- [ ] editing postgres join results
- [x] postgres arrays, interval and inet shown properly (also cidr, macaddr; editable via cast)
- [x] when connection is marked as "production" have lots of checks before changes are made. (`production = true` / form toggle)
    - [x] maybe refuse runs that update until confirm dialog is passed (grid saves always confirm too)
- [x] dadbod-completion style auto-completion in squeal plugin for nvim (omnifunc + blink source, from the connection's schema)
- [x] allow other fields to be pulled from 1pass (username, host, port, etc)
- [x] scratch pads should live in ~/.local/state or somewhere (probably not ~/.cache because they are long lived session scripts) that isn't XDG_CONFIG
    - [x] maybe add config entry for where it is with a default (`scratch = { dir = … }`)
- [x] prefix folder name for connections so acme { local, prod } becomes acme:local, acme:prod in the connection picker and makes it so you can name "prod" connections "prod" without conflicting each other
- [ ] connection form, copy to clipboard and open settings

# UI
- [x] put status in title bar or in a new bottom most bar (gpui status bar: connection state, edits, query time; title starts with the connection)
- [x] tabs (one per script or table): listed buffers in a bar over the editor, badges, prod in red, a results grid per tab, table tabs from the explorer
- [x] a row inspector panel
- [x] organize connections into folders (nested tables; launcher folder column, menu submenus, form folder row)
- [x] checkbox to toggle between uri and connection by parts (username, database, host, port, etc)

- [x] instead of starting on neovim with connection as a sidebar. fuzzy search connections with conn info aside from the name in the results. hitting `:` would start how we currently start (the user is likely trying to edit a file or the settings)
- [x] maybe allow panels to be their own windows (`:Squeal <pane> window`, "Pop out" on right-click, View menu)
    - [x] row inspector
    - [x] results grid (inline cell field draws in its window; `:` brings the main window forward for the cmdline)
    - [x] explorer
    - [x] remember pane windows (open + position) across launches (session.json: also the main window, tabs, explorer, active connection)
    - [x] cmdline in the grid's window for `:w` instead of bringing the main window forward (and `:` keeps focus on the pane)
- [x] "Hide" on every pane's right-click menu; View menu to show/hide panes
- [x] allow temp hiding of panels that aren't useful all the time like schema panel (⌘B explorer, ⌘J results)
- [x] middleclick close tab
- [x] remember previous session conenctions scratch pads etc
- [x] <c-w><space> to fuzzy find pane/window you want to nav to
- [x] :bd to close pane/window you are on (if not main window)
- [ ] title bar should reflect zoomed state so its obvious you are zoomed

# bugs
- [x] when the results table is saved, it scrolls to the bottom right instead of staying where it is
- [x] when in a result cell hitting "i" puts you at the start of the line

# etc, smaller rough edges (from the README)
- [x] no right-click menu (grid, explorer, editor)
- [x] pane sizes aren't remembered between launches
- [x] font ligatures are turned off (`font = { ligatures = true }`)
- [x] long cmdlines are clipped rather than scrolled
