# Query variables

Mockup: https://claude.ai/artifact/Pjuq6yYcwnagkoBRKXHVGW (save popup, run form, syntax card).

## Syntax

`{name}`, `{name:type}`, `{name:type=default}` anywhere outside strings,
comments, quoted identifiers and dollar quotes (the lexer `sql::split` uses).
Types: text, int, number, date, timestamp, bool, uuid. Same name twice is one
value; the same name with two different types is an error. `{1,2}` and
anything else that isn't `{` letter… `}` is left alone.

## Values go in as checked literals, not bind parameters

The mockup said parameters. Splicing is what we do instead, because:

- remote sqlite runs `sqlite3` over ssh: there's nothing to bind to;
- postgres infers a parameter's type from context, so a `date` sent as text
  fails `created_at > $1` (we'd need chrono types per kind) and `limit $1`
  wants an integer;
- the query log then shows the SQL that ran, and grid editability
  (`sql::simple_select`) sees a plain statement.

Each kind is checked before it's spliced: int / number / bool must parse and
go in bare (`true`/`false`); date, timestamp and uuid must match their shape
and go in quoted; text is quoted with `'` doubled (postgres has
`standard_conforming_strings` on by default, sqlite has no backslash escapes).
Not for table or column names.

## Part A: the run form (done)

- `src/vars.rs`: find / check / fill, unit tested.
- Any run (`⌘↵`, a range, `⇧⌘↵`, ▶ in the saved pane) whose statements
  have variables opens the form instead of running: one row per variable,
  nvim fields like the connection form, the SQL with values filled in under
  them, `⌘↵` runs (production still asks after filling), `<Esc>` cancels.
- Last values remembered per connection and query (saved file, or the
  buffer's path), in `vars.json` in the state dir; defaults otherwise.
- `ws.vars_form` beside `ws.form`; the many "is a modal up" checks become
  `ws.modal()`.

## Part B: ⌘⇧S save popup (done)

- The statement under the cursor (or selection), its literals as chips;
  `<Tab>` / click picks one, `<Space>` makes it a variable (name guessed from
  the column it's compared with, type from the literal), name and type
  editable, "default" keeps the literal as `=default`.
- Name field; saves to `scripts/<folder>/<name>.sql` (replaces
  `:Squeal savequery`'s name prompt when run with no name).

## Later

`{status:enum(a|b)}` dropdowns, `in {ids:int[]}` lists.
