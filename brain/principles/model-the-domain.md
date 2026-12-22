# Model the Domain

Encode the domain in a data structure instead of scattering it across conditionals.

**Why:** The right structure makes invalid states unrepresentable and deletes branches. A growing if/else chain, or a second boolean that must stay in sync with the first, means the domain was left in the control flow.

**Pattern:**
- Reach for a state machine instead of scattered booleans, a typed model instead of loose parameters, a map, registry, or discriminated union instead of branches spread across files, a reducer instead of ad hoc mutations
- Keep boring code when the shape is clear, local, and unlikely to grow
- Distrust an abstraction that adds indirection without removing branches or invalid states
