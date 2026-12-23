# Query pane: the SQL pane rebuilt

Asked for on 2026-12-15: rebuild the SQL pane in rscode's (VS Code's) style. It was built in `src/query/` next to
the old SQL pane and offered as "Query" in the pane picker. On 2026-12-21 the user asked to keep only the new
pane: the old `src/sql_pane/` is gone, every `sql` container opens in the Query pane, the picker has one "SQL"
entry, and agents (`sg-sql`, `agent::sql_cmd`) drive it.

Containers stay `sql` with the same `sqlState`, so the Electron app keeps opening them as its SQL pane. Those
made as "Query" carry `extra.sqlEngine = "code"`, which Lite no longer reads. The saved connections, sessions,
run queue, Postgres plans and state format moved with the pane (`crate::query::{store, session, run, plan,
state}`).

The user chose all four parts:

1. **The query console on the Code pane's editor** (`src/code/editor`), with completion of tables and columns
   (`sql-lang`). ⌘↩ runs the statement, ⇧⌘↩ the script.
2. **The schema tree** behaves like the Code pane's explorer: keys, multi-selection and find.
3. **VS Code's look:** tabs, side bar, a bottom panel with Results / Output / Explain, and a status bar.
4. **A new result grid:** virtualized and painted as one element like the editor, with cell and range selection,
   copy (TSV, CSV, JSON, SQL INSERT), sort, and staged row edits.
