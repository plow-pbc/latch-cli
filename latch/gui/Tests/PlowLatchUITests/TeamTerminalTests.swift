import AppKit
@testable import SwiftTerm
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

    /// A window that's the key one only when told, as the app never comes forward.
    private final class Window: Offscreen {
        var key = false
        override var isKeyWindow: Bool { key }
    }

    private func show(_ view: NSView) -> Window {
        let window = Window(contentRect: CGRect(x: -4000, y: -4000, width: 900, height: 600), styleMask: [.titled], backing: .buffered, defer: false)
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
    private func app(attach: String = "echo $*; exec cat") async throws -> AppModel {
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
        #expect(text(try #require(terminals(in: window.contentView).first)).contains("attach sous"))
        for row in app.rows where row.team?.running != true {
            app.selectedRow = row.id
            await waitUntil { window.layoutIfNeeded(); return self.terminals(in: window.contentView).isEmpty }
        }
    }

    // A lead can exit with its cooks still running, its session then showing
    // one: the terminal goes, though its attach goes on. A read that fails
    // says nothing of the lead, so it stays.
    @Test func aTerminalLastsAsLongAsItsLead() async throws {
        let failed = LatchError.unreachable("Busy."), said = Mutex<Result<String, LatchError>>(.failure(failed)), app = try await app()
        let window = show(NSHostingView(rootView: AgentsView().environment(app))), first = try #require(terminals(in: window.contentView).first)
        await waitUntil { self.text(first).contains("attach") }
        runner.status = { try said.withLock { $0 }.get() }
        let reads = Mutex(0)
        runner.listing = { if reads.withLock({ $0 += 1; return $0 }) == 3 { throw failed } }
        app.place = .account(.agents)
        let watch = Task { await app.watchTeams(every: .milliseconds(20)) }
        defer { watch.cancel() }
        await waitUntil { window.layoutIfNeeded(); return reads.withLock { $0 } > 6 }
        #expect(terminals(in: window.contentView).first === first && first.process.running)
        said.withLock { $0 = .success(#"{"agents":[{"name":"ada","state":"idle"},{"name":"sous","state":"exited"}]}"#) }
        await waitUntil(within: .seconds(10)) { window.layoutIfNeeded(); return self.terminals(in: window.contentView).isEmpty }
        #expect(app.shownRow?.team?.state == "Not running")
        await waitUntil { !first.process.running }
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

    // tmux fits a session to the terminal last used: coming back to the
    // window counts as use, so a larger one attached elsewhere no longer
    // cuts it off; so too when what attached is run by setup.
    @Test(arguments: [false, true]) func comingBackToTheWindowClaimsTheSessionsSize(inSetup: Bool) async throws {
        // Told to start only once its first layout has sized it.
        let session = "read go; trap 'echo resized' WINCH; echo ready; while :; do sleep 0.05; done"
        let terminal = terminal(inSetup ? "(\(session)); true" : session)
        defer { terminal.stop() }
        let window = show(terminal)
        terminal.process.send(data: Array("go\n".utf8)[...])
        await waitUntil { self.text(terminal).contains("ready") }
        #expect(!text(terminal).contains("resized"))
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        await waitUntil { self.text(terminal).contains("resized") }
    }

    // It takes the Mac's light or dark look as that changes, and tells a
    // program that asked, which then finds the new background: how Claude's
    // "auto" theme follows it.
    @Test(arguments: [(NSAppearance.Name.aqua, NSAppearance.Name.darkAqua, "997;1", "rgb:170a/170a/1999"), (.darkAqua, .aqua, "997;2", "rgb:ffff/ffff/ffff")])
    func aProgramHearsTheMacsLookChange(from: NSAppearance.Name, to: NSAppearance.Name, told: String, background: String) async throws {
        let terminal = terminal(#"stty raw -echo; printf '\033[?2031hready.'; dd bs=1 count=9 2>/dev/null | tr -d '\033'; printf '\033]11;?\007'; dd bs=1 count=24 2>/dev/null | tr -d '\033'; exec cat"#)
        defer { terminal.stop() }
        let window = show(terminal)
        window.appearance = NSAppearance(named: from)
        await waitUntil { self.text(terminal).contains("ready.") }
        window.appearance = NSAppearance(named: to)
        await waitUntil { self.text(terminal).contains(told) && self.text(terminal).contains(background) }
    }

    // A session can put text on the clipboard, as Claude's own copy does,
    // while it has the keyboard, but never read it.
    @Test func aSessionCanCopyButNotReadTheClipboard() async throws {
        pasteboard.setString("secret", forType: .string)
        // "copied" in base64, once the read has had time to be answered. It
        // then stays: SwiftTerm may drop what a program says as it exits.
        let terminal = terminal(#"stty raw -echo min 0 time 5; printf '\033]52;c;?\007'; got=$(dd bs=100 count=1 2>/dev/null | wc -c); printf 'got%d.' $got; printf '\033]52;c;Y29waWVk\007'; stty min 1; exec cat"#)
        defer { terminal.stop() }
        let window = show(terminal)
        for (key, focused) in [(true, false), (false, true)] {
            window.key = key
            window.makeFirstResponder(focused ? terminal : nil)
            terminal.clipboardCopy(source: terminal, content: Data("elsewhere".utf8))
            #expect(pasteboard.string(forType: .string) == "secret")
        }
        window.key = true
        await waitUntil { self.pasteboard.string(forType: .string) == "copied" }
        #expect(text(terminal).contains("got0."))
    }

    // SwiftTerm's own check decides which web links open; other kinds never
    // do. Neither its alerts nor a browser opens here.
    @Test func onlyWebLinksSwiftTermAllowsOpen() async throws {
        let terminal = terminal("exec cat")
        defer { terminal.stop() }
        _ = show(terminal)
        var opened: [String] = [], said: [String] = []
        let click = { (link: String) in
            terminal.activateLink(link, params: [:], isExplicit: true, presentAlert: { alert, _, _ in said.append(alert.messageText) }, open: { opened.append($0.absoluteString) })
        }
        click("https:///no-host")
        await waitUntil { !said.isEmpty }
        try #require(said == ["Link blocked"], "The next links would open a browser.")
        click("https://example.com/\u{202E}gpj.exe")
        await waitUntil { said.count == 2 }
        for link in ["file:///etc/hosts", "mailto:a@example.com", "x-app://run", "HTTPS://example.com/ok"] { click(link) }
        await waitUntil { !opened.isEmpty }
        #expect(opened == ["HTTPS://example.com/ok"] && said == ["Link blocked", "Link blocked"])
    }

    /// Agent Teams, with stand-ins for plow, kitchen and claude in the
    /// test's folder, and samson in it, listed once there and live once
    /// started; `opened` runs as Terminal would be opened.
    private func samson(client: any LatchClient = TeamsTests.Agents(), signedOut: Bool = true, opened: @escaping (URL) -> Void = { _ in }) async throws -> AppModel {
        let home = runner.folder.path, tools = runner.program.deletingLastPathComponent()
        let real = ["plow", "kitchen", "claude", "codex", "latch", "tmux"].filter { name in ["/usr/bin", "/bin"].contains { FileManager.default.fileExists(atPath: "\($0)/\(name)") } }
        try #require(real.isEmpty, "It would run this Mac's own programs.")
        try writeTool(tools.appending(path: "claude"), #"echo Paste code; read code; [ "$code" = good ] || { echo Bad code; exit 1; }"#)
        // What it leaves behind outlasts a hang-up by a second.
        try writeTool(tools.appending(path: "plow"), #"""
            [ $1 = setup ] || exit 0
            echo "$*" >> "$HOME/setups"; (trap '' HUP; while kill -0 $$; do sleep 0.1; done; sleep 1) 2>/dev/null & claude || exit
            mkdir -p "$HOME/Plow/agents/samson/.plow"; touch "$HOME/started"; kitchen attach sous; echo Left
            """#)
        try writeTool(tools.appending(path: "kitchen"), #"case $1 in open) touch "$HOME/started";; attach) echo $$ >> "$HOME/attached"; echo session; while [ -e "$HOME/started" ]; do read -t 1 line && break; done;; esac"#)
        var kitchen = Kitchen(run: { run in
            if run.arguments.first == "status" { return Data(#"{"agents":[{"name":"sous","state":"idle"}]}"#.utf8) }
            if run.arguments.first == "suspend" { try FileManager.default.removeItem(atPath: "\(home)/started") }
            if run.arguments.first == "open" { try Data().write(to: URL(filePath: "\(home)/started")) }
            let cwd = "\(home)/Plow/agents/samson", there = FileManager.default.fileExists(atPath: cwd), live = FileManager.default.fileExists(atPath: "\(home)/started")
            return Data(#"{"kitchens":[\#(there ? #"{"id":"k9","name":"sam","cwd":"\#(cwd)","running":\#(live),"attach_command":\#(live ? #""a""# : "null")}"# : "")]}"#.utf8)
        }, program: { tools.appending(path: $0) }, latch: (tools.appending(path: "latch"), runner.folder), scripts: runner.folder)
        kitchen.environment = ["HOME": home, "PATH": "\(tools.path):/usr/bin:/bin"]
        kitchen.credentials = runner.folder.appending(path: "credentials")
        kitchen.missing = { signedOut ? .claudeSignIn : nil }
        let app = AppModel(client: client, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.open = opened
        await app.enter(.account(.agents))
        return app
    }

    /// Creates samson in New Team, up to its sign-in.
    private func create(_ app: AppModel) async throws -> TeamSetup {
        let sheet = TeamSheet(home: runner.folder.path)
        sheet.name = "samson"
        app.sheet = .team(sheet)
        await sheet.submit(app: app)
        #expect(app.sheet == nil && sheet.error == nil)
        let setup = try #require(app.setups.first)
        await signIn(setup)
        return setup
    }

    private func signIn(_ setup: TeamSetup) async { await waitUntil { setup.terminal.map(self.text)?.contains("Paste code") == true } }

    private func type(_ line: String, in setup: TeamSetup) { setup.terminal?.process.send(data: Array("\(line)\n".utf8)[...]) }

    private func lines(_ file: String) -> [String] {
        (try? String(contentsOf: runner.folder.appending(path: file), encoding: .utf8))?.split(separator: "\n").map(String.init) ?? []
    }

    // A new team is set up in a row of its own, which goes on out of sight;
    // once live, that same terminal is the team's, with no second attach,
    // through its agent joining the row. Leaving it then ends it, and coming
    // back attaches.
    @Test func aNewTeamKeepsTheTerminalItWasSetUpIn() async throws {
        let app = try await samson()
        app.stage(agents: .init(agents: try #require(app.agents).filter { $0.uid != "u1" }), standings: [:])
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        let setup = try await create(app), terminal = try #require(setup.terminal), pid = terminal.process.shellPid
        #expect(app.shownRow == .setup(setup) && app.shownRow?.place == .thisMac && app.quitQuestion() != nil)
        func shows(_ wanted: ProcessTerminal?) -> Bool { window.layoutIfNeeded(); return terminals(in: window.contentView).first === wanted }
        await waitUntil { shows(terminal) }
        app.selectedRow = "u2"
        await waitUntil { shows(nil) }
        #expect(terminal.process.running)
        app.selectedRow = setup.folder
        await waitUntil { shows(terminal) }
        type("good", in: setup)
        // Another page shows: the one watch goes on for the setup.
        app.place = .account(.activity)
        let watch = Task { await app.watchTeams(every: .milliseconds(5)) }
        defer { watch.cancel() }
        // The agent setup made is listed once its team is live.
        await waitUntil { app.setups.isEmpty && app.agents?.contains { $0.uid == "u1" } == true }
        app.place = .account(.agents)
        #expect(app.setups.isEmpty && app.shownRow?.team?.id == "k9" && app.quitQuestion() == nil)
        await waitUntil { self.lines("attached").count == 1 && self.text(terminal).contains("session") }
        try "# plow-agent-uid: u1\n".write(to: runner.folder.appending(path: "Plow/agents/samson/.plow/agent.env"), atomically: true, encoding: .utf8)
        await app.refreshTeams()
        try await Task.sleep(for: .milliseconds(300))
        #expect(app.shownRow?.id == "u1" && shows(terminal))
        #expect(terminal.process.running && terminal.process.shellPid == pid && lines("attached").count == 1 && lines("setups").count == 1)
        app.selectedRow = "u2"
        await waitUntil { !terminal.process.running }
        app.selectedRow = "k9"
        await waitUntil { self.lines("attached").count == 2 }
        #expect(!shows(terminal))
    }

    // A team that went live out of sight, then stopped and started there,
    // shows its new session, not that setup's ended.
    @Test func aSessionThatEndedOutOfSightIsForgotten() async throws {
        let app = try await samson(), setup = try await create(app), terminal = try #require(setup.terminal)
        app.stage(agents: .init(agents: try #require(app.agents).filter { $0.uid != "u1" }), standings: [:])
        app.selectedRow = "u2"
        type("good", in: setup)
        await waitUntil { self.lines("attached").count == 1 }
        await app.refreshTeams()
        // Whatever found it live, the agent setup made is listed.
        await waitUntil(within: .seconds(10)) { app.agents?.contains { $0.uid == "u1" } == true }
        let team = try #require(app.teams?.first)
        #expect(app.attached[team.id] === terminal)
        await app.setRunning(team, false)
        await waitUntil { !terminal.process.running }
        try Data().write(to: runner.folder.appending(path: "started"))
        await app.refreshTeams()
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        app.selectedRow = team.id
        await waitUntil { window.layoutIfNeeded(); return self.terminals(in: window.contentView).first.map { $0.process.running && self.text($0).contains("session") } == true }
        #expect(lines("attached").count == 2)
    }

    // Moving to the team's row can take it out of the window for a moment,
    // which isn't leaving it.
    @Test func aTerminalBetweenRowsIsNotLeft() async throws {
        let terminal = terminal("exec cat"), view = NSView()
        defer { terminal.stop() }
        _ = show(view)
        var left = false
        terminal.left = { left = true }
        view.addSubview(terminal)
        terminal.removeFromSuperview()
        try await Task.sleep(for: .milliseconds(50))
        view.addSubview(terminal)
        try await Task.sleep(for: .seconds(1))
        #expect(!left)
        terminal.removeFromSuperview()
        await waitUntil { left }
    }

    // Left with Ctrl-b d, setup's terminal says it's disconnected, as any
    // team's does, and only Reconnect attaches again.
    @Test func leavingTheSessionAfterSetupDisconnects() async throws {
        let app = try await samson()
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        let setup = try await create(app), terminal = try #require(setup.terminal)
        type("good", in: setup)
        await waitUntil { self.lines("attached").count == 1 }
        await app.refreshTeams()
        type("", in: setup)
        await waitUntil { !terminal.process.running }
        let key = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
                                                characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        #expect(lines("attached").count == 1)
        await waitUntil { window.layoutIfNeeded(); return window.performKeyEquivalent(with: key) }
        await waitUntil { self.lines("attached").count == 2 }
    }

    // A setup that ends first keeps its last words, runs again on just what
    // was asked, and closes. New Team on its folder meanwhile only shows it.
    @Test func aSetupThatEndsCanRunAgainOrClose() async throws {
        let app = try await samson(), setup = try await create(app)
        app.selectedRow = "u2"
        #expect(try await create(app) == setup && app.shownRow == .setup(setup) && lines("setups").count == 1)
        type("bad", in: setup)
        await waitUntil { setup.state == .ended }
        #expect(setup.terminal.map(text)?.contains("Bad code") == true && app.quitQuestion() == nil && app.shownRow == .setup(setup))
        app.runAgain(setup)
        await signIn(setup)
        #expect(setup.state == .here && lines("setups").count == 2 && Set(lines("setups")).count == 1)
        type("bad", in: setup)
        await waitUntil { setup.state == .ended }
        app.close(setup)
        #expect(app.setups.isEmpty && app.shownRow?.id == "u2")
    }

    // Open in Terminal opens the same setup only once all of Plow's own has
    // gone, then waits for the team, whose terminal then attaches.
    @Test func openInTerminalStopsPlowsOwnSetupFirst() async throws {
        var left: [Int32] = [], group: pid_t = 0, script: URL?
        let app = try await samson { left.append(kill(-group, 0)); script = $0 }
        let window = show(NSHostingView(rootView: AgentsView().environment(app))), setup = try await create(app)
        group = try #require(setup.terminal).process.shellPid
        try #require(group > 0 && kill(-group, 0) == 0)
        await app.openInTerminal(setup)
        #expect(left == [-1] && setup.state == .inTerminal && app.quitQuestion() == nil)
        #expect(try String(contentsOf: #require(script), encoding: .utf8).contains(" setup --folder='\(setup.folder)' "))
        try FileManager.default.createDirectory(atPath: setup.folder, withIntermediateDirectories: true)
        try Data().write(to: runner.folder.appending(path: "started"))
        await app.refreshTeams()
        await waitUntil { window.layoutIfNeeded(); return self.lines("attached").count == 1 }
        #expect(app.setups.isEmpty && lines("setups").count == 1)
    }

    // Closed, or run again, while Plow's own stops, it doesn't open Terminal.
    @Test(arguments: [false, true]) func openInTerminalCanBeCalledOff(byClosing: Bool) async throws {
        let app = try await samson { Issue.record("opened \($0)") }, setup = try await create(app)
        let opening = Task.immediate { await app.openInTerminal(setup) }
        #expect(setup.state == .inTerminal)
        if byClosing { app.close(setup) } else { app.runAgain(setup) }
        await opening.value
        #expect(app.setups == (byClosing ? [] : [setup]) && setup.state == (byClosing ? .inTerminal : .here))
        app.endSetups()
    }

    // With Claude signed out, Start signs in and starts in the team's row.
    @Test func aSignedOutStartRunsInTheTeamsRow() async throws {
        try FileManager.default.createDirectory(at: runner.folder.appending(path: "Plow/agents/samson"), withIntermediateDirectories: true)
        let app = try await samson(), team = try #require(app.teams?.first)
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        await app.setRunning(team, true)
        let setup = try #require(app.setups.first), terminal = try #require(setup.terminal)
        #expect(app.rows.count == 4 && app.shownRow?.team == team && app.quitQuestion()?.messageText == "Quit Plow while sam is starting?")
        await signIn(setup)
        type("good", in: setup)
        await waitUntil { self.lines("attached").count == 1 }
        await app.refreshTeams()
        await waitUntil { window.layoutIfNeeded(); return self.terminals(in: window.contentView).first === terminal }
        #expect(app.setups.isEmpty && terminal.process.running && lines("attached").count == 1)
    }

    // Quitting asks only while a setup runs with no live team; quit, setup
    // is hung up on, as when a Terminal window closes. Closing the window
    // asks the same, and stays open.
    @Test func quittingAsksOnlyWhileASetupRuns() async throws {
        let latch = UpdatingClient(), app = try await samson(client: latch)
        var asked: [String] = [], quits = false
        app.askToQuit = { asked.append($0.messageText); return quits }
        #expect(app.mayQuit() && asked.isEmpty)
        let setup = try await create(app), group = try #require(setup.terminal).process.shellPid
        #expect(!app.mayQuit() && asked.count == 1 && kill(-group, 0) == 0)
        let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 900, height: 600), styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let main = MainWindowController(app: app, window: window, defaults: nil), before = PlowLatchApp.model
        window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        window.orderFrontRegardless()
        windows.append(window)
        var replies: [NSApplication.TerminateReply] = []
        app.quit = { replies.append(AppDelegate().applicationShouldTerminate(.shared)) }
        PlowLatchApp.model = app
        let closes = main.windowShouldClose(window)
        PlowLatchApp.model = before
        #expect(!closes && replies == [.terminateCancel] && asked.count == 2 && kill(-group, 0) == 0)
        // The installer quits Plow with a signal, which asks nothing.
        await app.installUpdate()
        #expect(latch.calls.isEmpty && asked.count == 3)
        quits = true
        await app.installUpdate()
        #expect(latch.calls.first == "update" && app.mayQuit() && asked.count == 5)
        app.endSetups()
        await waitUntil { kill(-group, 0) != 0 }
        #expect(!FileManager.default.fileExists(atPath: setup.folder))
    }

    // An update quits Plow without asking once it's downloaded, so none
    // starts meanwhile.
    @Test func noSetupStartsDuringAnUpdate() async throws {
        let latch = UpdatingClient(), app = try await samson(client: latch), sheet = TeamSheet(home: runner.folder.path)
        let begun = Gate(), release = Gate()
        latch.updating = { await begun.open(); await release.wait() }
        let update = Task { await app.installUpdate() }
        await begun.wait()
        sheet.name = "samson"
        app.sheet = .team(sheet)
        await sheet.submit(app: app)
        #expect(app.setups.isEmpty && sheet.error?.message == "Plow is updating. Try again when it's done." && app.sheet == .team(sheet))
        app.endSetups()
        release.open()
        await update.value
        _ = try await create(app)
        app.endSetups()
    }

    // A running team given a line restarts, and its row shows its new
    // session, not that the old one ended; nothing opens Terminal.
    @Test func aTeamGivenALineShowsItsNewSession() async throws {
        let cwd = runner.folder.appending(path: "Plow/agents/samson"), latch = TeamActionsTests.Latch()
        try FileManager.default.createDirectory(at: cwd, withIntermediateDirectories: true)
        try Data().write(to: runner.folder.appending(path: "started"))
        latch.other = "a1"
        let app = try await samson(client: latch, signedOut: false) { Issue.record("opened \($0)") }
        let window = show(NSHostingView(rootView: AgentsView().environment(app)))
        app.selectedRow = "k9"
        await waitUntil { window.layoutIfNeeded(); return self.lines("attached").count == 1 }
        let old = try #require(terminals(in: window.contentView).first)
        // Showing as it restarts, with another row picked by the end.
        try await app.giveLine(latch.lines[0], to: try #require(app.teams?.first))
        #expect(app.shownRow?.id == "a9" && app.shownRow?.team?.id == "k9")
        await waitUntil {
            window.layoutIfNeeded()
            return self.terminals(in: window.contentView).first.map { $0 !== old && $0.process.running && self.text($0).contains("session") } == true
        }
        #expect(!old.process.running)
    }
}
