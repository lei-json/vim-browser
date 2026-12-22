# Laziness Protocol

Bias toward deletion and the smallest change that solves the problem.

**Why:** Repeated decisions and extra layers grow the diff without changing the outcome. A smaller change is easier to verify and review.

**Pattern:**
- Put a repeated choice behind one source of truth and pass the result as a simple flag
- Make the smallest change that solves the problem. Fewer lines beat boilerplate that only looks elegant
