# Minimize Reader Load

Reader load is the work a reader must do to understand code. Guard two axes: layers between the question and the answer, and hidden or mutable state held in the reader's head.

**Why:** Wrappers and scattered mutable state make "where does X come from?" and "what can change X?" expensive to answer.

**Pattern:**
- Collapse layers that only forward: one-caller wrappers, adapters with no second implementation, pass-through methods
- Shrink state scope: returns over mutations, locals over fields, fields over module state, module state over globals. Derive instead of sync
- Name an invariant once at the boundary, not in every consumer
- The test: a new reader can answer both questions in under 30 seconds
