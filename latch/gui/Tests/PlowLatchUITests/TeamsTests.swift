import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// Agent Teams: this Mac's teams from `kitchen ls`, beside the account's
/// agents, and Start, Stop and Open in Terminal running the right kitchen.
@MainActor
struct TeamsTests {
    /// Two of your own agents both named scout, the first leading a team,
    /// and a cloud agent; or what's given.
    struct Agents: LatchClient {
        let stateDir = "/s"
        var result: Result<AgentsList, LatchError> = .success(.init(agents: [
            .init(uid: "u3", name: "scout", kind: "own"),
            .init(uid: "u2", name: "willow", kind: "cloud"),
            .init(uid: "u1", name: "scout", kind: "own"),
        ]))
        func agents(host: String?) async throws -> AgentsList { try result.get() }
    }

    /// A kitchen that records each run's arguments and answers `ls` as
    /// kitchen does: zeta, stopped; k2 in the folder `plow setup` made for
    /// the scout u3; and k3, stopped, in a copy of that folder. It's at
    /// `program`, a stand-in that prints what it was asked.
    nonisolated final class Runner: @unchecked Sendable {
        private let ran = Mutex<[[String]]>([])
        /// Runs as each `ls` does; `ls` fails if it throws.
        var listing: @Sendable () async throws -> Void = {}
        var runs: [[String]] { ran.withLock { $0 } }
        let folder = ContractTests.latchDir.appending(path: "../.dev/tests/teams \(UUID().uuidString)").standardized
        var program: URL { folder.appending(path: "bin/kitchen") }

        init() throws {
            for name in ["scout", "scout-copy"] {
                let setup = folder.appending(path: "Plow/agents/\(name)/.plow")
                try FileManager.default.createDirectory(at: setup, withIntermediateDirectories: true)
                try "PLOW_API_BASE=https://plow.example\nPLOW_AGENT_TOKEN=secret\n# plow-agent-uid: u3\n"
                    .write(to: setup.appending(path: "agent.env"), atomically: true, encoding: .utf8)
            }
            try FileManager.default.createDirectory(at: program.deletingLastPathComponent(), withIntermediateDirectories: true)
            try "#!/bin/sh\necho kitchen \"$@\"\n".write(to: program, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: program.path)
        }

        deinit { try? FileManager.default.removeItem(at: folder) }

        var listed: String {
            #"""
            {"kitchens": [
              {"attach_command": null, "cwd": "/nowhere/zeta", "id": "k1", "name": "zeta", "running": false},
              {"attach_command": null, "cwd": "\#(folder.path)/Plow/agents/scout-copy", "id": "k3", "name": "scout-copy", "running": false},
              {"attach_command": "kitchen attach --kitchen-id='k2'", "cwd": "\#(folder.path)/Plow/agents/scout", "id": "k2", "name": "kitchen-agents-agents-scout", "running": true}
            ]}
            """#
        }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                self.ran.withLock { $0.append(run.arguments) }
                guard run.arguments == ["ls"] else { return Data("{}".utf8) }
                try await self.listing()
                return Data(self.listed.utf8)
            }, program: { self.program }, scripts: folder)
        }
    }

    private func app(_ kitchen: Kitchen, client: Agents = Agents()) async -> AppModel {
        let app = AppModel(client: client, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        await app.enter(.account(.agents))
        return app
    }

    // The team in the folder `plow setup` made for an agent is that
    // agent's row, by the uid its agent.env records, not by name; of two
    // with its uid, the lower kitchen id, the other its own row. The
    // agents come first, then the teams with no agent. The first row
    // shows until one is picked; a team picked stays picked in its
    // agent's row. Coming back reads the teams again.
    @Test func aTeamWhoseLeadIsAnAgentIsOneRow() async throws {
        let runner = try Runner()
        let app = await app(runner.kitchen)
        #expect(app.rows.map { $0.agent?.uid } == ["u3", "u2", "u1", nil, nil])
        #expect(app.rows.map { $0.team?.id } == ["k2", nil, nil, "k3", "k1"])
        #expect(app.shownRow?.id == "u3")
        await app.enter(.account(.agents))
        #expect(runner.runs == [["ls"], ["ls"]])
        app.selectedRow = "k2"
        app.stage(agents: .init(agents: try #require(app.agents).reversed()), standings: [:])
        #expect(app.shownRow?.id == "u3")
    }

    // Start resumes the team in the background; Stop suspends it. Each
    // reads the teams again, the team busy until it has.
    @Test func startAndStopRunKitchenOnTheTeamsIdThenListAgain() async throws {
        let runner = try Runner()
        let app = await app(runner.kitchen)
        let teams = try #require(app.teams)
        let busy = Mutex<[Set<String>]>([])
        runner.listing = { [weak app] in let now = await app?.teamsBusy; busy.withLock { $0.append(now ?? []) } }
        await app.setRunning(teams[0], true)
        await app.setRunning(teams[2], false)
        #expect(busy.withLock { $0 } == [["k1"], ["k2"]])
        #expect(runner.runs == [
            ["ls"],
            ["open", "--kitchen-id", "k1", "--resume", "--detach", "--no-wait"], ["ls"],
            ["suspend", "--kitchen-id", "k2"], ["ls"],
        ])
        // Stopped, but not read again: no team shows running.
        runner.listing = { throw LatchError.unreachable("No kitchen.") }
        await app.setRunning(teams[2], false)
        #expect(!app.rows.contains { $0.team?.running == true })
    }

    // Open in Terminal opens a script that runs the team's attach command
    // with the kitchen the app found, even on a PATH without it.
    @Test func openInTerminalRunsTheTeamsAttachCommand() async throws {
        let app = await app(try Runner().kitchen)
        var opened: [URL] = []
        app.open = { opened.append($0) }
        app.openInTerminal(try #require(app.teams?.last))
        let script = try #require(opened.first)
        #expect(script.path.contains("/.dev/tests/teams "))
        let ran = try await LatchProcess(executable: script, arguments: [], environment: ["PATH": "/usr/bin:/bin"]).output()
        #expect(String(decoding: ran, as: UTF8.self) == "kitchen attach --kitchen-id=k2\n")
        #expect(!FileManager.default.fileExists(atPath: script.path))
    }

    // The page waits for both reads; with either failed, it shows only
    // its notices, each with its Try Again, rather than saying there's
    // nothing.
    @Test func thePageWaitsForBothReadsAndShowsFailuresNotAnEmptyPage() async throws {
        let none = Agents(result: .success(.init(agents: [])))
        let pending = AppModel(client: none, kitchen: try Runner().kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        await pending.refreshAgentList()
        #expect(AgentsPage(pending) == .listing)
        let failing = Kitchen(run: { _ in throw LatchError.unreachable("No kitchen.") }, program: { URL(filePath: "/") })
        #expect(await AgentsPage(app(failing, client: Agents(result: .failure(.unreachable("No latch."))))) == .failed)
        #expect(await AgentsPage(app(failing, client: none)) == .failed)
    }

    // kitchen runs without the Plow credentials or the latch and kitchen
    // the app may have been started inside.
    @Test func kitchenRunsWithoutInheritedSessionCredentials() {
        let inherited = ["HOME": "/Users/me", "PATH": "/bin", "PLOW_AGENT_TOKEN": "t", "PLOW_TOKEN_FILE": "f", "PLOW_API_BASE": "b",
                         "PLOW_API_URL": "u", "PLOW_HOME": "/h", "LATCH_STATE_DIR": "/s", "KITCHEN_INSTANCE": "k"]
        let given = Kitchen.environment(inherited)
        #expect(Set(given.keys) == ["HOME", "PATH"])
        #expect(given["PATH"]?.hasSuffix(":/bin") == true)
    }

    // The retired Python kitchen, a link into its `claude-kitchen` tool, is
    // named for plow setup to replace, never run.
    @Test func thePythonKitchenIsNamedNotRun() throws {
        let runner = try Runner()
        let tool = runner.folder.appending(path: "uv/tools/claude-kitchen/bin/kitchen"), bin = runner.folder.appending(path: "local-bin")
        for folder in [tool.deletingLastPathComponent(), bin] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        try "#!/bin/sh\n".write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool.path)
        try FileManager.default.createSymbolicLink(at: bin.appending(path: "kitchen"), withDestinationURL: tool)
        let error = #expect(throws: LatchError.self) { try Kitchen.locate("kitchen", on: bin.path) }
        #expect(error == .unreachable("\(bin.path)/kitchen is the old Python kitchen. Run plow setup in Terminal to replace it with Kitchen."))
    }

    // New Agent's wait names the page the agent shows up on.
    @Test func newAgentSaysWhereTheAgentShowsUp() {
        #expect(NewAgent.waiting.contains(AccountPage.agents.title))
    }
}
