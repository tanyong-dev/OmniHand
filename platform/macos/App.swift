import SwiftUI

final class Delegate: NSObject, NSApplicationDelegate {
    let inventory = Inventory()
    let bridge = ConsoleBridge()
    func applicationDidFinishLaunching(_ notification: Notification) {
        inventory.local.channel.start(inventory.local)
        inventory.discover()
        inventory.restoreConnections()
        do { try bridge.start(inventory) } catch { inventory.bridgeFailed = true }
        NSApp.activate(ignoringOtherApps: true)
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) { bridge.stop(); inventory.shutdown() }
}

@main struct LabConsole: App {
    @NSApplicationDelegateAdaptor(Delegate.self) var delegate
    var body: some Scene {
        Window("OmniHand", id: "console") {
            Console(inventory: delegate.inventory)
        }.defaultSize(width: 1080, height: 695).windowResizability(.contentMinSize)
    }
}
