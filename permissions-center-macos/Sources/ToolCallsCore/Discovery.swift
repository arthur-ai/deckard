import Foundation

/// One thing that gave an agent away: a package, an app, a folder.
public struct FoundEvidence: Equatable {
    public let route: String
    public let id: String
    public let path: String

    /// "npm package: /usr/local/lib/node_modules/…"
    public var text: String {
        (Discovery.routes[route] ?? "Found") + ": " + (path.hasPrefix("/") ? path : id)
    }
}

/// An agent `discover.py` found on this Mac.
public struct FoundAgent: Equatable, Identifiable {
    public let id: String
    public let name: String
    public let type: String
    public let version: String
    public let running: Bool
    public let traceOnly: Bool
    public let isNew: Bool
    public let evidence: [FoundEvidence]
    /// Governed, but not in the last scan.
    public var unseen = false

    public var status: String {
        unseen ? "Not in the last scan" : running ? "Running" : traceOnly ? "Settings folder only" : "Installed"
    }
}

/// Whether the guard can be in another agent, and is: from `apply.py status`,
/// which reads guard/agents.json. An agent it doesn't list can't be governed yet.
public struct GovernedAgent: Equatable {
    public let id: String
    public let name: String
    /// on | off | waiting | unfinished | broken | through | partly
    public let state: String
    public let canAsk: Bool
    public let through: Bool
    public let step: String
    public let note: String

    public static func parse(_ value: Any?) -> [String: GovernedAgent] {
        var out: [String: GovernedAgent] = [:]
        for (id, raw) in ((value as? [String: Any]) ?? [:]).prefix(200) {
            guard let a = raw as? [String: Any] else { continue }
            let state = Clean.text(a["state"], max: 10)
            guard ["on", "off", "waiting", "unfinished", "broken", "through"].contains(state) else { continue }
            out[id] = GovernedAgent(
                id: Clean.text(id, max: 80), name: Clean.text(a["name"], max: 80),
                state: state == "through" && (a["partly"] as? Bool ?? false) ? "partly" : state,
                canAsk: a["canAsk"] as? Bool ?? false, through: !Clean.text(a["through"], max: 20).isEmpty,
                step: Clean.text(a["step"], max: 400), note: Clean.text(a["note"], max: 400))
        }
        return out
    }

    /// The row's label; nil is an agent there is no way into yet.
    public static func label(_ agent: GovernedAgent?) -> String {
        switch agent?.state {
        case "on", "through": return "Governed"
        case "off": return "Not governed"
        case "waiting": return "When the guard is on"
        case "unfinished": return "One step left"
        case "broken": return "Hook missing"
        case "partly": return "Partly governed"
        default: return "Can't govern yet"
        }
    }

    public static func about(_ agent: GovernedAgent?) -> String {
        switch agent?.state {
        case "on": return "Deckard's hook is in this agent's settings, so your rules apply to its tool calls."
        case "off": return "Govern adds Deckard's hook to this agent's settings, so your rules apply to its tool calls."
        case "waiting": return "The guard is off. Your rules will apply to this agent when you turn it on."
        case "unfinished": return "Deckard's hook is in place, but this agent won't run it until you do the step below. Your rules don't apply to it yet."
        case "broken": return "Deckard's hook is no longer in this agent's settings, so your rules don't apply to it."
        case "through": return "This agent runs the hook Deckard put in Claude Code's settings, so your rules apply to it too."
        case "partly": return "Your rules reach only part of what this agent does."
        default: return "Deckard has no way to check this agent's tool calls before they run."
        }
    }

    /// The agents the guard was put in that the scan didn't list, so they can be let go.
    public static func unseen(_ agents: [String: GovernedAgent], found: [FoundAgent]) -> [FoundAgent] {
        let seen = Set(found.map(\.id))
        return agents.values
            .filter { ["on", "waiting", "unfinished", "broken"].contains($0.state) && !$0.through && !seen.contains($0.id) }
            .sorted { $0.name < $1.name }
            .map { FoundAgent(id: $0.id, name: $0.name, type: "", version: "", running: false, traceOnly: false,
                              isNew: false, evidence: [], unseen: true) }
    }
}

/// What one scan found, checked and bounded; nil before the first scan.
public struct Discovery: Equatable {
    public let scannedAt: Int64
    public let specVersion: String
    public let known: Int
    public let agents: [FoundAgent]
    /// The sources that couldn't be read, in words.
    public let gaps: [String]

    public static func parse(_ object: [String: Any]) -> Discovery? {
        guard object["agents"] is [Any] else { return nil }
        return Discovery(
            scannedAt: Clean.ms(object["scannedAt"]),
            specVersion: Clean.text(object["specVersion"], max: 20),
            known: Clean.count(object["known"]),
            agents: Clean.list(object["agents"], max: 200).map { a in
                FoundAgent(
                    id: Clean.text(a["id"], max: 80), name: Clean.text(a["name"], max: 80),
                    type: Clean.text(a["type"], max: 60), version: Clean.text(a["version"], max: 40),
                    running: a["running"] as? Bool ?? false, traceOnly: a["traceOnly"] as? Bool ?? false,
                    isNew: a["new"] as? Bool ?? false,
                    evidence: Clean.list(a["evidence"], max: 12).map {
                        FoundEvidence(route: Clean.text($0["route"], max: 40), id: Clean.text($0["id"], max: 400),
                                      path: Clean.text($0["path"], max: 400))
                    })
            }.filter { !$0.id.isEmpty },
            gaps: Clean.list(object["gaps"], max: 30).map {
                let source = Clean.text($0["source"], max: 40)
                return sources[source] ?? source
            })
    }

    static let routes = [
        "bundle_ids": "App",
        "homebrew": "Homebrew",
        "launchd_prefixes": "Background service",
        "running_apps": "Running app",
        "npm": "npm package",
        "running_npm": "Running npm package",
        "pypi": "Python tool",
        "python_packages": "Python package",
        "extension_ids": "Browser extension",
        "native_messaging_hosts": "Browser connection",
        "vscode_extensions": "Editor extension",
        "jetbrains_plugins": "JetBrains plugin",
        "images": "Container image",
        "container_images": "Running container",
        "image_labels": "Container image",
        "state_dirs": "Settings folder",
        "binaries": "Program",
        "process_paths": "Running program",
        "model_stores": "Model folder",
        "deb_packages": "Debian package",
        "rpm_packages": "RPM package",
        "desktop_ids": "App launcher",
        "systemd_prefixes": "Background service",
    ]

    static let sources = [
        "apps": "apps",
        "browser": "browser extensions",
        "containers": "containers",
        "desktop-linux": "app launchers",
        "filesystem": "home folders",
        "filesystem-linux": "home folders",
        "homebrew": "Homebrew",
        "jetbrains": "JetBrains plugins",
        "mcp-servers": "MCP servers",
        "native-messaging": "browser connections",
        "native-messaging-linux": "browser connections",
        "packages": "npm packages",
        "packages-linux": "Debian and RPM packages",
        "ports": "open ports",
        "projects": "project folders",
        "running": "running programs",
        "running-darwin": "running apps",
        "runtime": "background services",
        "runtime-linux": "background services",
        "systemd": "background services",
        "vscode": "editor extensions",
    ]

    /// Why a scan failed, from the script's {"error": ...}.
    public static func failure(_ object: [String: Any]?) -> String {
        switch object?["error"] as? String {
        case "osquery": return "Discovering agents needs osquery. Install it with “brew install --cask osquery”, then try again."
        case "download": return "Couldn't download ai-detection-spec. Check your connection and try again."
        default: return "The scan didn't work. Try again."
        }
    }
}
