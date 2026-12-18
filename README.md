<p align="center">
  <img src="docs/assets/deckard-hero.png" alt="Deckard by Arthur banner" width="100%">
</p>

# Arthur Deckard

[![CI](https://github.com/arthur-ai/deckard/actions/workflows/ci.yaml/badge.svg)](https://github.com/arthur-ai/deckard/actions/workflows/ci.yaml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

**Scan your endpoints, cloud, and network for shadow Agents and track them in your SIEM.**

Deckard scans your systems (cloud AI platforms, endpoints, network logs and
your SIEM) for AI agents, and sends every one it finds to Elasticsearch, Splunk, your SIEM or any
webhook. It's headless, read-only, and runs entirely in your environment.

<p align="center">
  <img src="docs/assets/dashboard-screenshot.png" alt="Screenshot of the Deckard dashboard with found agents" width="66%">
</p>

## Quickstart

Find the AI agents on your own machine in a couple of minutes, with no accounts or
credentials. You need Docker with Compose 2.24 or later, and
[osquery](https://osquery.io/downloads) (`brew install --cask osquery` on a Mac).

### Set up with a coding agent

Paste this into Claude Code, Cursor, Codex or any coding agent on your machine:

```text
Download https://raw.githubusercontent.com/arthur-ai/deckard/main/docs/agent-setup/prompt.md with curl, read all of it, and follow its instructions to set up Arthur Deckard on this machine.
```

It checks your machine first and, if something needs installing or your password, stops and
tells you the command to run yourself. Then it runs the steps below, shows you the agents it
found, and can walk you through adding a cloud, MDM or SIEM source and your own destination.
The [prompt](docs/agent-setup/prompt.md) never has it run `sudo`, and is plain Markdown to
read first.

### Or by hand

```bash
git clone https://github.com/arthur-ai/deckard.git
cd deckard && ./start.sh
```

`start.sh` checks your machine, then scans it while it starts an Elasticsearch and a viewer,
and opens the viewer's welcome page in your browser, where you can add your cloud, MDM and SIEM
sources while the scan runs. Then it starts Deckard, waits for the scan to arrive, and prints
the agents it found. It stays running so the viewer can scan this machine again; Ctrl-C stops
that, and leaves Deckard running. It installs nothing
and never runs `sudo`: if something is missing, it stops and prints the command to run
yourself. The scan lists what's installed on this machine using the osquery queries from
[ai-detection-spec](https://github.com/arthur-ai/ai-detection-spec), our open format and
catalog for finding AI agents on a machine. Beside agents, it reports the MCP servers and
agent frameworks it finds, for which it also looks in the Python environments and
`node_modules` folders under your home. It changes nothing and doesn't need root.

```text
Deckard · scanning my-laptop

✓ Machine ready      Docker 29.9.2 · 63 GB RAM · osquery 5.24.0
✓ Viewer running     Elasticsearch + viewer · 8s
✓ Viewer opened      http://localhost:7493 · add your cloud, MDM and SIEM sources there
✓ Scanned            38s
✓ Deckard running    5s
✓ Scan published     4 AI agents found

AI agents on this machine
  Claude Code   Coding agent    ~/.claude/
  Codex CLI     Coding agent    ~/.codex/
  Hermes Agent  Personal agent  ~/.local/bin/hermes
  Pi            Coding agent    ~/.pi/

See them      http://localhost:7493
Rescan        Scan now in the viewer, while this runs
Add sources   cloud, MDM or SIEM: the viewer's welcome page or Sources tab

Leave this running to scan this machine from the viewer. Ctrl-C stops that; Deckard keeps running.
```

Open [localhost:7493](http://localhost:7493) to see every AI agent Deckard has found, where
it is, when it was first and last seen, and whether the latest scan still reports it. The
viewer also shows how each source's scans are going, and puts what needs attention at the top:
new agents, failing scans, and cloud scopes or machines Deckard couldn't read. Click an agent
for everything its source reported. The **MCP servers** tab lists the MCP servers your
sources report, with the tools seen on each and the agents using it. The **Agent
frameworks** tab lists the libraries agents are built with, such as LangChain, found on each
machine, with every environment they're installed in. While `./start.sh` runs,
**Scan now** on this machine's source rescans it (or run `./start.sh` again); each cloud, MDM
and SIEM source has a **Scan now** button on the Sources tab, and **Add source** there
adds one, with a connection test first.

Next, add your cloud, MDM or SIEM sources to
[`docker-compose/discovery.yaml`](docker-compose/discovery.yaml) (it has commented
examples), and point its `destination` at your own Elasticsearch, Splunk or webhook. Deckard
reads the file only when its container starts, so apply each change with
`docker compose up -d --force-recreate deckard`. See
[`docker-compose/`](docker-compose/README.md) for more.

### On Windows

`start.sh` and the coding agent's setup run on macOS and Linux. On Windows, run the two
steps yourself. You need Docker Desktop and osquery 5.17.0 or later (its `.msi` installer).
From PowerShell:

```powershell
git clone https://github.com/arthur-ai/deckard.git
cd deckard\docker-compose
powershell -NoProfile -ExecutionPolicy Bypass -File .\scan-local.ps1
docker compose up -d --wait
```

`scan-local.ps1` runs the same scan and doesn't need an administrator. Deckard sends what
it found to Elasticsearch within a minute of starting: open the viewer at
[localhost:7493](http://localhost:7493) as above. To
rescan, run `scan-local.ps1` again, then `docker compose restart deckard`. See
[On Windows](docker-compose/README.md#on-windows) for what the script needs.

## Deploy on Kubernetes

```bash
kubectl create namespace deckard
kubectl -n deckard create secret generic deckard-credentials \
  --from-literal=SPLUNK_HEC_TOKEN="$SPLUNK_HEC_TOKEN"

helm install deckard oci://ghcr.io/arthur-ai/charts/deckard -n deckard --set-file config=discovery.yaml
```

The config references each key in the Secret as `${NAME}`. See the
[chart's README](charts/deckard/README.md) for the details and cloud workload identity.

Each [release](https://github.com/arthur-ai/deckard/releases) publishes the image
`arthurplatform/deckard` and this chart at the same version; add `--version` to pin one.

## Integrations

| Class | Sources |
|---|---|
| Cloud AI platforms and workloads | Vertex AI Agent Engine, AWS Bedrock and AgentCore, Cloud Run and GKE, ECS and EKS, Vercel |
| Endpoints and servers | Jamf Pro, Google Compute Engine, AWS EC2, this machine (`scan-local.sh`, or `scan-local.ps1` on Windows) |
| Network and gateway logs | AWS CloudWatch Logs, Google Cloud Logging |
| Security telemetry | Splunk Enterprise, Elastic Security |

**Destinations:** Elasticsearch and Elastic Security, Splunk HTTP Event Collector, or any
HTTPS webhook.

Missing one you use? [Open an issue](https://github.com/arthur-ai/deckard/issues).

## Documentation

- [How Deckard works](docs/how-it-works.md): discovery classes, sources and scans
- [Events and alerting](docs/events.md): what your SIEM receives and what to alert on
- [Configuration reference](https://github.com/arthur-ai/arthur-engine/blob/main/ml-engine/docs/standalone-discovery.md):
  every source's fields and permissions, destination options, scheduling

## Contributing

Deckard is the standalone discovery mode of the
[Arthur Engine](https://github.com/arthur-ai/arthur-engine), where its code lives. This
repository holds its deployment and docs. Bug reports and integration requests are welcome
in [issues](https://github.com/arthur-ai/deckard/issues); report security issues
privately, as described in [SECURITY.md](SECURITY.md). How releases are made:
[RELEASING.md](RELEASING.md).

## License

[MIT](LICENSE)
