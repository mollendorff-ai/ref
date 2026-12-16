# Ref Competition

Checked 2026-12-16 against Ref 1.13.0.
Based on each tool's own docs and README; I did not run the other tools.
The claims about Ref were checked against its code and README on the same day.

## The answer: keep Ref, and refocus it

Ref still makes sense, but not as a general web scraper.
That space is crowded and well funded.
Ref's place is narrower and real: **a local, one-call reader for signed-in pages in agent pipelines.**
One small binary, with no Python, Node or cloud account (it needs Chrome or Chromium installed), reads a page with sessions you set up yourself, and returns compact JSON that says honestly when it hit a login wall, a paywall or a size limit.

No single tool I found does all of that in one piece.
Several tools now do parts of it, and two of them do the "log in once, reuse the profile headless" trick that used to be Ref's main edge.
So the edge is the combination and the honesty, not any one feature.

Why not retire it:

- The use case is still open.
  Agent platforms' built-in fetch tools can't see your logged-in pages.
  The hosted readers (Jina, Firecrawl) can only take cookies you copy out and send to their servers.
  The browser MCPs that do use your sessions are built to click and type, not to hand back a clean, bounded page.
- As a showcase it is in good shape: Rust, MCP, 100% line coverage, honest docs, releases with SHA-256 checksums and build-provenance attestations.

Why refocus:

- Crawl4AI now has the same login-once workflow (`crwl profiles`), plus Markdown, PDF and a big community.
  On features alone it covers most of what Ref does, for people who accept Python.
- Playwright MCP keeps a persistent profile by default, and Chrome DevTools MCP and Browser Use can attach to your real signed-in Chrome (Chrome 144 and later).
  For interactive work they beat Ref.
- Vercel's agent-browser is the closest in shape: a Rust CLI for agents, with MCP, sessions and attach-to-Chrome.
  It is built for clicking through pages, not for extracting them, but it shows that "Rust CLI for agents" alone is no longer unusual.

## What Ref actually is (from its README)

- Headless Chrome renders the page, waits for the network to go quiet, keeps the main content and outputs compact JSON (sections, Markdown tables and lists, code blocks apart, null fields dropped).
- `status` is `ok`, `dead`, `redirect`, `paywall` or `login`, from real signs of a wall.
  Size limits are reported, never silent.
- `ref login` opens a visible Chrome on Ref's own saved profile; you sign in and pass human checks yourself; later runs use it headless.
  It does not touch your everyday profile, and does not solve CAPTCHAs.
- `ref pdf` gives the same JSON for text PDFs, with table and heading detection (no OCR).
- Extras: proxy, `--selector`, custom user agent (for SEC EDGAR), reference tools (`scan`, `verify-refs`, `check-links`, `refresh-data`), MCP server with six tools and a file sandbox.
- One binary per platform for macOS, Linux and Windows (the Linux builds are static), MIT.
  CI tests Linux only.

## The landscape

Stars and activity read from GitHub on 2026-12-16, only to show who is active.

| Tool | What it is | Your signed-in sessions | Output | PDF | Runs where | License |
|---|---|---|---|---|---|---|
| **Ref** | Reader CLI + MCP | Own saved profile, log in once | Compact JSON with status and truncation flags | Yes, text only | Local binary (needs Chrome) | MIT |
| **Crawl4AI** (89K stars) | Python crawler for LLMs | Persistent profiles, log in once (`crwl profiles`) | Markdown, filtered "fit" Markdown | Yes | Local, plus hosted cloud | Apache-2.0 |
| **Firecrawl** (221K) | Scrape and crawl API | Copy a cookie in, or script the login | Markdown, HTML, JSON by schema | Yes | Hosted; self-host is limited | AGPL-3.0 |
| **Jina Reader** (12K) | URL prefix to Markdown | Forward cookies with a header (uncached) | Markdown, text, HTML, JSON | Yes | Hosted; Docker image | Apache-2.0 |
| **Playwright MCP** (41K) | Browser control for agents | Persistent profile by default; extension attaches to your browser | Accessibility snapshot | No reader | Local | Apache-2.0 |
| **Chrome DevTools MCP** (64K) | Chrome control and debugging | Auto-connect to your running Chrome (144+, you click Allow) | Accessibility tree, scripts | No reader | Local | BSD-3 |
| **agent-browser** (Vercel, 56K) | Rust browser CLI for agents | Sessions, profiles, attach with `--cdp` or `--auto-connect` | Compact snapshot with element refs | Saves pages as PDF | Local | Apache-2.0 |
| **Browser Use** (124K) | Python agent that drives a browser | Attaches to your Chrome or a copy of a profile | Agent actions | No reader | Local or cloud | MIT |
| **Stagehand / Steel / Lightpanda** | Browser infrastructure for agents | Contexts and sessions, mostly hosted | Varies | Varies | Mostly hosted | MIT, Apache, AGPL |
| **kreuzcrawl** | Rust crawl engine with Chrome fallback | Not documented | HTML, Markdown, metadata | Not documented | Local library | Elastic 2.0 (not open source) |
| **MarkItDown, Docling, Marker** | File converters | None | Markdown, JSON | Yes, strong; OCR | Local | MIT, Apache |
| **MCP fetch server, Trafilatura** | Plain fetch plus extraction | None | Markdown or text | No | Local | Open |
| **Agent platform tools** (Claude web fetch, Claude in Chrome, ChatGPT agent) | Built into the chat | Only the in-browser ones, inside that product | Varies | Some | Vendor | Closed |
| **Cloudflare Markdown for Agents** | Site serves Markdown on `Accept: text/markdown` | None | Markdown | No | At the site | Paid plans |

## Where Ref is weaker or redundant

- **Interaction:** no clicking, forms, scrolling or multi-step flows.
  Every browser MCP above does that.
- **Extraction quality:** Ref's main-content picker is simple heuristics.
  Trafilatura and Crawl4AI's filters are more mature; on odd layouts you need `--selector`.
- **PDF:** no OCR, simple table detection.
  Docling and Marker are far stronger for documents.
- **Crawling:** single pages only, no site crawl.
- **Platforms:** macOS and Windows not tested end to end, though the owner uses it on a Mac.
- **Using your real browser:** Ref deliberately keeps its own profile.
  That is safer, but Chrome DevTools MCP and Browser Use now let an agent use the browser you are already signed in to, with no second login.

## Where Ref is still ahead

- **One clean read, honestly labelled.**
  `login` and `paywall` statuses and reported truncation are rare.
  Most tools hand back whatever came out and let the agent guess.
- **Sessions stay on your machine.**
  Hosted readers need your cookies on their servers.
- **No runtime to install beyond Chrome.**
  Crawl4AI and Browser Use need Python and Playwright; the MCPs need Node.
- **Same shape for pages and PDFs**, plus a PDF behind a login fetched with the profile's cookies (through `ref fetch` on its URL).
- **Reference checking** (`scan`, `verify-refs`, `check-links`) has no direct match in this list.

## If you keep it: refocus ideas (small, no scope creep)

1. Lead the README with the pipeline use case: "read pages you're signed in to, from a script or an agent, locally."
2. Say plainly what Ref is not: not a browser driver, not a crawler, not OCR.
   Point to Playwright MCP or Crawl4AI for those.
3. When a site offers `Accept: text/markdown` (Cloudflare sites), use it as a fast path and skip Chrome.
   Optional, and worth an ADR first.
4. Close the Mac gap with the MACOS_CHECK you already have on the roadmap.

## Sources

- Ref README: https://github.com/mollendorff-ai/ref
- Crawl4AI identity-based crawling: https://docs.crawl4ai.com/advanced/identity-based-crawling/
- Firecrawl authenticated scraping: https://docs.firecrawl.dev/developer-guides/advanced-guides/authenticated-scraping
- Jina Reader: https://github.com/jina-ai/reader
- Playwright MCP user profile: https://playwright.dev/mcp/configuration/user-profile
- Chrome DevTools MCP auto-connect: https://developer.chrome.com/docs/devtools/agents/use-cases/auto-connect
- agent-browser: https://github.com/vercel-labs/agent-browser
- Browser Use real browser: https://docs.browser-use.com/open-source/customize/browser/real-browser.md
- kreuzcrawl: https://docs.rs/crate/kreuzcrawl/0.3.0
- Cloudflare Markdown for Agents: https://developers.cloudflare.com/fundamentals/reference/markdown-for-agents
- Bright Data comparison (vendor blog, ranks itself first): https://brightdata.com/blog/ai/best-llm-ready-markdown-fetch-tools
