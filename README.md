# Möllendorff Ref

[![CI](https://github.com/mollendorff-ai/ref/actions/workflows/ci.yml/badge.svg)](https://github.com/mollendorff-ai/ref/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/mollendorff-ref.svg)](https://crates.io/crates/mollendorff-ref)
[![Tests](https://img.shields.io/endpoint?url=https://gist.githubusercontent.com/lctavares/d9c9e10e8e272d266ce29ae71e9d42e9/raw/ref-tests.json)](https://github.com/mollendorff-ai/ref/actions)
[![Coverage](https://img.shields.io/endpoint?url=https://gist.githubusercontent.com/lctavares/d9c9e10e8e272d266ce29ae71e9d42e9/raw/ref-coverage.json)](https://github.com/mollendorff-ai/ref/actions)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Renders web pages and PDFs into compact JSON for LLM agents.

> **Status:** a personal open-source project, usable but young (no known production users).
> It was built with AI coding assistants (Claude) under the maintainer's direction; changes go through pull requests and CI.
> See [Limitations](#limitations) before relying on it.

**Read pages you're signed in to, from a script or an agent, on your own machine.**
You sign in once in a normal Chrome window ([`ref login`](#signed-in-pages-your-saved-profile)); after that, one call renders a page headless with those sessions and returns its main content as compact JSON, with a `status` that says when it hit a login wall or a paywall and flags that say when a size limit cut it.
The sessions stay on your machine.
Use ref as a command in any shell where Chrome or Chromium is installed (yours, a script's, or one an agent runs commands in) or as an [MCP server](#mcp-server-mode).

### What ref is not, by design

ref does one thing: it reads a page's content and hands it back, small and labelled.
It leaves the rest to tools built for it:

- **Not a browser driver**: no clicking, typing, form filling, scrolling or multi-step flows.
  For that, use a browser-control tool such as Playwright MCP or Chrome DevTools MCP.
- **Not a crawler**: one page per call, no following links across a site.
  For that, use a crawler such as Crawl4AI.
- **Not OCR**: PDFs must have a text layer; scanned pages and images are not read.
  For that, use a document converter such as Docling or Marker.

[docs/research/2026-12-16-competition.md](docs/research/2026-12-16-competition.md) compares ref with those tools, from their own docs.

## The problem

LLM agents are bad at getting fresh web content:

- **Stale training data**: without explicit tooling, models answer from their training corpus, even when a search tool is available.
- **Raw HTML is noisy**: a fetched page is mostly navigation, scripts and markup, which costs tokens and hides the content.
- **JavaScript-heavy sites**: many sites return an empty HTML shell and load the content with JavaScript, so a plain HTTP fetch sees nothing.
- **Sign-ins and human checks**: much of what is worth reading sits behind a login, a subscription or an "I am human" check, which an agent's web tool cannot get past.

## What ref does

Chrome renders the page and waits for the network to go quiet (so JavaScript-loaded content arrives), then ref keeps the main content and outputs compact JSON.
With a [saved profile](#signed-in-pages-your-saved-profile), Chrome does this signed in to your sites, with the sessions you set up yourself.

```
┌──────────┐    ┌────────────┐    ┌───────────────┐    ┌──────────┐
│ Headless │ →  │ networkIdle│ →  │ Keep content, │ →  │ Compact  │
│ Chrome   │    │ wait (SPA) │    │ drop page UI  │    │ JSON out │
└──────────┘    └────────────┘    └───────────────┘    └──────────┘
```

### Output example

```bash
ref fetch https://example.com/report 2>/dev/null | jq .
```

```json
{
  "url": "https://example.com/report",
  "status": "ok",
  "http": 200,
  "title": "Quarterly report",
  "sections": [
    {
      "level": 1,
      "heading": "Quarterly report",
      "content": "Intro paragraph.\n\n- Revenue up 12%\n- Costs flat\n\n| Region | Q3 |\n| --- | --- |\n| North | 150 |\n\n> Strong quarter, said the CFO.\n\nLoose closing remark in a div."
    }
  ],
  "chars": 175
}
```

- Paragraphs, lists, tables, block quotes and definition lists are kept in document order; lists and tables come out as Markdown.
- Navigation, headers, footers, asides and forms outside the article are dropped (`--raw` keeps them).
  Of a Wikipedia page, or any other MediaWiki site's, only the title and the article's text are kept, without its table of contents and navigation boxes.
- Code blocks go to a separate `code` array with the detected language.
- Text before the first heading goes into a section whose heading is `Content` (level 1).
- Null fields and empty arrays are omitted.

### Status and HTTP code

`status` is one of `ok`, `dead`, `redirect`, `paywall`, `login`, `blocked` or `empty`; `http` is the HTTP status of the main document as Chrome received it.
Any 4xx or 5xx response is `dead`, unless the page is a bot check.
`empty` means the page answered and ref found no text and no code block in it; a PDF without extractable text is `empty` too.
A page is `paywall` or `login` only when there is a real sign of a wall: `isAccessibleForFree: false` in the page's JSON-LD or microdata, a wall overlay element, or wall wording or a password field on a page with little readable text.
A page that only mentions the property, in its text or in other scripts, is not a wall.
`blocked` means the site showed a test for humans, or a refusal of automated browsers, in place of the page, whatever its HTTP code ([ADR-010](docs/adr/ADR-010-BOT-CHECKS.md)).
A captcha box in an ordinary form is not a bot check.

### Size limits are reported, never silent

By default each section is limited to 5,000 characters and a page to 50 sections; links are limited to 50.
A cut section has `"truncated": true`, the page has `"truncated": true`, and an alert says which limit applied and how to lift it:

```bash
ref fetch --max-chars 0 --max-sections 0 https://example.com/long-article   # no limits
```

Other alerts say when nothing readable was found (naming the selector, when one matched), when `--selector` matched nothing (ref then returns the main content), and when a URL turned out to be a PDF (ref then extracts it as `ref pdf` would).

Set the user agent with `--user-agent` (on `fetch` and `check-links`).
By default ref sends Chrome's own user agent plus `mollendorff-ref/<version>`; the option replaces it with exactly the text you give, for pages and PDF downloads.
Some sites refuse anyone who does not declare who is asking: **SEC EDGAR needs a name and an email** in it, and answers HTTP 403 otherwise:

```bash
ref fetch --user-agent "Jane Doe jane@example.com" https://www.sec.gov/Archives/edgar/data/... 2>/dev/null | jq .
```

Without the option, a 403 adds an alert saying the site may want a declared user agent.
Over MCP, `ref_fetch` and `ref_check_links` take a `user_agent` parameter that does the same for that call only; other calls on the same server keep Chrome's own user agent.

Extract one element with `--selector`:

```bash
ref fetch --selector "#pricing-table" https://example.com 2>/dev/null | jq .
```

A selector that matches a heading alone returns that heading, as a section with empty `content`.
One that matches navigation, a header, a footer or an aside returns its text, and short text such as `$5` is kept.

### PDF extraction

```bash
ref pdf document.pdf 2>/dev/null | jq .
ref pdf https://example.com/report.pdf 2>/dev/null | jq .
```

Same JSON structure, plus table detection (columns found from where text sits on the page, header inference, Markdown output) and heading detection (numbered sections, Roman numerals, ALL CAPS, academic and legal formats).
The title and author come from the PDF's metadata when it has usable ones, else from the text; the title is then the largest text of the first page.
A raised number reads as an exponent, `10¹⁸` or `d^(-0.5)`, and a small fraction as `1/√d`.
Column headings over two lines are joined into one header row: "BLEU" over "EN-DE" and "EN-FR" gives "BLEU EN-DE" and "BLEU EN-FR".
An alert names the tables in which a row with empty cells does not line up with the others, because its cells may then be in the wrong column.
Detected tables are in a `tables` array; section text keeps their cells on single-spaced lines.

### Proxy

`--proxy <URL>` sends everything a command fetches through one proxy: the pages Chrome loads and the PDFs ref downloads itself.
It is accepted by `ref fetch`, `ref pdf`, `ref check-links`, `ref verify-refs`, `ref refresh-data`, `ref login` and `ref mcp`.

```bash
ref fetch --proxy http://proxy.example.com:3128 https://example.com 2>/dev/null | jq .
ref fetch --proxy socks5://127.0.0.1:1080 https://example.com 2>/dev/null | jq .   # for example an SSH tunnel: ssh -D 1080 host
```

- The address is `scheme://host:port` with the scheme `http`, `https`, `socks5` or `socks5h`; a missing port is `80` for `http` and `443` for `https`, and required for the others.
- A SOCKS5 proxy always looks names up itself, in Chrome and in the downloads, so `socks5` and `socks5h` mean the same.
- A user name or password in the address is refused: Chrome cannot take them on its command line, and a password there would be visible to every user of the machine in the process list.
  Use a proxy that lets this machine in without one, for example an SSH tunnel.
- `REF_PROXY` gives the proxy when `--proxy` is not given, so `ref mcp` can be set up without a flag; the option wins.
  Either one wins over the proxy variables (`http_proxy` and the like) that Chrome and the downloads read on their own.
  Without either, ref chooses no proxy and those defaults stay as they are.
- Addresses on this machine (`localhost`, `127.0.0.1`, `::1`) never go through the proxy, for pages and downloads alike.
- A page that cannot load because the proxy cannot be reached is `dead` with an alert like `PROXY_FAILED: net::ERR_PROXY_CONNECTION_FAILED (proxy http://127.0.0.1:3128)`, not a fact about the site.
- Chrome never sends a user name or password from the proxy variables, so a proxy that needs them refuses the page.
  The page is `dead` with a `PROXY_FAILED` alert that says the proxy from the environment has a user name or password ref cannot send yet, without repeating them.
  Meanwhile, a local proxy that adds the credentials, with `REF_PROXY` pointed at it, works.
- Over MCP the proxy belongs to the server: `ref mcp --proxy ...` sends the pages and PDF downloads of every tool through it.
  A call cannot choose another one, because the server's Chrome is started once with it.
- `ref login --proxy ...` opens the sign-in window through the same proxy, since sites often tie a session to the address it was made from.
- `ref update` and `ref scan` do not use `--proxy`.

## Commands

| Command | Description |
|---------|-------------|
| `ref fetch <url>` | Render page via Chrome, output structured JSON |
| `ref pdf <file\|url>` | Extract text and tables from PDFs |
| `ref scan <files>` | Find URLs in Markdown, build references.yaml |
| `ref verify-refs <file>` | Check reference entries, update status, list each result |
| `ref check-links <file>` | Validate URL health (HTTP status codes) |
| `ref refresh-data --url <url>` | Pull amounts and percentages from a page's main content, each with the words around it |
| `ref login [urls]` | Open Chrome with ref's saved profile to sign in to your sites once |
| `ref init` | Create references.yaml template |
| `ref update` | Self-update from GitHub releases (SHA-256 verified) |
| `ref mcp` | Start MCP server (JSON-RPC 2.0 over stdio) |

Exit codes: `0` when everything succeeded, `1` when any URL or file failed, `2` when the command itself failed, `130` when stopped by Ctrl-C or SIGTERM.
For `ref fetch` and `ref pdf`, a page failed when its `status` is anything but `ok`: a login page, a paywall, a redirect to another host, a bot check and an empty page exit `1` like a dead one, and every page is still printed ([ADR-009](docs/adr/ADR-009-EXIT-CODES.md)).
The `www.` and the mobile copy of a site (`m.`, `mobile.`) are not another host.
`ref check-links` counts a redirect to another host as failed; `ref verify-refs` exits `1` only for `dead` references and for those it could not check because the proxy failed, since a paper behind a paywall or a bot check still exists, and a page that did not answer in time may.
A Chrome that crashes or stops answering counts as the command failing (exit code `2`, no report), never as a failed URL.

### References file

`ref scan` keeps one entry per URL in references.yaml, however the URL is written.
URLs that differ only in the case of the scheme or host, a default port, a trailing `/`, a `#fragment` or `utm_*` parameters share an entry, which keeps the first spelling; `http://` and `https://` stay separate.
Entries that are already duplicates in the file are merged the same way: citations and categories are combined, a real title beats a bare URL, and the worse status is kept.
When a scanned file no longer cites a URL, that file is removed from the entry's `cited_in`; files not scanned this time are left alone.
An entry cited nowhere is kept with status `stale`, `ref verify-refs` skips it, and it goes back to `pending` once a file cites it again.
The JSON output counts these as `merged_urls` and `stale_urls`.

`ref verify-refs` opens each URL and writes the entry's status, the time and a note with the reason.
A page that does not answer within `--timeout` is tried once more, alone, and is then `timeout`, not `dead` ([ADR-011](docs/adr/ADR-011-SLOW-REFERENCES.md)).
A title that is only the URL becomes the page's title when the page is `ok`; a title you wrote is kept.
When the proxy failed, the entry stays as it was, because nothing was learned about it.
The JSON output lists each entry in `references`: `url`, `status`, `was` (the status before, if it changed), `new_title`, `notes`, and `unchecked: true` when the proxy failed.
With `--dry-run` the list is the same and the file is not changed.
Progress goes to stderr; JSON goes to stdout.

## Signed-in pages: your saved profile

Many useful pages sit behind a sign-in, a subscription or an "I am human" check.
ref reads them with your own sessions, which you set up once in a normal Chrome window.

### First time

1. Run `ref login`, optionally with the sites you want to open:

   ```bash
   ref login https://www.example-news.com https://portal.example.org
   ```

   A normal, visible Chrome window opens with ref's saved profile.
   Without URLs it opens an empty window.
2. In that window, sign in to your sites, accept their cookie banners and pass any "I am human" checks yourself.
3. Quit that Chrome completely (Cmd-Q on a Mac, or close every window elsewhere).
   Chrome writes cookies to disk every few seconds and on quit; quitting makes sure everything is saved and frees the profile for ref.
4. Use ref as usual. `ref fetch`, `ref check-links`, `ref verify-refs`, `ref refresh-data` and the MCP browser tools now run headless Chrome with that profile and see those sites signed in.
   ref prints `Using saved profile <folder>` on stderr, so you can tell which profile a run used.
   `ref pdf` does not use the profile: it downloads a PDF URL itself, without Chrome or its cookies, so it also works where Chrome is not installed.
   For a PDF behind a sign-in, use `ref fetch` on its URL: when a page turns out to be a PDF, ref downloads it with the cookies Chrome has for that address (the saved profile's sessions and any `--cookies` file).

### Later

- **A session expired** (a page comes back as `login` or `paywall`, or with much less content than you see in your browser): run `ref login <that site>` again, sign in, quit.
- **Adding a site**: the same, `ref login <new site>`.
- **Upgrading from 1.7 or earlier**: older versions kept cookies only by accident, in a temporary folder, so run `ref login` once to set up the saved profile.

### Where it lives and how it behaves

- The saved profile is the folder `.ref/chrome-profile` in your home folder (`~/.ref/chrome-profile` on macOS and Linux, `%USERPROFILE%\.ref\chrome-profile` on Windows).
  ref uses it automatically once it exists and never deletes it.
- It is separate from your everyday Chrome, which keeps running as usual.
  ref does not use your everyday profile: since version 136, Chrome refuses remote control of it to protect its cookies, and ref says so if you point it there.
  Chrome 144 and later let you opt in to remote debugging of your running browser (`chrome://inspect/#remote-debugging`) for tools that attach to it; ref does not do that, and a separate profile also keeps an agent out of your everyday sessions.
- Only one Chrome can use the profile at a time: quit the `ref login` window before fetching, and stop `ref mcp` before running `ref login`.
  ref says which process holds it if you forget.
- `--profile <folder>` uses another saved profile (for example one per project); `--profile fresh` runs with an empty, temporary profile instead, deleted afterwards.
  `fetch`, `check-links`, `verify-refs`, `refresh-data` and `mcp` take it; without it, the `REF_CHROME_PROFILE` environment variable gives the same choice.
- With the saved profile, ref sends Chrome's normal user agent, because sessions and human-check passes are often tied to it.
- ref creates the folder (and `.ref`) readable by its owner only (mode 0700) on macOS and Linux; a folder that already exists keeps its permissions, so check one made by an older version.
- Treat the profile folder like a password: it holds your sessions.
  An agent using ref through MCP browses those sites as you, so only connect agents you trust.

`ref fetch --cookies cookies.txt` sends cookies from a Netscape-format cookie file instead, for a one-off run.
Treat that file like a password too.

## MCP Server Mode

`ref mcp` starts a persistent MCP server over stdio.
AI applications call tools directly.
The browser tools (`ref_fetch`, `ref_check_links`, `ref_verify_refs`, `ref_refresh_data`) share one Chrome, started on the first call and started again if it stops answering.

Six tools: `ref_fetch`, `ref_pdf`, `ref_check_links`, `ref_scan`, `ref_verify_refs`, `ref_refresh_data`.

**Claude Code** (`.mcp.json` in project root):

```json
{
  "mcpServers": {
    "ref": {
      "command": "ref",
      "args": ["mcp"]
    }
  }
}
```

**Claude Desktop** (`~/Library/Application Support/Claude/claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "ref": {
      "command": "/usr/local/bin/ref",
      "args": ["mcp"]
    }
  }
}
```

MCP tools only read and write files inside the directory the server was started in, or the folder given with `ref mcp --root <folder>`.
`ref_scan` writes only `.yaml` or `.yml` files, never overwrites a file that is not already a references file, and refuses hard-linked files; outputs are written to a temporary file and renamed into place.
If that folder is the filesystem root, file tools are refused.

See [docs/mcp-integration.md](docs/mcp-integration.md) for the full setup guide and tool reference.

## Use with agent orchestrators

ref can be the web tool for [Asimov](https://github.com/mollendorff-ai/asimov), a vendor-neutral orchestrator for AI coding CLIs (Claude Code, Gemini CLI, Codex CLI).
Asimov's `freshness` protocol can tell agents to prefer `ref fetch` over built-in search, so they read current pages instead of answering from training data.
Whether to forbid other tools entirely is your call; check that ref works for the sites you need first.

## Security

- Only `http` and `https` URLs are opened; `file://`, `data:` and other schemes are refused.
  Any `http` or `https` address is opened, including `localhost` and private network addresses, so an agent that can call ref can reach services on your machine and network.
- Chrome runs with its sandbox unless ref runs as root, `REF_CHROME_NO_SANDBOX=1` is set, or Chrome cannot start with it (ref then retries without it and prints a warning).
- Without a saved profile, each run uses its own temporary Chrome profile, deleted afterwards (also after Ctrl-C or SIGTERM).
  If a run is killed outright (SIGKILL), the next run on Linux stops its leftover Chrome and removes its profile.
  A saved profile (see above) is never deleted.
- ref turns off Chrome's optional background services (sync, metrics, safe-browsing updates, translation and others).
  Chrome still makes a few calls of its own to Google, such as component update and account checks, that these switches do not stop; block them at your firewall or proxy if that matters to you.
- With a temporary profile, the user agent is Chrome's own plus `mollendorff-ref/<version>`; with your saved profile it is Chrome's own.
  ref reuses the sessions and checks you completed yourself; it does not solve CAPTCHAs or disguise itself in other ways.
- With a proxy, the proxy sees every address ref opens, and the content of pages and PDFs fetched over plain `http`.
  Chrome still makes the few calls of its own described above, and those go through the proxy as well.
- Reading a site while signed in is subject to that site's terms of service; check that automated access is allowed before you point ref at it.

## Limitations

- **Bot walls and CAPTCHAs**: ref does not solve them. With your saved profile, a check you passed in `ref login` usually carries over until it expires; without it, sites that block automated browsers will block ref too, and those pages come back as `blocked`. A check ref does not recognise (in a language other than English, for one) comes back as `dead`, or as `ok` with the text of the check itself.
- **Character encoding**: a page that declares no encoding (no `Content-Type` charset and no `<meta charset>`) is decoded the way Chrome guesses, often as Windows-1252, so accented text can come out garbled; ref does not change that.
- **Content heuristics**: main-content selection (`main`, `article`, then common class names, then `body`) can miss content on unusual layouts; use `--selector` or `--raw`.
  When `main` holds exactly one `article` with at least a third of its text, only the article is kept (a GitHub repository page gives its README, not the file list and sidebar); `--selector main` keeps all of `main`.
- **Late rendering**: content that appears only after a timer, with no network activity, can be missed; ref waits for the network to go quiet, not for arbitrary scripts.
- **Web components**: text in open shadow roots is read; closed shadow roots cannot be.
- **Paywall, login and bot-check detection** are heuristics and can be wrong either way.
- **PDFs**: text-based PDFs only (no OCR). Tables are found from column alignment, so tables with merged cells, ruled grids without gaps, or text wrapped inside a cell can come out split or missed, and columns less than one letter height apart are read as one.
- **Platforms**: CI tests Linux; macOS and Windows builds are produced but not tested end to end.

## Install

From [releases](https://github.com/mollendorff-ai/ref/releases):

```bash
# macOS (Apple Silicon)
curl -L https://github.com/mollendorff-ai/ref/releases/latest/download/ref-aarch64-apple-darwin.tar.gz | tar xz
sudo mv ref /usr/local/bin/

# macOS (Intel)
curl -L https://github.com/mollendorff-ai/ref/releases/latest/download/ref-x86_64-apple-darwin.tar.gz | tar xz
sudo mv ref /usr/local/bin/

# Linux (x64)
curl -L https://github.com/mollendorff-ai/ref/releases/latest/download/ref-x86_64-unknown-linux-musl.tar.gz | tar xz
sudo mv ref /usr/local/bin/

# Linux (ARM64)
curl -L https://github.com/mollendorff-ai/ref/releases/latest/download/ref-aarch64-unknown-linux-musl.tar.gz | tar xz
sudo mv ref /usr/local/bin/
```

Each release includes `checksums.txt` (SHA-256). It proves the download is intact, not who built it.
Releases from v1.8.4 onward also carry a build-provenance attestation; verify a file with
`gh attestation verify <file> --repo mollendorff-ai/ref`.

From crates.io:

```bash
cargo install mollendorff-ref
```

## Requirements

- Chrome or Chromium (for fetch, check-links, verify-refs, refresh-data, login and the MCP browser tools)

ref starts the program named by the `REF_CHROME_PATH` environment variable when it is set, and refuses to start if that is not a program it can run, rather than use another Chrome.
Otherwise it starts the first of `google-chrome-stable`, `google-chrome`, `chromium`, `chromium-browser` or `chrome` (`chrome.exe` on Windows) found in the folders on `PATH`, in order, then the first Chrome installed where it usually is (`/usr/bin` and the like on Linux, `/Applications` on macOS, `Program Files` on Windows).
When it finds none, the error lists everything it looked at.
- Rust toolchain (build from source only)

## License

[MIT](LICENSE)
