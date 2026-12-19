// swift-tools-version:5.9
import PackageDescription

// Tool Calls for macOS: a menu-bar app showing each coding agent's tool calls
// over the last 24 hours, its permissions, and agent-guard. The data and the
// guard are the Omarchy plugin's Python scripts in ../permissions-center-menu;
// build.sh copies them into the app bundle.
let package = Package(
    name: "ToolCalls",
    platforms: [.macOS(.v13)],
    targets: [
        // Foundation only: parsing the scripts' output and running them.
        .target(name: "ToolCallsCore"),
        // The SwiftUI menu-bar app.
        .executableTarget(name: "ToolCalls", dependencies: ["ToolCallsCore"]),
        .testTarget(name: "ToolCallsCoreTests", dependencies: ["ToolCallsCore"]),
    ]
)
