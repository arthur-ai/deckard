import { test } from "node:test";
import assert from "node:assert/strict";
import {
  agentFrameworksQuery,
  machineFirsts,
  config,
  es,
  EsError,
  mcpServersQuery,
  overview,
  reportsMcpServers,
  shapeAgentFrameworks,
  shapeAgents,
  shapeMcpServers,
  shapeSources,
  sightingsQuery,
  sourcesQuery,
} from "../lib.mjs";
import { agentBuckets, fakeEs, frameworkBuckets, mcpServerBuckets, NOW, sourceBuckets } from "./fixtures.mjs";

const cfg = config({ ES_URL: "http://es:9200/", ES_USERNAME: "u", ES_PASSWORD: "p" });

test("config reads the environment", () => {
  assert.equal(cfg.url, "http://es:9200");
  assert.equal(cfg.auth, `Basic ${Buffer.from("u:p").toString("base64")}`);
  assert.equal(cfg.index, "logs-arthur.discovery-*");
  assert.equal(config({ ES_API_KEY: "k", ES_USERNAME: "u" }).auth, "ApiKey k");
  assert.equal(config({}).auth, null);
});

test("an agent's status comes from its source's last successful scan", () => {
  const sources = shapeSources(sourceBuckets);
  const agents = Object.fromEntries(shapeAgents(agentBuckets, sources, NOW).map((a) => [a.name, a]));
  // The failed scan after it doesn't make it gone.
  assert.equal(agents["Claude Code"].status, "current");
  assert.equal(agents.Cursor.status, "gone");
  assert.equal(agents["support-bot"].status, "current");
  assert.equal(agents["x-caller"].status, "unknown");
});

test("new means first reported after its source's first scan, in the last 7 days", () => {
  const sources = shapeSources(sourceBuckets);
  const agents = Object.fromEntries(shapeAgents(agentBuckets, sources, NOW).map((a) => [a.name, a]));
  assert.equal(agents["support-bot"].is_new, true);
  assert.equal(agents["old-bot"].is_new, false, "found by the source's first scan");
  assert.equal(agents["Claude Code"].is_new, false, "first seen over 7 days ago");
  assert.equal(agents["x-caller"].is_new, false, "no scan outcomes to compare against");
});

test("sources carry what the page alerts on", () => {
  const [jamf, vertex] = shapeSources(sourceBuckets);
  assert.equal(jamf.name, "corp-macs");
  assert.equal(jamf.last_scan.succeeded, false);
  assert.equal(jamf.last_scan.error_code, "authentication_failed");
  assert.equal(jamf.last_scan.device_coverage.devices_unreadable, 1);
  assert.equal(jamf.last_success_at, "2026-11-13T10:00:00.000Z");
  assert.equal(jamf.failed_scans, 2);
  assert.equal(jamf.recent.length, 2);
  assert.deepEqual(vertex.last_scan.denied_scopes, [{ scope: "projects/acme-dev-456", reason: "permission_denied" }]);
});

test("overview follows composite pages and lists sources that sent no outcomes", async () => {
  const { call, calls } = fakeEs({ pageSize: 2 });
  const o = await overview(cfg, call);
  assert.equal(o.agents.length, agentBuckets.length);
  assert.equal(o.mcp_servers.length, mcpServerBuckets.length);
  assert.equal(o.agent_frameworks.length, frameworkBuckets.length);
  assert.equal(o.sources.length, 4);
  const gateway = o.sources.find((s) => s.name === "llm-gateway");
  assert.equal(gateway.last_scan, null, "a source that sent only MCP servers is listed too");
  const siem = o.sources.find((s) => s.name === "siem");
  assert.equal(siem.scans, 0);
  assert.equal(siem.last_scan, null);
  assert.ok(calls.some((c) => c.body.aggs.c.composite.after), "asked for a second page");
  assert.ok(calls.every((c) => c.path === "/logs-arthur.discovery-*/_search"));
});

test("sightings asks for one agent from one source", () => {
  const q = sightingsQuery("src", "ext");
  assert.deepEqual(q.query.bool.filter.slice(1), [{ term: { "source.id": "src" } }, { term: { "agent.external_id": "ext" } }]);
});

test("sightings asks for an MCP server by its own event type and field", () => {
  const q = sightingsQuery("src", "ext", "mcp_server");
  assert.deepEqual(q.query.bool.filter, [
    { term: { event_type: "arthur.discovery.mcp_server" } },
    { term: { "source.id": "src" } },
    { term: { "mcp_server.external_id": "ext" } },
  ]);
});

test("MCP servers are read from their own events, never counted among agents", () => {
  const q = mcpServersQuery();
  assert.deepEqual(q.query.bool.filter, [{ term: { event_type: "arthur.discovery.mcp_server" } }]);
  assert.deepEqual(q.aggs.c.composite.sources[1], { external_id: { terms: { field: "mcp_server.external_id" } } });
  assert.deepEqual(q.aggs.c.aggs.latest.top_hits._source.includes, ["mcp_server", "source", "@timestamp"]);
});

test("an MCP server has an agent's status and newness, and carries what the source said", () => {
  const sources = shapeSources(sourceBuckets);
  const servers = Object.fromEntries(shapeMcpServers(mcpServerBuckets, sources, NOW).map((m) => [m.name, m]));
  assert.equal(servers.bigquery.status, "current");
  assert.equal(servers.bigquery.is_new, true);
  assert.equal(servers.maps.status, "gone");
  assert.equal(servers.github.status, "unknown", "its source sends no scan outcomes");
  assert.equal(servers.github.mcp_server.detection, "called");
  assert.deepEqual(servers.github.mcp_server.used_by, ["litellm:gw:virtual_key:9f3b"]);
  assert.equal(servers.bigquery.mcp_server.used_by, undefined, "left out when none was seen");
  assert.equal(servers.github.agent, undefined);
});

test("an MCP server is new only after its source's first scan that could report servers", () => {
  const [jamf, vertex] = shapeSources(sourceBuckets);
  assert.equal(jamf.first_mcp_scan_at, null, "on a release that doesn't report them");
  assert.equal(vertex.first_mcp_scan_at, "2026-11-05T00:00:00.000Z");
  const servers = Object.fromEntries(shapeMcpServers(mcpServerBuckets, [jamf, vertex], NOW).map((m) => [m.name, m]));
  assert.equal(servers.drive.is_new, false, "found by the first scan after the upgrade, though weeks after the source's first scan");
  assert.equal(servers.bigquery.is_new, true);
});

test("a source could report MCP servers from its first outcome whose reports names them", () => {
  assert.deepEqual(sourcesQuery().aggs.c.aggs.first_mcp.filter.bool.filter[1], reportsMcpServers());
  const [byReports, beforeReports] = reportsMcpServers().bool.should;
  assert.deepEqual(byReports, { term: { "outcome.reports": "mcp_server" } });
  // Before outcomes said what their source can report, every outcome carried
  // mcp_servers_published, a machine source's too, which could not see servers until
  // Deckard 0.2.4: only a gateway's or a registry's counts.
  assert.deepEqual(beforeReports.bool.must_not, [{ exists: { field: "outcome.reports" } }]);
  assert.deepEqual(beforeReports.bool.filter[0], { exists: { field: "outcome.mcp_servers_published" } });
  const vendors = beforeReports.bool.filter[1].terms["outcome.vendor"];
  assert.ok(vendors.includes("litellm"));
  for (const machine of ["local", "jamf_pro", "gcp_compute_engine", "aws_ec2"]) assert.ok(!vendors.includes(machine), machine);
});

test("a scan's outcome says how many MCP servers it sent, when the release reports them", () => {
  const [jamf, vertex] = shapeSources(sourceBuckets);
  assert.equal(jamf.last_scan.mcp_servers_published, null);
  assert.equal(vertex.last_scan.mcp_servers_published, 2);
  assert.equal(vertex.recent[0].mcp_servers_published, 2);
});

test("a scan's outcome says how many agent frameworks it sent, when the release reports them", () => {
  const [jamf, vertex] = shapeSources(sourceBuckets);
  assert.equal(jamf.last_scan.agent_frameworks_published, null);
  assert.equal(vertex.last_scan.agent_frameworks_published, 0);
  assert.equal(vertex.recent[0].agent_frameworks_published, 0);
});

test("sightings asks for an agent framework by its own event type and field, and nothing else", () => {
  const q = sightingsQuery("src", "ext", "agent_framework");
  assert.deepEqual(q.query.bool.filter, [
    { term: { event_type: "arthur.discovery.agent_framework" } },
    { term: { "source.id": "src" } },
    { term: { "agent_framework.external_id": "ext" } },
  ]);
  assert.throws(() => sightingsQuery("src", "ext", "scan_outcome"), /kind is one of/);
});

test("agent frameworks are read from their own events, never counted among agents", () => {
  const q = agentFrameworksQuery();
  assert.deepEqual(q.query.bool.filter, [{ term: { event_type: "arthur.discovery.agent_framework" } }]);
  assert.deepEqual(q.aggs.c.composite.sources[1], { external_id: { terms: { field: "agent_framework.external_id" } } });
  assert.deepEqual(q.aggs.c.aggs.latest.top_hits._source.includes, ["agent_framework", "source", "@timestamp"]);
});

test("an agent framework is new only after its source's first scan that could report one", () => {
  assert.deepEqual(sourcesQuery().aggs.c.aggs.first_framework.filter.bool.filter[1], { term: { "outcome.reports": "agent_framework" } });
  const [jamf, vertex] = shapeSources(sourceBuckets);
  assert.equal(jamf.first_framework_scan_at, "2026-11-10T10:00:00.000Z");
  assert.equal(vertex.first_framework_scan_at, null);
  const fw = Object.fromEntries(shapeAgentFrameworks(frameworkBuckets.filter((b) => b.key.external_id.startsWith("mac-1:")), [jamf, vertex], NOW).map((x) => [x.name, x]));
  assert.equal(fw.LangChain.is_new, true);
  assert.equal(fw.LangChain.status, "current", "reported by the last successful scan; the failed one after doesn't count");
  assert.equal(fw.LangGraph.is_new, false, "found by the first scan that could report frameworks");
  assert.equal(fw.CrewAI.status, "gone");
  assert.equal(fw.LangChain.agent_framework.creation_source.observations.occurrences.length, 2);
  assert.equal(fw.LangChain.agent, undefined);
});

test("newness counts only a source's successful scans: a failed one found nothing", () => {
  const aggs = sourcesQuery().aggs.c.aggs;
  for (const name of ["first", "first_mcp", "first_framework"]) {
    assert.deepEqual(aggs[name].filter.bool.filter[0], { term: { "outcome.succeeded": true } }, name);
    assert.deepEqual(aggs[name].aggs.at, { min: { field: "@timestamp" } }, name);
  }
  const [jamf] = shapeSources(sourceBuckets);
  assert.equal(jamf.first_scan_at, "2026-10-01T00:00:00.000Z");
});

test("on a machine, an MCP server or framework is new only after the first the machine reported", () => {
  const sources = shapeSources(sourceBuckets);
  const fw = shapeAgentFrameworks(frameworkBuckets, sources, NOW);
  const on = (machine, name) => fw.find((x) => x.external_id === `${machine}:${name}`);
  // Mac 2's collector was updated after the source's first scan that could report
  // frameworks: what it reported first was there before.
  assert.equal(on("mac-2", "langchain").is_new, false);
  assert.equal(on("mac-2", "vercel-ai").is_new, false, "reported in the same scan as the machine's first");
  assert.equal(on("mac-1", "langchain").is_new, true, "two days after Mac 1's first");

  // The two kinds share the machine's start: its collector brought both.
  const server = {
    key: { source_id: "jamf-1", external_id: "mac-2:playwright" },
    doc_count: 1,
    first: { value: Date.parse("2026-11-12T09:00:00.900Z"), value_as_string: "2026-11-12T09:00:00.900Z" },
    last: { value: Date.parse("2026-11-13T10:00:00.500Z"), value_as_string: "2026-11-13T10:00:00.500Z" },
    latest: { hits: { hits: [{ _source: {
      source: { id: "jamf-1", name: "corp-macs", vendor: "jamf_pro", config_name: "all-macs" },
      mcp_server: { external_id: "mac-2:playwright", name: "Playwright MCP", detection: "running", creation_source: { type: "ENDPOINT", address: { instance: "mac-2" } } },
    } }] } },
  };
  const machines = machineFirsts([[[server], "mcp_server"], [frameworkBuckets, "agent_framework"]]);
  assert.equal(machines.get("jamf-1\u0000mac-2"), Date.parse("2026-11-12T09:00:00.500Z"));
  const canReport = sources.map((s) => (s.id === "jamf-1" ? { ...s, first_mcp_scan_at: "2026-11-10T10:00:00.000Z" } : s));
  assert.equal(shapeMcpServers([server], canReport, NOW, machines)[0].is_new, false);
  // A gateway's server has no machine: only its source's start counts.
  assert.equal(machineFirsts([[mcpServerBuckets, "mcp_server"]]).size, 0);
});

test("es() says what went wrong", async () => {
  const answer = (status, body) => async () => new Response(JSON.stringify(body), { status });
  await assert.rejects(es(cfg, "/x", {}, answer(401, { error: { reason: "bad password" } })), (e) => e instanceof EsError && /credentials: bad password/.test(e.message));
  await assert.rejects(es(cfg, "/x", {}, answer(403, { error: { reason: "no" } })), /may not read logs-arthur\.discovery-\*/);
  await assert.rejects(es(cfg, "/x", {}, async () => { throw new TypeError("fetch failed", { cause: { code: "ECONNREFUSED" } }); }), /can't be reached \(ECONNREFUSED\)/);
  await assert.rejects(es(cfg, "/x", {}, async () => new Response("<html>", { status: 200 })), /isn't JSON/);
  assert.deepEqual(await es(cfg, "/x", {}, answer(200, { ok: 1 })), { ok: 1 });
});
