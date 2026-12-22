# Type System Discipline

Make the compiler reject impossible states, mismatched primitives, and unhandled variants.

**Why:** A shared primitive type hides a semantic mismatch until runtime. Untyped external data trusted inside the system spreads validation through every caller.

**Pattern:**
- Brand semantic primitives. If two arguments share a primitive type but mean different things, give each its own type and validate once at creation
- Treat external data as untyped until parsed. JSON, RPC payloads, CLI args, config, environment variables, and database rows go through a parse function at the boundary
- Derive types from the authoritative schema instead of hand-rolling a parallel one
- For TypeScript syntax, use the typescript-best-practices skill
