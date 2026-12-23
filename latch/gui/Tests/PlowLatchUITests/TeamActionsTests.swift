import AppKit
import Foundation
import SwiftUI
import Synchronization
import Testing
@testable import PlowLatchUI

/// New Team, Give It a Line and Close: the latch, plow and kitchen each
/// runs, the folder's settings, and Terminal opened on the team.
@MainActor
final class TeamActionsTests {
    /// latch, recording the agents it makes and removes; `lines` are
    /// Plow's lines.
    nonisolated final class Latch: LatchClient, @unchecked Sendable {
        let stateDir = "/s"
        private let calls = Mutex<[String]>([])
        var said: [String] { calls.withLock { $0 } }
        var refusesRemoval = false
        /// The account has no phone number or Apple ID to greet.
        var noTextHandle = false
        /// The greeting of each try.
        private(set) var greetings: [String?] = []
        /// Another agent in the account, made outside the app.
        var other: String?
        var lines = [AgentLine(uid: "ln_1", number: "+15550000005", name: "Maple", available: true),
                     AgentLine(uid: "ln_2", number: "+15550000006", name: "Cedar", available: false)]

        func agents(host: String?) async throws -> AgentsList {
            let made = said.contains { $0.hasPrefix("new ") } && !said.contains("removed a9")
            let uids = (made ? ["a9"] : []) + [other].compactMap { $0 }
            return try Fixtures.decode(#"{"agents":[\#(uids.map { #"{"kind":"own","name":"\#($0)","uid":"\#($0)"}"# }.joined(separator: ","))]}"#)
        }
        /// Run as the lines are read.
        var reading: (@Sendable () async -> Void)?
        func agentLines() async throws -> [AgentLine] { await reading?(); return lines }
        /// Its credential file names the agent, as latch's does.
        func newOwnAgent(name: String, line: String, greeting: String?, key: String, credentialFile: String) async throws -> AgentsList.Agent {
            greetings.append(greeting)
            if noTextHandle, greeting != nil { throw LatchError.failed(LatchFailure(code: "no_text_handle", message: "")) }
            calls.withLock { $0.append("new \(name) \(line) \(credentialFile)") }
            try FileManager.default.createDirectory(atPath: (credentialFile as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            try "PLOW_AGENT_TOKEN=secret\n# plow-agent-uid: a9\n".write(toFile: credentialFile, atomically: true, encoding: .utf8)
            return try Fixtures.decode(#"{"kind":"own","line":{"number":"+15550000005"},"name":"\#(name)","uid":"a9"}"#)
        }
        func removeAgent(_ uid: String) async throws {
            if refusesRemoval { throw LatchError.unreachable("Not removed.") }
            calls.withLock { $0.append("removed \(uid)") }
        }
    }

    /// kitchen and plow, recording each run; a folder kitchen opens is
    /// listed from then on, running.
    nonisolated final class Runner: @unchecked Sendable {
        private let state = Mutex<(runs: [ToolRun], teams: [String])>(([], []))
        /// The program (kitchen, plow), kitchen command or last argument (plow's
        /// folder, not its check) that fails, if any; kitchen failing is
        /// kitchen missing.
        var failing: String?
        /// What this Mac lacks for a team to start.
        var missing: Kitchen.Missing?
        /// What `status` says of each lead.
        var lead = "idle"
        /// Run as the check runs.
        var checking: (@Sendable () async -> Void)?
        var runs: [ToolRun] { state.withLock { $0.runs } }

        func add(_ team: String) { state.withLock { $0.teams.append(team) } }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                if [run.program, run.arguments.first, run.arguments.last].contains(self.failing) { throw LatchError.unreachable("No \(self.failing!).") }
                if run.arguments.first == "status" { return Data(#"{"agents":[{"name":"sous","state":"\#(self.lead)"}]}"#.utf8) }
                return self.state.withLock { state in
                    state.runs.append(run)
                    if run.arguments == ["open", "--detach", "--no-wait"], let folder = run.folder {
                        state.teams.append(#"{"attach_command":"kitchen attach --kitchen-id='t9'","cwd":"\#(folder)","id":"t9","name":"x","running":true}"#)
                    }
                    if run.arguments == ["ls"] { return Data(#"{"kitchens":[\#(state.teams.joined(separator: ","))]}"#.utf8) }
                    return Data("{}".utf8)
                }
            }, program: {
                if self.failing == "kitchen" { throw LatchError.unreachable("No kitchen.") }
                return URL(filePath: "/opt/kitchen")
            }, missing: { await self.checking?(); return self.missing })
        }
    }

    let folder = ContractTests.latchDir.appending(path: "../.dev/tests/teams-\(UUID().uuidString.prefix(8))").standardized.path
    let latch = Latch(), runner = Runner()
    var opened: [URL] = []
    lazy var app = makeApp()

    /// The app as launched, a new one each time.
    func makeApp(still: Bool = true) -> AppModel {
        var kitchen = runner.kitchen
        kitchen.scripts = URL(filePath: folder)
        kitchen.credentials = URL(filePath: "\(folder)/credentials")
        let app = AppModel(client: latch, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: still)
        app.open = { [unowned self] in opened.append($0) }
        return app
    }

    deinit { try? FileManager.default.removeItem(atPath: folder) }

    /// The script Terminal was given, read once.
    private func terminal() throws -> String {
        let script = try #require(opened.last)
        return try String(contentsOf: script, encoding: .utf8)
    }

    /// The credential `team`'s folder links to, which latch was asked to
    /// make: in the app's own folder.
    private func kept(_ team: String) throws -> String {
        let kept = try FileManager.default.destinationOfSymbolicLink(atPath: "\(team)/.plow/agent.env")
        #expect(kept.hasPrefix("\(folder)/credentials/") && kept.hasSuffix("/agent.env"))
        return kept
    }

    /// plow checked, before the agent is made, then preparing its folder.
    private var plowInstall: [ToolRun] {
        let run = ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", "\(folder)/research"])
        return [ToolRun(program: "plow", arguments: run.arguments + ["--check"]), run]
    }

    // Its agent is made with its credential in the folder, and plow makes
    // the folder ready, before kitchen opens the team. The agent greets its
    // owner, unless the account has nowhere to text one.
    @Test(arguments: [false, true]) func aNewTeamWithALineGetsItsAgentBeforeItOpens(noTextHandle: Bool) async throws {
        latch.noTextHandle = noTextHandle
        let team = "\(folder)/research"
        try await app.newTeam(in: team, line: latch.lines[0])
        let hello = "Hey! I'm research, your new agent. You can text me here anytime."
        #expect(latch.greetings == (noTextHandle ? [hello, nil] : [hello]))
        #expect(latch.said == ["new research ln_1 \(try kept(team))"])
        #expect(runner.runs == plowInstall + [ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: team), ToolRun(arguments: ["ls"])])
        // The credential's folder is ignored by git, as the folder may be a
        // checkout.
        #expect(try String(contentsOfFile: "\(team)/.plow/.gitignore", encoding: .utf8) == "*\n")
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", "t9"]])
        #expect(opened.isEmpty && app.selectedRow == "t9")
        app.openInTerminal(try #require(app.teams?.first))
        // Terminal's own PATH may lack the folder setup puts tmux in.
        #expect(try terminal().contains("export PATH='\(NSHomeDirectory())/.local/bin:"))
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // latch is given the greeting only when there is one.
    @Test(arguments: [nil, "Hey!"]) func latchIsGivenTheGreeting(greeting: String?) async throws {
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        let script = URL(filePath: "\(folder)/latch")
        try writeTool(script, """
            printf '%s\\n' "$@" > "\(folder)/argv"
            echo '{"agent":{"kind":"own","name":"ada","uid":"a9"}}'
            """)
        let client = LiveLatchClient(executable: script, stateDir: folder)
        _ = try await client.newOwnAgent(name: "ada", line: "ln_1", greeting: greeting, key: "k1", credentialFile: "/c")
        let argv = try String(contentsOfFile: "\(folder)/argv", encoding: .utf8).split(separator: "\n").map(String.init)
        #expect(argv.dropFirst(2) == ["agents", "new", "--own", "--name", "ada", "--line", "ln_1", "--credential-file", "/c", "--idempotency-key", "k1"]
            + (greeting.map { ["--greeting", $0] } ?? []))
    }

    // A team kitchen lists as running restarts to take up its line, though
    // the sheet saw it stopped, then shows in Terminal; a restart that fails
    // is said, with the teams read again.
    @Test(arguments: [false, true], [false, true]) func aLineForARunningTeamRestartsIt(wasRunning: Bool, fails: Bool) async throws {
        runner.failing = fails ? "open" : nil
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: wasRunning)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(#"{"attach_command":null,"cwd":"\#(team.cwd)","id":"t1","name":"research","running":true}"#)
        var said: LatchError?
        do { try await app.giveLine(latch.lines[0], to: team) } catch { said = error as? LatchError }
        #expect(said == (fails ? .unreachable("research has its line, but couldn't restart to use it.", detail: "No open.") : nil))
        #expect(latch.said == ["new research ln_1 \(try kept(team.cwd))"])
        let restart = [ToolRun(arguments: ["suspend", "--kitchen-id", "t1"]), ToolRun(program: "plow", arguments: ["check-latch", "--team", team.cwd]), ToolRun(arguments: ["open", "--kitchen-id", "t1", "--resume", "--detach", "--no-wait"])]
        let ls = ToolRun(arguments: ["ls"])
        #expect(runner.runs == plowInstall + [ls] + restart.dropLast(fails ? 1 : 0) + [ls])
        #expect(opened.isEmpty == fails)
        if !fails { #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t1'\n")) }
    }

    // A new team whose lead stops while the sheet says what's next closes
    // it, or its Open Terminal does, on Agent Teams' Start; no Terminal opens.
    @Test(arguments: [false, true]) func aNewTeamThatStopsIsLeftToStart(clicked: Bool) async throws {
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        app.sheet = .team(sheet)
        await sheet.submit(app: app)
        let host = NSHostingView(rootView: TeamSheetView(flow: sheet).environment(app))
        host.layoutSubtreeIfNeeded()
        #expect(app.sheet == .team(sheet))
        runner.lead = "exited"
        if clicked { await sheet.openMade(app: app) } else {
            await app.refreshTeams()
            await waitUntil { host.layoutSubtreeIfNeeded(); return self.app.sheet == nil }
        }
        #expect(app.sheet == nil && opened.isEmpty && app.shownRow?.team?.state == "Not running")
    }

    // A team kitchen doesn't list now isn't restarted, as the sheet saw it.
    @Test func aLineForAnUnlistedTeamRestartsNothing() async throws {
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: true)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        try await app.giveLine(latch.lines[0], to: team)
        #expect(runner.runs == plowInstall + [ToolRun(arguments: ["ls"])] && opened.isEmpty)
        #expect(latch.greetings == ["Hey! I'm research, your new agent. You can text me here anytime."])
    }

    // New Team and Give It a Line open tall enough to show their form,
    // not at the least height a scrolling form allows, and grow with it.
    @Test(arguments: [false, true]) func theSheetOpensShowingItsForm(forTeam: Bool) {
        let flow = TeamSheet(team: forTeam ? Team(id: "t1", name: "research", cwd: folder, running: false) : nil, home: folder)
        let sheet = NSHostingController(rootView: TeamSheetView(flow: flow).environment(app))
        sheet.sceneBridgingOptions = []
        let main = NSViewController()
        main.view = NSView(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        // Off every display, as other tests' windows are: one on a display
        // would be the window a timed hook waits on.
        let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 800, height: 600), styleMask: [.titled],
                               backing: .buffered, defer: false)
        window.contentViewController = main
        main.presentAsSheet(sheet)
        window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        defer { main.dismiss(sheet); window.orderOut(nil) }
        for lines in [nil, latch.lines] {
            flow.lines = lines
            RunLoop.main.run(until: Date().addingTimeInterval(0.5))
            #expect(abs(sheet.view.frame.height - sheet.view.fittingSize.height) < 8)
        }
    }

    // No free line: the sheet says so and can't give one, and a new team
    // is made without one, its folder prepared by plow (its lead with no
    // login of anyone's) and opened. The sheet stays to say what's next;
    // its Open Terminal closes it and shows the team there.
    @Test func noFreeLineIsSaidAndTheTeamIsMadeWithoutOne() async throws {
        latch.lines.removeAll()
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        sheet.wantsLine = true
        await sheet.load(app: app)
        #expect(sheet.lines == [] && !sheet.ready)
        sheet.wantsLine = false
        // A name is one folder in the one chosen, never a path out of it.
        for name in ["../research", "a/b", ".."] {
            sheet.name = name
            await sheet.submit(app: app)
            #expect(!sheet.ready && runner.runs.isEmpty)
        }
        sheet.name = "research"
        app.sheet = .team(sheet)
        await sheet.submit(app: app)
        #expect(sheet.error == nil)
        #expect(sheet.made?.id == "t9" && app.sheet == .team(sheet) && opened.isEmpty)
        await sheet.openMade(app: app)
        #expect(app.sheet == nil)
        #expect(latch.said.isEmpty)
        let team = "\(folder)/Plow/agents/research"
        #expect(runner.runs.filter { ![["ls"], ["--check"]].contains($0.arguments.suffix(1)) } == [ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", team]),
                                ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: team)])
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // With kitchen missing, or plow missing or too old for what's asked of
    // it, no line is claimed.
    @Test func aMissingProgramStopsALineBeforeItsClaimed() async throws {
        for program in ["kitchen", "plow"] {
            runner.failing = program
            await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/\(program)", line: self.latch.lines[0]) }
        }
        #expect(latch.said.isEmpty && runner.runs.isEmpty)
    }

    // A Mac a team can't start on, as kitchen would find it, claims no
    // line and makes nothing: the sheet says what's missing, then,
    // checked again once it's fixed, makes the team.
    @Test(arguments: [Kitchen.Missing.claudeSignIn, .tools]) func aTeamThatCantStartHereIsNotMade(missing: Kitchen.Missing) async throws {
        runner.missing = missing
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        sheet.wantsLine = true
        await sheet.load(app: app)
        await sheet.submit(app: app)
        // Said where Agent Teams says it, from the same check.
        #expect(app.teamsMissing == missing && sheet.error == nil)
        #expect(latch.said.isEmpty && runner.runs.isEmpty && !FileManager.default.fileExists(atPath: sheet.folder))
        // Meanwhile the line picked was taken: back in Plow, before and
        // after the fix, another free line isn't picked in its place.
        latch.lines[0].available = false
        latch.lines.append(AgentLine(uid: "ln_3", number: "+15550000007", name: "Birch", available: true))
        await sheet.load(app: app, again: true)
        #expect(sheet.line == nil)
        runner.missing = nil
        await sheet.load(app: app, again: true)
        #expect(await app.teamNeeds() == nil && sheet.line == nil && !sheet.ready)
        sheet.line = "ln_3"
        await sheet.submit(app: app)
        #expect(sheet.error == nil && latch.said.count == 1 && latch.said[0].hasPrefix("new research ln_3 "))
    }

    // Start asks the same first: with something missing kitchen isn't told
    // to start, and the page says what's missing, not that Start failed.
    @Test func aTeamThatCantStartHereIsNotStarted() async {
        let team = Team(id: "t1", name: "samson", cwd: "\(folder)/samson", running: false)
        runner.missing = .claude
        await app.setRunning(team, true)
        #expect(app.teamsMissing == .claude && app.teamFailure == nil && app.teamsBusy.isEmpty)
        #expect(runner.runs == [ToolRun(arguments: ["ls"])])
        // Stop needs none of it.
        await app.setRunning(team, false)
        #expect(runner.runs.contains(ToolRun(arguments: ["suspend", "--kitchen-id", "t1"])))
        runner.missing = nil
        await app.setRunning(team, true)
        #expect(app.teamsMissing == nil && runner.runs.contains { $0.arguments.first == "open" })
    }

    // A line taken while the sheet checks, as a second return from
    // Terminal can find it, stops Give It a Line; it never makes a new team.
    @Test func aLineGoneDuringTheCheckStopsGiveLine() async throws {
        let sheet = TeamSheet(team: Team(id: "t1", name: "research", cwd: "\(folder)/research", running: false), home: folder)
        await sheet.load(app: app)
        runner.checking = { await MainActor.run { sheet.line = nil } }
        await sheet.submit(app: app)
        #expect(latch.said.isEmpty && runner.runs.isEmpty && sheet.error == nil)
    }

    // Lines read again, as each return to Plow does, hide the picker until
    // they're in; a read that ends late, the sheet's first or another, as
    // the sheet checks, never swaps the line picked since for another.
    @Test(arguments: [false, true]) func aLateReadNeverSwapsTheLinePicked(again: Bool) async throws {
        latch.lines[1] = AgentLine(uid: "ln_3", number: "+15550000007", name: "Birch", available: true)
        let sheet = TeamSheet(team: Team(id: "t1", name: "research", cwd: "\(folder)/research", running: false), home: folder)
        if again {
            await sheet.load(app: app)
            #expect(sheet.line == "ln_1")
        }
        let begun = Gate(), release = Gate()
        latch.reading = { await begun.open(); await release.wait() }
        let late = Task { await sheet.load(app: app, again: again) }
        await begun.wait()
        #expect(sheet.lines == nil && !sheet.ready)
        latch.reading = nil
        await sheet.load(app: app, again: true)
        sheet.line = "ln_3"
        runner.checking = { await release.open(); await late.value }
        await sheet.submit(app: app)
        #expect(sheet.error == nil && latch.said.count == 1 && latch.said[0].hasPrefix("new research ln_3 "))
    }

    // The sheet's first read, ending while the lines are read again, keeps
    // the line picked between them.
    @Test func aLateFirstReadKeepsTheLinePickedAsAnotherRuns() async {
        latch.lines[1] = AgentLine(uid: "ln_3", number: "+15550000007", name: "Birch", available: true)
        let sheet = TeamSheet(home: folder)
        let begun = [Gate(), Gate()], release = [Gate(), Gate()]
        latch.reading = { await begun[0].open(); await release[0].wait() }
        let first = Task { await sheet.load(app: app) }
        await begun[0].wait()
        latch.reading = nil
        await sheet.load(app: app, again: true)
        sheet.line = "ln_3"
        latch.reading = { await begun[1].open(); await release[1].wait() }
        let another = Task { await sheet.load(app: app, again: true) }
        await begun[1].wait()
        release[0].open()
        await first.value
        #expect(sheet.line == "ln_3")
        release[1].open()
        await another.value
        #expect(sheet.line == "ln_3")
    }

    // Agent Teams, under the sheet, does the checking as it opens: what it
    // found still shows once the sheet has come and gone.
    @Test func theSheetLeavesWhatsMissingAsAgentTeamsFoundIt() async {
        let app = makeApp(still: false)
        app.stage(teams: [], missing: .claudeSignIn)
        runner.missing = .claude
        let flow = TeamSheet(home: folder)
        let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 480, height: 400), styleMask: [.titled],
                               backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: TeamSheetView(flow: flow).environment(app))
        // Its content put in, off every display again.
        window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        window.orderFrontRegardless()
        #expect(window.screen == nil)
        await waitUntil { flow.lines != nil }
        window.close()
        #expect(app.teamsMissing == .claudeSignIn)
    }

    // A check that's stopped, as a page left stops it, leaves what the last
    // one found.
    @Test func aStoppedCheckLeavesWhatWasFound() async {
        runner.missing = .claudeSignIn
        #expect(await app.teamNeeds() == .claudeSignIn)
        runner.missing = nil
        let stopped = Task { withUnsafeCurrentTask { $0?.cancel() }; return await app.teamNeeds() }
        #expect(await stopped.value == .claudeSignIn && app.teamsMissing == .claudeSignIn)
    }

    // Sign In is Claude's own, in Terminal, with the folder setup puts
    // claude in on PATH; the return to Plow finds it done. A script that
    // can't be written, as with no folder for it, is said.
    @Test func claudesSignInOpensInTerminal() async throws {
        app.signInToClaude()
        #expect(opened.isEmpty && app.teamFailure?.title == "Couldn't open Claude's sign-in in Terminal")
        app.teamFailure = nil
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        app.place = .account(.agents)
        runner.missing = .claudeSignIn
        #expect(await app.teamNeeds() == .claudeSignIn)
        app.signInToClaude()
        let script = try terminal()
        #expect(script.contains("export PATH='\(NSHomeDirectory())/.local/bin:") && script.contains("\nclaude auth login "))
        #expect(app.teamsMissing == .claudeSignIn && app.teamFailure == nil)
        runner.missing = nil
        await app.activated()
        #expect(app.teamsMissing == nil)
    }

    // kitchen failing to start a team once it's made says the team is
    // there but didn't start, with kitchen's reason, not just that Plow
    // couldn't.
    @Test(arguments: [true, false]) func aTeamThatWontStartIsSaidToBeMade(withLine: Bool) async throws {
        runner.failing = "open"
        let error = await #expect(throws: LatchError.self) {
            try await self.app.newTeam(in: "\(self.folder)/research", line: withLine ? self.latch.lines[0] : nil)
        }
        let said = withLine ? "research has its line, but couldn't start." : "research couldn't start. Its folder is ready."
        #expect(error == .unreachable(said, detail: "No open."))
    }

    // It may be making an agent, which its folder's settings and link are for.
    @Test func aTeamWithoutALineLeavesAnUnfinishedSetupAlone() async throws {
        runner.failing = "--check"
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: nil) }
        #expect(runner.runs.isEmpty)
    }

    // Kitchen opened the team but can't list it: it may be running, so it
    // isn't called failed, nor is it to be made again unlooked for.
    @Test func aTeamOpenedButNotListedIsNotSaidToHaveFailed() async throws {
        runner.failing = "ls"
        let error = await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: nil) }
        #expect(runner.runs.contains { $0.arguments.first == "open" })
        #expect(error == .unreachable("Plow couldn't find research in the team list. Check Agent Teams before trying again."))
    }

    // A folder that already has a team is given a line on its page, which
    // restarts it, not by New Team.
    @Test func newTeamInATeamsFolderIsRefused() async throws {
        runner.add(#"{"attach_command":null,"cwd":"\#(folder)/research","id":"t1","name":"research","running":true}"#)
        await app.refreshTeams()
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: self.latch.lines[0]) }
        #expect(latch.said.isEmpty)
    }

    // plow failing once the line is taken: said so, plow's words kept, the
    // agent listed for removal, and no Terminal. Once it's removed, though
    // Kitchen never listed the folder and the app was opened again since,
    // the folder can take a line again.
    @Test func setupFailingAfterTheLineIsTakenSaysSo() async throws {
        runner.failing = "\(folder)/research"
        let error = await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: self.latch.lines[0]) }
        #expect(error == .unreachable("The new agent has the line, but team setup failed.", detail: "No \(folder)/research."))
        #expect(app.agents?.map(\.uid) == ["a9"] && opened.isEmpty)
        // Nor is a second line taken there: the folder holds a credential.
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: self.latch.lines[0]) }
        #expect(latch.said.count == 1)
        let agent = try #require(app.agents?.first)
        app = makeApp()
        await app.removeAgent(agent)
        runner.failing = nil
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        #expect(latch.said.count == 3 && app.teams?.first?.agentUID == "a9")
    }

    // A team without a line never takes up a credential already in its
    // folder: New Team says so, and nothing runs but plow's check.
    @Test func noLineInAFolderHoldingACredentialIsRefused() async throws {
        try FileManager.default.createDirectory(atPath: "\(folder)/research/.plow", withIntermediateDirectories: true)
        try Data("# plow-agent-uid: b2\n".utf8).write(to: URL(filePath: "\(folder)/research/.plow/agent.env"))
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: nil) }
        #expect(runner.runs.map(\.arguments.last) == ["--check"])
    }

    // A link into the app's store goes only once its credential is gone:
    // one another login's agent still holds, unlisted here, stays, readable
    // or not; and a link that can't be removed stops the line before it's
    // claimed.
    @Test(arguments: [(false, true), (false, false), (true, true)]) func aLinkToALiveOrStuckCredentialStopsALine(stuck: Bool, readable: Bool) async throws {
        let plow = "\(folder)/research/.plow", kept = "\(folder)/credentials/b7/agent.env"
        for dir in [plow, "\(folder)/credentials/b7"] { try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true) }
        if !stuck { try Data("# plow-agent-uid: b7\n".utf8).write(to: URL(filePath: kept)) }
        try FileManager.default.createSymbolicLink(atPath: "\(plow)/agent.env", withDestinationPath: kept)
        try Data("*\n".utf8).write(to: URL(filePath: "\(plow)/.gitignore"))
        chmod(plow, stuck ? 0o500 : 0o700)
        chmod("\(folder)/credentials/b7", readable ? 0o700 : 0)
        defer { chmod(plow, 0o700); chmod("\(folder)/credentials/b7", 0o700) }
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: self.latch.lines[0]) }
        #expect(latch.said.isEmpty && (try? FileManager.default.destinationOfSymbolicLink(atPath: "\(plow)/agent.env")) == kept)
    }

    // Close names the agent its team's folder names, read again if the
    // account's list lacks it.
    @Test func closeAsksAboutTheAgentItWouldRemove() async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        try Data("# plow-agent-uid: b2\n".utf8).write(to: URL(filePath: "\(folder)/research/.plow/agent.env"))
        await app.refreshTeams()
        latch.other = "b2"
        let team = try #require(app.teams?.first)
        await app.askClose(team)
        let agent = try #require(app.agents?.first { $0.uid == "b2" })
        #expect(app.sheet == .confirm(.closeTeam(team, agent: agent)))
    }

    // Close says what goes: the number its agent answers on, if it has an
    // agent, and what the team holds. It says a folder stays only where New
    // Team makes them; elsewhere Kitchen may have made it, and may remove it.
    @Test(arguments: [("Plow/agents/research", "~/Plow/agents/research remains."), ("code/research", "Work in its folder isn't lost."),
                      ("Plow/agents/scout/research", "Work in its folder isn't lost.")])
    func closeSaysWhatGoes(folder: String, kept: String) throws {
        let team = Team(id: "t1", name: "research", cwd: "\(NSHomeDirectory())/\(folder)", running: true)
        var agent = AgentsList.Agent(uid: "a9", name: "scout", line: .init(number: "+16505550104"))
        // On one line: no-break spaces and hyphens.
        let phone = try #require(agent.phone).replacing(" ", with: "\u{A0}").replacing("-", with: "\u{2011}")
        #expect(Confirmation.closeTeam(team, agent: agent).detail == "The team stops running and gives up its iMessage number, \(phone). Chats close, and its agent, teammates, tickets, and notes are deleted. \(kept)")
        agent.line = nil
        #expect(Confirmation.closeTeam(team, agent: agent).detail == "The team stops running, chats close, and its agent, teammates, tickets, and notes are deleted. \(kept)")
        #expect(Confirmation.closeTeam(team, agent: nil).detail == "The team stops running, and teammates, tickets, and notes are deleted. \(kept)")
    }

    @Test func removeAsksToCloseOnlyForATeamsLead() async throws {
        latch.other = "b2"
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        let team = try #require(app.teams?.first)
        let lead = try #require(app.agents?.first { $0.uid == "a9" }), alone = try #require(app.agents?.first { $0.uid == "b2" })
        await app.askRemove(alone)
        #expect(app.sheet == .confirm(.removeAgent(alone)))
        await app.askRemove(lead)
        #expect(app.sheet == .confirm(.closeTeam(team, agent: lead)))
    }

    // Until this Mac's teams are read, an agent may lead one unseen.
    @Test func removeWaitsForTheTeamList() async throws {
        latch.other = "b2"
        await app.refreshAgentList()
        let agent = try #require(app.agents?.first)
        func drawn(disabled: Bool = false) throws -> Data {
            let items = VStack { AgentMenuItems(agent: agent) }.buttonStyle(.plain).disabled(disabled).environment(app)
            return try #require(ImageRenderer(content: items).nsImage?.tiffRepresentation)
        }
        #expect(try drawn() == drawn(disabled: true))
        await app.refreshTeams()
        #expect(try app.teams != nil && drawn() != drawn(disabled: true))
        runner.failing = "ls"
        await app.refreshTeams()
        #expect(try app.teamsError != nil && drawn() == drawn(disabled: true))
    }

    // An agent that can't be removed is said as Remove Agent says it.
    @Test(arguments: [false, true]) func closeClosesTheTeamAndRemovesItsAgent(refused: Bool) async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        latch.refusesRemoval = refused
        await app.askClose(try #require(app.teams?.first))
        guard case let .confirm(confirmation)? = app.sheet else { Issue.record("Close wasn't asked"); return }
        await app.confirmed(confirmation)
        #expect(runner.runs.contains(ToolRun(arguments: ["close", "--kitchen-id", "t9"])))
        #expect(latch.said.contains("removed a9") != refused && app.agents?.map(\.uid) == (refused ? ["a9"] : []))
        #expect(app.teamFailure == nil && (app.agentRemoveError != nil) == refused)
        // Its credential stays linked only if the agent does.
        #expect(FileManager.default.fileExists(atPath: "\(folder)/research/.plow/agent.env") == refused)
    }

    // Removing an agent deletes its credential, which its team's folder
    // linked to, so Give It a Line shows again there; a credential file
    // the owner put in another folder, though it names the same agent, stays.
    @Test func removingAnAgentDeletesItsCredential() async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        let own = "\(folder)/own/.plow/agent.env"
        try FileManager.default.createDirectory(atPath: "\(folder)/own/.plow", withIntermediateDirectories: true)
        try Data("# plow-agent-uid: a9\n".utf8).write(to: URL(filePath: own))
        runner.add(#"{"attach_command":null,"cwd":"\#(folder)/own","id":"t2","name":"own","running":false}"#)
        await app.refreshTeams()
        let kept = try kept("\(folder)/research")
        await app.removeAgent(try #require(app.agents?.first))
        #expect(!FileManager.default.fileExists(atPath: kept) && FileManager.default.fileExists(atPath: own))
        #expect(app.teams?.map(\.agentUID) == [nil, "a9"])
    }

    // A line whose team setup failed once its credential was linked, so
    // the team was never read again with it: removing the agent still
    // deletes it.
    @Test func removingAnAgentWhoseSetupFailedDeletesItsCredential() async throws {
        let team = "\(folder)/research"
        try FileManager.default.createDirectory(atPath: team, withIntermediateDirectories: true)
        runner.add(#"{"attach_command":null,"cwd":"\#(team)","id":"t1","name":"research","running":false}"#)
        await app.refreshTeams()
        runner.failing = team
        _ = try? await app.giveLine(latch.lines[0], to: try #require(app.teams?.first))
        let kept = try kept(team)
        await app.removeAgent(try #require(app.agents?.first))
        #expect(!FileManager.default.fileExists(atPath: kept))
        #expect(app.teams?.map(\.agentUID) == [nil])
    }
}
