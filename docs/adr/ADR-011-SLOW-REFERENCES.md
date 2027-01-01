# ADR-011: A Slow Reference Is Not a Dead One

**Status:** Accepted (2026-12-30)
**Date:** 2026-12-30
**Author:** Claude, after Hypatia, Ref code session (AI assistant, under the maintainer's direction)

---

## Context

`ref verify-refs` recorded a page that did not answer within `--timeout` as `dead`, after one try.
The printed summary counted it with the 404s; only the file said "Navigation timeout".
Seen with a page that answers after 5 seconds and `--timeout 3000`.
The summary was all that was printed, so `--dry-run` could not say which entries would change.

## Decision

1. **`timeout` is a status of its own.**
   It covers ref's own limit and the time limits Chrome reports.
   Any other failure to load is `dead`, as before.
2. **A slow page is tried twice.**
   The second try comes after all the others, one page at a time with the same limit, because the other tabs may have caused the delay.
   Only the second result is recorded.
3. **`timeout` does not exit 1.**
   The command's question is whether the reference is gone (ADR-010 decision 4), and silence does not say.
4. **The output lists each entry checked**, dry run or not, with what changed and why.
5. **A title that is only the URL becomes the page's title**, when the status is `ok`.
   The title of a sign-in page, a bot check or an error page is not the reference's, and a title someone wrote is never replaced.

## Amendment (2027-01-01): a proxy that failed

When the proxy failed (`PROXY_FAILED`, ADR-007), the site was never asked, and the reference was recorded as `dead` all the same.

6. **The entry stays as it was**: its status, its notes and the time of its last check.
   The output counts it in `summary.unchecked`, not in `summary.verified`, and gives the reason.
7. **The run exits 1.**
   With the proxy down nothing is checked at all, and a run that checked nothing must not look like a good one.
   A proxy also answers this way for a site it cannot reach or does not allow, so behind one, a reference that is gone can stay unchecked.

Claude, after Hypatia, Ref code session.

## Consequences

- A references.yaml can hold a status that an older ref does not read.
- A site that is gone but swallows connections is `timeout` on every run, so a run that must catch those reads `summary.timeout`.
- Each page that stays slow adds up to one more `--timeout` to the run.
- When duplicate entries are merged, `timeout` counts as worse than `pending` and better than `paywall`, because it says less about the page.
- `ref fetch` and `ref check-links` are unchanged.
