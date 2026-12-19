import AppKit
import SwiftUI
import ToolCallsCore

@main
struct ToolCallsApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var stats = StatsModel.shared

    var body: some Scene {
        // The bar widget: the owl, with the 24-hour count in its tooltip;
        // clicking it opens the popup card.
        MenuBarExtra {
            PopupView()
                .environmentObject(stats)
                .environmentObject(GuardModel.shared)
        } label: {
            Image(nsImage: Owl.image())
                .help("\(stats.stats == nil ? "–" : Fmt.number(stats.total)) tool calls in the last 24 hours")
        }
        .menuBarExtraStyle(.window)
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        // A script that exits before reading its stdin must not kill the app.
        signal(SIGPIPE, SIG_IGN)
        // Menu bar only, no Dock icon (Info.plist says so too; this covers `swift run`).
        NSApp.setActivationPolicy(.accessory)
        // The menu never shows, but its key equivalents make Cmd-C/V/X/A/Z
        // work in the text fields, Cmd-W close the window and Cmd-Q quit.
        NSApp.mainMenu = Self.makeMenu()
        StatsModel.shared.start()
    }

    static func makeMenu() -> NSMenu {
        let main = NSMenu()

        let app = NSMenu()
        app.addItem(withTitle: "Quit Tool Calls", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        main.addItem(submenu: app, title: "Tool Calls")

        let file = NSMenu(title: "File")
        file.addItem(withTitle: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w")
        main.addItem(submenu: file, title: "File")

        let edit = NSMenu(title: "Edit")
        edit.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        let redo = edit.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "z")
        redo.keyEquivalentModifierMask = [.command, .shift]
        edit.addItem(.separator())
        edit.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        main.addItem(submenu: edit, title: "Edit")
        return main
    }
}

private extension NSMenu {
    func addItem(submenu: NSMenu, title: String) {
        let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        item.submenu = submenu
        addItem(item)
    }
}
