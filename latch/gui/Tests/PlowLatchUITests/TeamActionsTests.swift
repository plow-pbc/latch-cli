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
        var lines = [AgentLine(uid: "ln_1", number: "+15550000005", name: "Maple", available: true),
                     AgentLine(uid: "ln_2", number: "+15550000006", name: "Cedar", available: false)]

        func agents(host: String?) async throws -> AgentsList {
            let made = said.contains { $0.hasPrefix("new ") } && !said.contains("remove a9")
            return try Fixtures.decode(made ? #"{"agents":[{"kind":"own","line":{"number":"+15550000005"},"name":"made","uid":"a9"}]}"# : #"{"agents":[]}"#)
        }
        func agentLines() async throws -> [AgentLine] { lines }
        /// Its credential file names the agent, as latch's does.
        func newOwnAgent(name: String, line: String, credentialFile: String) async throws -> AgentsList.Agent {
            calls.withLock { $0.append("new \(name) \(line) \(credentialFile)") }
            try "PLOW_AGENT_TOKEN=secret\n# plow-agent-uid: a9\n".write(toFile: credentialFile, atomically: true, encoding: .utf8)
            return try Fixtures.decode(#"{"kind":"own","line":{"number":"+15550000005"},"name":"\#(name)","uid":"a9"}"#)
        }
        func removeAgent(_ uid: String) async throws { calls.withLock { $0.append("remove \(uid)") } }
    }

    /// kitchen and plow, recording each run; a folder kitchen opens is
    /// listed from then on, running.
    nonisolated final class Runner: @unchecked Sendable {
        private let state = Mutex<(runs: [ToolRun], teams: [String])>(([], []))
        /// The program this Mac lacks, if any.
        var missing: String?
        var runs: [ToolRun] { state.withLock { $0.runs } }

        func add(_ team: String) { state.withLock { $0.teams.append(team) } }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                self.state.withLock { state in
                    state.runs.append(run)
                    if run.arguments == ["open", "--detach", "--no-wait"], let folder = run.folder {
                        state.teams.append(#"{"attach_command":"kitchen attach --kitchen-id='t9'","cwd":"\#(folder)","id":"t9","name":"x","running":true}"#)
                    }
                    if run.arguments == ["ls"] { return Data(#"{"kitchens":[\#(state.teams.joined(separator: ","))]}"#.utf8) }
                    if run.program == "plow" { return Data(#"{"plugin_dir":"\#(run.environment["PLOW_HOME"]!)/claude/plugin/plow"}"#.utf8) }
                    return Data("{}".utf8)
                }
            }, program: { name in
                if name == self.missing { throw LatchError.unreachable("No \(name).") }
                return URL(filePath: "/opt/\(name)")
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

    private var plowInstall: ToolRun {
        ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", "\(folder)/research"],
                environment: ["PLOW_HOME": "\(folder)/research/.plow"])
    }

    @Test func aNewTeamWithoutALineIsOpenedInItsFolderThenShownInTerminal() async throws {
        try await app.newTeam(in: "\(folder)/research", line: nil)
        #expect(runner.runs == [ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: "\(folder)/research"), ToolRun(arguments: ["ls"])])
        #expect(latch.said.isEmpty)
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // Its agent is made with its credential in the folder, plow's plugin is
    // written there, and the settings that make the lead speak as the agent
    // are in place before kitchen opens the team.
    @Test func aNewTeamWithALineGetsItsAgentBeforeItOpens() async throws {
        let team = "\(folder)/research"
        try FileManager.default.createDirectory(atPath: "\(team)/.plow", withIntermediateDirectories: true)
        try Data("notes/".utf8).write(to: URL(filePath: "\(team)/.plow/.gitignore"))
        try await app.newTeam(in: team, line: latch.lines[0])
        #expect(latch.said == ["new research ln_1 \(team)/.plow/agent.env"])
        #expect(runner.runs == [plowInstall, ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: team), ToolRun(arguments: ["ls"])])
        let settings = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: URL(filePath: "\(team)/.kitchen.json"))) as? NSDictionary)
        #expect(settings.value(forKeyPath: "sous.claude.pluginDirs") as? [String] == ["\(team)/.plow/claude/plugin/plow"])
        #expect(settings.value(forKeyPath: "sous.claude.settings.env.PLOW_HOME") as? String == "\(team)/.plow")
        #expect(settings.value(forKeyPath: "cooks.claude.settings.env.PLOW_HOME") as? String == "\(team)/.plow/cooks")
        #expect((settings.value(forKeyPath: "cooks.claude.settings.enabledPlugins") as? [String: Bool])?["plow@plow"] == false)
        // The credential's folder is ignored by git, as the folder may be a
        // checkout, its own rules kept.
        #expect(try String(contentsOfFile: "\(team)/.plow/.gitignore", encoding: .utf8) == "notes/\n*\n")
        #expect(app.rows.map { [$0.agent?.uid, $0.team?.id] } == [["a9", "t9"]])
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t9'\n"))
    }

    // A running team restarts to take up its line, then shows in Terminal.
    @Test func aLineForARunningTeamRestartsIt() async throws {
        let team = Team(id: "t1", name: "research", cwd: "\(folder)/research", running: true, attachCommand: "kitchen attach --kitchen-id='t1'")
        try FileManager.default.createDirectory(atPath: team.cwd, withIntermediateDirectories: true)
        try await app.giveLine(latch.lines[0], to: team)
        #expect(latch.said == ["new research ln_1 \(team.cwd)/.plow/agent.env"])
        #expect(runner.runs == [plowInstall, ToolRun(arguments: ["suspend", "--kitchen-id", "t1"]),
                                ToolRun(arguments: ["open", "--kitchen-id", "t1", "--resume", "--detach", "--no-wait"]), ToolRun(arguments: ["ls"])])
        #expect(try terminal().hasSuffix("exec '/opt/kitchen' attach --kitchen-id='t1'\n"))
    }

    // No free line: the sheet says so and can't give one, and a new team
    // is made without one.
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
        #expect(runner.runs.first == ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: "\(folder)/Plow/agents/research"))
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

    // With kitchen or plow missing, no line is claimed.
    @Test func aMissingProgramStopsALineBeforeItsClaimed() async throws {
        for program in ["kitchen", "plow"] {
            runner.missing = program
            await #expect(throws: LatchError.self) { try await self.app.newTeam(in: "\(self.folder)/\(program)", line: self.latch.lines[0]) }
        }
        #expect(latch.said.isEmpty && runner.runs.isEmpty)
    }

    @Test func closeClosesTheTeamAndRemovesItsAgent() async throws {
        try await app.newTeam(in: "\(folder)/research", line: latch.lines[0])
        let row = try #require(app.rows.first)
        await app.confirmed(.closeTeam(try #require(row.team), agent: row.agent))
        #expect(runner.runs.contains(ToolRun(arguments: ["close", "--kitchen-id", "t9"])))
        #expect(latch.said.last == "remove a9")
        #expect(app.teamFailure == nil)
    }

    // Settings that can't be read stop a line before it's claimed, and
    // are left as they were.
    @Test func unreadableSettingsStopALineBeforeItsClaimed() async throws {
        let team = "\(folder)/research"
        try FileManager.default.createDirectory(atPath: team, withIntermediateDirectories: true)
        try Data("{not json".utf8).write(to: URL(filePath: "\(team)/.kitchen.json"))
        await #expect(throws: LatchError.self) { try await self.app.newTeam(in: team, line: self.latch.lines[0]) }
        #expect(latch.said.isEmpty && runner.runs.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: "\(team)/.plow/agent.env"))
        #expect(try String(contentsOfFile: "\(team)/.kitchen.json", encoding: .utf8) == "{not json")
    }

    // What the folder's settings already held stays, under the team's own.
    @Test func settingsKeepWhatTheFolderHad() throws {
        try FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        try Data(#"{"sous":{"claude":{"pluginDirs":["/mine"],"model":"opus"}},"review":"knightwatch"}"#.utf8)
            .write(to: URL(filePath: "\(folder)/.kitchen.json"))
        try Kitchen.writeSettings(in: folder, plugin: "/plow", over: Kitchen.settings(in: folder))
        let settings = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: URL(filePath: "\(folder)/.kitchen.json"))) as? NSDictionary)
        #expect(settings.value(forKeyPath: "sous.claude.pluginDirs") as? [String] == ["/mine", "/plow"])
        #expect(settings.value(forKeyPath: "sous.claude.model") as? String == "opus")
        #expect(settings["review"] as? String == "knightwatch")
    }
}
