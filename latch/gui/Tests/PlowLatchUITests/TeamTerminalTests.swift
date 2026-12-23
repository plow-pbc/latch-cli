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

    // After a detach it says it's disconnected, and Reconnect, its default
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

    nonisolated private static let tmux = Kitchen.environment(["PATH": "/usr/bin"])["PATH"]!.split(separator: ":").map { "\($0)/tmux" }
        .first(where: FileManager.default.isExecutableFile)

    // On a real tmux, with kitchen's own way of attaching: alone, the session
    // is Plow's size. Open in another window too, it keeps that one's size
    // through being shown and Plow coming to the front, until a click or a key
    // in Plow's; leaving the row gives the other its size back.
    @Test(.enabled(if: tmux != nil)) func onlyAClickOrAKeyTakesASessionsSizeFromAnotherWindow() async throws {
        // Run in its folder: a socket's whole path would be too long.
        let tmux = try #require(Self.tmux), here = "cd '\(runner.folder.path)' && exec"
        @discardableResult func ask(_ command: String) throws -> String {
            let process = Process(), out = Pipe()
            (process.executableURL, process.arguments, process.standardOutput) = (URL(filePath: "/bin/sh"), ["-c", "\(here) \(tmux) -S s -f /dev/null \(command)"], out)
            try process.run()
            return String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        }
        try ask("new-session -d -s kitchen cat")
        defer { _ = try? ask("kill-server") }
        func size() -> String? { try? ask("display -p -t kitchen '#{window_width}x#{window_height}'").trimmingCharacters(in: .newlines) }
        // Less tmux's own line at the bottom.
        func fits(_ terminal: ProcessTerminal) -> Bool { size() == "\(terminal.terminalDimensions.cols)x\(terminal.terminalDimensions.rows - 1)" }

        let app = try await app(attach: "\(here) tmux -S s set-option -t =kitchen: status on ';' attach-session -t =kitchen")
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        func shown() -> ProcessTerminal? { terminals(in: window.contentView).first }
        await waitUntil { shown().map(fits) == true }

        let other = terminal("\(here) \(tmux) -S s attach -t kitchen")
        defer { other.stop() }
        _ = show(other)
        await waitUntil { fits(other) }
        let stopped = try #require(app.rows.first { $0.team?.running == false }).id
        for (type, mark) in [(NSEvent.EventType.leftMouseDown, "before a click"), (.keyDown, "before a key")] {
            app.selectedRow = stopped
            await waitUntil { window.layoutIfNeeded(); return shown() == nil && fits(other) }
            app.selectedRow = nil
            await waitUntil { window.layoutIfNeeded(); return (try? ask("list-clients").split(separator: "\n").count) == 2 }
            let plow = try #require(shown())
            NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
            // Its answer comes after all that tmux was asked before.
            plow.process.send(data: Array("\(mark)\n".utf8)[...])
            await waitUntil { self.text(other).contains(mark) }
            #expect(fits(other))
            window.makeFirstResponder(plow)
            let place = plow.convert(CGPoint(x: 50, y: 50), to: nil)
            NSApp.sendEvent(try #require(type == .keyDown
                ? .keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
                            characters: "x", charactersIgnoringModifiers: "x", isARepeat: false, keyCode: 7)
                : .mouseEvent(with: type, location: place, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
                              eventNumber: 0, clickCount: 1, pressure: 1)))
            await waitUntil { fits(plow) }
        }
        app.selectedRow = stopped
        await waitUntil { window.layoutIfNeeded(); return fits(other) }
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
