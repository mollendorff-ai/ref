# Working on Ref in a session

How an agent's session works on Ref: where it starts, how a pull request lands, and what it leaves the next session.
The rules are in [AGENTS.md](../AGENTS.md), with the crew name a session signs with.
A lesson that holds for every session goes here, in the pull request of the session that learned it, and not in a handoff.

## Starting

1. Read `AGENTS.md`, this page, `.asimov/project.yaml` and `.asimov/roadmap.yaml`.
2. If the owner gave you a handoff, read it: it carries only what is not on `main`.
3. Start your branch from the newest `main`: `git fetch origin main && git checkout -B <your branch> origin/main`, then push it the first time with `git push -u origin <your branch>`.
4. Read `git log origin/main --oneline -15` and the open pull requests before you start, so you do not redo work in flight.

## Pull requests

- Open a pull request when the work is ready, as ready for review, not a draft.
- **The merge queue lands a pull request.**
  `main` takes a change only through the queue, with merge method Merge, and its one required check is `CI passed`.
  Queue a crew pull request once its required checks are green (merges are fully automated from 2026-12-24; see AGENTS.md), through the auto-merge route (`PUT .../pulls/{n}/ccr/auto_merge` with `merge_method=merge`, on a tool that has it); never call the direct merge.
  The answer is `{"enabled":true,...}`, though the pull request's `auto_merge` field still reads null: read its timeline (`added_to_merge_queue`, `removed_from_merge_queue`) or `merged` to see where it is.
- A pull request whose last CI run was before a change to the workflow may lack `CI passed`: merge `main` in, push, and wait for it.
- For stacked pull requests, land them in order: once one merges, merge the new `main` into the next, push, wait for `CI passed`, then queue it.
- Bring `main` in with a merge (`git fetch origin main && git merge origin/main`), never a rebase, and never force-push.
- Before pushing to a pull request's branch, check that it is still open: once it has merged, the work goes on a new branch from `main`.
- A completed check suite is not a green one: read each check run's conclusion.

## Lessons

- Use the Rust version that CI uses (`cargo +1.100.1` on 2027-01-01): another version's clippy finds other things.
- The coverage gate counts closing braces too: an `if let` that never fails leaves a line uncovered.
- Clippy's pedantic group refuses a function of more than 100 lines, in test code too, so run clippy after the last edit, not before it.
- The test suite takes about a minute, because one test waits 31.5 seconds for a slow page on purpose.
- chromiumoxide gives every command 30 seconds, and its settings do not change that.
- pdf-extract runs the pictures of a PDF as drawing instructions, hence `src/pdf/mend.rs`.
- Before claiming that nothing got worse, run the old and the new build on the same real files or saved pages.
  It has found faults that the tests missed.
- Take a bot check's wording and markup from a captured page, and check which parts of it are shown: ScienceDirect hides the part that names Cloudflare.
- Some sites answer 429 after a few requests (Wikipedia does): save a page once and serve it locally.
- A test that fails once in CI has a cause.
  The fetch test that failed on 2026-11-22 and 2027-01-02 showed a real fault with a window of a few milliseconds; trying many timings against a slow answer found it, and the fast local server had hidden it.
- No event arrives for the release workflow: watch it with a background loop.

## Handing off

- **A session clears at about 200,000 tokens of context, and never later than 300,000.**
  Every step reads the whole context again, so a step costs more as the context grows, and sharply past 300,000.
- At that point the session finishes the item it is on, writes its handoff as its last message, and stops, so the owner can clear it and give the handoff to a fresh session.
- The handoff carries only what is not on `main`: the branch, the open pull requests and their CI, work half done, and what was found but not yet written down.
  What is next is the roadmap; how to work is this page.
- Handoffs are saved outside the repository, where the owner keeps them; never commit one.
