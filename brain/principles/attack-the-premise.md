# Attack the Premise

When two or more fixes that share one premise have failed the same gate, suspect the premise, not the fixes.

**Why:** Another fix that assumes the same premise fails the same way. The shared assumption is the defect.

**Pattern:**
- Write the premise down: the one sentence every failed fix assumed
- Test it before the next fix. Find an observation that would come out differently if the premise were false, and make it
- Look at how the failures are distributed, not only at how large they are
- If the evidence contradicts the premise, change what puts the losing case there instead of adding a mechanism that cleans up after it
