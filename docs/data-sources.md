# Data sources

Codex CLI 0.x rollouts and Claude Code 2.1.x were checked against live
installations on 2026-07-17. OpenCode v2.3.2 was checked on 2026-11-20
and Antigravity CLI 1.5.21 on 2026-12-01.
Field lists show only what the collectors consume. Conversation content
is never returned to the collectors as parsed data (see `docs/privacy.md`).

## Codex CLI

**Location:** `~/.codex/sessions/YYYY/MM/DD/rollout-<timestamp>-<uuid>.jsonl`
(plus `~/.codex/archived_sessions/` when it exists, deduplicated against the
live copies by session id).

Each line is `{"timestamp": "<RFC3339>", "type": "...", "payload": {...}}`.
Consumed line types:

### `session_meta`

```json
{"type":"session_meta","payload":{
  "id":"<session-uuid>", "timestamp":"<RFC3339>",
  "cwd":"<redacted>", "cli_version":"0.99.0", "source":"cli"}}
```

Used for: session identity, start time, project name (basename of `cwd`
only), CLI version (doctor). `instructions` and git metadata are ignored.

### `turn_context`

```json
{"type":"turn_context","payload":{"model":"gpt-5.6-terra","effort":"high"}}
```

Used for: attributing subsequent token deltas to the correct model,
including mid-session model switches, and showing the latest turn's
reasoning effort in the sessions table and detail popup. Missing, null,
or empty effort values are shown as unavailable; they never inherit a
previous turn's effort. JSON snapshots expose this as `reasoning_effort`.
Claude and Codex SQLite-only sessions show effort as unavailable.

### `event_msg` with `payload.type == "token_count"`

```json
{"type":"event_msg","payload":{"type":"token_count",
  "info":{
    "total_token_usage":{"input_tokens":55239,"cached_input_tokens":37632,
      "output_tokens":483,"reasoning_output_tokens":45,"total_tokens":55722},
    "last_token_usage":{...same shape, per turn...},
    "model_context_window":258400},
  "rate_limits":{
    "primary":{"used_percent":42,"window_minutes":10080,"resets_at":1784516428},
    "secondary":null,
    "credits":null,"plan_type":"plus"}}}
```

Semantics the collector depends on (verified empirically):

- `total_token_usage` is **cumulative per session**; the collector diffs
  consecutive snapshots to get deltas, saturating at zero per category.
- Codex `input_tokens` **includes** `cached_input_tokens`; the domain's
  `input` excludes cached tokens, so the mapping subtracts.
- `total_tokens = input_tokens + output_tokens`; `reasoning_output_tokens`
  is a subset of output.
- **Fork/inheritance heuristic:** in every fresh session observed, the
  first `token_count` has `total_token_usage == last_token_usage`. A first
  counter where they differ means the cumulative total contains inherited
  history (fork/resume) that another file already accounted for; only the
  `last_token_usage` part is counted and the cumulative becomes the
  baseline.
- `rate_limits` is account-level, provider-authoritative data. Windows are
  classified **by `window_minutes`** (240–360 → five-hour, 9000–11500 →
  weekly, else unknown), never by `primary`/`secondary` position — live
  data shows `primary` carrying the *weekly* window with `secondary`
  absent. `resets_at` is unix seconds; an alternative
  `resets_in_seconds` (relative) form is also accepted for older formats.
- `credits` is parsed when present as a number or `{balance: ...}`; on the
  observed plan it is `null`, so this path is fixture-tested only.

### Not used

- `~/.codex/history.jsonl` (prompt history — content, no token data).
- `~/.codex/session_index.jsonl` (index; sessions are discovered directly).
- `auth.json` (never opened; `doctor` reports existence only).
- The `codex app-server` JSON-RPC interface could provide push-based
  account usage; not used in the MVP to stay read-only and process-free.

### Codex state database (`~/.codex/state_N.sqlite`)

Newer Codex CLIs (observed with 0.144.x) run an in-process app-server and
record sessions as rows in a `threads` table — sometimes without writing a
rollout file at all. lmtop opens the highest-numbered `state_N.sqlite`
read-only (100 ms busy timeout, never blocking the CLI's writes) and reads
per thread: `id`, `cwd` (basename only, for the project column), `model`,
cumulative `tokens_used`, `created_at`, `updated_at`. Sessions already
owned by a rollout file are skipped, so nothing is double counted.

Limits of this source, surfaced rather than papered over: `tokens_used`
is a single total with no input/cached/output split (deltas are recorded
as *unattributed* tokens, which count toward totals but never pretend to
have a direction), and the table carries no rate-limit snapshots — quota
freshness still depends on rollout files or `--live`.

`logs_N.sqlite` (tracing output) is not read: it contains log text, not
usage data.

## Claude Code

**Location:** `~/.claude/projects/<project-slug>/<session-uuid>.jsonl`,
plus nested subagent transcripts under
`<slug>/<session-uuid>/subagents/agent-*.jsonl` and workflow-spawned agents
another two levels down (`subagents/workflows/wf_*/agent-*.jsonl`).
Discovery walks the tree recursively — fixed-depth globs silently miss the
workflow tier, which carries real usage.

Each line is a self-describing record. Only `type == "assistant"` lines are
consumed (other types — `user`, `attachment`, `file-history-delta`,
`summary`, etc. — are skipped):

```json
{"type":"assistant","uuid":"...","sessionId":"<session-uuid>",
 "timestamp":"2026-07-17T05:39:15.613Z","cwd":"<redacted>",
 "version":"2.1.212","isSidechain":false,"requestId":"req_...",
 "message":{"id":"msg_...","model":"claude-fable-5",
   "usage":{"input_tokens":2,"cache_creation_input_tokens":21833,
            "cache_read_input_tokens":20546,"output_tokens":681, "...":"..."}}}
```

Semantics the collector depends on (verified empirically):

- Usage is **per API request**, not cumulative.
- Claude Code writes **one line per content block**, repeating the same
  `message.id` and identical `usage` on consecutive lines. Usage is counted
  **once per unique `message.id`** (`requestId`, then line `uuid`, as
  fallbacks). The same global dedup key also collapses forked/resumed
  sessions that inherit history lines, and archived copies.
- Claude `input_tokens` **excludes** cache tokens; `cache_read_input_tokens`
  maps to the domain's cached input, `cache_creation_input_tokens` to
  cache-creation input.
- `model == "<synthetic>"` marks client-generated error placeholders with
  no real API usage; skipped.
- Sidechain lines (`isSidechain: true`, subagent traffic) carry real usage
  and are counted toward the session and week.
- Unknown top-level `usage` keys ending in `_tokens` are preserved in the
  domain's `other` map for forward compatibility.
- `usage.iterations[]`, when non-empty, is the per-turn truth for
  responses that involved multiple server-side turns: the top-level
  counters silently omit the largest turn (verified empirically:
  `top_output == sum(iterations) - max(iterations)` on every multi-turn
  line inspected, an undercount of up to 12x on single messages). For
  single-turn lines `iterations[0]` equals the top level. The collector
  therefore sums `iterations[]` whenever present and falls back to the
  top-level counters otherwise.
- Model ids observed: `claude-fable-5`, `claude-opus-4-8`,
  `claude-sonnet-5`, `claude-haiku-4-5-*`, `<synthetic>`. Normalization
  keeps raw ids and classifies unknown families as `Other`.

### Quota

Claude Code caches its own subscription-quota view in **`~/.claude.json`**
under `cachedUsageUtilization`:

```json
{"cachedUsageUtilization":{"fetchedAtMs":1784075794565,
  "utilization":{
    "five_hour":{"utilization":27,"resets_at":"2026-07-15T02:40:00+00:00"},
    "seven_day":{"utilization":35,"resets_at":"2026-07-20T10:00:00+00:00"},
    "limits":[{"kind":"weekly_scoped","group":"weekly","percent":52,
               "resets_at":"...","scope":{"model":{"display_name":"Fable"}},
               "is_active":true}, "..."]}}}
```

The collector extracts exactly this subtree and nothing else from the file
(which also holds account identifiers and OAuth metadata — never read into
program state):

- `five_hour.utilization` / `seven_day.utilization` → the 5-hour and
  weekly windows (percent + `resets_at`).
- `limits[]` entries **with a model scope** → model-specific limits,
  displayed as e.g. `Weekly (Fable)`. Unscoped entries duplicate the named
  windows and are skipped.
- `fetchedAtMs` → the snapshot's capture time. This is a **cache** that
  Claude Code refreshes while in use; the dashboard shows its age and
  refuses burn projections from stale samples.

If `~/.claude.json` is absent the `provider_quota` and `reset_times`
capabilities are not declared and the UI shows quota as unavailable —
unless the live collector below is enabled.
Claude exposes no local credit balance, so `credits` is never declared.

### Not used

- `settings.json`, `.credentials.json` (presence of the credentials file
  is reported by `doctor`; contents are never read), `stats-cache.json`
  (Claude Code's own all-time totals; useful only as a manual cross-check).
- Everything in `~/.claude.json` other than `cachedUsageUtilization`.
- Sidechain agent transcripts beyond their usage fields.

## OpenCode

**Location:** an explicit `[providers.opencode].db_path` overrides
discovery. Otherwise lmtop checks `$XDG_DATA_HOME/opencode/opencode.db`
(if set to an absolute path), then `~/.local/share/opencode/opencode.db`.
Linux/XDG was tested. The macOS fallback
`~/Library/Application Support/opencode/opencode.db` and Windows fallback
`%LOCALAPPDATA%\opencode\opencode.db` are best effort and **unverified**.
Legacy JSON storage is not read.

The SQLite database is opened read-only with a 100 ms busy timeout.
Verified schema: OpenCode **v2.3.2**, migration
`20261116213417_automation_active_index`. Missing required tables or
columns make OpenCode usage unavailable; corrupt or locked databases
degrade OpenCode health without stopping lmtop. `doctor` shows the
redacted database path, OpenCode version, and latest migration when known.

### Sessions and messages

From `session_v2`, lmtop consumes the session ID, parent ID, working
directory basename, creation/update timestamps (milliseconds), and
session counters for reconciliation. Version and archive time are
diagnostic fields. Archived usage still counts, and child sessions roll
up to the root.

From `session_message`, only assistant rows are used. lmtop reads the
message and session IDs, creation/update timestamps, and these JSON paths
via SQL `json_extract`:

| Paths | Use |
|---|---|
| `$.model.providerID`, `$.model.id`, `$.model.variant` | Upstream, model, and reasoning effort |
| `$.time.completed`, `$.finish` | Event time and completion/error eligibility |
| `$.tokens.input`, `$.tokens.output`, `$.tokens.reasoning`, `$.tokens.cache.read`, `$.tokens.cache.write` | Per-message token usage |

- A message counts once it has a completion timestamp and recorded usage.
  Errors with tokens count; errors with no recorded tokens are reported in
  `doctor`. Later token increases are added as deltas, not duplicate turns.
- `input` excludes cache reads and writes. lmtop's `output` is OpenCode's
  `output + reasoning`; reasoning is also shown as an informational subset,
  not added again to the total. The mapping was matched against Claude
  Code transcripts (`405 + 222 = 627` output tokens). The maintainer also
  reports checking a `gpt-6.2-sol` turn against raw OpenAI response usage;
  this does not independently verify every upstream. Unknown token paths
  are not collected.
- `claude-agent` is skipped by default because its usage already appears
  in Claude Code transcripts. The rule applies per message, not per
  session. Direct Anthropic API traffic through OpenCode is not mirrored
  by Claude Code and is counted under OpenCode.
- The latest counted message supplies the model, upstream, and any
  recognized effort (`minimal`, `low`, `medium`, `high`, `xhigh`).
  Context tokens are input plus cache reads and writes on that turn.
  Context limits are **unavailable**; no window size is inferred.

### Auxiliary calls and quota

Session counters sometimes exceed the sum of all completed messages in
the session. For each token category, a positive difference is included
at the session update time under **auxiliary (model unknown)** only if
all assistant upstreams are known and counted. A skipped or unknown
upstream withholds the residual. `doctor` separates counted and withheld
auxiliary tokens; a visible session shows its withheld total in the detail
popup. These are observed token totals, not cost or quota estimates.

OpenCode has no quota of its own. If observed upstream traffic and local
auth metadata indicate a shared plan, the quota area points to Codex for
ChatGPT or to Claude for Anthropic OAuth. The pointer does not prove
which plan paid for an individual turn. No quota percentages or session
tokens are moved between providers. `--live` refreshes the plan's own
Codex or Claude panel, not OpenCode.

## Antigravity CLI

Verified on Linux with `agy` **1.5.21** on 2026-12-01. Each row below
is one fresh `agy -p "reply ok" --model … --output-format json` turn.
The CLI and an independent wire decode of the new step agreed exactly.

| Requested model | Step enum | Served ID (`1.19`) | Input (2) | Output (3) | Thinking (9) | Cache read (5) |
|---|---:|---|---:|---:|---:|---:|
| `gemini-4-neon-low` | 1534 | `gemini-4-neon` | 15,120 | 18 | 16 | 0 |
| `gemini-4-carbon-low` | 1438 | `gemini-4-carbon` | 15,105 | 5 | 0 | 0 |
| `gemini-4-hydrogen-low` | 1527 | `gemini-4-hydrogen` | 15,813 | 20 | 18 | 0 |
| `gemini-pro-orchestrator-argon` | 1427 | `gemini-4-carbon` | 16,065 | 129 | 124 | 0 |

The last turn recorded `gemini-4-carbon-high` as its request ID
(`3.28`). Both model fields identify Carbon. A served Argon ID and a
multi-generation planner/executor handoff remain unverified. Historical
rows confirmed 1532 = `gemini-4-neon`, 1402 = `claude-opus-5-5-high`
and 1404 = `claude-sonnet-5-5-medium`. The step reference at `20.3`
located each matching generation, including nonzero generation indices.

### Local conversation data

On Linux the default directory is `~/.gemini/antigravity-cli`.
`providers.antigravity.data_dir` overrides it. The same home-relative
layout is used on macOS and Windows, where it remains unverified.

| Source | Fields consumed | Use |
|---|---|---|
| `conversation_summaries.db`, `conversation_summaries` | `conversation_id`, `parent_conversation_id`, `workspace_uris`, `last_modified_time`, `last_user_input_time` | Root session, first file URI's basename, retention cutoff and fallback activity time |
| `conversations/<uuid>.db`, `steps` | `idx`, `metadata` where `step_type = 15` | Timestamped response accounting |
| Same database, `gen_metadata` | `data` for one `idx` on first encounter with an unrecognized enum | Verify response and model identity, extract served ID, optional request effort and context window |

Doctor also reads `status`, `killed` and `nesting_depth` from the
summaries. In retained conversation files it counts `trajectory_meta`
IDs and checks whether their `cascade_id` matches the conversation.
Only aggregate counts appear in diagnostics.

The collector opens SQLite read-only with a 100 ms busy timeout. The
database and WAL modification times and sizes gate incremental reads.
When steps grow, the collector revisits the last response or the first
pending response. Compaction replays rows against the conversation's
response-ID ledger. Each category contributes only its positive delta.
An unreadable file or unrecognized wire layout appears in collector
health and `doctor`. Other readable conversations still contribute.
Responses older than the retention horizon age out of the ledger.

| Step metadata path | Wire value | Accounting |
|---|---|---|
| `1.1`, `1.2` | seconds, nanoseconds | UTC event time |
| `9.1`, `9.7` | enum, opaque response ID | Model and deduplication |
| `9.2` | input | Uncached input |
| `9.5` | cache read | Cached input, zero when absent |
| `9.3` | output | Includes thinking |
| `9.9`, `9.10` | thinking, visible output | Thinking is an informational subset of output |
| `9.6` | upstream enum | 24 = Google, 26 = Anthropic. Other values keep their number |
| `20.3` | generation index | Omitted zero inside a present reference identifies row 0 |

A turn contributes `9.2 + 9.5 + 9.3` to the total. Cache writes are
unreported and contribute zero. Unknown varint counters in fields 2–20
are retained as `agy_field_<n>` outside the total. Child conversations
roll up to their root. The latest counted response supplies the session
model, upstream and context input. Claude Opus and Sonnet turns inside
Antigravity stay on the Google plan.

A model lookup checks the generation's `1.4.7` response ID and `1.4.1`
enum before accepting `1.19` as the served model. `3.6` gives the
context window when present. The verified ID and available window are
cached by enum. Request effort from `3.28` belongs only to that
response. Subsequent responses can still report effort via a suffix in
the served ID. Missing effort or context window stays unavailable.
Unresolved enums appear as `agy-model-<n>`. The collector never scans
generation blobs to fill gaps. The missing-usage diagnostic covers
response steps only.

### Antigravity plan quota

The optional probe runs `agy -p /usage --output-format json` at most
once per 300 seconds in a running collector. Each tested probe reported
zero turns and zero tokens. Each `line` or `snapshot` invocation starts
a new collector. The CLI authenticates itself and writes its own log.

The group and bucket names in `command.data.groups[].buckets[]`
identify weekly and five-hour windows. Gemini tiers share the Gemini
group. Claude and GPT share a second group. Unknown groups and window
names remain visible. The JSON snapshot expresses the provider's
`remaining_fraction` as `used_percent = (1 − remaining_fraction) × 100`.
The dedicated view truncates remaining percentages to whole numbers to
match the CLI text command. It shows the epoch reset sentinel as
“no reset pending” for an untouched bucket. API-key sign-in (exit 2)
has no plan quota. A failed refresh keeps the previous readings with
their capture time and a stale flag. Each bucket has its own trend,
projection and scoped alerts.

### Passive 429 signal

The newest exhaustion in the last seven days is shown even offline.
lmtop tails regular `log/cli-YYYYMMDD_HHMMSS.log` files, matching
`ResourceExhausted, HTTP 429`, `Individual quota reached` and an
explicit reset duration. The filename dates the local glog timestamp,
including December-to-January rollover. Ambiguous local times are skipped.

On 2026-11-25 the CLI logged the same exhaustion twice, milliseconds
apart at 19:44:21 JST, with a reset in 4h35m16s. These give one
historical event and an approximate reset of 00:19:37 the next day.
The event has no percentage. Its scope stays “a group” unless exactly
one fresh, exhausted live group reports the corresponding reset.
`doctor` reports the seven-day count and the latest hit.

## Live quota (opt-in, `network_quota = true` / `--live`)

For Codex, live quota is fetched by asking the Codex CLI itself first:
lmtop spawns a short-lived `codex app-server` subprocess (JSON-RPC over
stdio) and calls `account/rateLimits/read` — the same call behind the
usage block in Codex's own status panel, so the numbers match it exactly
(used percent, window duration, reset time, credits). The subprocess
authenticates with its own stored credentials; lmtop reads no token on
this path. It is killed as soon as the response arrives. This became the
primary route when the HTTP usage endpoint's bot protection started
challenging third-party TLS fingerprints outright (`cf-mitigated:
challenge`, verified 2026-07-17) — impersonating a browser would be an
arms race; asking the CLI is not.

The direct HTTP endpoints below remain as fallbacks (for Codex, only
when the `codex` binary is unavailable).

## Live quota endpoints (fallback)

The file-based sources above update only while the CLI runs *on this
machine* — usage from another device, or simply time passing, is invisible
to them, and a cached window can even outlive its own reset. The opt-in
live collector closes that gap by querying the endpoint each CLI's own
status screen uses, authenticated with the token that CLI already stores
(verified 2026-07-17):

- **Claude:** `GET https://api.anthropic.com/api/oauth/usage` with the
  OAuth token from `~/.claude/.credentials.json` and header
  `anthropic-beta: oauth-2025-04-20`. The response body is exactly the
  `utilization` subtree cached in `~/.claude.json`, so it flows through
  the same parser. Fetched at most once per minute.
- **Codex:** `GET https://chatgpt.com/backend-api/codex/usage` with the
  token and `chatgpt-account-id` from `~/.codex/auth.json`. Response
  carries `rate_limit.primary_window` / `secondary_window`
  (`used_percent`, `limit_window_seconds`, `reset_at`) plus
  `credits.balance`; it is normalized into the rollout `rate_limits`
  shape and ingested through the same path. Fetched at most once per
  five minutes — the endpoint sits behind bot protection that answers
  403 to clients it dislikes or that poll too fast. (It also rejects
  rustls and curl TLS fingerprints outright, which is why lmtop uses
  native-tls/OpenSSL, the same stack as the Codex CLI itself.)

A failed live fetch degrades to the file-based sources and says so in the
collector health line; expired tokens are reported ("run Claude Code /
Codex to refresh"), never refreshed by lmtop. See `docs/privacy.md` for
the exact credential-handling contract.

## Freshness caveat

The default collectors are file-based: quota snapshots and token counts
are only as fresh as the most recent agent activity on this machine. The
dashboard surfaces this — quota lines older than 10 minutes carry an age
marker, burn/exhaustion projections are suppressed entirely when the
newest quota sample is older than 30 minutes rather than extrapolating
stale trends, and a window whose reported reset time has already passed
is rendered as *stale* (the percentage describes a finished window, not
the current one). Successful live probes refresh quota independently of local token activity.

## Schema drift

Provider storage formats can change between CLI versions. The
collectors parse defensively (missing fields degrade to "unknown", never
panic), count parse errors into collector health, and unknown quota-window
durations render as unknown windows instead of being force-fitted into the
five-hour/weekly buckets. OpenCode fingerprints its SQLite schema before
reading usage rather than partially parsing an unsupported schema.
