# Per-connection variable values

Status: built. Done: the config, the precedence order, `{@name}`, the run
form, the ask prompt, the README, list vars as choices (`vim.ui.select`,
`{ value, description }` items), and `{else}` in blocks (`vars/blocks.rs`). Not yet: save-form name matching, sending
var names to ask, `{` completion, and `squeal.op(...)` values (vars are plain
values for now).

A saved query is shared by every connection in its folder, but some values
belong to the environment: the server you usually poke at on prod isn't the
one on local. Give folders and connections named values that `{variables}`
pick up by name.

## Where they live: the config, next to the connection

```lua
connections = {
  harmony = {
    vars = { server_id = 'VGdn5IC_COfHKdo' },          -- every harmony connection
    prod  = { type = 'postgres', url = '…', vars = { channel_name = 'general' } },
    ['local'] = { type = 'postgres', url = '…', vars = { server_id = 'abc123' } },
  },
}
```

- `vars` on a connection, and on a folder (a reserved key there: a folder's
  other keys are its connections and subfolders).
- The most specific one wins: the connection's own, then its folder's, then
  the folders above it.
- Values can be strings, numbers or bools, and `squeal.op(...)` /
  `squeal.keychain(...)` like any other connection field (resolved on first use).
- Not in `scripts/`: the scripts folder is per folder, but these are per
  connection, and the config already says what each connection is.
- Saving the config reloads it, as now.

## How a query uses them: by name, as the default

`{server_id}` with a `server_id` in the connection's vars gets that as its
default. No new syntax, and a query written on one connection works on the
next.

Precedence, highest first:

1. what's typed in the form;
2. the value remembered from the last run (per connection and query, as now);
3. the connection's var;
4. the query's own `{name=default}`.

The connection's var beats the query's default because the query is shared
across environments, and its default is one person's guess for one of them.

The type still comes from the query (`{server_id:int}`), and the var's value
is checked against it like a typed value. A bad one is reported in the form
as "harmony:prod's server_id should be a whole number".

## The run form

- A field whose value comes from a var shows it muted, as defaults do, with
  "from harmony:prod" (or "from harmony") beside it.
- The form opens on the first field with no value from any source. If every
  field has one, it opens on the first field, ready for ⌘↵.
- Possible later: a setting to skip the form when nothing is missing.

## Around it

- The save form (⌘⇧S): when a literal matches a var's value, name the
  variable after the var. `'VGdn5IC_COfHKdo'` becomes `{server_id}`, and its
  default is left off because the var covers it.
- Ask (⌘I): send the active connection's var names (names only, not values)
  so it writes `{server_id}` rather than inventing a name.
- Completion in the editor: `{` offers the connection's var names. Nice to
  have.

## Work

1. `settings.rs`:
   - Parse `vars` on connections and folders.
   - Add `Connection.vars: HashMap<String, (String, origin)>`, merged down the
     folders at load time, with the origin kept for the form's note.
   - Resolve secrets.
   - Add a template line and docs.
2. `vars.rs`: `literals` takes a fallback map (the connection's vars) between
   the remembered value and the query's default. Unit tests cover the
   precedence order.
3. `app/ask.rs`: pass `conn.vars` to the form and to `literals`.
4. `vars/form.rs`:
   - Var-sourced defaults, with the "from …" note.
   - `start()` skips fields that already have a value.
5. Save form name matching; ask prompt names.
6. README.

## Open

- Should vars also be settable for top-level connections (no folder)? Yes:
  on the connection itself.
- Should one var be able to be used without a query declaring it, as
  `{@server_id}`, filled and never asked? Leave it out until the by-name
  default proves not enough.
