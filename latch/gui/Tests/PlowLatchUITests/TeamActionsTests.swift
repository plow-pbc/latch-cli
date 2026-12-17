import Foundation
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
        var lines = [AgentLine(uid: "ln_1", number: "+15550000005", name: "Maple", available: true),
                     AgentLine(uid: "ln_2", number: "+15550000006", name: "Cedar", available: false)]

        func agents(host: String?) async throws -> AgentsList {
            let made = said.contains { $0.hasPrefix("new ") } && !said.contains("removed a9")
            return try Fixtures.decode(made ? #"{"agents":[{"kind":"own","line":{"number":"+15550000005"},"name":"made","uid":"a9"}]}"# : #"{"agents":[]}"#)
        }
        func agentLines() async throws -> [AgentLine] { lines }
        /// Its credential file names the agent, as latch's does; the folder's
        /// settings are edited while it's asked.
        func newOwnAgent(name: String, line: String, credentialFile: String) async throws -> AgentsList.Agent {
            calls.withLock { $0.append("new \(name) \(line) \(credentialFile)") }
            try "PLOW_AGENT_TOKEN=secret\n# plow-agent-uid: a9\n".write(toFile: credentialFile, atomically: true, encoding: .utf8)
            let folder = URL(filePath: credentialFile).deletingLastPathComponent().deletingLastPathComponent()
            try Data(#"{"edited":true}"#.utf8).write(to: folder.appending(path: ".kitchen.json"))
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
        /// The program (kitchen, plow) or kitchen command that fails, if any;
        /// kitchen failing is kitchen missing.
        var failing: String?
        var runs: [ToolRun] { state.withLock { $0.runs } }

        func add(_ team: String) { state.withLock { $0.teams.append(team) } }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                if [run.program, run.arguments.first].contains(self.failing) { throw LatchError.unreachable("No \(self.failing!).") }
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
            })
        }
    }

    let folder = ContractTests.latchDir.appending(path: "../.dev/tests/teams-\(UUID().uuidString.prefix(8))").standardized.path
    let latch = Latch(), runner = Runner()
    var opened: [URL] = []
    lazy var app: AppModel = {
        var kitchen = runner.kitchen
        kitchen.scripts = URL(filePath: folder)
        let app = AppModel(client: latch, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.open = { [unowned self] in opened.append($0) }
        return app
    }()

    deinit { try? FileManager.default.removeItem(atPath: folder) }

    /// The script Terminal was given, read once.
    private func terminal() throws -> String {
        let script = try #require(opened.last)
        return try String(contentsOf: script, encoding: .utf8)
    }

    /// plow checked, before the agent is made, then preparing its folder.
    private var plowInstall: [ToolRun] {
        let run = ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", "\(folder)/research"])
        return [ToolRun(program: "plow", arguments: run.arguments + ["--help"]), run]
    }

    // Its agent is made with its credential in the folder, and plow makes
    // the folder ready, before kitchen opens the team; settings edited
    // meanwhile are plow's to keep.
    @Test func aNewTeamWithALineGetsItsAgentBeforeItOpens() async throws {
        let team = "\(folder)/research"
        try FileManager.default.createDirectory(atPath: "\(team)/.plow", withIntermediateDirectories: true)
        try Data("notes/\n*\n!agent.env".utf8).write(to: URL(filePath: "\(team)/.plow/.gitignore"))
        try await app.newTeam(in: team, line: latch.lines[0])
        #expect(latch.said == ["new research ln_1 \(team)/.plow/agent.env"])
        #expect(runner.runs == plowInstall + [ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: team), ToolRun(arguments: ["ls"])])
        #expect(try String(contentsOfFile: "\(team)/.kitchen.json", encoding: .utf8) == #"{"edited":true}"#)
        // The credential's folder is ignored by git, as the folder may be a
        // checkout, its own rules kept, under the last.
        #expect(try String(contentsOfFile: "\(team)/.plow/.gitignore", encoding: .utf8) == "notes/\n*\n!agent.env\n*\n")
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", "t9"]])
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // A running team restarts to take up its line, then shows in Terminal;
    // a restart that fails is said, with the teams read again.
    @Test(arguments: [false, true]) func aLineForARunningTeamRestartsIt(fails: Bool) async throws {
        runner.failing = fails ? "open" : nil
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: true)
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        let gave: Void? = try? await app.giveLine(latch.lines[0], to: team)
        #expect((gave == nil) == fails)
        #expect(latch.said == ["new research ln_1 \(team.cwd)/.plow/agent.env"])
        let restart = [ToolRun(arguments: ["suspend", "--kitchen-id", "t1"]), ToolRun(arguments: ["open", "--kitchen-id", "t1", "--resume", "--detach", "--no-wait"])]
        #expect(runner.runs == plowInstall + restart.dropLast(fails ? 1 : 0) + [ToolRun(arguments: ["ls"])])
        #expect(opened.isEmpty == fails)
        if !fails { #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t1'\n")) }
    }

    // No free line: the sheet says so and can't give one, and a new team
    // is made without one, opened in its folder, then shown in Terminal.
    @Test func noFreeLineIsSaidAndTheTeamIsMadeWithoutOne() async throws {
        latch.lines.removeAll()
        let sheet = TeamSheet(home: folder)
        sheet.name = "research"
        sheet.wantsLine = true
        await sheet.load(app: app)
        #expect(sheet.lines == [] && !sheet.ready)
        sheet.wantsLine = false
        await sheet.submit(app: app)
        #expect(sheet.error == nil)
        #expect(latch.said.isEmpty)
        #expect(runner.runs == [ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: "\(folder)/Plow/agents/research"), ToolRun(arguments: ["ls"])])
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // Of teams whose leads speak as one agent, the one this app gave it
    // joins its row, though a copy of its folder has a lower kitchen id.
    @Test func theTeamThisAppGaveAnAgentJoinsItsRow() async throws {
        try await app.giveLine(latch.lines[0], to: Team(id: "t5", name: "t5", cwd: "\(folder)/t5", running: false))
        try FileManager.default.copyItem(atPath: "\(folder)/t5", toPath: "\(folder)/t1")
        for id in ["t1", "t5"] {
            runner.add(#"{"attach_command":null,"cwd":"\#(folder)/\#(id)","id":"\#(id)","name":"\#(id)","running":false}"#)
        }
        await app.refreshTeams()
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", "t5"], [nil, "t1"]])
    }

    // A team whose folder has since been given another agent's credential
    // leaves the row of the agent this app gave it, so Close there can't
    // remove that agent.
    @Test func aTeamWhoseFolderNamesAnotherAgentLeavesItsFirstAgentsRow() async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        try Data("# plow-agent-uid: b2\n".utf8).write(to: URL(filePath: "\(folder)/research/.plow/agent.env"))
        await app.refreshTeams()
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", nil], [nil, "t9"]])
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

    // Close waits for the account's agents for a team whose folder names
    // one, so that agent is removed with it.
    @Test func closeWaitsForTheAgentATeamNames() async {
        let team = Team(id: "t1", name: "research", cwd: folder, running: false, agentUID: "a9")
        #expect(!app.canClose(team) && app.canClose(Team(id: "t2", name: "notes", cwd: folder, running: false)))
        await app.refreshAgentList()
        #expect(app.canClose(team))
    }

    // An agent that can't be removed is said as Remove Agent says it.
    @Test(arguments: [false, true]) func closeClosesTheTeamAndRemovesItsAgent(refused: Bool) async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        latch.refusesRemoval = refused
        let row = try #require(app.rows.first)
        await app.confirmed(.closeTeam(try #require(row.team), agent: row.agent))
        #expect(runner.runs.contains(ToolRun(arguments: ["close", "--kitchen-id", "t9"])))
        #expect(latch.said.contains("removed a9") != refused && app.agents?.map(\.uid) == (refused ? ["a9"] : []))
        #expect(app.teamFailure == nil && (app.agentRemoveError != nil) == refused)
    }

    // Settings or ignore rules that can't be read, or a plow setup not yet
    // finished there, stop a line before it's claimed, the file left as it was.
    @Test(arguments: [".kitchen.json", ".plow/.gitignore", ".plow/setup.json"])
    func aFolderThatCantTakeAnAgentStopsALineBeforeItsClaimed(file: String) async throws {
        let team = "\(folder)/research"
        try FileManager.default.createDirectory(atPath: "\(team)/.plow", withIntermediateDirectories: true)
        try Data([0xff]).write(to: URL(filePath: "\(team)/\(file)"))
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: team, line: self.latch.lines[0]) }
        #expect(latch.said.isEmpty && runner.runs.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: "\(team)/.plow/agent.env"))
        #expect(try Data(contentsOf: URL(filePath: "\(team)/\(file)")) == Data([0xff]))
    }

    // A linked ignore file, which git doesn't follow, stops a line too.
    @Test func aLinkedIgnoreFileStopsALineBeforeItsClaimed() async throws {
        try FileManager.default.createDirectory(atPath: "\(folder)/research/.plow", withIntermediateDirectories: true)
        try Data("*\n".utf8).write(to: URL(filePath: "\(folder)/rules"))
        try FileManager.default.createSymbolicLink(atPath: "\(folder)/research/.plow/.gitignore", withDestinationPath: "\(folder)/rules")
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/research", line: self.latch.lines[0]) }
        #expect(latch.said.isEmpty)
    }
}
