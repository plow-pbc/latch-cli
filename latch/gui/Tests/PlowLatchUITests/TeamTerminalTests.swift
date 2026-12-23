import AppKit
import SwiftTerm
import SwiftUI
import Synchronization
import Testing
@testable import PlowLatchUI

/// The terminal in Agent Teams, on stand-in programs in windows off every
/// display, copying to a pasteboard of the test's own, never the person's.
@MainActor
final class TeamTerminalTests {
    private let runner: TeamsTests.Runner
    private let pasteboard = NSPasteboard.withUniqueName()
    private var windows: [NSWindow] = []

    init() throws { runner = try TeamsTests.Runner() }

    isolated deinit {
        windows.forEach { $0.close() }
        pasteboard.releaseGlobally()
        // A view may outlive the test, and its runner with it.
        try? FileManager.default.removeItem(at: runner.folder)
    }

    private func show(_ view: NSView) -> NSWindow {
        let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 900, height: 600), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        window.orderFrontRegardless()
        window.layoutIfNeeded()
        windows.append(window)
        return window
    }

    private func terminal(_ script: String) -> ProcessTerminal {
        let terminal = ProcessTerminal(TerminalCommand(program: URL(filePath: "/bin/sh"), arguments: ["-c", script], environment: ["PATH": "/usr/bin:/bin"]))
        terminal.pasteboard = pasteboard
        return terminal
    }

    private func text(_ terminal: ProcessTerminal) -> String { String(decoding: terminal.getBufferAsData(), as: UTF8.self) }

    private func terminals(in view: NSView?) -> [ProcessTerminal] {
        guard let view else { return [] }
        return (view as? ProcessTerminal).map { [$0] } ?? view.subviews.flatMap(terminals)
    }

    /// Agent Teams, on a kitchen whose `attach` is a script.
    private func app(attach: String = "echo $2; exec cat") async throws -> AppModel {
        try writeTool(runner.program, attach)
        let app = AppModel(client: TeamsTests.Agents(), kitchen: runner.kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        await app.enter(.account(.agents))
        return app
    }

    // A team on this Mac shows its session; a cloud agent, one of your own
    // that leads no team here, and a stopped team show none. The keys go to
    // the team shown: another taking its row ends its attach and shows its own.
    @Test func eachLiveTeamOnThisMacHasItsOwnTerminal() async throws {
        let app = try await app()
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        func shows(_ id: String) -> Bool { terminals(in: window.contentView).first.map { text($0).contains("--kitchen-id=\(id)") } == true }
        await waitUntil { shows("k2") }
        let first = try #require(terminals(in: window.contentView).first)
        app.stage(teams: try #require(app.teams) + [Team(id: "k0", name: "scout", cwd: "/s", running: true, attachCommand: "a", agentUID: "u3")])
        await waitUntil { shows("k0") && !first.process.running }
        #expect(Set(app.rows.map(\.place)) == [.thisMac, .cloud, .other])
        for row in app.rows where row.team?.running != true {
            app.selectedRow = row.id
            await waitUntil { window.layoutIfNeeded(); return self.terminals(in: window.contentView).isEmpty }
        }
    }

    // Kitchen calls a lead that just exited starting until it sees its
    // program gone: the row never says so, even as another team's start is
    // watched.
    @Test func aLeadThatExitedIsNeverShownStarting() async throws {
        let app = try await app(), team = try #require(app.shownRow?.team), state = Mutex("starting")
        runner.status = { #"{"agents":[{"name":"sous","state":"\#(state.withLock { $0 })"}]}"# }
        let ended = Task { await app.sessionEnded(team, every: .milliseconds(100)) }
        await app.refreshTeams()
        #expect(app.shownRow?.team?.state == "Running")
        state.withLock { $0 = "exited" }
        await ended.value
        #expect(app.shownRow?.team?.lead == .exited)
    }

    // After a detach it says the session closed, and Reconnect, its default
    // button, attaches again.
    @Test func reconnectAttachesAgainAfterADetach() async throws {
        let app = try await app(attach: #"cd "\#(runner.folder.path)"; mkdir ran 2>/dev/null || { echo back; exec cat; }"#)
        let window = show(NSHostingView(rootView: TeamTerminal(team: try #require(app.shownRow?.team), kitchen: runner.kitchen).environment(app)))
        let first = try #require(terminals(in: window.contentView).first)
        await waitUntil { !first.process.running }
        let key = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
                                                characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        await waitUntil { window.layoutIfNeeded(); return window.performKeyEquivalent(with: key) }
        await waitUntil { self.terminals(in: window.contentView).first.map { self.text($0).contains("back") } == true }
        #expect(!window.performKeyEquivalent(with: key))
    }

    // Showing it, or Tab, leaves the keyboard where it was: the next key
    // would go to a live agent.
    @Test func showingItNeverTakesTheKeyboard() throws {
        let field = NSTextField(frame: CGRect(x: 0, y: 560, width: 200, height: 24)), content = NSView()
        let terminal = terminal("exec cat")
        defer { terminal.stop() }
        content.addSubview(field)
        let window = show(content)
        window.makeFirstResponder(field)
        let before = window.firstResponder
        content.addSubview(terminal)
        #expect(window.firstResponder === before)
        window.recalculateKeyViewLoop()
        for _ in 0..<5 {
            window.selectNextKeyView(nil)
            #expect(window.firstResponder !== terminal)
        }
    }

    // tmux fits a session to the terminal last used: coming back to the
    // window counts as use, so a larger one attached elsewhere no longer
    // cuts it off.
    @Test func comingBackToTheWindowClaimsTheSessionsSize() async throws {
        // Told to start only once its first layout has sized it.
        let terminal = terminal("read go; trap 'echo resized' WINCH; echo ready; while :; do sleep 0.05; done")
        defer { terminal.stop() }
        let window = show(terminal)
        terminal.process.send(data: Array("go\n".utf8)[...])
        await waitUntil { self.text(terminal).contains("ready") }
        #expect(!text(terminal).contains("resized"))
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        await waitUntil { self.text(terminal).contains("resized") }
    }

    // A session can put text on the clipboard, as Claude's own copy does,
    // but never read it.
    @Test func aSessionCanCopyButNotReadTheClipboard() async throws {
        pasteboard.setString("secret", forType: .string)
        // "copied" in base64, once the read has had time to be answered.
        let terminal = terminal(#"stty raw -echo min 0 time 5; printf '\033]52;c;?\007'; got=$(dd bs=100 count=1 2>/dev/null | wc -c); printf 'got%d.' $got; printf '\033]52;c;Y29waWVk\007'"#)
        defer { terminal.stop() }
        _ = show(terminal)
        await waitUntil { self.pasteboard.string(forType: .string) == "copied" }
        #expect(text(terminal).contains("got0."))
    }
}
