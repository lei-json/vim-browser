# Separate Before Serializing Shared State

When concurrent actors might write the same file, branch, key, or object, first ask whether they need one shared object or are publishing independent facts.

**Why:** A lock around a shared write target hides a design that did not need to share. Instructions are not concurrency control. Two workers writing their own field into one `state.json` is still shared mutation.

**Pattern:**
- Default to giving each actor its own file, key, branch, or state directory, and merge only where the state is read
- Serialize access structurally only when one shared write target is a real invariant: a lockfile, a single writer, sequential phases, or compare-and-swap
- Treat "we need a lock" as a prompt to check the sharing first
