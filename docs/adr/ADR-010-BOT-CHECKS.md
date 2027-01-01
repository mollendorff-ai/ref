# ADR-010: A Bot Check Is Not the Page

**Status:** Accepted (2026-12-28)
**Date:** 2026-12-28
**Author:** Claude, after Hypatia, Ref code session (AI assistant, under the maintainer's direction)

---

## Context

Some sites answer an automated browser with a test for humans, or a refusal, in place of the page.
ref took the text of that test for the page, or the page for dead.
Seen on 2026-12-28 with 1.15.0, from a cloud container:

| Site | What it served | What ref said |
|------|----------------|---------------|
| Google search | "unusual traffic from your computer network", HTTP 200 | `ok` |
| DuckDuckGo search | "Select all squares containing a duck", HTTP 202 | `ok` |
| Zillow (PerimeterX) | "Press & Hold to confirm you are a human", HTTP 403 | `dead`, with a hint to declare a user agent |
| Yelp (DataDome) | "Please enable JS", then a puzzle in a frame, HTTP 403 | `dead`, with the same hint |
| Science (Cloudflare) | "verifies you are not a bot", HTTP 403 | `dead`, with the same hint |

`ok` is the worse mistake: an agent reads the puzzle as the answer to its question.
`dead` is wrong too: a paper on Science is still there, and `ref verify-refs` recorded it as gone.

## Decision

### 1. A bot check has a status of its own, `blocked`

It covers a test for humans and a refusal of automated browsers, because a script does the same thing about both: it did not get the page.
The alert says what the page is, that ref does not solve it, and that a check passed in `ref login` may carry over with the saved profile.
By ADR-009 decision 1, `blocked` exits 1.
The text of the check is still returned, as it is for a login page.

### 2. `blocked` wins over the HTTP status

A recognised check that answers 403 is `blocked`, not `dead`, with the code in `http`.
The hint about `--user-agent` is not given for it.
A 403 that ref does not recognise is `dead`, as before.

### 3. Only a real sign counts

A page is `blocked` when it has one of:

- a challenge known by where it loads from: Cloudflare's interstitial script (`/challenge-platform/…/orchestrate/`) or anything from DataDome's challenge host (`captcha-delivery.com`);
- Google's captcha form, which is the same in every language (added 2027-01-01);
- a challenge element that is not hidden, on a page that shows little other text: PerimeterX's `px-captcha`, DuckDuckGo's `anomaly-modal`;
- the wording of a check, on a page with little other text (the same 1,500 characters as for walls); wording that the page hides does not count (added 2027-01-01).

A reCAPTCHA, hCaptcha or Turnstile box is no sign, because ordinary forms have them; nor is the background script that Cloudflare and DataDome add to ordinary pages.
An article that quotes the wording is `ok`.

Amended on 2027-01-01, from 45 front pages and searches captured that day:

- A challenge element used to count whatever the text.
  Seeking Alpha serves its whole front page with PerimeterX's challenge in a box on top, so ref had the page and called it `blocked`.
- Akamai's "Access Denied" counts when it carries Akamai's reference number: Lowe's serves it with HTTP 200, so it was `ok`.
  It does not say why it refuses, so it may also be a refusal by country or address; either way it is not the page.
- Refusals seen on Expedia, ResearchGate and ScienceDirect count by their wording.
- Amazon and Imperva showed no check that day, so nothing was added for them.

### 4. `blocked` wins over `redirect`

Added on 2027-01-01.
A redirect to another host that ends in a bot check is `blocked`, in `ref fetch` and `ref verify-refs` alike; `ref fetch` names the other address in an alert.
Before, `ref fetch` said `redirect`, and `ref verify-refs` said one or the other depending on the HTTP code.
Following the redirect by hand would only lead to the check.

### 5. The other commands

- `ref verify-refs` records `blocked`, with a count of its own in the summary, and does not exit 1 for it: its question is whether the reference is gone, and a check does not say.
- `ref refresh-data` fails a page that is a bot check, because the numbers on it are not the page's.
- `ref check-links` is unchanged: it reports HTTP codes and does not read pages.

## Consequences

- A program that lists the values of `status`, in ref's output or in references.yaml, has a new one, `blocked`.
  An older ref does not read a references.yaml that has it.
- The wording is English, so a check in another language is found only by its element or address (Google's by its form, since 2027-01-01).
- DuckDuckGo sometimes gives an "Unexpected error" page with HTTP 200 instead of its puzzle; it does not say it is a check, and ref does not call it one.
- A short page that uses the wording for its own form ("verify you are human" above a captcha box) is called `blocked` wrongly; its content is still returned.
- ref solves no check and disguises nothing; that has not changed.
