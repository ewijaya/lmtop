# Privacy model

This application is **local-first**. Its job is to summarize usage metadata
that already exists on your machine — it does not need, and does not take,
anything else.

## What is read

| Source | What is used | What is ignored |
|---|---|---|
| Codex CLI session logs (`~/.codex/sessions/`) | session id, timestamps, working-directory basename, model ids, token counters, provider rate-limit percentages | prompt text, model output, tool calls, instructions |
| Claude Code session logs (`~/.claude/projects/`) | session id, timestamps, working-directory basename, model ids, per-request token usage | message content, tool output, attachments |
| Claude Code quota cache (`~/.claude.json` → `cachedUsageUtilization` only) | quota percentages, reset times, model-scoped limit percentages, fetch time | every other key in the file — account ids, OAuth metadata, machine ids, feature flags |
| Codex state database (`~/.codex/state_N.sqlite`, `threads` table, read-only) | thread id, timestamps, working-directory basename, model id, cumulative token total | thread titles, first user messages, previews, git metadata, every other column and table |
| OpenCode SQLite database (`opencode.db`, read-only) | session/message IDs and timestamps, working-directory basename, model and upstream IDs, effort, token counters, schema version, auth classification for plan pointers | message bodies, parts, titles, diffs, cost, credential values |
| Antigravity CLI SQLite databases | Response-step timestamps, IDs, token counts, session relationships, workspace basename and model metadata | Step content, conversation text, full-text indexes and credentials |
| Custom provider source (only if you configure one) | the JSON you point it at | — |

Session files are parsed line by line for the specific metadata fields
above. Prompt bodies, assistant output, and tool results are present in
those files but are **never stored, aggregated, logged, or displayed** —
parsing extracts token counts and identifiers only.

### OpenCode SQLite

The database is opened read-only with a 100 ms busy timeout and is never
written to. Queries select only the usage metadata listed in
[`data-sources.md`](data-sources.md#opencode). SQLite extracts the named
JSON paths with `json_extract`; raw message JSON, message parts, titles
and diffs are not returned to the collector. Only the directory basename
is retained.

For plan pointers, when there is eligible OpenAI or Anthropic usage, the
`credential` query selects only `integration_id` and the auth
classification fields `$.type` and `$.methodID`. The raw credential
value, API keys, and access and refresh tokens are never selected.
OpenCode does not make network calls for this feature.

### Antigravity CLI

lmtop opens the summaries and UUID-named conversation databases
read-only with a 100 ms busy timeout. It filters `steps` by `step_type`
and selects only `idx` and `metadata`. The wire reader skips unrelated
fields. `step_payload` contains prompts, responses and tool I/O and is
never selected. The summary query reads IDs, workspace URIs and
timestamps. It never selects `title`, `preview` or `raw_summary`.
Only the project basename reaches a session. Doctor additionally counts
run states, killed flags, nesting depths and matching trajectory links.
It does not output trajectory or cascade IDs.

**The generation blob contains the full prompt, tools and messages.**
For a previously unseen model enum, lmtop reads at most one such blob
per run, by primary key. It checks the response ID and enum at
`1.4.7` and `1.4.1`, reads the served model at `1.19` and, when present,
the context window and requested model at `3.6` and `3.28`. The rest
is skipped by length and the borrowed blob is dropped immediately.
A failed match leaves the enum unresolved.

lmtop never opens `antigravity-oauth-token`, `mcp_oauth_tokens.json`,
Antigravity's `history.jsonl`, `brain/`, or the FTS tables. The same
exclusion applies to annotations, implicit context and plugin data.
SQLite may consult its own WAL and shared-memory sidecars for a
consistent read.

For passive exhaustion reporting, lmtop tails recent `log/cli-*.log`
files. It keeps timestamps and reset durations only for individual-quota
HTTP 429 messages. Info-level authentication lines containing account
emails are discarded. Raw log text is never retained, printed, persisted
or included in errors.

## Opt-in live quota (`network_quota` / `--live`)

Disabled by default. When you enable it, and only then:

- For Antigravity, lmtop runs `agy -p /usage --output-format json` with
  inherited environment, null stdin and the home directory as its working
  directory. It reads quota metadata from stdout and discards stderr.
  The child handles Google authentication and writes a log in its own log
  directory. lmtop sends no direct Google request and handles no Google
  credential. The child is killed and reaped on timeout (20 seconds).
- For Codex, lmtop first spawns a short-lived `codex app-server`
  subprocess and asks it for rate limits over JSON-RPC. The CLI
  authenticates itself with its own stored credentials — lmtop reads no
  token at all on this path — and the subprocess is killed once the
  response arrives.
- Only when that is unavailable (or for Claude, always) does lmtop read
  the **access token** the provider's own CLI already stores locally
  (`~/.claude/.credentials.json` → `claudeAiOauth.accessToken`;
  `~/.codex/auth.json` → `tokens.access_token` and `tokens.account_id`).
- The token is used for exactly one thing: the `Authorization` header of a
  GET request to that provider's own usage endpoint
  (`api.anthropic.com/api/oauth/usage`;
  `chatgpt.com/backend-api/codex/usage`). It is never logged, persisted,
  displayed, or sent anywhere else, and nothing else in the credential
  files is read into program state.
- Responses contain only quota percentages, reset times, plan/credit
  metadata — the same numbers the provider's CLI shows in its own status
  screen. Refresh tokens are never touched; tokens are never refreshed or
  modified.
- `--offline` always wins over `network_quota`, whatever the config says.

## What is never done

- **No credential secrets without opt-in.** By default, token material
  from authentication files (`auth.json`, `.credentials.json`, keychains)
  is never read, printed, persisted, uploaded, or logged. OpenCode's
  auth classification above is non-secret metadata, not credential
  material. With `network_quota` enabled, only the token fields listed
  above are read for the single purpose described above.
- **No credential modification.** Codex and Claude authentication files
  are never written to.
- **No network calls by default.** Without `network_quota`/`--live`, zero
  network requests are made. Live collection uses the CLI commands and
  provider usage endpoints listed above. `--offline` guarantees nothing touches the network.
- **No API keys.** Core functionality never asks for one.
- **No telemetry.** Nothing leaves your machine.
- **No transcript copies.** Raw session files are never copied into any
  application database or cache. The one thing lmtop persists (unless
  `history.persist = false`) is its own history file
  (`~/.local/share/lmtop/history.jsonl` or platform equivalent):
  per-minute token totals and quota percentages with provider names and
  timestamps — no session ids, no project names, no content. It never
  leaves your machine and is pruned after `history.retention_days`.
- **No prompt content in errors.** Parse failures are counted, not quoted.
  Diagnostics replace the home directory with `~` and never include file
  contents.
- **No full paths in the UI.** Sessions display only the basename of their
  working directory (e.g. `myproject`), not the full path.

## Logging

Logging is off by default. Setting the diagnostic log environment variable
writes tracing output to the platform cache directory; log messages contain
file names and counters, never session content or credentials.

## Snapshot output

`snapshot --json` emits exactly the normalized domain model: token counts,
model identifiers, session ids, project basenames, quota percentages, and
health states. Review it once (`snapshot --json | less`) if you plan to
pipe it anywhere — it is designed to be safe to share, but it does include
project directory basenames and session ids.
