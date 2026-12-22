# Build the Lever

When the work is not trivial, build the tool that does it or proves it. The tool is the artifact a reviewer can rerun.

**Why:** Hand work does not survive the session and cannot be checked by someone else. The bar is triviality, not repetition.

**Pattern:**
- Do the first unit by hand, then build the tool and prove it by rerunning it on that unit. Make it safe to rerun
- A deterministic tool beats fan-out. When you do fan out, write the recipe, the verification contract, and the fences as one skill the delegates read and cannot edit
- Applying this produces a file: a script, codemod, generator, or delegate skill. Commit it when the work outlives the session
- Build the smallest script that does or proves the job
