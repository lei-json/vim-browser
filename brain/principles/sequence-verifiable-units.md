# Sequence Work into Verifiable Units

Order work as small units that each end in a state you can check, and do not advance until the current one is green.

**Why:** A sweep or migration that is only checked at the end hides which unit broke. Delivery order is itself evidence: the failing test before the fix, the subtraction before the reshape, the baseline before the treatment.

**Pattern:**
- In a sweep, migration, or run of similar edits, each unit is a bracket: known-good state, one change, run the check, proceed
- Run the per-unit check even when a tool does the edits
- Each commit lands on its own
