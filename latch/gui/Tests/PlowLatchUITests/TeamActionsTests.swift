import AppKit
import Foundation
import SwiftUI
import Synchronization
import Testing
@testable import PlowLatchUI

/// New Team, Start, Give It a Line and Close: the latch, plow and kitchen
/// each runs, the folder's settings, and what the app's terminal or Terminal
/// is given.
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
            return try Fixtures.decode(#"{"agents":[\#(uids.map { #"{"kind":"own","name":"\#($0)","standing":{"exec_blocked":\#(host != nil)},"uid":"\#($0)"}"# }.joined(separator: ","))]}"#)
        }
        /// Run as the lines are read.
        var reading: (@Sendable () async -> Void)?
        var failsLines = false
        func agentLines() async throws -> [AgentLine] {
            await reading?()
            if failsLines { throw LatchError.unreachable("Not read.") }
            return lines
        }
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

    /// kitchen and plow, recording each run, and listing the teams added.
    nonisolated final class Runner: @unchecked Sendable {
        private let state = Mutex<(runs: [ToolRun], teams: [String])>(([], []))
        /// The program (kitchen, plow), kitchen command or last argument (plow's
        /// folder, not its check) that fails, if any; kitchen failing is
        /// kitchen missing.
        var failing: String?
        /// What this Mac lacks for a team to start.
        var missing: Kitchen.Missing?
        /// What `status` says of each lead.
        let lead = Mutex("idle")
        /// Where kitchen and plow are.
        var at = ["kitchen": "/opt/kitchen", "plow": "/opt/plow"]
        /// How many closes leave the team, its agents still exiting.
        let unclosed = Mutex(0)
        /// What any other close says.
        var closed = #"{"closed":true,"deleted":true}"#
        /// Run before each stop.
        var stopping: (@Sendable () async -> Void)?
        /// Run as the check runs.
        var checking: (@Sendable () async -> Void)?
        var runs: [ToolRun] { state.withLock { $0.runs } }

        func add(_ id: String, in folder: String, running: Bool = false, name: String = "research") {
            state.withLock { $0.teams.append(#"{"attach_command":null,"cwd":"\#(folder)","id":"\#(id)","name":"\#(name)","running":\#(running)}"#) }
        }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                if [run.program, run.arguments.first, run.arguments.last].contains(self.failing) { throw LatchError.unreachable("No \(self.failing!).") }
                if run.arguments.first == "status" { return Data(#"{"agents":[{"name":"sous","state":"\#(self.lead.withLock { $0 })"}]}"#.utf8) }
                if run.arguments.first == "suspend" { await self.stopping?() }
                let left = run.arguments.first == "close" && self.unclosed.withLock { left in left -= 1; return left >= 0 }
                return self.state.withLock { state in
                    state.runs.append(run)
                    if left { return Data(#"{"closed":true,"stopped":false,"deleted":false,"warnings":["Still running."]}"#.utf8) }
                    if run.arguments.first == "close" {
                        state.teams.removeAll { $0.contains(#""id":"\#(run.arguments.last!)""#) }
                        return Data(self.closed.utf8)
                    }
                    if run.arguments == ["ls"] { return Data(#"{"kitchens":[\#(state.teams.joined(separator: ","))]}"#.utf8) }
                    return Data("{}".utf8)
                }
            }, program: { name in
                guard self.failing != name, let at = self.at[name] else { throw LatchError.unreachable("No \(name).") }
                return URL(filePath: at)
            }, latch: (URL(filePath: "/"), URL(filePath: "/")), missing: { await self.checking?(); return self.missing })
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
        kitchen.latch = (URL(filePath: "\(folder)/own latch/latch"), URL(filePath: "\(folder)/it's state"))
        kitchen.environment = ["HOME": folder, "PATH": "\(folder)/it's bin:/usr/bin:/bin", "KITCHEN_HOME": "\(folder)/it's kitchens"]
        kitchen.credentials = URL(filePath: "\(folder)/its $(id) \"store\"")
        let app = AppModel(client: latch, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: still)
        app.open = { [unowned self] in opened.append($0) }
        return app
    }

    init() throws {
        // The app runs setup itself, on stand-ins or nothing.
        let real = ["claude", "codex", "latch", "plow", "kitchen", "tmux"].filter { name in ["/opt", "/usr/bin", "/bin"].contains { FileManager.default.fileExists(atPath: "\($0)/\(name)") } }
        try #require(real.isEmpty, "It would run this Mac's own programs.")
    }

    deinit { try? FileManager.default.removeItem(atPath: folder) }

    /// The script the app's terminal ran, once it has ended there with no
    /// program found, written again.
    private func inTerminal() async throws {
        let setup = try #require(app.setups.first)
        await waitUntil { setup.ended }
        opened.append(try setup.script())
    }

    /// The script Terminal was given, read once.
    private func terminal() throws -> String {
        let script = try #require(opened.last)
        return try String(contentsOf: script, encoding: .utf8)
    }

    /// The credential `team`'s folder links to, which latch was asked to
    /// make: in the app's own folder.
    private func kept(_ team: String) throws -> String {
        let kept = try FileManager.default.destinationOfSymbolicLink(atPath: "\(team)/.plow/agent.env")
        #expect(kept.hasPrefix("\(folder)/its $(id) \"store\"/") && kept.hasSuffix("/agent.env"))
        return kept
    }

    /// Runs the script Terminal was given as Terminal would, with stand-ins
    /// for `programs` (shell scripts, by path in `folder`), others first on
    /// its PATH and a profile's own settings: what they print.
    private func ran(_ programs: [String: String]) async throws -> String {
        let others = ["claude", "latch", "plow", "kitchen", "tmux", "brew"].map { ("terminal/\($0)", "echo another $0 >> '\(folder)/calls'") }
        for (path, script) in programs.merging(others, uniquingKeysWith: { $1 }) {
            try FileManager.default.createDirectory(atPath: ("\(folder)/\(path)" as NSString).deletingLastPathComponent, withIntermediateDirectories: true)
            try writeTool(URL(filePath: "\(folder)/\(path)"), script)
        }
        let script = try #require(opened.last), findsThisMacs = try terminal().contains("/.local/bin")
        try #require(!findsThisMacs, "It would run this Mac's own programs.")
        let profile = ["PATH": "\(folder)/terminal:/usr/bin:/bin", "HOME": "/x", "CLAUDE_CONFIG_DIR": "/x", "KITCHEN_HOME": "/x", "KITCHEN_INSTANCE": "x", "LATCH_HOST": "x", "PLOW_HOME": "/x"]
        let printed = try await LatchProcess(executable: script, arguments: [], environment: profile).output()
        #expect(!FileManager.default.fileExists(atPath: script.path))
        return String(decoding: printed, as: UTF8.self)
    }

    /// A stopped team, `t9`, whose lead was given a line.
    private func teamWithALine() async throws {
        let team = Team(id: "t9", name: "research", cwd: "\(folder)/research", running: false)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(team.id, in: team.cwd)
        try await app.giveLine(latch.lines[0], to: team)
    }

    /// plow checked, before the agent is made, then preparing its folder.
    private var plowInstall: [ToolRun] {
        let run = ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", "\(folder)/research"])
        return [ToolRun(program: "plow", arguments: run.arguments + ["--check"]), run]
    }

    // A line's agent is made with its credential linked from the folder, and
    // plow makes the folder ready; a stopped team isn't started. The agent
    // greets its owner, unless the account has nowhere to text one.
    @Test(arguments: [false, true]) func aLineMakesTheTeamsAgent(noTextHandle: Bool) async throws {
        latch.noTextHandle = noTextHandle
        let team = "\(folder)/research"
        try await teamWithALine()
        let hello = "Hey! I'm research, your new agent. You can text me here anytime."
        #expect(latch.greetings == (noTextHandle ? [hello, nil] : [hello]))
        #expect(latch.said == ["new research ln_1 \(try kept(team))"])
        #expect(runner.runs == plowInstall + [ToolRun(arguments: ["ls"])])
        // The credential's folder is ignored by git, as the folder may be a
        // checkout.
        #expect(try String(contentsOfFile: "\(team)/.plow/.gitignore", encoding: .utf8) == "*\n")
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", "t9"]] && opened.isEmpty)
        app.openInTerminal(try #require(app.teams?.first))
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach sous --kitchen-id='t9'\n"))
    }

    // New Team is `plow setup`, given the folder, name and line
    // as they are, whatever a shell would make of them, by the app's plow, with
    // its latch, login, tools and settings, not a shell's. The app makes nothing.
    @Test(arguments: [#"it's $HOME "x" `id` \\"#, "--yes; exit 1", "two  spaces\nand *", "日本"], ["ln_1", nil])
    func newTeamRunsSetup(name: String, line: String?) async throws {
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        runner.at["plow"] = "\(folder)/app's/plow"
        let sheet = TeamSheet(home: "\(folder)/a $(id) 'home'")
        await sheet.load(app: app)
        sheet.name = name
        if line == nil { sheet.line = nil }
        await sheet.submit(app: app)
        #expect(sheet.setup?.line?.uid == line)
        #expect(sheet.error == nil && !FileManager.default.fileExists(atPath: sheet.parent) && latch.said.isEmpty && runner.runs.isEmpty)
        try await inTerminal()
        let tools = ["claude", "kitchen", "tmux"].map { "it's bin/\($0)" }
        let given = try await ran(["app's/plow": #"""
            printf '%s\0' "$HOME" "$KITCHEN_HOME" "$CLAUDE_CONFIG_DIR$KITCHEN_INSTANCE$LATCH_HOST$PLOW_HOME"
            for tool in latch claude kitchen tmux brew; do printf '%s\0' "$(command -v $tool)"; done
            printf '%s\0' "$@"
            """#, "own latch/latch": "", "own latch/plow": "echo another"].merging(tools.map { ($0, "") }) { $1 })
        let found = ["", "/it's kitchens"].map { folder + $0 } + [""] + (["own latch/latch"] + tools).map { "\(folder)/\($0)" } + [""]
        let asked: [String] = found + ["setup", "--folder=\(sheet.parent)/\(name)", "--name=\(name)", line.map { "--line=\($0)" } ?? "--no-line",
                               "--latch-state-dir=\(folder)/it's state", "--credentials-dir=\(folder)/its $(id) \"store\"", "--yes", "--tools-as-is"]
        #expect(given == asked.map { "\($0)\0" }.joined())
    }

    // A setup whose script can't be written, as with no folder for it, is
    // said in the sheet, which stays to try again.
    @Test func aSetupThatCantRunIsSaid() async throws {
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        app.sheet = .team(sheet)
        await sheet.load(app: app)
        await sheet.submit(app: app)
        #expect(sheet.error != nil && sheet.setup == nil && app.sheet == .team(sheet) && app.setups.isEmpty)
    }

    // With Claude signed out, which the page doesn't say, Start and a line's
    // restart run Claude's own sign-in, then the team. Left undone,
    // it starts nothing, nor if the app's plow, saying why, refuses a folder that
    // changed meanwhile; an older plow, or none (now or from the first), is fine.
    @Test(arguments: [false, true], [("exit 1", "exit 0", "exit 1"), ("exit 0", "exit 0", nil), ("exit 0", "echo '{}' >&2; exit 2", nil), ("exit 0", nil, nil),
                                     ("cd ~/research; mkdir -p .plow; mv .plow moved; ln -s moved .plow",
                                      #"[ ! -L "$3/.plow" ] || { echo '{"error":{"code":"failed","message":"A link."}}' >&2; exit 1; }"#, "exit 1: A link.")])
    func aSignedOutTeamSignsInThenStarts(givenALine: Bool, then: (claude: String, plow: String?, refusal: String?)) async throws {
        let team = Team(id: "t'1", name: "research", cwd: "\(folder)/research", running: givenALine)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(team.id, in: team.cwd, running: givenALine)
        runner.missing = .claudeSignIn
        runner.at = ["kitchen": "\(folder)/it's bin/kitchen", "plow": then.plow == nil && givenALine ? nil : "\(folder)/app's/plow"].compactMapValues { $0 }
        if givenALine {
            let sheet = TeamSheet(team: team)
            await sheet.load(app: app)
            await sheet.submit(app: app)
            #expect(sheet.error == nil && runner.runs.contains(ToolRun(arguments: ["suspend", "--kitchen-id", team.id])))
        } else {
            await app.setRunning(team, true)
        }
        #expect(app.teamsMissing == nil && app.teamFailure == nil && opened.isEmpty && !runner.runs.contains { $0.arguments.first == "open" })
        try await inTerminal()
        let calls = "\(folder)/calls", log = #"echo "${0##*/} $*" >> '\#(calls)'"#
        var programs = ["it's bin/claude": "\(log); \(then.claude)", "it's bin/kitchen": log], said: String?
        programs["app's/plow"] = then.plow.map { "\(log); \($0)" }
        do { _ = try await ran(programs) } catch { said = LatchError.from(error).details }
        let checked = then.claude == "exit 1" || then.plow == nil ? "" : "plow check-latch --team \(team.cwd)\n"
        let started = then.refusal == nil ? "kitchen open --kitchen-id=t'1 --resume --detach --no-wait\nkitchen attach sous --kitchen-id=t'1\n" : ""
        #expect(try said == then.refusal && String(contentsOfFile: calls, encoding: .utf8) == "claude auth login\n" + checked + started)
        // Signed in since, Start is kitchen's own.
        runner.missing = nil
        await app.setRunning(team, true)
        #expect(opened.count == 1 && runner.runs.contains { $0.arguments.first == "open" })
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
    // the sheet saw it stopped, then its row shows; a restart that fails is
    // said, with the teams read again.
    @Test(arguments: [false, true], [false, true]) func aLineForARunningTeamRestartsIt(wasRunning: Bool, fails: Bool) async throws {
        runner.failing = fails ? "open" : nil
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: wasRunning)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(team.id, in: team.cwd, running: true)
        var said: LatchError?
        do { try await app.giveLine(latch.lines[0], to: team) } catch { said = error as? LatchError }
        #expect(said == (fails ? .unreachable("research has its line, but couldn't restart to use it.", detail: "No open.") : nil))
        #expect(latch.said == ["new research ln_1 \(try kept(team.cwd))"])
        let restart = [ToolRun(arguments: ["suspend", "--kitchen-id", "t1"]), ToolRun(program: "plow", arguments: ["check-latch", "--team", team.cwd]), ToolRun(arguments: ["open", "--kitchen-id", "t1", "--resume", "--detach", "--no-wait"])]
        let ls = ToolRun(arguments: ["ls"])
        #expect(runner.runs == plowInstall + [ls] + restart.dropLast(fails ? 1 : 0) + [ls])
        #expect(opened.isEmpty && app.selectedRow == (fails ? nil : "t1"))
    }

    // A stop already running is over before a line restarts the team.
    @Test func aLineWaitsForAStopThatsRunning() async throws {
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: true), begun = Gate(), release = Gate()
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(team.id, in: team.cwd, running: true)
        runner.stopping = { await begun.open(); await release.wait() }
        let stop = Task { await app.setRunning(team, false) }
        await begun.wait()
        let line = Task { try await app.giveLine(latch.lines[0], to: team) }
        await waitUntil { self.runner.runs.contains(self.plowInstall[1]) }
        try await Task.sleep(for: .milliseconds(300))
        #expect(runner.runs == plowInstall)
        release.open()
        _ = try await (stop.value, line.value)
        #expect(app.teamsBusy.isEmpty && runner.runs.filter { $0.arguments.first == "suspend" }.count == 2)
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

    // With no line free, New Team makes a team without, but not before the
    // lines are read. A name is one folder in
    // ~/Plow/agents, never a path out of it.
    @Test func noFreeLineOrABadNameOpensNothing() async throws {
        let sheet = TeamSheet(home: folder)
        latch.lines.removeAll()
        sheet.name = "research"
        #expect(!sheet.ready)
        await sheet.load(app: app)
        #expect(sheet.lines == [] && sheet.line == nil && sheet.ready)
        for name in ["../research", "a/b", "..", " "] {
            sheet.name = name
            await sheet.submit(app: app)
            #expect(!sheet.ready && opened.isEmpty)
        }
    }

    // Lines that can't be read are read again on asking, the first then picked.
    @Test func linesThatCantBeReadAreReadAgain() async throws {
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        latch.failsLines = true
        await sheet.load(app: app)
        #expect(sheet.error != nil && !sheet.ready)
        latch.failsLines = false
        await sheet.load(app: app)
        #expect(sheet.error == nil && sheet.line == "ln_1" && sheet.ready)
    }

    // With kitchen missing, or plow missing, too old for what's asked of it,
    // or refusing an unfinished setup, whose link stays, no line is claimed.
    @Test func aMissingProgramStopsALineBeforeItsClaimed() async throws {
        let link = "\(folder)/research/.plow/agent.env", kept = "\(folder)/its $(id) \"store\"/b7/agent.env"
        try FileManager.default.createDirectory(atPath: "\(folder)/research/.plow", withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(atPath: link, withDestinationPath: kept)
        for program in ["kitchen", "plow", "--check"] {
            runner.failing = program
            await #expect(throws: LatchError.self) { try await self.teamWithALine() }
        }
        #expect(try latch.said.isEmpty && runner.runs.isEmpty && FileManager.default.destinationOfSymbolicLink(atPath: link) == kept)
    }

    // A Mac a team can't start on, as kitchen would find it, claims no
    // line and makes nothing: the sheet says what's missing, then,
    // checked again once it's fixed, makes the team.
    @Test func aTeamThatCantStartHereIsNotMade() async throws {
        runner.missing = .tools
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        await sheet.load(app: app)
        await sheet.submit(app: app)
        // Said where Agent Teams says it, from the same check.
        #expect(app.teamsMissing == .tools && sheet.error == nil)
        #expect(opened.isEmpty && app.setups.isEmpty)
        // Meanwhile the line picked was taken: back in Plow, before and
        // after the fix, another free line isn't picked in its place.
        latch.lines[0].available = false
        latch.lines.append(AgentLine(uid: "ln_3", number: "+15550000007", name: "Birch", available: true))
        await sheet.load(app: app)
        #expect(sheet.picked == nil && !sheet.ready)
        runner.missing = nil
        await sheet.load(app: app)
        #expect(await app.teamNeeds() == nil && !sheet.ready)
        sheet.line = "ln_3"
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        await sheet.submit(app: app)
        try await inTerminal()
        #expect(try sheet.error == nil && terminal().contains(" --line='ln_3' "))
    }

    // A line taken during Claude's sign-in doesn't stay picked after it.
    @Test func signingInToClaudeReadsTheLinesAgain() async throws {
        runner.missing = .claudeSignIn
        _ = await app.teamNeeds()
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        await sheet.load(app: app)
        let window = showOffscreen(NSHostingView(rootView: TeamSheetView(flow: sheet).environment(app)), size: CGSize(width: 480, height: 400))
        defer { window.close() }
        window.layoutIfNeeded()
        #expect(app.claudeSignedOut && sheet.picked?.uid == "ln_1")
        latch.lines[0].available = false
        runner.missing = nil
        _ = await app.teamNeeds()
        await waitUntil { window.layoutIfNeeded(); return sheet.lines == [] }
        #expect(sheet.line == "ln_1" && !sheet.ready)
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

    // Create reads the lines once more: with the one picked taken since, or
    // not read, it makes nothing, and can be pressed again.
    @Test(arguments: [false, true]) func createMakesNothingWithoutItsLine(unread: Bool) async throws {
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        await sheet.load(app: app)
        (latch.failsLines, latch.lines[0].available) = (unread, unread)
        await sheet.submit(app: app)
        #expect(app.setups.isEmpty && !sheet.ready && !sheet.working && sheet.line == "ln_1" && (sheet.error != nil) == unread)
        (latch.failsLines, latch.lines[0].available) = (false, true)
        await sheet.load(app: app)
        await sheet.submit(app: app)
        #expect(app.setups.count == 1 && sheet.error == nil)
    }

    // Pressed twice before it's seen to work, Create runs one setup.
    @Test(arguments: ["ln_1", nil]) func createPressedTwiceRunsOneSetup(line: String?) async throws {
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        let sheet = TeamSheet(home: folder), checks = Mutex(0)
        sheet.name = "research"
        await sheet.load(app: app)
        sheet.line = line
        runner.checking = { checks.withLock { $0 += 1 }; try? await Task.sleep(for: .milliseconds(50)) }
        async let first: Void = sheet.submit(app: app), second: Void = sheet.submit(app: app)
        _ = await (first, second)
        #expect(checks.withLock { $0 } == 1 && app.setups.count == 1 && sheet.error == nil)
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
        let late = Task { await sheet.load(app: app) }
        await begun.wait()
        #expect(sheet.lines == nil && !sheet.ready)
        latch.reading = nil
        await sheet.load(app: app)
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
        await sheet.load(app: app)
        sheet.line = "ln_3"
        latch.reading = { await begun[1].open(); await release[1].wait() }
        let another = Task { await sheet.load(app: app) }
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
        app.stage(teams: [], missing: .tools)
        runner.missing = .claude
        let flow = TeamSheet(home: folder)
        let window = showOffscreen(NSHostingView(rootView: TeamSheetView(flow: flow).environment(app)), size: CGSize(width: 480, height: 400))
        #expect(window.screen == nil)
        await waitUntil { flow.lines != nil }
        window.close()
        #expect(app.teamsMissing == .tools)
    }

    // A check that's stopped, as a page left stops it, leaves what the last
    // one found.
    @Test func aStoppedCheckLeavesWhatWasFound() async {
        runner.missing = .claude
        #expect(await app.teamNeeds() == .claude)
        runner.missing = nil
        let stopped = Task { withUnsafeCurrentTask { $0?.cancel() }; return await app.teamNeeds() }
        #expect(await stopped.value == .claude && app.teamsMissing == .claude)
    }

    // A folder that already has a team is given a line on its page, which
    // restarts it, not by New Team.
    @Test func newTeamInATeamsFolderIsRefused() async throws {
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        try FileManager.default.createDirectory(atPath: sheet.folder, withIntermediateDirectories: true)
        runner.add("t1", in: sheet.folder)
        await app.refreshTeams()
        await sheet.load(app: app)
        await sheet.submit(app: app)
        #expect(sheet.error == .unreachable("\(sheet.folder) already has a team. Choose a different name."))
        #expect(opened.isEmpty && app.setups.isEmpty)
    }

    // plow failing once the line is taken: said so, plow's words kept, the
    // agent listed for removal, and no Terminal. Once it's removed, though
    // the app was opened again since,
    // the folder can take a line again.
    @Test func setupFailingAfterTheLineIsTakenSaysSo() async throws {
        runner.failing = "\(folder)/research"
        let error = await #expect(throws: LatchError.self) { try await self.teamWithALine() }
        #expect(error == .unreachable("The new agent has the line, but team setup failed.", detail: "No \(folder)/research."))
        #expect(app.agents?.map(\.uid) == ["a9"] && opened.isEmpty)
        // Nor is a second line taken there: the folder holds a credential.
        await #expect(throws: LatchError.self) { try await self.teamWithALine() }
        #expect(latch.said.count == 1)
        let agent = try #require(app.agents?.first)
        app = makeApp()
        await app.removeAgent(agent)
        runner.failing = nil
        try await teamWithALine()
        #expect(latch.said.count == 3 && app.teams?.first?.agentUID == "a9")
    }

    // A link into the app's store goes only once its credential is gone:
    // one another login's agent holds, unlisted here, stays, readable or not;
    // and a link that can't be removed stops the line before it's claimed.
    @Test(arguments: [(false, true), (false, false), (true, true)]) func aLinkToALiveOrStuckCredentialStopsALine(stuck: Bool, readable: Bool) async throws {
        let plow = "\(folder)/research/.plow", store = "\(folder)/its $(id) \"store\"/b7", kept = "\(store)/agent.env"
        for dir in [plow, store] { try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true) }
        if !stuck { try Data("# plow-agent-uid: b7\n".utf8).write(to: URL(filePath: kept)) }
        try FileManager.default.createSymbolicLink(atPath: "\(plow)/agent.env", withDestinationPath: kept)
        try Data("*\n".utf8).write(to: URL(filePath: "\(plow)/.gitignore"))
        chmod(plow, stuck ? 0o500 : 0o700)
        chmod(store, readable ? 0o700 : 0)
        defer { chmod(plow, 0o700); chmod(store, 0o700) }
        await #expect(throws: LatchError.self) { try await self.teamWithALine() }
        #expect(latch.said.isEmpty && (try? FileManager.default.destinationOfSymbolicLink(atPath: "\(plow)/agent.env")) == kept)
    }

    // Close names the agent its team's folder names, read again if the
    // account's list lacks it.
    @Test func closeAsksAboutTheAgentItWouldRemove() async throws {
        try await teamWithALine()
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
        try await teamWithALine()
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
        try await teamWithALine()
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

    // A team kitchen couldn't delete yet is closed again; one it never
    // deletes keeps its agent.
    @Test(arguments: [1, 99]) func closeTriesAgainWhileItsAgentsExit(unclosed: Int) async throws {
        try await teamWithALine()
        runner.unclosed.withLock { $0 = unclosed }
        await app.closeTeam(try #require(app.teams?.first), agent: try #require(app.agents?.first))
        let closed = unclosed == 1
        #expect(runner.runs.filter { $0 == ToolRun(arguments: ["close", "--kitchen-id", "t9"]) }.count == (closed ? 2 : 3))
        #expect(latch.said.contains("removed a9") == closed && app.teams?.isEmpty == closed)
        #expect(app.teamFailure?.title == (closed ? nil : "Couldn't close research") && app.teamFailure?.error.details == (closed ? nil : "Still running."))
    }

    // A close that doesn't say the team was deleted removes no agent.
    @Test(arguments: [#"{"closed":true}"#, "closed"]) func aCloseThatDoesntSayItDeletedKeepsTheAgent(reply: String) async throws {
        try await teamWithALine()
        runner.closed = reply
        await app.closeTeam(try #require(app.teams?.first), agent: try #require(app.agents?.first))
        #expect(!latch.said.contains("removed a9") && FileManager.default.fileExists(atPath: "\(folder)/research/.plow/agent.env"))
        #expect(app.teamFailure?.title == "Couldn't close research")
    }

    // Close confirmed while the team is stopping follows the stop; confirmed
    // twice, it closes once and says nothing went wrong.
    @Test func closeWaitsForAStopThatsRunning() async throws {
        try await teamWithALine()
        let team = try #require(app.teams?.first), begun = Gate(), release = Gate()
        runner.stopping = { await begun.open(); await release.wait() }
        let stop = Task { await app.setRunning(team, false) }
        await begun.wait()
        await app.askClose(team)
        guard case let .confirm(confirmation)? = app.sheet else { Issue.record("Close wasn't asked"); return }
        let closes = (0..<2).map { _ in Task { await app.confirmed(confirmation) } }
        try await Task.sleep(for: .milliseconds(300))
        #expect(!runner.runs.contains { ["suspend", "close"].contains($0.arguments.first) })
        release.open()
        await stop.value
        for close in closes { await close.value }
        #expect(runner.runs.compactMap(\.arguments.first).filter { ["suspend", "close"].contains($0) } == ["suspend", "close"])
        #expect(app.teams?.isEmpty == true && app.agents?.isEmpty == true && latch.said.contains("removed a9") && app.teamFailure == nil)
    }

    // Close confirmed while a signed-out start still checks what it needs
    // takes away the sign-in that start opens.
    @Test func closeEndsTheSignInOfAStartThatsRunning() async throws {
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: false), begun = Gate(), release = Gate()
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        runner.add(team.id, in: team.cwd)
        runner.missing = .claudeSignIn
        await app.refreshTeams()
        runner.checking = { await begun.open(); await release.wait() }
        let start = Task { await app.setRunning(team, true) }
        await begun.wait()
        let close = Task { await app.closeTeam(team, agent: nil) }
        try await Task.sleep(for: .milliseconds(200))
        release.open()
        _ = await (start.value, close.value)
        #expect(app.setups.isEmpty && app.teams?.isEmpty == true)
    }

    // Removing an agent deletes its credential, which its team's folder
    // linked to, so Give It a Line shows again there; a credential file
    // the owner put in another folder, though it names the same agent, stays.
    @Test func removingAnAgentDeletesItsCredential() async throws {
        try await teamWithALine()
        let own = "\(folder)/own/.plow/agent.env"
        try FileManager.default.createDirectory(atPath: "\(folder)/own/.plow", withIntermediateDirectories: true)
        try Data("# plow-agent-uid: a9\n".utf8).write(to: URL(filePath: own))
        runner.add("t2", in: "\(folder)/own", name: "own")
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
        runner.add("t1", in: team)
        await app.refreshTeams()
        runner.failing = team
        _ = try? await app.giveLine(latch.lines[0], to: try #require(app.teams?.first))
        let kept = try kept(team)
        await app.removeAgent(try #require(app.agents?.first))
        #expect(!FileManager.default.fileExists(atPath: kept))
        #expect(app.teams?.map(\.agentUID) == [nil])
    }
}
