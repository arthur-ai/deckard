# Events and alerting

Deckard sends four kinds of event to its destination: one per agent found, one per MCP
server found, one per agent framework found, and one per scan. Each kind of thing a scan
finds is an event type of its own, `arthur.discovery.<kind>`, so a search or an alert on
agents never counts the others. More kinds may be added, each with its own event type.

## Discovered agents

One event per agent per scan:

```json
{
  "event_type": "arthur.discovery.agent",
  "schema_version": 1,
  "observed_at": "2026-10-07T18:00:00.123456+00:00",
  "source": {"id": "6b0f…", "name": "vertex-prod", "vendor": "gcp_vertex", "config_name": "agent-engines"},
  "agent": {
    "external_id": "projects/123456789012/locations/us-central1/reasoningEngines/111…",
    "name": "personal-assistant",
    "last_seen": "2026-10-07T17:58:12+00:00"
  }
}
```

Each agent records which source found it, where it runs, and when it was last seen, so you
can follow up with the team that owns it. `agent` also carries whatever else the source
reported, such as the models it calls and the tools it uses.

Every scan sends what the source reports now, so the same agents arrive each time. Dedupe on
`agent.external_id` and `source.id`.

## Discovered MCP servers

One event per MCP server per scan, from a source that can see them: an LLM gateway or a
registry, or a machine the endpoint collector scanned (`local`, `jamf_pro`,
`gcp_compute_engine` and `aws_ec2`):

```json
{
  "event_type": "arthur.discovery.mcp_server",
  "schema_version": 1,
  "observed_at": "2026-10-07T18:00:00.123456+00:00",
  "source": {"id": "6b0f…", "name": "llm-gateway", "vendor": "litellm", "config_name": "requests"},
  "mcp_server": {
    "external_id": "litellm:litellm.example.com:4000:mcp_server:github",
    "name": "github",
    "last_seen": "2026-10-07T17:58:12+00:00",
    "detection": "called",
    "tools": [{"name": "github-get_issue", "arguments": []}],
    "used_by": ["litellm:litellm.example.com:4000:virtual_key:9f3b…"]
  }
}
```

An MCP server is never sent as an agent, so a search or an alert on
`arthur.discovery.agent` does not count servers.

- `detection` says how the source knows the server is there. From a gateway or a registry:
  `called`, tool calls to it passed through the gateway; `registered`, it is in the
  gateway's or registry's own list of servers. From a machine, the strongest it showed:
  `running`, a process of it is running; `configured`, an MCP client's configuration names
  it; `installed`, its package is there. Treat a value not listed here as the server being
  there.
- `tools` lists the tools the source saw on it. It is left out when the source saw none.
- `used_by` lists the `agent.external_id` of each agent from the same source seen using the
  server. It is left out when none was seen, and what that means depends on the source.
  LiteLLM records who calls a server, so there it means nothing called the server in the
  scan's lookback window, or every call to it failed. AgentCore, API Management, Agent
  Registry and Kong record no callers, and a machine cannot tell which agent launched a
  server, so there it is not the same as no agent using it.
- From a machine, `creation_source` says where the server is, as an agent's does: the
  machine's name and user, and the package or process it was found by (`occurrences`).

A machine finds a server by its package (one `npx` or `uvx` fetched) or its running
process, and only a server the
[catalog](https://github.com/arthur-ai/ai-detection-spec) lists. A remote server known
only by its URL, such as Linear's or Sentry's, is not seen from a machine.

Dedupe on `mcp_server.external_id` and `source.id`. The same server seen through two
gateways, or on two machines, is two events.

## Discovered agent frameworks

One event per agent framework per machine per scan, from the sources that read machines. A
framework is a library an agent is built with, such as LangChain or the Vercel AI SDK, found
where it is installed: in a Python environment or a `node_modules` folder. It says an agent
may be built there, never that one is, so it is never sent or counted as an agent:

```json
{
  "event_type": "arthur.discovery.agent_framework",
  "schema_version": 1,
  "observed_at": "2026-12-16T18:00:00.123456+00:00",
  "source": {"id": "8c2e…", "name": "all-macs", "vendor": "jamf_pro", "config_name": "managed"},
  "agent_framework": {
    "external_id": "6F1A2B3C-0000-4000-8000-0123456789AB:langchain",
    "name": "LangChain",
    "last_seen": "2026-12-16T17:42:10+00:00",
    "runs_on": "endpoint",
    "platform": "darwin",
    "creation_source": {
      "type": "ENDPOINT",
      "observations": {
        "install_path": "~/proj/.venv/lib/python3.12/site-packages",
        "version": "1.4.7",
        "occurrences": [
          {"kind": "pip", "path": "~/proj/.venv/lib/python3.12/site-packages", "version": "1.4.7"},
          {"kind": "pip", "path": "~/other/.venv/lib/python3.12/site-packages", "version": "0.3.21"}
        ],
        "host_name": "nadia-mbp"
      }
    }
  }
}
```

`occurrences` lists each project or environment the framework is installed in, up to a
cap. Dedupe on `agent_framework.external_id` and `source.id`.

## Scan outcomes

With `emit_scan_outcomes: true`, each scan also sends one `arthur.discovery.scan_outcome`
event saying whether it succeeded, how many agents it sent (`records_published`), how many
of each other kind (`mcp_servers_published`, `agent_frameworks_published`, 0 included),
and why it failed if it did.

`outcome.reports` lists the kinds the source can report at all, such as
`["agent", "mcp_server"]`, so a 0 can be read: from a source that reports `mcp_server`, the
scan sent no server, while one that does not report it could not have seen any. A source starts
reporting a kind when a Deckard release teaches it to (the machine sources learned MCP
servers and agent frameworks in Deckard 0.2.4), so its first outcome whose `reports` holds
a kind is when that kind's events begin.

A scan of machines (`jamf_pro`, `local`, `gcp_compute_engine`, `aws_ec2`) or of container
workloads (`aws_containers`, `gcp_containers`) also says which catalog it matched with, in
`outcome.catalog`:

```json
"catalog": {
  "origin": "channel",
  "format": "ai-detection-spec/0.6",
  "commit": "fe850a4fec4d2d44e3236946f22f98894d2d8a13",
  "sequence": "971",
  "channel": "ok",
  "channel_checked_at": "2026-12-21T22:37:06.789994+00:00"
}
```

`origin` is `channel` for a catalog Deckard [fetched](how-it-works.md#keeping-the-catalog-current),
`shipped` for the one it came with, and `config` for one in the source's own `query`.
`channel` says how the latest fetch ended: `ok`, `not-newer` (the shipped catalog is as
new as any published) and `off` need nothing from you, and the
[configuration reference](https://github.com/arthur-ai/arthur-engine/blob/main/ml-engine/docs/standalone-discovery.md#the-catalog-a-scan-matched-with)
lists the rest.

## What to alert on

- **A new `agent.external_id`**: an agent nobody has seen before.
- **A new `mcp_server.external_id`**: an MCP server nobody has seen before, and in
  `used_by`, the agents already using it. Count a server as new only after its source's
  first outcome whose `reports` holds `mcp_server`; otherwise the first scan after an
  upgrade calls every server on every machine new.
- **`outcome.succeeded: false`**: a source Deckard can no longer read. `error_code` says why
  (`authentication_failed`, `permission_denied`, …).
- **A non-empty `outcome.denied_scopes`**: a cloud project or account inside the scope that
  the scan was refused, so its agents are invisible.
- **`outcome.device_coverage.unreadable_devices`**: machines the scan could not read, such as
  ones the endpoint collector has never reported from. A machine Deckard cannot see is where
  unmanaged AI sits.
- **`outcome.catalog.channel` other than `ok`, `not-newer` or `off`, for a day**: Deckard
  cannot fetch a newer catalog, so an agent added to it since is not found. `frozen` means
  new agents are now published in a format this release cannot read, and the fix is a
  Deckard release that reads it.

The [configuration reference](https://github.com/arthur-ai/arthur-engine/blob/main/ml-engine/docs/standalone-discovery.md#what-the-destination-receives)
documents every field.
