import AppKit
import SwiftTerm
import SwiftUI
import Synchronization
import Testing
@testable import PlowLatchUI

/// The terminal in Agent Teams, on stand-in programs in windows off every
/// display. Nothing here reaches the person's clipboard: copies go to a
/// pasteboard of the test's own.
@MainActor
final class TeamTerminalTests {
    private let folder = ContractTests.latchDir.appending(path: "../.dev/tests/terminal-\(UUID().uuidString.prefix(8))").standardized
    private let pasteboard = NSPasteboard.withUniqueName()
    private let team = Team(id: "k1", name: "scout", cwd: "/s", running: true, attachCommand: "kitchen attach --kitchen-id='k1'", agentUID: "u1")
    private var windows: [NSWindow] = []

    init() throws { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }

    isolated deinit {
        windows.forEach { $0.close() }
        pasteboard.releaseGlobally()
        try? FileManager.default.removeItem(at: folder)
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

    /// An app whose kitchen is `attach`, a script, with `status` its lead's states in turn.
    private func app(attach: String = "echo attached; exec cat", states: [String] = ["idle"]) throws -> AppModel {
        let program = folder.appending(path: "kitchen"), left = Mutex(states)
        try "#!/bin/sh\n\(attach)\n".write(to: program, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: program.path)
        let kitchen = Kitchen(run: { run in
            guard run.arguments == ["ls"] else {
                let state = left.withLock { $0.count > 1 ? $0.removeFirst() : $0[0] }
                return Data(#"{"agents":[{"name":"sous","state":"\#(state)"}]}"#.utf8)
            }
            return Data(#"{"kitchens":[{"attach_command":"a","cwd":"/s","id":"k1","name":"scout","running":true}]}"#.utf8)
        }, program: { program })
        return AppModel(client: TeamsTests.Agents(), kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
    }

    // A team on this Mac shows its session; a cloud agent, one of your own
    // that leads no team here, and a stopped team show none, and leaving a
    // row ends its attach.
    @Test func onlyALiveTeamOnThisMacHasATerminal() async throws {
        let app = try app()
        app.place = .account(.agents)
        await app.refreshAgentList()
        app.stage(teams: [team, Team(id: "k2", name: "idle", cwd: "/s", running: false)])
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        app.selectedRow = "k1"
        await waitUntil(within: .seconds(10)) { self.terminals(in: window.contentView).first.map { self.text($0).contains("attached") } == true }
        let shown = try #require(terminals(in: window.contentView).first)
        for row in app.rows where row.team?.id != "k1" {
            app.selectedRow = row.id
            await waitUntil(within: .seconds(10)) { window.layoutIfNeeded(); return self.terminals(in: window.contentView).isEmpty }
        }
        #expect(Set(app.rows.map(\.place)) == [.thisMac, .cloud, .other])
        await waitUntil(within: .seconds(10)) { !shown.process.running }
    }

    // Kitchen calls a lead that just exited starting until it sees its
    // program gone: the row never says so.
    @Test func aLeadThatExitedIsNeverShownStarting() async throws {
        let app = try app(states: ["idle", "starting", "starting", "exited"])
        await app.refreshTeams()
        #expect(app.teams?.first?.state == "Running")
        var shown = ["Running"], done = false
        Task { await app.sessionEnded(team, every: .milliseconds(20)); done = true }
        await waitUntil(within: .seconds(10)) {
            if let state = app.teams?.first?.state, state != shown.last { shown.append(state) }
            return done
        }
        #expect(shown == ["Running", "Not running"] && app.teams?.first?.lead == .exited)
    }

    // After a detach it says the session closed, and Reconnect, its default
    // button, attaches again.
    @Test func reconnectAttachesAgainAfterADetach() async throws {
        let runs = folder.appending(path: "runs")
        let app = try app(attach: #"echo x >> "\#(runs.path)"; [ "$(wc -l < "\#(runs.path)")" -gt 1 ] && { echo back; exec cat; }"#)
        let window = show(NSHostingView(rootView: TeamTerminal(team: team).environment(app)))
        let first = try #require(terminals(in: window.contentView).first)
        await waitUntil(within: .seconds(10)) { !first.process.running }
        let key = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
                                                characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        await waitUntil(within: .seconds(10)) { window.layoutIfNeeded(); return window.performKeyEquivalent(with: key) }
        await waitUntil(within: .seconds(10)) { self.terminals(in: window.contentView).first.map { self.text($0).contains("back") } == true }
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
        let terminal = terminal("trap 'echo resized' WINCH; echo ready; while :; do sleep 0.05; done")
        defer { terminal.stop() }
        let window = show(terminal)
        await waitUntil(within: .seconds(10)) { self.text(terminal).contains("ready") }
        // Past any resize of its first layout.
        try await Task.sleep(for: .milliseconds(300))
        let before = text(terminal).components(separatedBy: "resized").count
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        await waitUntil(within: .seconds(10)) { self.text(terminal).components(separatedBy: "resized").count == before + 1 }
    }

    // A session can put text on the clipboard, as Claude's own copy does,
    // but never read it.
    @Test func aSessionCanCopyButNotReadTheClipboard() async throws {
        pasteboard.setString("secret", forType: .string)
        // "copied" in base64, once the read has had time to be answered.
        let terminal = terminal(#"stty raw -echo min 0 time 5; printf '\033]52;c;?\007'; got=$(dd bs=100 count=1 2>/dev/null | wc -c); printf 'got%d.' $got; printf '\033]52;c;Y29waWVk\007'"#)
        defer { terminal.stop() }
        _ = show(terminal)
        await waitUntil(within: .seconds(10)) { self.pasteboard.string(forType: .string) == "copied" }
        #expect(text(terminal).contains("got0."))
    }
}
