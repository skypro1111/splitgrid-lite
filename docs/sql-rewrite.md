# Query pane: a second SQL pane

Asked for on 2026-12-15: rebuild the SQL pane in rscode's (VS Code's) style. As with the Code pane
(`docs/ide-rewrite.md`), **the SQL pane (`src/sql_pane/`) stays as it is**. The new pane is built next to it in
`src/query/` and offered as "Query" in the pane picker (`SPLITGRID_DEBUG_QUERY_PANE=0` hides it).

It is saved as a `sql` container with `extra.sqlEngine = "code"`, so the Electron app opens it as its SQL pane.
It shares the SQL pane's saved connections, sessions, run queue, Postgres plans and `sqlState` format
(`crate::sql_pane::{store, session, run, plan, state}`). It started as a copy of the SQL pane's interface.

The user chose all four parts:

1. **The query console on the Code pane's editor** (`src/code/editor`), with completion of tables and columns
   (`sql-lang`). ⌘↩ runs the statement, ⇧⌘↩ the script.
2. **The schema tree** behaves like the Code pane's explorer: keys, multi-selection and find.
3. **VS Code's look:** tabs, side bar, a bottom panel with Results / Output / Explain, and a status bar.
4. **A new result grid:** virtualized and painted as one element like the editor, with cell and range selection,
   copy (TSV, CSV, JSON, SQL INSERT), sort, and staged row edits.

Not yet: agents (`sg-sql`, `agent::sql_cmd`) drive SQL panes only, not Query panes.
