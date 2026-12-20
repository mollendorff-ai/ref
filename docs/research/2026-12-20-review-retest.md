# Retest of 1.14.0 by the reviewer of 1.13.0

The reviewer whose hands-on report was triaged in [2026-12-19-review-triage.md](2026-12-19-review-triage.md) retested Ref 1.14.0.
What follows is the reviewer's report, relayed by the owner; we did not repeat these runs, except where marked.

## CHROME_PATH (Linux)

- The musl tarball's SHA-256 matched `checksums.txt`.
- A bad `REF_CHROME_PATH` was refused by name, with exit code 2.
- With no Chrome anywhere, the error listed `REF_CHROME_PATH`, the five names looked for on `PATH` and the seven fixed paths.
- `REF_CHROME_PATH` set to chrome-headless-shell, and a Chrome found on `PATH` alone, both fetched https://example.com: status ok, HTTP 200, exit code 0.

This matches what we saw before the release (pull request #81) and on the published Linux binary on 2026-12-19: checksum, version, and a bad `REF_CHROME_PATH` refused by name.

## Authenticated proxy (PROXY_AUTH, still open)

The reviewer's only way out was an HTTP proxy that needs a user name and a password, given in the usual proxy variables.
`ref fetch https://example.com` exited 1 with status dead, 0 characters and the alert `PROXY_FAILED: net::ERR_TUNNEL_CONNECTION_FAILED (proxy from the environment)`.
The alert names the environment's proxy but does not say that it needs credentials ref cannot send.

The reviewer saw this as better than 1.13.0; it is not a change: 1.14.0 changed nothing in proxy handling, and 1.13.0 already labels a tunnel failure `PROXY_FAILED` with "(proxy from the environment)" (`describe_error` in `src/browser/page.rs`).
Which label a proxy that wants credentials gets depends on how it refuses: on 2026-12-19 a test proxy that answered 407 gave `NETWORK_ERROR: net::ERR_INVALID_AUTH_CREDENTIALS` instead.

The reviewer's suggested alert: "PROXY_FAILED: proxy from the environment requires authentication, which ref does not support yet; unset the proxy variables or use an unauthenticated proxy."
The reviewer's workaround: a local forwarding proxy on 127.0.0.1:18080 that adds the credentials, with `REF_PROXY` pointed at it.

## Not retested

SOCKS, PAC files, Kerberos, exit codes, refresh-data, verify-refs, Wikipedia extraction and PDF tables.

Claude Opus 5.5, after Hypatia, Ref code session, 2026-12-20.
