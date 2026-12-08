#!/usr/bin/env python3
"""Build demo/sample.json, the data `deckard --demo-sample` opens on.

Every agent and scan outcome in it is one the engine itself emitted in the differential
harness (`harness/out/<scenario>/engine.events.json`, from `harness/run.sh`), against the
fake vendors' made-up data. This script only picks the realistic ones, renames the sources,
and marks how each agent's life goes in the demo's history:

  always  in every scan
  new     only in the last two scans, so it shows as new
  gone    only in the first two, so it shows as no longer reported

The app re-dates everything to the moment it starts (see `src/demo.rs`).

    python3 crates/app/demo/make_sample.py      (from desktop/, after harness/run.sh)
"""
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE.parent.parent.parent / "harness" / "out"


def load(path):
    text, dec, i, out = path.read_text(), json.JSONDecoder(), 0, []
    while True:
        while i < len(text) and text[i].isspace():
            i += 1
        if i >= len(text):
            return out
        obj, i = dec.raw_decode(text, i)
        out.append(obj)


def events(scenario, source, config=None):
    ev = [e for e in load(OUT / scenario / "engine.events.json") if e.get("source", {}).get("name") == source]
    if config:
        ev = [e for e in ev if e["source"].get("config_name") == config]
    return ev


def agents(ev, names):
    by_name = {}
    for e in ev:
        if e.get("event_type") == "arthur.discovery.agent":
            by_name.setdefault(e["agent"]["name"], e["agent"])
    missing = [n for n in names if n not in by_name]
    if missing:
        sys.exit(f"not in the harness output: {missing}")
    return [by_name[n] for n in names]


def mcp_servers(ev, lives):
    """The source's MCP servers, in the order the engine sent them, one life each."""
    by_id = {}
    for e in ev:
        if e.get("event_type") == "arthur.discovery.mcp_server":
            by_id.setdefault(e["mcp_server"]["external_id"], e["mcp_server"])
    servers = list(by_id.values())
    if len(servers) != len(lives):
        sys.exit(f"expected {len(lives)} MCP servers, the harness output has {len(servers)}")
    return [{"life": life, "agent": s} for s, life in zip(servers, lives)]


def outcome(ev):
    for e in ev:
        if e.get("event_type") == "arthur.discovery.scan_outcome" and e["outcome"].get("succeeded"):
            o = dict(e["outcome"])
            for k in ("job_id", "scan_id", "started_at", "finished_at"):
                o.pop(k, None)
            if isinstance(o.get("output_column_check"), dict):
                o["output_column_check"].pop("checked_at", None)
            return o
    sys.exit("no successful outcome")


def source(name, vendor, config_name, fields, picked, lives, outcome_of, query="", language="none", lookback=0, **extra):
    assert len(picked) == len(lives)
    return {
        "name": name,
        "vendor": vendor,
        "config_name": config_name,
        "fields": fields,
        "config": {"name": config_name, "query": query, "query_language": language, "lookback_window_seconds": lookback},
        "outcome": outcome_of,
        "agents": [{"life": life, "agent": a} for a, life in zip(picked, lives)],
        **extra,
    }


sources = []

ev = events("fixtures", "local-workstation")
local = agents(ev, ["Claude Code", "Codex CLI", "Cursor", "aider", "goose"])
sources.append(source("this-machine", "local", "inventory", [], local, ["always", "always", "always", "new", "gone"], outcome(ev)))

ev = events("fixtures", "bedrock-prod")
names = [
    "report-writer calling Bedrock",
    "batch-job calling cohere.command-r-v1:0",
    "support-agent-1",
    "support-agent-2",
    "support-agent-3",
    "support-agent-10",
]
sources.append(
    source(
        "aws-prod",
        "aws_bedrock",
        "agents-and-callers",
        [{"key": "regions", "value": "us-east-1, us-west-2"}],
        agents(ev, names),
        ["always", "always", "always", "always", "new", "gone"],
        outcome(ev),
        mcp_servers=mcp_servers(ev, ["always", "always", "new"]),
    )
)

ev = events("gcp", "vertex-prod")
names = [
    "batch-job calling gemini-2.5-flash",
    "batch-job calling gemini-2.5-flash, gemini-2.5-pro",
    "support-agent-000",
    "support-agent-001",
    "support-agent-002",
]
sources.append(
    source(
        "gcp-ml",
        "gcp_vertex",
        "agent-engines",
        [{"key": "project_id", "value": "acme-ml-prod"}, {"key": "location", "value": "us-central1"}],
        agents(ev, names),
        ["always", "always", "always", "new", "always"],
        outcome(ev),
    )
)

ev = events("jamf", "jamf-all")
jamf_outcome = outcome(ev)
# The harness fleet is mostly unreadable on purpose; a demo fleet has a few stragglers.
cov = jamf_outcome["device_coverage"]
cov.update(devices_in_scope=214, devices_read=214, devices_decoded=211, devices_unreadable=3)
cov["unreadable_by_reason"] = {"never-reported": 2, "no-cache": 1}
cov["unreadable_devices"] = [d for d in cov["unreadable_devices"] if d["reason"] in ("never-reported", "no-cache")][:3]
sources.append(
    source(
        "jamf-macs",
        "jamf_pro",
        "extension-attribute",
        [
            {"key": "base_url", "value": "https://acme.jamfcloud.com"},
            {"key": "client_id", "value": {"secret": "demo-jamf-client-id"}},
            {"key": "client_secret", "value": {"secret": "demo-jamf-client-secret"}},
        ],
        agents(ev, ["Claude Code", "Codex CLI", "Cursor", "OpenClaw", "aider", "goose"]),
        ["always", "always", "always", "new", "always", "gone"],
        jamf_outcome,
    )
)

ev = events("aws_containers", "containers-prod")
names = [
    "prod-ecs/agent-web [OpenHands] (runs as agent-task-role, shared by 2 workloads)",
    "prod-ecs/family:hermes [Hermes Agent] (runs as ecs-instance-role, node role, shared by 3 workloads)",
    "prod-ecs/family:nightly-agent [Letta] (runs as override-role)",
    "prod-ecs/rollout [Open WebUI] (runs as webui-role)",
    "prod-eks/team-a/agent [goose] (runs as agent-task-role, shared by 2 workloads)",
    "prod-eks/team-b/nightly [Hermes Agent] (runs as eks-node-role, node role, shared by 6 workloads; gpu-node-role, node role, shared by 6 workloads)",
]
sources.append(
    source(
        "aws-containers",
        "aws_containers",
        "workloads",
        [{"key": "regions", "value": "us-east-1, us-west-2"}],
        agents(ev, names),
        ["always", "always", "always", "new", "always", "always"],
        outcome(ev),
    )
)

ev = events("gcp_containers", "run-gke-prod")
names = [
    "gke-prod/sandbox/scratch [SWE-agent] (runs as 123456789012-compute@developer.gserviceaccount.com, node account, shared by 7 workloads)",
    "gke-prod/team/agent [goose] (runs as agent-sa@ctr-prod.iam.gserviceaccount.com, 123456789012-compute@developer.gserviceaccount.com, node account, shared by 7 workloads)",
    "gke-prod/team/digest [Hermes Agent] (runs as agent-sa@ctr-prod.iam.gserviceaccount.com, 123456789012-compute@developer.gserviceaccount.com, node account, shared by 7 workloads)",
    "nightly [aider] (runs as AI-Batch@ctr-prod.iam.gserviceaccount.com)",
    "webui [Open WebUI] (runs as agent-sa@ctr-prod.iam.gserviceaccount.com, shared by 3 workloads)",
]
sources.append(
    source(
        "gcp-containers",
        "gcp_containers",
        "workloads",
        [{"key": "project_ids", "value": "acme-apps-prod"}],
        agents(ev, names),
        ["always", "always", "always", "gone", "always"],
        outcome(ev),
    )
)

ev = events("vercel", "vercel-everything")
names = ["chat-app", "docs-search", "support-agent", "image-gen", "gateway-app", "preview-bot"]
sources.append(
    source(
        "vercel-team",
        "vercel_ai",
        "projects",
        [{"key": "team_id", "value": "team_acme"}, {"key": "access_token", "value": {"secret": "demo-vercel-token"}}],
        agents(ev, names),
        ["always", "always", "always", "always", "always", "new"],
        outcome(ev),
    )
)

ev = events("aws-network", "route53-prod", "day")
names = [
    "10.0.2.20 in vpc-0a1b2c3d calling Amazon Bedrock, Azure OpenAI",
    "10.0.2.21 in vpc-0a1b2c3d calling llm.gateway.corp.internal",
    "i-0abc12345678def01 calling Anthropic, OpenAI",
    "mi-0123456789 calling DeepSeek, Groq, Mistral AI and 2 more",
]
sources.append(
    source(
        "aws-dns-logs",
        "aws_network",
        "day",
        [
            {"key": "region", "value": "us-east-1"},
            {"key": "log_group_names", "value": "/aws/route53/resolver-queries"},
            {"key": "log_format", "value": "route53_resolver_query_log"},
        ],
        agents(ev, names),
        ["always", "always", "always", "new"],
        outcome(ev),
        lookback=86400,
    )
)

ev = events("siem", "splunk-prod", "proxy-logs")
sources.append(
    source(
        "splunk",
        "splunk_enterprise",
        "proxy-logs",
        [
            {"key": "base_url", "value": "https://splunk.acme.example:8089"},
            {"key": "auth_token", "value": {"secret": "demo-splunk-token"}},
        ],
        agents(ev, ["python on host-a", "node on host-b", "go on host-d"]),
        ["always", "always", "always"],
        outcome(ev),
        query="index=proxy dest_host=*openai* | stats max(_time) as last_seen by external_id, name",
        language="spl",
        lookback=86400,
        # Its latest scan fails, so the demo has a source to fix.
        last_scan_fails={
            "error_code": "authentication_failed",
            "error": "SplunkError: the search API answered 401 Unauthorized: the token has expired",
        },
    )
)

# Scopes the containers scan was refused, as the engine reports them.
for s in sources:
    if s["vendor"] == "aws_containers":
        s["outcome"]["denied_scopes"] = [
            {"reason": "permission_denied", "scope": "111122223333/us-east-1/ecs/batch-ecs"},
            {"reason": "permission_denied", "scope": "111122223333/us-east-1/eks/noaccess-eks"},
        ]

# The harness's own names read oddly in a demo: make them a fictional company's.
text = json.dumps({"sources": sources}, indent=1, sort_keys=True) + "\n"
for old, new in (("harness-workstation", "acme-laptop"), ("harness-prod", "acme-ml-prod"), ("team_harness", "team_acme")):
    text = text.replace(old, new)
assert "harness" not in text, "a harness name is left in the sample"
out = HERE / "sample.json"
out.write_text(text)
print(f"{out}: {len(sources)} sources, {sum(len(s['agents']) for s in sources)} agents")
