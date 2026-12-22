# Explain the Number

Before you measure, and before you trust, report, or act on a number, find what limits it and rule out that it measured something else.

**Why:** A speedup, regression, throughput, latency, or eval result can be noise, skipped work, or a path that never ran. Acting on it without a limiter spends the next change on the wrong thing.

**Pattern:**
- Write the decision before you run. Name the result that would change it, and the noise floor. Stop when the run-to-run spread is larger than the effect
- Ask "why not double?" Name the resource or code path that bounds the result, from a profile or counters taken during a run
- List what else the number could be measuring and rule out each one with evidence
- Keep the run count, the spread, and the limiter with the number
- For a performance number, run the benchmark-checklist skill
