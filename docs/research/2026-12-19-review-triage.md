# Triage of the 1.13.0 hands-on review

A hands-on review of Ref 1.13.0 (2026-12-18, Linux sandbox, release tarball, public pages only, about 25 calls) reported nine defects.
Each was reproduced here on 1.13.0 (release build of main at 1f1ab34, Linux, Chrome at /usr/bin/google-chrome) on 2026-12-19 before it was filed.
The review said its own sandbox contaminated the timings and the verify-refs timeouts; those parts were discounted and checked again.
The filed items are in `.asimov/roadmap.yaml`, in this order of priority.

| # | Reported | Reproduced | Outcome |
| --- | --- | --- | --- |
| 1 | No way to point ref at a Chrome outside the fixed paths | Yes, from the code: fixed paths only, no option, no variable, no PATH search; also the not-found message lists 4 of the 7 Linux paths | Filed: CHROME_PATH |
| 3 | Status and exit code disagree | Yes: status login, "Done: 0/1 OK", exit 0; an ok page with chars 0 exits 0; found more: the empty-content alert says "try --selector" when a selector matched a heading alone | Filed: EXIT_CODES, ADR-009 first |
| 2 | Authenticated proxy unsupported, error misleads | Yes, with a local proxy that asks for credentials: Chrome never sends them, and the alert is NETWORK_ERROR: net::ERR_INVALID_AUTH_CREDENTIALS with no word on credentials | Filed: PROXY_AUTH, moved from the backlog, with a quick honest-error step first |
| 5 | refresh-data loses the scale and the label | Yes: "$2.916 trillion" gives unit null because trillion is not in the unit list; a page with nothing found is success with no alert | Filed: REFRESH_DATA |
| 4 | verify-refs calls slow pages dead | Yes, without the sandbox: a page slower than --timeout is dead, noted only in the file; --dry-run prints counts only; titles stay URLs | Filed: VERIFY_REFS. The review's 61 s and its two false deads were not reproduced here (4 entries in 3.4 s), so those numbers were the sandbox |
| 6 | Wikipedia page furniture in the content | Yes, and worse: the first sections are "Toggle the table of contents", the table of contents and a list of 314 language editions | Filed: WIKIPEDIA_CHROME |
| 7 | PDF tables garbled, wrong title | Yes, and worse: three columns land in one cell; the title is the licence line; PDF output has no alerts field to warn with | Filed: PDF_TABLES |
| 8 | Speed varies (10.1 s, 27.6 s, 18.6 s) | No: GitHub repo 1.5 s, Wikipedia 2.3 s and 2.7 s, react.dev 1.7 s; --timeout already bounds the wait | Not filed: the sandbox's proxy, as the review itself warned. A timing field can be asked for on its own |
| 9 | A 404 page returns its content under status dead | Yes, by design | Not filed: the page as received can say why (moved, renamed), status and http are the second and third keys, and the exit code is 1 |

Not Ref's: the sandbox's Chromium refused to start ("Hatch WebGL domain policy is required").
CHROME_PATH lets a user name the Chrome that works.
