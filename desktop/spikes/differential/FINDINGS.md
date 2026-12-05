# M0 spike 2: differential harness

**Verdict:** the harness works. The Deckard 0.2.3 engine image (pinned digest) and a Rust port of `aws_bedrock` emit identical events and make identical AWS calls across three scenarios. No engine changes were needed.

`./run.sh` reports `events: identical` and `AWS calls: identical`, and exits 0.

- Both sides sent 124 agents, 3 MCP servers and 3 outcomes. Two of the outcomes are failed scans, as the scenarios intend.
- The engine side takes about 25–45 s; the port 0.5 s.

## What it caught

- **A real port bug on the first run, not planted.** The Rust SDK fills in a required field that the response leaves out, so a missing `updatedAt` became the epoch. The port reported agent `AGT0000050` with `last_seen` in 1970, where the engine skips it. Fixed by treating the epoch as "not reported". Expect the same in every AWS connector.
- **Two injected bugs, both caught and then reverted.**
  - Dropping every page after the first: the port went from 124 agents to 105, and the call diff showed the missing page-2 requests.
  - Treating `ThrottlingException` as a refused call: one caller record disappeared.

## How it works

`run.sh` builds the workspace and runs `harness`:

1. **Serve.** One loopback server is both the fake AWS (`harness/src/fake_aws.rs`) and the event receiver (`POST /__events/{engine|port}`).
2. **Run the engine.** Docker runs `arthurplatform/deckard:0.2.3` with `ML_ENGINE_DISCOVERY_CONFIG=scenarios/discovery.yaml` and `AWS_ENDPOINT_URL` pointing at the fake. The harness waits for one outcome per (source, config), saves the logs and removes the container.
3. **Run the port.** `deckard-headless --once` runs on the same file with the same environment.
4. **Compare.** It masks, sorts and diffs, writing `out/events.diff` and `out/aws-calls.diff`. It exits 1 on any difference or any request with no fixture.

### Fake AWS routing

- Both SDKs send every service to one host through `AWS_ENDPOINT_URL`.
- The server routes each request by its SigV4 credential scope (access key, region, service). The access key picks the scenario.
- Each protocol answers in its own shape: REST-JSON errors in `x-amzn-ErrorType`, JSON 1.1 errors in `__type`, STS errors in query-protocol XML.
- The server issues page tokens itself.
- A request with no fixture fails the run. Otherwise it would pass as a refused part on both sides.

### Scenarios

- **`bedrock-prod`, two regions:**
  - 120 agents over 2 pages, including one missing `updatedAt`, one with a blank id, one with an empty name and one with milliseconds.
  - Runtimes over 2 pages, one with no ARN.
  - Two gateways: one with MCP, Lambda and untyped targets, and one whose targets listing is refused.
  - CloudTrail events from a role, a streaming copy, an SSO role, root, an `AccessDenied` call, an IAM user's throttled call, a non-model event, and a call with no model.
  - In us-west-2, `ListAgents` is refused and `ListAgentRuntimes` returns `UnrecognizedClientException`.
- **`bedrock-denied`:** every part is refused, so the scan fails as `permission_denied`.
- **`bedrock-badkey`:** STS refuses the key and quotes it back, so the scan fails as `authentication_failed` with the key shown as `[redacted]`.

## Masked fields

- On each event: `observed_at`.
- On each outcome: `job_id`, `scan_id`, `started_at`, `finished_at` and `checked_at`.

Masking keeps whether a field was null. Event order isn't compared, but batch boundaries are, through `batches_published`. Everything else is compared exactly, including the UUIDv5 ids, `last_seen`, names, counts and full error strings.

## Overrides needed

None.

- The engine's boto3 1.43 honours `AWS_ENDPOINT_URL`.
- The webhook sink accepts plain http with `allow_insecure_http: true`.
- The container runs with `--network host`, so the fake server binds to loopback only. That works on Linux CI. Docker Desktop on macOS would need the `host.docker.internal` route instead.

## Hard to mirror

1. **Missing required fields.** The SDK fills them with defaults (the epoch for timestamps, `""` for strings, `[]` for lists) where Python sees them as absent. Fixtures should leave out every field upstream treats as optional.
2. **Python's coercions:** `str(x or "")`, truthiness, `or {}`.
3. **Two datetime formats.** pydantic writes UTC as `Z`, with `.ffffff` only when the microseconds are set; `isoformat()` writes `+00:00`. Precision is cut to microseconds.
4. **Generator semantics.** Pages read before a failure are kept, and the batch in progress is lost on a fatal error.
5. **Error text.** The "could not be reached" error embeds botocore's own text, so it can't match. The engine's fallback redaction uses regex features that need `fancy-regex` in Rust; only exact-match redaction is ported.
6. **Not ported:** `role_arn`, stop and cancel, webhook retries, and full config validation.

## Engine gap

`aws_bedrock` doesn't implement `ReportsDeniedScopes`. A part refused in one region gives `succeeded: true` and `denied_scopes: []`, and the refusal appears only as a log warning. That breaks the "blind spots are reported" principle. The port mirrors the engine, so the fix belongs upstream.

## Size

| | Lines | Code only |
|---|---|---|
| Python: `aws_bedrock` + `aws_credentials` | 1,366 | 983 |
| Rust: `aws_bedrock` + `aws_credentials` | 1,003 | 893 |
| Rust scaffolding | 498 | |
| Harness | 632 | |

The release binary is 38 MB, unstripped.

## Recommendation

Use this harness as the gate for the agent-driven sync, with four additions:

1. Require fixtures to cover the lines each upstream change touches, by running the engine under `coverage.py`.
2. Compare warnings as well as events.
3. Record request parameters in the call log, not just the operation and page.
4. Have something other than the porting agent write the fixtures, for example by deriving them from the upstream PR's own tests.

## Files

- `run.sh`
- `harness/src/{main,fake_aws,normalize}.rs`
- `deckard-headless/src/{main,config,scan,sink}.rs`
- `deckard-headless/src/connectors/{mod,aws_credentials}.rs`
- `deckard-headless/src/connectors/aws_bedrock/{mod,client}.rs`
- `scenarios/discovery.yaml`
- `fixtures/<access key>/<region>/<Operation>.json`
- `out/` (git-ignored)
