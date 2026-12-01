# PRD: Antigravity collector (Gemini 4 Neon, Carbon, Hydrogen, Argon)

| | |
|---|---|
| **Status** | Verified on Linux with agy 1.5.21 (see §15 and docs/data-sources.md) |
| **Author** | Edward Wijaya |
| **Date** | 2026-12-01 |
| **Target version** | lmtop 0.5.0 (minor bump: new provider + new model families) |
| **Verified against** | Antigravity CLI `agy` 1.5.21 (`~/.local/bin/agy`), consumer sign-in, 28 local conversations (2026-11-23 → 2026-12-01), 1,219 generations |

---

## 1. Summary

lmtop watches Codex CLI, Claude Code and OpenCode. Google's
**Antigravity CLI** (`agy`) is a fourth coding agent. It runs the
Gemini 4 model line: **Neon**, **Carbon**, **Hydrogen**, and the
**Orchestrator** planners (Neon, Carbon, **Argon**). It also runs Claude
Opus 5.5 and Sonnet 5.5 on Google's quota. None of this usage is visible
to lmtop today.

This PRD adds a read-only **Antigravity collector** with two parts:

1. **Observed tokens.** Read `agy`'s per-conversation SQLite files and
   decode the per-generation usage record (input, cache read, output,
   thinking, model). This feeds sessions, calendar-week totals, model
   breakdown and rate history.
2. **Quota (opt-in).** Run `agy -p /usage --output-format json`. It
   returns Google's own weekly and 5-hour *remaining fractions* for the
   "Gemini Models" group and the "Claude and GPT models" group, with
   reset times. lmtop shows these as the Antigravity quota bars.

It also adds model families so Neon, Carbon, Hydrogen and Argon each get
their own name, color and breakdown row instead of falling into `Other`.

## 2. Problem

### 2.1 What is broken today

| What happens | Where it is recorded | Visible in lmtop? |
|---|---|---|
| Gemini 4 Neon / Carbon / Hydrogen turns in `agy` | `~/.gemini/antigravity-cli/conversations/<uuid>.db` | ❌ |
| Orchestrator (Neon / Carbon / Argon planner + executor) turns | same | ❌ |
| Claude Opus 5.5 / Sonnet 5.5 turns **inside `agy`** | same (Google bills them, not Anthropic) | ❌, and they are **not** in `~/.claude/projects` |
| Antigravity weekly and 5-hour quota | only on Google's side; `agy /usage` shows it | ❌ |
| Quota exhaustion (`HTTP 429 … Individual quota reached … Resets in 4h35m16s`) | `~/.gemini/antigravity-cli/log/cli-*.log` | ❌ |

Observed on this machine (2026-12-01): 1,168 Gemini 4 Neon generations,
42 Claude Opus 5.5 (High) generations, 2 Claude Sonnet 5.5 (Medium)
generations, plus 7 generations with no usage record. Also one hit of the
weekly-group 429 on 2026-11-25. All of it is missing from lmtop.

### 2.2 Why it matters

- **Capacity planning is blind to a whole plan.** `/usage` currently
  reads Gemini weekly 90 % remaining and 5-hour **61 %** remaining. A
  user who hits the 5-hour wall mid-task gets no warning from lmtop.
- **Model-mix views are wrong.** Week totals and breakdowns omit every
  Antigravity token, and nothing on screen says so. That breaks the "surface
  the gap" working agreement.
- **Claude-via-Antigravity is a trap.** It looks like Claude usage but
  draws on the *Antigravity* "Claude and GPT models" quota, not the
  Anthropic subscription that the Claude panel tracks. It must not be
  folded into the Claude panel (§5).

## 3. Goals and non-goals

### Goals

- **G1.** Every completed `agy` generation with a usage record appears
  in the observed-token views: sessions table, calendar week, model
  breakdown, rate chart, `snapshot --json`, `line`.
- **G2.** Neon, Carbon, Hydrogen and Argon each show as their own model
  family with a stable display name and color. Effort suffixes (`-low`
  … `-xhigh`) become `reasoning_effort` and are not part of the model
  name.
- **G3.** Token semantics match `src/domain/tokens.rs` exactly (§6.4),
  and a test pins them.
- **G4.** With `network_quota` / `--live` on, Antigravity quota shows as
  provider-reported windows (weekly + 5h, per model group) with reset
  times, burn trend and alerts, the same way Codex and Claude windows do.
- **G5.** Read-only and non-blocking. The collector never writes to
  `agy` state, never reads `agy`'s OAuth token, never parses prompt or
  response text, and degrades to *unavailable* on format drift instead
  of guessing.
- **G6.** The same health, capability, `doctor` and config surface as
  the other collectors.

### Non-goals

- **Converting tokens to quota or back.** `/usage` says it directly:
  "Quota is consumed proportionally to the cost of the tokens." The
  weights are not published. lmtop shows the provider's fraction and the
  observed tokens side by side and never derives one from the other.
- **Calling Google's quota API directly.** `agy` talks to an internal
  `v1internal:retrieveUserQuotaSummary` endpoint with the token in
  `~/.gemini/antigravity-cli/antigravity-oauth-token`. lmtop will not
  read that token or call an undocumented internal API (§7.2 has the
  rationale).
- **Cost / AI credits.** `agy` has `/credits`. Same stance as the
  README: cost is not implemented. Deferred (Q5).
- **Gemini CLI (`~/.gemini/tmp`, `gemini` binary), the Antigravity IDE,
  `GEMINI_API_KEY` sessions' AI Studio billing, remote agents
  (`--remote-agent`).** Only local `agy` conversations are in scope. API-key
  sessions still have token records and are counted; they just have no
  quota (§7.3).
- **Writing to `agy`, the ACP server, or the remote-control daemon.**

## 4. Users and scenarios

- **S1. Gemini-heavy day.** Edward codes in `agy` on Neon (High) and
  wants to see the 5-hour window's remaining fraction and projected
  exhaustion next to Claude's and Codex's, in the Planner view.
- **S2. Orchestrator run.** A Carbon (or Argon) planner hands execution
  to Hydrogen. Both models' tokens show in one session, split by model in
  the breakdown.
- **S3. Claude inside `agy`.** Opus 5.5 turns in `agy` show under
  Antigravity, against the "Claude and GPT models" quota group. The
  Claude panel's numbers do not change.
- **S4. Subagents.** `agy` subagents (e.g. `gemini-4-hydrogen-tiered-high`,
  `gemini-3.5-flash-lite`) write their own conversation file. Their usage
  rolls into the parent session.
- **S5. `agy` not installed.** Collector reports *unavailable* ("no
  Antigravity CLI data found"). No errors, no empty-panel noise.
- **S6. Quota exhausted.** After a 429, lmtop shows the group as
  exhausted with the reset countdown, even without `--live` (P2, §7.4).

## 5. Key product decisions

**D1. Antigravity is its own provider.** `Provider::Antigravity`
(serde `"antigravity"`, display `"Antigravity"`). It is an agent product
with its own quota, so it matches the definition in `src/domain/mod.rs`.

**D2. Claude models used inside `agy` stay under Antigravity.** They are
billed to Google's "Claude and GPT models" quota group, not the
Anthropic plan, and they never appear in Claude Code transcripts. So
there is **no double counting and no `SharedPlan` pointer**. The model
breakdown still shows them as Opus / Sonnet (existing families), so the
model mix is honest across providers.

**D3. Gemini model families are new `ModelFamily` variants**, not
`Other`:

| `ModelFamily` | Label | Matches raw ids containing |
|---|---|---|
| `GeminiNeon` | `Neon` | `neon` |
| `GeminiCarbon` | `Carbon` | `carbon`, **and** bare `gemini-pro-orchestrator` (that id *is* Orchestrator (Carbon), observed in `agy models`) |
| `GeminiHydrogen` | `Hydrogen` | `hydrogen` |
| `GeminiArgon` | `Argon` | `argon` |
| `Gemini` | `Gemini` | any other `gemini-*` (e.g. `gemini-3.5-flash-lite`, `gemini-3.8-flash`) |

Rejected: one `Gemini` family. The user-facing point of this feature is
telling the four tiers apart, and Claude already gets per-tier families
(Fable / Opus / Sonnet / Haiku).

**D4. Quota comes from `agy` itself, not from lmtop holding a Google
token.** See §7.2.

## 6. Data source specification (observed tokens)

### 6.1 Location and discovery

1. `providers.antigravity.data_dir`, if configured.
2. `~/.gemini/antigravity-cli` (Linux, observed). No verified
   environment override was found. Use the explicit path for other layouts.

> **Verify before release:** macOS path (expected the same
> `~/.gemini/antigravity-cli`). Windows best effort:
> `%USERPROFILE%\.gemini\antigravity-cli`.

Files read, and nothing else:

| Path | Read for |
|---|---|
| `conversations/<uuid>.db` (one SQLite file per conversation, incl. subagents) | usage, timestamps, model |
| `conversation_summaries.db` | session metadata: workspace, parent, timestamps |
| `log/cli-*.log` (P2 only) | 429 quota-exhausted lines (§7.4) |

**Never read:** `antigravity-oauth-token`, `mcp_oauth_tokens.json`,
`history.jsonl` (prompt text), `brain/` (transcripts, 579 MB here),
`annotations/`, `implicit/`, `plugin_data/`, `conversations_fts*`
tables (full-text prompt and response index).

Only files whose stem is a UUID and whose extension is exactly `.db` are
scanned. That excludes the backups `agy conversations compact` keeps, and
WAL/SHM side files (§13).

Open every SQLite file exactly like `codex_db.rs`:
`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, `busy_timeout(100 ms)`.
Every failure degrades that file to *skipped* (counted in `doctor`),
never a panic, never a wait on `agy`'s write lock.

### 6.2 SQLite tables consumed

**`conversation_summaries.db` → `conversation_summaries`** (one row per
conversation)

| Column | Use |
|---|---|
| `conversation_id` | session id; matches the `.db` file stem |
| `parent_conversation_id`, `nesting_depth` | roll subagents into their root (§6.6) |
| `workspace_uris` | project = basename of the first `file://` URI (`store::project_name`) |
| `last_modified_time`, `last_user_input_time` | fallback `last_activity`; cheap change detection |
| `killed`, `status` | diagnostics only |

`title`, `preview` and `raw_summary` hold conversation text and are
**never selected**.

**`conversations/<uuid>.db` → `steps`**

| Column | Use |
|---|---|
| `idx` | step index (ledger key part) |
| `step_type` | only `15` (model response step) carries usage; filter `WHERE step_type = 15` in SQL |
| `metadata` | protobuf, **small** (≈190–1,800 B). Holds timestamps and the usage record (§6.3) |

`step_payload`, `render_info`, `task_details`, `error_details` and
`permissions` hold content and are **never selected**.

**`conversations/<uuid>.db` → `gen_metadata`**: one row per
generation. Its blob is **large (≈118 KB) and contains the full system
prompt, tools and messages**. It is read only to resolve model names
(§6.5), never on the hot path.

**`trajectory_meta`**: `trajectory_id`, `cascade_id`. Diagnostics only.

### 6.3 Protobuf layout (reverse-engineered, verified)

There is no published `.proto`. Field numbers were found by
wire-decoding every row on this machine and cross-checking against
known values. lmtop ships a **minimal wire-format walker** (~100 lines,
no new dependency). It descends only into the field paths below and
skips every other length-delimited field without decoding it. It never
turns bytes into strings except the model-id field.

`steps.metadata` (step_type 15):

| Path | Type | Meaning |
|---|---|---|
| `1.1` / `1.2` | varint | created at: unix seconds / nanos → **event timestamp** |
| `7.1` / `8.1` | varint | later timestamps (likely first-token / completed). Not used in v1 |
| `9` | message | **usage record** (`ModelUsage`, same shape as `gen_metadata` `1.4`) |
| `9.7` | string | response id → **dedup key** and join key to `gen_metadata` |
| `11` | varint | model enum (same as `9.1`) |
| `20.3` | varint | generation index inside the step reference, zero when omitted inside a present field 20. Direct key for a single model lookup |

`ModelUsage` (at `steps.metadata` `9` and `gen_metadata` `1.4`):

| Field | Meaning | Evidence |
|---|---|---|
| `1` | model enum (`1532` = gemini-4-neon, `1402` = claude-opus-5-5-high, `1404` = claude-sonnet-5-5-medium) | constant per model across 1,212 rows |
| `2` | **input tokens, excluding cache** | see identity below |
| `3` | **output tokens, including thinking** | `3 = 9 + 10` on every Gemini row (873 + 254 = 1127; 3109 + 1952 = 5061; 6036 + 26285 = 32321) |
| `5` | cache-read tokens | absent on first turn of a conversation |
| `6` | API provider enum (`24` Google, `26` Anthropic) | constant per vendor |
| `7` | response id | equals step `9.7` |
| `9` | thinking tokens | absent on Claude rows |
| `10` | response (visible) tokens | Claude rows: `3 = 10` |

**Input excludes cache, verified by context growth.** In conversation
`277e6228…`, each turn's cache read is exactly the previous turn's
`input + cache_read` plus 1:
13,208 → 13,209; 13,209 + 4,246 = 17,455 → 17,456; 17,456 + 4,627 =
22,083 → 22,084. If `input` already contained the cache, the sums would
double. The same pattern holds in every multi-turn conversation.

`gen_metadata.data`:

| Path | Meaning |
|---|---|
| `1.4` | `ModelUsage` (identical values to the matching step) |
| `1.19` | **model id actually served**, e.g. `gemini-4-neon`, `claude-opus-5-5-high`. Changes per generation when the user switches models mid-conversation (observed in `4997768b…`) |
| `3.28` | model id *requested*, with effort, e.g. `gemini-4-neon-high`. Present on 25 of 1,219 rows only |
| `3.6` | context window (`262144` for Neon) |

The generation table has only `idx`, `data` and `size`. Use the step's
`20.3` to read one primary-key row, then require both response ID
(`9.7 = 1.4.7`) and enum to match. All six initial enum lookups
(including a historical nonzero index) and the Neon Low lookup matched.
The accounting source is exclusively step type 15, as in §13.1.
Unmatched generation blobs cannot be inspected under §10. Doctor counts
response **steps** without usage. The historical seven generation-only
records cannot be classified by this collector.

Four single-turn CLI checks completed on 2026-12-01. All four matched
fields 2/3/9/5 exactly. See the table in `docs/data-sources.md`.


### 6.4 Token semantics → domain

| `TokenCounts` field | From `ModelUsage` |
|---|---|
| `input` | `2` |
| `cached_input` | `5` (0 when absent) |
| `cache_creation` | **0, not reported.** Claude-via-`agy` rows have no cache-write field. `doctor` says so; it is not guessed |
| `output` | `3` (already includes thinking) |
| `reasoning` | `9` (informational subset of `output`; 0 when absent) |
| `unattributed` | 0 |
| `other` | any unknown *varint* field number inside `ModelUsage` in the range 2–20 not listed above, keyed `agy_field_<n>`, kept for forward compatibility (shown in `doctor`, not in totals) |

Getting `output` wrong matters. Adding `9` on top of `3` would
double-count thinking. On one observed Neon turn, 7,205 of 7,453 output
tokens (97 %) were thinking, so the error would nearly double that
turn's output. A unit test pins this.

### 6.5 Model resolution

The step row has only the numeric model enum. The display name comes
from `gen_metadata` `1.19`:

1. Seed table of verified enums: `1532 → gemini-4-neon`,
   `1402 → claude-opus-5-5-high`, `1404 → claude-sonnet-5-5-medium`.
2. When a step has an enum not in the table, read the **one**
   `gen_metadata` row with the same response id, extract `1.19` (and
   `3.6`, `3.28` if present), drop the blob, and cache
   `enum → (model id, context window)` in memory for the rest of the run.
3. If that fails, the model is `agy-model-<enum>` under `ModelFamily::Other`,
   visible in the breakdown. It is never guessed from the plan or from
   neighbouring turns.

Normalization of raw ids (`ModelIdentity::normalize`):

- Strip a trailing effort suffix `-(low|medium|high|xhigh|max)` →
  `reasoning_effort` candidate.
- Strip `-tiered` (subagent routing variant).
- `gemini-4-neon` → display **`Neon 4`**, family `GeminiNeon`. Same
  pattern for Carbon / Hydrogen.
- `gemini-pro-orchestrator-argon` → **`Argon (Orchestrator)`**,
  `GeminiArgon`. `gemini-pro-orchestrator-neon` → `Neon (Orchestrator)`.
  Bare `gemini-pro-orchestrator` → `Carbon (Orchestrator)`,
  `GeminiCarbon`.
- `claude-opus-5-5-high` → existing Claude path → `Opus 5.5`, effort
  `high`.
- Raw id is always preserved in `ModelIdentity.raw`.

The Argon verification turn recorded `gemini-4-carbon` at `1.19`
and `gemini-4-carbon-high` at `3.28`. Display the served model. These
fields carry no Argon identifier from which to derive a badge. Request
effort from a lookup describes only that response and is never cached
as effort for other responses.


### 6.6 Session mapping

| `SessionUsage` field | Source |
|---|---|
| `provider` | `Provider::Antigravity` |
| `id` | root conversation id |
| `model` | model of the latest counted generation |
| `reasoning_effort` | effort suffix of `3.28` / `1.19` for that generation when present, else *unavailable* (never inherited from earlier turns) |
| `project` | basename of the first `workspace_uris` entry |
| `started_at` | earliest step `1.1` |
| `last_activity` | latest counted step `1.1`, else `last_modified_time` |
| `tokens`, `tokens_by_model` | sum of counted generations |
| `context_tokens` | latest generation: `input + cached_input` |
| `context_window` | `gen_metadata` `3.6` when resolved for that model, else *unavailable* |
| `upstream` (existing field) | `"google"` / `"anthropic"` from `ModelUsage.6` (`24` / `26`; unknown → raw number) |

**Subagents** (`parent_conversation_id` non-empty): their generations
are attributed to the root conversation, matching Claude subagent and
OpenCode child-session handling. 1 subagent conversation locally.

### 6.7 Incremental scanning

- **File gate:** per conversation file, remember `(mtime, size)` of the
  `.db` *and* its `-wal`. Unchanged → skip without opening. On this
  machine that skips 27 of 28 files on a typical refresh.
- **Window:** files whose `last_modified_time` (from the summaries DB)
  is older than `retention_cutoff` are not opened.
- **Query:** `SELECT idx, metadata FROM steps WHERE step_type = 15 AND
  idx > ?`. The last seen `idx` per conversation is the cursor. Steps are
  append-only by index.
- **Ledger:** `HashMap<(conversation_id, response_id), TokenCounts>`. A
  generation seen again with different numbers records only
  `saturating_delta`. Compaction rewrites (`agy conversations compact`)
  therefore produce no double counts.
- **Cursor reset:** if a file's step count shrinks (compaction or
  `conversations clean`), reset that file's cursor to 0 and rely on the
  ledger.
- Ledger entries older than the retention cutoff are trimmed with
  `UsageStore::trim`.

## 7. Quota

### 7.1 Source: `agy -p /usage --output-format json`

Verified output (2026-12-01, trimmed):

```json
{"status":"SUCCESS","usage":{"input_tokens":0,"output_tokens":0,...},
 "command":{"name":"usage","data":{"groups":[
  {"name":"Gemini Models",
   "description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen, Orchestrator (Neon), Orchestrator (Carbon), Orchestrator (Argon)",
   "buckets":[
    {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.9025,"reset_time":"2026-12-08T08:46:57Z"},
    {"id":"gemini-5h","window":"5h","remaining_fraction":0.6132,"reset_time":"2026-12-01T13:46:57Z"}]},
  {"name":"Claude and GPT models",
   "description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
   "buckets":[
    {"id":"3p-weekly","window":"weekly","remaining_fraction":0.9809,"reset_time":"2026-12-04T00:44:53Z"},
    {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}
```

Facts this gives us:

- **All four tiers share one quota.** Neon, Carbon, Hydrogen and every
  Orchestrator (incl. Argon) draw on the "Gemini Models" group. There is
  no per-tier quota to show, and lmtop will not invent one.
- The probe costs **zero tokens** (`usage` all zero, `num_turns: 0`).
- `reset_time = 1970-01-01T00:00:00Z` with `remaining_fraction = 1`
  means "nothing used, no reset pending". Map to `resets_at: None`.
  **Never render 1970.**

Mapping to `QuotaWindow`:

| `QuotaWindow` | From bucket |
|---|---|
| `kind` | `window`: `"weekly"` → `Weekly`, `"5h"` → `FiveHour`, else `Unknown` (shown as such) |
| `used_percent` | `(1 − remaining_fraction) × 100`. This is a unit flip of the provider's own number, not a token conversion |
| `window_minutes` | 10080 / 300 for known windows, else `None` |
| `resets_at` | `reset_time`, `None` for the epoch sentinel |
| `scope` | group name, shortened: `Gemini` / `Claude & GPT` (raw name kept in `doctor`) |
| `captured_at` | probe completion time |
| burn / projection / confidence | existing trend code |

On 1.5.21 the text command truncates remaining percentages (0.89813…
prints as 89%). Dedicated quota rows follow that convention. JSON and
trend calculations retain the provider fraction's precision.

Unknown groups or buckets (e.g. a future "GPT models" split) become
extra windows with their raw names. They are never dropped.

### 7.2 Why shell out to `agy` instead of calling the API

| Option | Verdict |
|---|---|
| **A. `agy -p /usage --output-format json`** | **Chosen.** Documented user-facing command with stable JSON. lmtop never touches Google credentials. `agy` handles token refresh, enterprise/ADC auth and plan changes |
| B. Call `cloudcode-pa…/v1internal:retrieveUserQuotaSummary` with the token from `antigravity-oauth-token` | Rejected. Internal, undocumented RPC. lmtop would have to read and refresh a Google OAuth token, which widens the privacy surface |
| C. Local language-server RPC (`exa.language_server_pb…/RetrieveUserQuotaSummary`) | Rejected. Only exists while an `agy` session runs. No discovery file (`daemon/` is empty) |

Costs of option A, measured: **4.2 s wall, ~260 MB RSS** per probe, and
`agy` writes one new `log/cli-*.log` file per run. Hence:

- **Opt-in**, consistent with the other providers: runs only with
  `providers.antigravity.network_quota = true` or `--live`.
  `--offline` always wins. It *is* a network call, just made by `agy`.
- **Interval 300 s** (`ANTIGRAVITY_FETCH_INTERVAL_SECS`), on the
  collector's blocking task, `timeout 20 s`. Kill the child on timeout.
- Spawn with `stdin = null`, `cwd = $HOME` (so it never picks up a
  project's `GEMINI.md` or workspace settings), env passthrough only.
- Exit code `2` = "no account quota" (`GEMINI_API_KEY` sessions,
  documented in the `agy` changelog) → quota *unavailable: API-key
  sign-in has no plan quota*, not an error.
- Non-zero exit, timeout, `status != "SUCCESS"` or JSON drift → keep the
  last good windows marked **stale**, health *degraded* with the reason.
- `agy` binary discovery: `providers.antigravity.agy_path`, else `agy`
  on `PATH`, else `~/.local/bin/agy`.

### 7.3 Without `--live`

There is no local quota cache, unlike Claude Code and Codex. Without the
probe, quota renders **"unavailable (enable `--live` for Antigravity
quota)"**. It does not show 0 % or 100 %.

### 7.4 Passive exhaustion signal (P2)

`agy` logs quota hits:

```
E1125 19:44:21.313008 … transport error (ResourceExhausted, HTTP 429): Individual quota reached. … Resets in 4h35m16s.
```

On 1.5.21 the two entries at 19:44:21.313008 and 19:44:21.315763
on 2026-11-25 describe the same 4h35m16s reset. Coalesce hits with
identical event and reset times at whole-second resolution. Dates in
`cli-YYYYMMDD_HHMMSS.log` and the glog prefixes use local time.

Tail only the newest `log/cli-*.log` files modified in the last 7 days.
Keep only lines matching `ResourceExhausted, HTTP 429` and extract the
timestamp and `Resets in <dur>`. Show *"quota reached at 19:44,
resets ≈ 00:19 (from agy log)"* with stale styling. This does not say
which group was hit, so it says "a group" unless `--live` data
identifies it. The logs also contain the account email
(`applyAuthResult: email=…`). Those lines are never matched or kept.

## 8. Product surface

### 8.1 Provider plumbing

- `Provider::Antigravity` (`"antigravity"`), added to `ALL`,
  `display_name`, `FromStr` (also accepts `agy`). `--provider antigravity`
  works.
- Theme: `antigravity` / `antigravity_dim` in every palette, plus colors
  for the five new model families (`src/tui/theme.rs`). ANSI color in
  `line` (`src/cli.rs`).
- `persist.rs`: new `p` value in history lines. Old files still parse.

### 8.2 Capabilities declared

| Capability | Declared |
|---|---|
| `local_token_usage` | ✅ |
| `active_session` | ✅ |
| `calendar_week_aggregation` | ✅ |
| `model_breakdown` | ✅ |
| `history` | ✅ |
| `provider_quota` | ✅ only while live quota is enabled and has succeeded at least once |
| `reset_times` | same as above |
| `credits` | ❌ (Q5) |

### 8.3 Views

- **Combined (`3`)** and **Planner (`4`)** include Antigravity when
  enabled and available. The Planner gets race bars for the Gemini group
  windows, and for the Claude & GPT group windows when they are not
  untouched (remaining < 1).
- **Dedicated view on key `6`** (`View::Antigravity`). Keys `1`–`5`
  are unchanged. Footer hints and help gain one entry.
- **Quota panel:** two scoped rows per window kind, e.g.
  `Weekly · Gemini 90% left · resets Tue 17:46`, `5h · Gemini 61% left ·
  resets 22:46`. Untouched windows show `100% left · no reset pending`.
- **Model breakdown:** Neon / Carbon / Hydrogen / Argon / Gemini rows
  with family colors. Claude-via-`agy` rows show as Opus / Sonnet under
  the Antigravity provider.
- **Sessions table:** Antigravity rows in provider color. The detail
  popup shows upstream (`google`/`anthropic`), effort and context window.
- **Header freshness:** Antigravity appears with the others. Quota age is
  shown separately from token-scan age.

### 8.4 Alerts

Existing `quota_thresholds` and `exhaustion_warn_minutes` apply to
Antigravity windows as to any other. The alert text names the group
("Antigravity 5h (Gemini) at 80 %").

### 8.5 `doctor`

```
Antigravity
  data dir:            ~/.gemini/antigravity-cli (found, read-only OK)
  agy:                 ~/.local/bin/agy (1.5.21)
  conversations:       28 (subagents: 1, skipped/unreadable: 0)
  generations:         1212 counted · 0 response steps without usage
  models:              gemini-4-neon 1168 · claude-opus-5-5-high 42 · claude-sonnet-5-5-medium 2
  unknown model enums: none
  cache writes:        not reported by agy (shown as 0)
  live quota:          enabled · last OK 2m ago · Gemini 5h 61% left · weekly 90% left
                       Claude & GPT 5h 100% left · weekly 98% left
  quota 429s (7 d):    1 (2026-11-25 19:44, resets in 4h35m)
```

Paths go through `diagnostics::redacted_dirs`.

### 8.6 `snapshot --json` and `line`

- `providers.antigravity` with the normalized snapshot. Quota windows
  carry `scope`. Sessions carry `upstream`.
- `line` adds an Antigravity segment only when the collector is
  available: week tokens, plus the tightest Gemini window when live quota
  is on (e.g. `AG 5h 39%`).

## 9. Configuration

```toml
[providers.antigravity]
enabled = true
# data_dir = "~/.gemini/antigravity-cli"
# agy_path = "~/.local/bin/agy"
network_quota = false     # runs `agy -p /usage` every 5 min when true (or with --live)
```

- `enabled` defaults to `true`. No data dir → *unavailable*, free for
  non-users.
- `docs/configuration.md` reference block updated.
  `documented_reference_config_matches_the_code` gains the new defaults.

## 10. Privacy and safety

`docs/privacy.md` gains an Antigravity section:

- SQLite files are opened read-only, with a 100 ms busy timeout. They are
  never written to.
- From `steps`, only `idx`, `step_type` and `metadata` are selected.
  `step_payload` (prompts, responses, tool I/O) is never selected.
- `gen_metadata.data` contains the full prompt. It is read **only** to
  resolve an unseen model enum, at most once per enum per run. Only field
  `1.19` (and `3.6`, `3.28`) is extracted, and the blob is dropped
  immediately. This is stated plainly, not hidden.
- From `conversation_summaries`, `title`, `preview` and `raw_summary`
  are never selected. Workspace URIs are reduced to a basename.
- `antigravity-oauth-token`, `mcp_oauth_tokens.json`, `history.jsonl`,
  `brain/` and the FTS tables are never opened.
- Live quota: lmtop runs `agy` and reads its stdout. lmtop itself
  sends nothing to Google and handles no Google credential. Each probe
  leaves one log file in `agy`'s log dir. That side effect is documented.
- The P2 log tail keeps only 429 lines. Email-bearing auth lines are
  never retained.

## 11. Testing

Fixtures are built in-test: temporary SQLite files with hand-encoded
protobuf blobs, via a small `encode_usage()` helper. No real `agy` data
is committed.

Unit tests (`src/collectors/antigravity.rs`, `…/antigravity/tests.rs`):

1. **Wire walker:** decodes nested messages, skips unknown
   length-delimited fields, rejects truncated varints/lengths without
   panicking.
2. **Token identity:** `{2: 14949, 3: 1127, 9: 873, 10: 254}` →
   `output == 1127`, `reasoning == 873`, `total == 14949 + 1127`. Thinking
   is not added twice.
3. **Cache semantics:** `{2: 4246, 5: 13209}` → `input 4246`,
   `cached_input 13209`.
4. **Claude row:** `{2: 21002, 3: 414, 5: 8996, 6: 26, 10: 414}` →
   `reasoning 0`, upstream `anthropic`, model `Opus/Sonnet` family.
5. Only `step_type = 15` rows are read (assert on the SQL constant).
   `step_payload` is never selected.
6. Incremental: new step appended → counted once. Unchanged file → not
   opened (mtime gate).
7. Compaction: file rewritten with the same response ids → zero delta.
   Step count shrinks → cursor reset, no double count.
8. Unknown model enum → resolved via `gen_metadata` `1.19` once and
   cached. Missing → `agy-model-<n>` under `Other`.
9. Subagent conversation rolls into its parent.
10. Mid-conversation model switch → `tokens_by_model` split, `model` is
    the latest.
11. Generation without `ModelUsage` → skipped, counted in diagnostics.
12. Locked DB (open write txn) → returns within the timeout, file
    skipped, health degraded.
13. Non-UUID or backup file names in `conversations/` are ignored.

Model normalization (`src/domain/model.rs`):

14. `gemini-4-neon`, `gemini-4-neon-high`, `gemini-4-hydrogen-tiered-xhigh`,
    `gemini-4-carbon-low`, `gemini-pro-orchestrator`,
    `gemini-pro-orchestrator-argon`, `gemini-pro-orchestrator-neon`,
    `gemini-3.5-flash-lite` → expected family, display and effort.
15. Existing Claude/GPT/unknown tests unchanged.

Quota (`src/collectors/live_quota.rs` or `antigravity_quota.rs`):

16. Parse the verified JSON above → 4 windows, correct scopes, kinds,
    `used_percent` (9.75, 38.68, 1.91, 0.0), and `resets_at: None` for
    the epoch sentinel.
17. Exit code 2 → *unavailable (API key)*. Timeout → stale last-good +
    degraded. `status != SUCCESS` → degraded.
18. Unknown bucket `window` → `QuotaWindowKind::Unknown`, kept.
19. `--offline` → `agy` never spawned (inject a spawner trait and assert
    zero calls).
20. P2: 429 log line parsed into timestamp and reset duration. Auth lines
    with email are ignored.

Integration (`tests/collectors.rs`): whole collector over a fixture dir
with a deterministic `ScanContext`. Check the week aggregate, history
buckets, session order and model breakdown rows.

Gate: `cargo test && cargo clippy --all-targets && cargo fmt --check`.

## 12. Rollout

| Milestone | Scope | Exit criteria |
|---|---|---|
| **M1. Collector core** | wire walker, `antigravity.rs` scan, ledger, subagent roll-up, model resolution, `Provider::Antigravity`, Gemini `ModelFamily` variants, config | Tests 1–15 pass. §6.3 verification run recorded. `snapshot --json` totals match a hand decode of this machine's data |
| **M2. Surface** | view `6`, theme + family colors, sessions/upstream, header, `line`, `doctor` | Manual TUI check at 80×24 and 120×40 with 4 providers. Footer width tests pass |
| **M3. Live quota** | `agy /usage` probe, window mapping, Planner bars, alerts | Tests 16–19. Bars match `agy /usage` on screen within one probe interval |
| **M4. Docs** | `data-sources.md` (field table + verified versions), `privacy.md`, `architecture.md`, `configuration.md`, README capability column + screenshot | Config doc test passes |
| **M5 (P2). 429 log signal** | §7.4 | Test 20 |

**Versioning (per CLAUDE.md):**

- This PRD is docs only → **no version bump** for the PRD commit.
- The M1 commit bumps **0.4.2 → 0.5.0** (minor: new provider and new
  model families). Every later `src/` commit in M2–M5 bumps the patch
  (0.5.1, 0.5.2, …) in the same commit, with `cargo check` so
  `Cargo.lock` stays in sync for `--locked` CI.
- After each bump: `cargo install --path . --locked`, then relaunch
  lmtop. The header's version identifies the build.
- **No `v*` tag** until Edward decides to release.

## 13. Acceptance criteria

1. On this machine, `lmtop snapshot --json` Antigravity week tokens
   equal the hand-decoded sum of `ModelUsage` (`2 + 5 + 3`) over
   step-type-15 rows since week start, deduplicated by response id.
   Exact equality.
2. Claude, Codex and OpenCode week totals are **identical** before and
   after enabling the collector.
3. Neon, Carbon, Hydrogen and Argon each show under their own name and
   color in the model breakdown as soon as one turn of each exists. Real turns verify Neon, Carbon and Hydrogen. Verify Argon normalization with a fixture until a served Argon ID is observed (Q1/Q3).
4. With `--live`, the Antigravity quota rows match `agy /usage` text
   output (percent and reset) and refresh within 5 minutes.
5. Without `--live`, quota says *unavailable* with the hint. Never 0 %,
   never 100 %, never 1970.
6. With `~/.gemini/antigravity-cli` absent, lmtop starts with no errors
   and Antigravity shows *unavailable*.
7. Locking or corrupting a conversation DB never stalls lmtop or `agy`.
8. A new Neon turn shows in the sessions table within one refresh
   interval after it completes.
9. `rg -n 'step_payload|raw_summary|preview|title|oauth' src/collectors/antigravity*`
   finds no SQL selecting them and no file open on token paths.

## 14. Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| Protobuf field numbers change in an `agy` update (no published schema; `agy` ships often: 1.5.13 → 1.5.21 in weeks) | **High** | Fingerprint: require `ModelUsage` fields 1, 2, 3 on ≥ 1 row and the `steps` columns. Otherwise health *unavailable: unsupported agy format (agy X.Y.Z)*. Pin verified versions in `data-sources.md`. Never partially guess |
| `/usage` JSON shape changes | Medium | Strict parse of the fields used. Drift → stale + degraded with the `agy` version |
| Probe cost (4 s, 260 MB, a log file per run) | Medium | Opt-in, 5-minute interval, timeout, documented side effect |
| Model enum ↔ name mapping differs per effort or plan | Medium | Names come from `gen_metadata` `1.19` at runtime; the seed table is a shortcut only |
| `cache_creation` hidden inside `input` for Claude-via-`agy` | Medium | Total is unaffected either way (input + cache_creation are both summed). The split is marked "not reported" |
| `agy conversations compact` / `clean` rewrites or deletes files | Medium | Response-id ledger + cursor reset. Deleted conversations keep already-counted history (same as other collectors) |
| Gemini CLI (`~/.gemini/tmp`) confused with `agy` | Low | Only `antigravity-cli/` is read. Gemini CLI is a separate future collector |
| UI crowding with five providers | Medium | Verify Combined at 80×24 in M2. Antigravity hides when unavailable |

## 15. Open questions

- **Q1 (resolved on 1.5.21).** Neon Low = 1534, Carbon Low = 1438,
  Hydrogen Low = 1527. The Argon request served Carbon High = 1427.
  A served Argon enum is still unobserved.
- **Q2.** Should live quota default **on** for Antigravity, since there
  is no other quota source? *Recommendation: no. Keep the "no network by
  default" promise. Show the `--live` hint in the panel instead.*
- **Q3 (resolved).** Label by verified served ID. This Argon request
  produced one Carbon step. Neither model field identified Argon.
- **Q4 (resolved).** Shipped in 0.5.3 after M1–M4 passed their gates.
- **Q5.** `agy /credits` (AI credits balance) as `Credits`?
  *Recommendation: defer. Check its JSON shape first; it is a balance,
  not a plan window, which fits the existing `Credits` type.*
