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

    public var status: String {
        running ? "Running" : traceOnly ? "Settings folder only" : "Installed"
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
