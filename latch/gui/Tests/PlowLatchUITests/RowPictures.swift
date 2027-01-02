import AppKit
import SwiftUI
import Testing
@testable import PlowLatchUI

@MainActor @Test func rowPictures() async throws {
    _ = NSApplication.shared
    let app = AppModel(client: VaultClient(), store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
    let out = URL(fileURLWithPath: ProcessInfo.processInfo.environment["PICTURES"]!)
    for dark in [false, true] {
        for state in ["none", "empty", "filled", "saved"] {
            var show: VaultShow = try Fixtures.decode(Fixtures.vaultShows["v1"]!)
            show.editableSecrets = state == "saved" ? ["Access code"] : []
            let editor = VaultEditor(editing: show, on: HostEntry(name: "Example", isThisMac: true))
            let view = NSHostingView(rootView: VaultItemSheet(editor: editor).environment(app).preferredColorScheme(dark ? .dark : .light))
            let window = showOffscreen(view, size: CGSize(width: 480, height: 520))
            defer { window.close() }
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            window.key = true
            window.makeKeyAndOrderFront(nil)
            try await Task.sleep(for: .milliseconds(600))
            func scroll(_ v: NSView) {
                if let s = v as? NSScrollView, let doc = s.documentView, s.bounds.height > 200 {
                    doc.scrollToVisible(NSRect(x: 0, y: doc.bounds.maxY - 1, width: 1, height: 1))
                }
                v.subviews.forEach { scroll($0) }
            }
            scroll(view)
            try await Task.sleep(for: .milliseconds(450))
            if state == "empty" || state == "filled" {
                if let add = buttons(in: view).first(where: { $0.accessibilityLabel() == "Add custom field" }) {
                    add.performClick(nil)
                } else {
                    print("No native add button, inserting model row")
                    editor.secrets.append(.init())
                }
                try await Task.sleep(for: .milliseconds(500))
                if state == "filled" {
                    editor.secrets[0].name = "Access code"
                    editor.secrets[0].value = "example"
                }
                scroll(view)
            }
            try await Task.sleep(for: .milliseconds(600))
            let mode = dark ? "dark" : "light"
            try Render.png(view, to: out.appendingPathComponent("\(mode)-\(state).png"))
        }
    }
}
