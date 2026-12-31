---
name: Yinz Pre-Push Checks Protocol
description: Applies when about to push commits or open a pull request in the Yinz repo.
trigger: relevance
---

- **Run `script/pre-push-checks` yourself and get exit 0 before every push.** Why: a hook runs only in a clone where hooks were installed, and may not fire when a tool does the push, so only your own run is certain. A failed check is fixed and the script rerun; the push waits.
- **Merge current `origin/main` into your branch before the run.** A failed fetch inside the script doesn't replace that. Why: a run against a stale main can pass what CI rejects.
- **Leave a check the script reports as skipped to CI; don't run it another way.** Why: CI runs those checks.
