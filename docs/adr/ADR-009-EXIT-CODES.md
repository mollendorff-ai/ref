# ADR-009: The Exit Code Agrees With the Status

**Status:** Accepted (2026-12-24)
**Date:** 2026-12-24
**Author:** Claude Opus 5.6, after Hypatia, Ref code session (AI assistant, under the maintainer's direction)

---

## Context

A script or an agent decides what to do next from the exit code, often without reading the JSON.
On 1.14.0 the two could disagree:

- `ref fetch https://github.com/login` printed status `login` and `Done: 0/1 OK`, and exited 0; a paywall and a redirect to another host did the same.
  Only `dead` gave 1, while the README said 1 "when any URL or file failed".
- A page in which nothing readable was found was status `ok` with `chars` 0, and exited 0.
- `--selector h1` on a page with an `h1` gave no content: a heading with nothing under it was dropped, and the alert suggested trying `--selector`.

This is the roadmap's `EXIT_CODES` item; the choices below are the author's.

## Decision

### 1. `ref fetch` and `ref pdf` exit 0 only when every page is `ok`

Any other status exits 1: `dead`, `login`, `paywall`, `redirect` and `empty`.
The exit code, the `Done: n/m OK` line and the MCP flag below use one count, so they cannot disagree.
A status added later is a failure unless this decision is changed.
Every page is still printed, with its status and alerts; 2 and 130 keep their meaning.

A redirect to another host counts, because ref returns no content for it, and `ref check-links` already counts it as failed.

### 2. A page with nothing readable has a status of its own, `empty`

`empty` means the page answered and ref found no text and no code block in it.
Calling it `ok` misleads, and calling it `dead` says something about the site that is not known: the page may render later, or show only pictures.
A page with code blocks and no other text is `ok`, although `chars` is 0, because `chars` counts the sections only.
A PDF with no extractable text, a scan for example, is `empty` too; it was `dead`.

### 3. An element asked for by selector is content, a heading included

When the element a selector matched holds headings and nothing else, the headings are returned as sections with empty content.
Short text, and page chrome when the element holds nothing else, are content too (added 2027-01-01).
When it holds nothing readable, the page is `empty` and the alert names the selector.
Without a selector, a heading alone is still not content.

### 4. Over MCP, `isError` is set when nothing the call asked for could be read

It applies to `ref_fetch`, `ref_pdf` and `ref_refresh_data`; the JSON is the same as before, with the reason in it.
For one URL this is the exit code's rule.
For several, one failed page does not make the call an error, because a client may treat an error's content as a failure as a whole and lose the pages that were read; each page has its own status.
`ref_check_links` and `ref_verify_refs` do not set it: finding a dead link is their result, not their failure.

## What does not change

- `ref check-links` exits 1 when any link failed, redirects included.
- `ref verify-refs` exits 1 only when a reference is `dead`.
  Its question is whether the reference still exists, and a paper behind a paywall does.
- `ref refresh-data` exits 1 when a page could not be loaded.
  It does not look for walls, nor say when it found no numbers; that is `REFRESH_DATA` on the roadmap.

## Consequences

- A script that relied on exit 0 for a login page, a paywall, a redirect or an empty page now sees 1.
  That is the purpose of the change, and it is in the changelog.
- A program that lists the values of `status` has a new one, `empty`.
- A bot check that answers with a page of text is still `ok`, because ref does not recognise it.
  Seen on 2026-12-24 with Google's "unusual traffic" page (HTTP 200) and DuckDuckGo's puzzle (HTTP 202).
  Recognising them is `BOT_CHECK` on the roadmap; the rule in decision 1 already covers whatever status they get.
