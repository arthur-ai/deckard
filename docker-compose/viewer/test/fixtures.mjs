// Elasticsearch's answers to the viewer's two overview queries, for a cluster holding:
//   corp-macs / all-macs   a Jamf source whose last scan failed, with one unreadable Mac
//   vertex-prod / engines  a Vertex source scanning fine, with a denied project
// and agents that are current, gone, new, and from a source with no scan outcomes; MCP
// servers from a LiteLLM source that sends no scan outcomes and from the Vertex one; and
// agent frameworks on a Mac the Jamf source reads.

export const NOW = Date.parse("2026-11-13T12:00:00Z");
const t = (iso) => ({ value: Date.parse(iso), value_as_string: iso });

const scan = (at, succeeded, extra = {}) => ({
  _source: {
    "@timestamp": at,
    outcome: { succeeded, records_published: succeeded ? 3 : 0, error_code: succeeded ? null : "authentication_failed", started_at: at, finished_at: at, ...extra },
  },
});

export const sourceBuckets = [
  {
    key: { source_id: "jamf-1", config_name: "all-macs" },
    doc_count: 40,
    // Its first successful scan.
    first: { doc_count: 38, at: t("2026-10-01T00:00:00.000Z") },
    // On a release that doesn't report MCP servers.
    first_mcp: { doc_count: 0, at: { value: null } },
    // Upgraded to a release that reports agent frameworks three days ago.
    first_framework: { doc_count: 4, at: t("2026-11-10T10:00:00.000Z") },
    failed: { doc_count: 2 },
    latest: {
      hits: {
        hits: [{
          _source: {
            "@timestamp": "2026-11-13T11:00:00.000Z",
            source: { id: "jamf-1", name: "corp-macs", vendor: "jamf_pro", config_name: "all-macs" },
            outcome: {
              succeeded: false,
              error_code: "authentication_failed",
              error: "Jamf refused the client credentials",
              started_at: "2026-11-13T11:00:00.000Z",
              finished_at: "2026-11-13T11:00:02.000Z",
              records_published: 0,
              denied_scopes: [],
              failed_records: [],
              device_coverage: {
                devices_read: 9,
                devices_in_scope: 10,
                devices_unreadable: 1,
                unreadable_devices: [{ device_key: "42", name: "Ana's MacBook", reason: "never-reported", last_reported: null }],
                unreadable_devices_truncated: 0,
              },
              // A machine source matches with the catalog, and says which. Here Deckard
              // could not reach the catalog's publisher, so it matched with its own.
              catalog: {
                sha: "c3fde1ee67b5",
                origin: "shipped",
                format: "ai-detection-spec/0.6",
                commit: "c9537906beba4f86dfdd931e4457a909c6029443",
                sequence: null,
                channel: "timeout",
                channel_checked_at: "2026-11-13T10:59:58.000Z",
                channel_current: null,
              },
            },
          },
        }],
      },
    },
    last_ok: { hit: { hits: { hits: [{ _source: { "@timestamp": "2026-11-13T10:00:00.000Z", outcome: { started_at: "2026-11-13T10:00:00.000Z" } } }] } } },
    recent: { hits: { hits: [scan("2026-11-13T11:00:00.000Z", false), scan("2026-11-13T10:00:00.000Z", true)] } },
  },
  {
    key: { source_id: "vertex-1", config_name: "engines" },
    doc_count: 10,
    first: { doc_count: 10, at: t("2026-11-01T00:00:00.000Z") },
    // Upgraded to a release that reports MCP servers four days in.
    first_mcp: { doc_count: 9, at: t("2026-11-05T00:00:00.000Z") },
    // A cloud source: it can't report agent frameworks.
    first_framework: { doc_count: 0, at: { value: null } },
    failed: { doc_count: 0 },
    latest: {
      hits: {
        hits: [{
          _source: {
            "@timestamp": "2026-11-13T11:30:00.000Z",
            source: { id: "vertex-1", name: "vertex-prod", vendor: "gcp_vertex", config_name: "engines" },
            outcome: {
              succeeded: true,
              started_at: "2026-11-13T11:30:00.000Z",
              finished_at: "2026-11-13T11:30:04.000Z",
              records_published: 2,
              mcp_servers_published: 2,
              agent_frameworks_published: 0,
              reports: ["agent", "mcp_server"],
              denied_scopes: [{ scope: "projects/acme-dev-456", reason: "permission_denied" }],
              failed_records: [],
            },
          },
        }],
      },
    },
    last_ok: { hit: { hits: { hits: [{ _source: { "@timestamp": "2026-11-13T11:30:00.000Z", outcome: { started_at: "2026-11-13T11:30:00.000Z" } } }] } } },
    recent: { hits: { hits: [scan("2026-11-13T11:30:00.000Z", true, { mcp_servers_published: 2, agent_frameworks_published: 0 })] } },
  },
];

const agent = (sourceId, sourceName, vendor, config, id, name, first, last, extra = {}) => ({
  key: { source_id: sourceId, external_id: id },
  doc_count: 5,
  first: t(first),
  last: t(last),
  latest: {
    hits: {
      hits: [{
        _source: {
          "@timestamp": last,
          source: { id: sourceId, name: sourceName, vendor, config_name: config },
          agent: { external_id: id, name, last_seen: last, ...extra },
        },
      }],
    },
  },
});

export const agentBuckets = [
  // Reported by the last successful Jamf scan (10:00); the failed 11:00 one doesn't count.
  agent("jamf-1", "corp-macs", "jamf_pro", "all-macs", "mac-1:claude-code", "Claude Code", "2026-10-01T00:00:00.500Z", "2026-11-13T10:00:00.500Z", {
    runs_on: "endpoint",
    creation_source: { type: "ENDPOINT", observations: { classification: "Coding agent", install_path: "/Users/ana/.claude/", host_name: "anas-mac" } },
  }),
  // Last reported before Jamf's last successful scan: gone.
  agent("jamf-1", "corp-macs", "jamf_pro", "all-macs", "mac-1:cursor", "Cursor", "2026-10-01T00:00:00.500Z", "2026-11-12T10:00:00.500Z"),
  // First reported well after Vertex's first scan, two days ago: new.
  agent("vertex-1", "vertex-prod", "gcp_vertex", "engines", "projects/1/reasoningEngines/9", "support-bot", "2026-11-11T09:00:00.000Z", "2026-11-13T11:30:00.300Z", {
    runs_on: "gcp",
    creation_source: { type: "CLOUD", address: { instance: "acme-prod", scope: "us-central1", resource_id: "9" } },
  }),
  // Reported in Vertex's first scan: not new.
  agent("vertex-1", "vertex-prod", "gcp_vertex", "engines", "projects/1/reasoningEngines/1", "old-bot", "2026-11-01T00:00:00.200Z", "2026-11-13T11:30:00.300Z"),
  // A source that never sent a scan outcome.
  agent("hook-1", "siem", "splunk_enterprise", "callers", "role/x", "x-caller", "2026-11-10T00:00:00.000Z", "2026-11-13T09:00:00.000Z"),
];

const server = (sourceId, sourceName, vendor, config, id, name, first, last, extra = {}) => ({
  key: { source_id: sourceId, external_id: id },
  doc_count: 3,
  first: t(first),
  last: t(last),
  latest: {
    hits: {
      hits: [{
        _source: {
          "@timestamp": last,
          source: { id: sourceId, name: sourceName, vendor, config_name: config },
          mcp_server: { external_id: id, name, last_seen: last, ...extra },
        },
      }],
    },
  },
});

export const mcpServerBuckets = [
  // Called through a gateway whose source sends no scan outcomes, by one of its agents.
  server("litellm-1", "llm-gateway", "litellm", "requests", "litellm:gw:mcp_server:github", "github", "2026-11-10T00:00:00.000Z", "2026-11-13T09:00:00.000Z", {
    detection: "called",
    tools: [{ name: "github-get_issue", arguments: [] }],
    used_by: ["litellm:gw:virtual_key:9f3b"],
  }),
  // Registered, with nothing the source can say about its tools or who uses it; first
  // reported after Vertex's first scan, two days ago: new.
  server("vertex-1", "vertex-prod", "gcp_vertex", "engines", "projects/1/locations/global/mcpServers/bigquery", "bigquery", "2026-11-11T09:00:00.000Z", "2026-11-13T11:30:00.300Z", {
    detection: "registered",
  }),
  // Reported by Vertex's first scan after its upgrade: there before, so not new.
  server("vertex-1", "vertex-prod", "gcp_vertex", "engines", "projects/1/locations/global/mcpServers/drive", "drive", "2026-11-05T00:00:00.400Z", "2026-11-13T11:30:00.300Z", {
    detection: "registered",
  }),
  // Last reported before Vertex's last successful scan: gone.
  server("vertex-1", "vertex-prod", "gcp_vertex", "engines", "projects/1/locations/global/mcpServers/maps", "maps", "2026-11-01T00:00:00.200Z", "2026-11-12T11:30:00.300Z", {
    detection: "registered",
  }),
];

const framework = (id, name, first, last, observations = {}) => ({
  // The device is the left half of the external_id, as the engine makes it.
  key: { source_id: "jamf-1", external_id: id },
  doc_count: 4,
  first: t(first),
  last: t(last),
  latest: {
    hits: {
      hits: [{
        _source: {
          "@timestamp": last,
          source: { id: "jamf-1", name: "corp-macs", vendor: "jamf_pro", config_name: "all-macs" },
          agent_framework: {
            external_id: id,
            name,
            last_seen: last,
            runs_on: "endpoint",
            platform: "darwin",
            creation_source: {
              type: "ENDPOINT",
              address: { instance: id.slice(0, id.indexOf(":")) },
              observations: { host_name: id.startsWith("mac-1:") ? "anas-mac" : "bens-mac", ...observations },
            },
          },
        },
      }],
    },
  },
});

export const frameworkBuckets = [
  // Installed in two environments, and first reported after the Mac's first scan that could
  // report frameworks: new.
  framework("mac-1:langchain", "LangChain", "2026-11-12T10:00:00.500Z", "2026-11-13T10:00:00.500Z", {
    install_path: "/Users/ana/proj/.venv/lib/python3.12/site-packages",
    version: "1.4.7",
    occurrences: [
      { kind: "pip", path: "/Users/ana/proj/.venv/lib/python3.12/site-packages", version: "1.4.7" },
      { kind: "pip", path: "/Users/ana/old/.venv/lib/python3.12/site-packages", version: "0.3.21" },
    ],
  }),
  // Reported by that first scan, though weeks after the source's first: not new.
  framework("mac-1:langgraph", "LangGraph", "2026-11-10T10:00:00.500Z", "2026-11-13T10:00:00.500Z", {
    install_path: "/Users/ana/proj/.venv/lib/python3.12/site-packages",
    version: "1.1.6",
  }),
  // Last reported before Jamf's last successful scan: gone.
  framework("mac-1:crewai", "CrewAI", "2026-11-10T10:00:00.500Z", "2026-11-12T10:00:00.500Z"),
  // A second Mac, whose collector was updated two days after Deckard: its first reports
  // were there before, so not new, though after the source's first scan that could report.
  framework("mac-2:langchain", "LangChain", "2026-11-12T09:00:00.500Z", "2026-11-13T10:00:00.500Z"),
  framework("mac-2:vercel-ai", "Vercel AI SDK", "2026-11-12T09:00:00.700Z", "2026-11-13T10:00:00.500Z"),
];

const BUCKETS = {
  "arthur.discovery.agent": agentBuckets,
  "arthur.discovery.mcp_server": mcpServerBuckets,
  "arthur.discovery.agent_framework": frameworkBuckets,
  "arthur.discovery.scan_outcome": sourceBuckets,
};

// A stand-in for es(): answers the agents, MCP servers, frameworks or sources query by what it filters
// on, one page at a time, so paging is exercised too.
export function fakeEs({ pageSize } = {}) {
  const calls = [];
  const call = async (_cfg, path, body) => {
    calls.push({ path, body });
    const type = body.query.bool.filter[0].term.event_type;
    const all = BUCKETS[type];
    const size = pageSize ?? body.aggs.c.composite.size;
    const after = body.aggs.c.composite.after;
    const start = after ? all.findIndex((b) => JSON.stringify(b.key) === JSON.stringify(after)) + 1 : 0;
    const buckets = all.slice(start, start + size);
    return { aggregations: { c: { buckets, after_key: buckets.at(-1)?.key } } };
  };
  return { call, calls };
}
