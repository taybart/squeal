# Query apps

Retool-ish tools inside squeal, for me: a saved query becomes a small app
with its inputs always on screen and its results under them. Later, several
queries in one app (buttons, forms, master/detail) and results shown as
more than a table.

## Concept

An app is a **tab**. Tabs are nvim buffers already, and each tab already
owns its results grid, so an app gets the tab bar, the connection badge,
the production tint, session restore and its own results for free.

When the current tab is an app, the editor rect isn't nvim's window: it's
painted natively, the same cell grid and colorscheme as the other panes.

```
 ┌ customers.sql ─ orders by customer ─ [pg prod] PROD ┐
 │                                                      │
 │  customer_id   [ 4812            ]  int              │
 │  since         [ 2026-11-01      ]  date             │
 │  status        [ paid          ▾ ]  from conn vars   │
 │                                                      │
 │  ▶ Run  ⌘↵        e edit sql      last run 0.21s    │
 ├──────────────────────────────────────────────────────┤
 │  results grid (the tab's, as now)                    │
```

- The fields are the vars form's rows (nvim fields, `vim.ui.select` for
  choices), lifted out of the modal so they can sit in a tab. The modal
  keeps using them.
- `⌘↵` / ▶ runs with what's in the fields. Values are remembered in
  `vars.json` like the run form's.
- `e` opens the `.sql` in a normal tab; writing it reloads the app.
- Production confirms still apply after filling.

## File format: SQL first

Apps are `.sql` files under `scripts/`, so they're saved queries with a
header and the variable syntax doesn't change. A Lua layout file is the
fallback if layouts outgrow comments, but SQL annotations should cover a
long way.

```sql
-- squeal: pg prod
-- app: orders by customer
select * from orders
where customer_id = {customer_id:int}
  and created_at >= {since:date=2026-01-01}
  [[ and status = {status} ]]
```

`-- app:` marks it (and names the tab). Without it, a saved query still
opens as an app with `o` in the saved pane, titled by its file name.

## Phases

### 1. Saved query → app tab

- `o` in the saved pane / `:Squeal app [name]` opens an app tab: a listed
  nvim buffer `squeal-app://<path>`, filetype `squealapp`, which tabs.lua
  reports with `app = true`.
- `vars::form`: split the rows/fields/preview from the modal shell
  (`FieldsForm` + `VarsForm` around it). The app pane owns a `FieldsForm`.
- `workspace`: `Focus::App`. Its keys and mouse handling go to the app
  pane, painted in `layout.editor` when the current tab is an app.
- Runs go through the existing statement path (fill → production check →
  worker), results into the tab's grid.
- Session restore saves app tabs as their path.

### 2. Result views

`-- view:` on the statement picks how its result is drawn in the results
rect. `v` cycles back to the table.

- `value`: one big number/string (first column, first row), for counts.
- `card`: the first row as label/value (the inspector's painter).
- `bar x=<col> y=<col>` / `line x=… y=…`: cell-grid bars and braille
  lines, painted with the colorscheme. No chart crate.

### 3. Composed apps

Several statements in one file, named, sharing variables:

```sql
-- app: refunds
-- @query orders
select id, total, status from orders where customer_id = {customer_id:int};

-- @query items  (master/detail: {orders.id} is the row selected there)
select * from order_items where order_id = {orders.id};

-- @button "Refund" confirm
update orders set status = 'refunded' where id = {orders.id};
-- after: orders
```

- Each `@query` gets a section with its own result (tab results become a
  list per app).
- `{q.col}`: the selected row in query `q`'s result. Changing the selection
  re-runs the queries that use it.
- `@button`: a write statement with a button. `confirm` always asks;
  production asks anyway. `after:` names the queries to re-run.

## Open questions

- Does the app pane replace the editor rect, or split it (fields on top,
  nvim with the SQL under them)? Starting with replace. `e` covers editing.
- Phase 3 layout: stacked sections, or a row of results side by side?
