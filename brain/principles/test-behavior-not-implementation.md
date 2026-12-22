# Test Behavior, Not Implementation

A test claims what users of the code can observe through its interface: return values, errors, state they can read back, and effects on outside systems.

**Why:** A test pinned to private helpers or call order fails when the internals change and stays green when the behavior breaks.

**Pattern:**
- Judge each test against two imagined edits. Break the behavior: if the test still passes, it proves nothing. Change the internals and keep every observable result: if the test fails, it is pinned to the implementation
- Keep a test that catches the first edit and survives the second. Rewrite or delete the rest
- Drive the code through its public interface. Derive the expected value from the requirement
- What an external service receives is behavior. A call to an internal helper is not
- Pair "this never happens" with a case where it does. Assert the error type callers branch on, not the message
