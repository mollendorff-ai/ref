# MCP Integration Guide

Run `ref mcp` to start a persistent MCP server over stdio.
The browser pool stays warm between tool calls — no Chrome restart per request.

## Setup

### Claude Code

Add `.mcp.json` to your project root:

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

### Claude Desktop

Edit `~/Library/Application Support/Claude/claude_desktop_config.json`:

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

### VS Code (Copilot / Continue)

Add to `.vscode/mcp.json`:

```json
{
  "servers": {
    "ref": {
      "command": "ref",
      "args": ["mcp"]
    }
  }
}
```

## Signed-in sites

The MCP server uses ref's saved profile (`~/.ref/chrome-profile`) when it exists, so tools see the sites you signed in to with `ref login`.
`ref_pdf` does not: it reads PDF files and downloads PDF URLs without Chrome.
For a PDF behind a sign-in, call `ref_fetch` on its URL; it downloads the PDF with the cookies Chrome has for that address.
Stop the server before running `ref login`, since only one Chrome can use the profile at a time.
However the server ends (its input closes, Ctrl-C or SIGTERM), it asks its Chrome to close and waits for it, so the profile keeps its newest sign-ins; a tool call still running then gets an error and does not start a new Chrome.
To use another profile, pass `--profile` (or set `REF_CHROME_PROFILE` in the server's environment); `--profile fresh` gives an empty, temporary profile:

```json
{
  "mcpServers": {
    "ref": {
      "command": "ref",
      "args": ["mcp", "--profile", "/Users/me/.ref/work-profile"]
    }
  }
}
```

All browser tools of one server share a single Chrome, so they never lock each other out of the profile.

An agent using these tools browses those sites as you.

## Tools

All tools return JSON in `CallToolResult` content.
Error responses use MCP error codes (invalid params, internal error).
`ref_fetch`, `ref_pdf` and `ref_refresh_data` set `isError` when nothing the call asked for could be read, with the reason still in the JSON; when some pages were read, look at each one's own status ([ADR-009](adr/ADR-009-EXIT-CODES.md)).

File paths (`ref_pdf` local files, `ref_scan`, `ref_verify_refs`, `ref_refresh_data`'s `file`) must stay inside the workspace: the directory the server was started in, or `ref mcp --root <folder>`.
Absolute paths elsewhere, `..`, symlinks that lead outside (including files matched by a `ref_scan` glob) and symlinks to missing files are refused with an invalid-params error.
When the workspace is the filesystem root, file tools are refused.

`parallel` and `concurrency` must be between 1 and 20.
The server keeps one browser with up to 20 tabs, shared by every browser tool; each call uses at most its own `parallel` / `concurrency` value, calls running at the same time share the tabs, and every tab is closed when its page is done.
Chrome starts on the first call that has pages to open.
If Chrome crashes or hangs, the call that meets it gets a tool error saying "Chrome failed", and the next call starts a new Chrome on the same profile (see [ADR-005](adr/ADR-005-CHROME-LIFECYCLE.md)).
Pages run with Chrome's cache off, so every call asks the sites again.
Only `http` and `https` URLs are fetched.

### ref_fetch

Render web pages via headless Chrome and return structured JSON.
URLs in one call are fetched concurrently, up to `parallel` tabs.
Each page reports `status` (`ok`, `dead`, `redirect`, `paywall`, `login`, `blocked` or `empty`), `http` when the server answered, and `"truncated": true` when content was cut.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `urls` | string[] | (required) | URLs to fetch |
| `parallel` | number | 4 | Pages fetched at once (1-20) |
| `timeout` | number | 30000 | Timeout per URL in ms |
| `raw` | boolean | false | Skip content cleaning |
| `selector` | string | - | CSS selector to extract a specific element, skipping content heuristics |
| `max_chars` | number | 5000 | Characters per section before it is cut and marked truncated (0 = no limit) |
| `max_sections` | number | 50 | Sections per page before the rest are dropped and the page is marked truncated (0 = no limit) |
| `user_agent` | string | Chrome's own | User agent for this call's pages and PDF downloads; SEC EDGAR, for one, answers 403 without a name and email |

```json
{
  "urls": ["https://example.com"],
  "timeout": 15000
}
```

A `user_agent` belongs to its call: calls running at the same time on the server's one Chrome each send their own, and a call without one sends Chrome's.
A `user_agent` that is empty or holds a line break is refused before Chrome starts.

### ref_pdf

Extract text, tables, and headings from PDF files.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `files` | string[] | (required) | PDF paths inside the workspace (the working directory, or `--root`), or http(s):// URLs |

```json
{
  "files": ["docs/report.pdf"]
}
```

### ref_check_links

Validate URL health using headless Chrome.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `urls` | string[] | (required) | URLs to check |
| `concurrency` | number | 5 | Parallel tabs (1-20) |
| `timeout` | number | 15000 | Timeout per URL in ms |
| `retries` | number | 1 | Retry count on failure |
| `user_agent` | string | Chrome's own | User agent for this call's pages |

```json
{
  "urls": ["https://example.com", "https://example.org"],
  "concurrency": 3
}
```

### ref_scan

Scan markdown files for URLs and build/update references.yaml.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `files` | string[] | (required) | File paths or glob patterns |
| `output` | string | "references.yaml" | Output file inside the workspace: `.yaml` or `.yml`, new, empty or already a references file, not hard-linked |
| `merge` | boolean | true | Merge with the existing file (`false` replaces it) |

```json
{
  "files": ["docs/*.md"],
  "output": "references.yaml"
}
```

### ref_verify_refs

Verify references.yaml entries by fetching each URL.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `file` | string | (required) | Path to references.yaml |
| `parallel` | number | 4 | Parallel browser tabs (1-20) |
| `category` | string[] | (all) | Filter by categories |
| `timeout` | number | 30000 | Timeout per URL in ms |
| `dry_run` | boolean | false | Don't write changes |

```json
{
  "file": "references.yaml",
  "category": ["research"],
  "dry_run": true
}
```

The result has a `summary` of counts and `references`, one entry per URL checked, dry run or not:

```json
{"url": "https://example.com/", "status": "ok", "was": "pending", "new_title": "Example Domain"}
```

`was` is there when the status changed, `new_title` when the entry had only its URL for a title, and `notes` when there is a reason to give.
A page that does not answer in time is tried once more, alone, and is then `timeout`, not `dead`.
So a call can take longer than `timeout` for each slow page.

### ref_refresh_data

Extract live data (amounts, percentages, statistics) from URLs.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `url` | string | - | Single URL to extract from |
| `file` | string | - | Markdown file to extract URLs from |
| `timeout` | number | 20000 | Timeout per URL in ms |

One of `url` or `file` is required.

Each amount has its `value`, `unit` (the scale as written: `trillion`, `bn`, `K`), `currency`, `raw` text and `context`; each percentage has `raw` and `context`.
`context` is the value's own line on the page, at most 60 characters on each side, so a bare `81.1%` says what it measures.
A page that was read and has neither is `success: true` with an alert that says so.
At most 10 amounts and 10 percentages are returned per page; an alert says how many there were when some are left out.

```json
{
  "url": "https://www.statista.com/statistics/123"
}
```

## Troubleshooting

**Chrome not found**: Ensure Chrome or Chromium is installed and in the standard location.
The server logs to stderr — check `ref mcp` stderr output for browser launch errors.

**No tools in client**: Verify the MCP config uses `"command": "ref"` and `"args": ["mcp"]`.
Run `ref mcp` manually and send an initialize request to confirm:

```json
{"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"0.1"}},"id":1}
```

**Debug logging**: Set `RUST_LOG=debug` environment variable for verbose output on stderr.

## Architecture

See [ADR-001](adr/ADR-001-MCP-SERVER-MODE.md) for design rationale.
