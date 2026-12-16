import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// Agent Teams: this Mac's teams from `kitchen ls`, beside the account's
/// agents, and Start, Stop and Open in Terminal running the right kitchen.
@MainActor
struct TeamsTests {
    /// Two of your own agents both named scout, and Willow (a cloud
    /// agent); or latch's error.
    struct Agents: LatchClient {
        let stateDir = "/s"
        var error: LatchError?
        func agents(host: String?) async throws -> AgentsList {
            if let error { throw error }
            return try Fixtures.decode(#"""
                {"agents":[
                  {"kind":"own","line":{"number":"+15550000002"},"name":"scout","uid":"u1"},
                  {"kind":"cloud","line":{"name":"Willow","number":"+15550000003"},"name":"willow","uid":"u2"},
                  {"kind":"own","line":{"number":"+15550000004"},"name":"scout","uid":"u3"}
                ]}
                """#)
        }
    }

    /// A kitchen that records each run's arguments and answers `ls` as
    /// kitchen does: zeta, stopped, and k2 in the folder `plow setup` made
    /// for the second scout, u3. It's at `program`, a stand-in that prints
    /// what it was asked.
    nonisolated final class Runner: @unchecked Sendable {
        private let ran = Mutex<[[String]]>([])
        var runs: [[String]] { ran.withLock { $0 } }
        let folder = FileManager.default.temporaryDirectory.appending(path: "teams \(UUID().uuidString)")
        var program: URL { folder.appending(path: "bin/kitchen") }

        init() throws {
            let setup = folder.appending(path: "Plow/agents/scout/.plow")
            try FileManager.default.createDirectory(at: setup, withIntermediateDirectories: true)
            try "PLOW_API_BASE=https://plow.example\nPLOW_AGENT_TOKEN=secret\n# plow-agent-uid: u3\n"
                .write(to: setup.appending(path: "agent.env"), atomically: true, encoding: .utf8)
            try FileManager.default.createDirectory(at: program.deletingLastPathComponent(), withIntermediateDirectories: true)
            try "#!/bin/sh\necho kitchen \"$@\"\n".write(to: program, atomically: true, encoding: .utf8)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: program.path)
        }

        deinit { try? FileManager.default.removeItem(at: folder) }

        var listed: String {
            #"""
            {"kitchens": [
              {"attach_command": null, "cwd": "/nowhere/zeta", "id": "k1", "name": "zeta", "running": false},
              {"attach_command": "kitchen attach --kitchen-id='k2'", "cwd": "\#(folder.path)/Plow/agents/scout", "id": "k2", "name": "kitchen-agents-agents-scout", "running": true}
            ]}
            """#
        }

        var kitchen: Kitchen {
            Kitchen(run: { arguments in
                self.ran.withLock { $0.append(arguments) }
                return Data((arguments == ["ls"] ? self.listed : "{}").utf8)
            }, program: { self.program })
        }
    }

    private func app(_ runner: Runner, client: Agents = Agents()) async -> AppModel {
        let app = AppModel(client: client, kitchen: runner.kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        await app.enter(.account(.agents))
        return app
    }

    // The team in the folder `plow setup` made for an agent is that
    // agent's row, by the uid its agent.env records, not by name; the
    // agents come first, then the teams with no agent.
    @Test func aTeamWhoseLeadIsAnAgentIsOneRow() async throws {
        let app = await app(try Runner())
        #expect(app.rows.map { $0.agent?.uid } == ["u1", "u2", "u3", nil])
        #expect(app.rows.map { $0.team?.id } == [nil, nil, "k2", "k1"])
    }

    // Start resumes the team in the background; Stop suspends it. Each
    // reads the teams again.
    @Test func startAndStopRunKitchenOnTheTeamsIdThenListAgain() async throws {
        let runner = try Runner()
        let app = await app(runner)
        let teams = try #require(app.teams)
        await app.setRunning(teams[0], true)
        await app.setRunning(teams[1], false)
        #expect(runner.runs == [
            ["ls"],
            ["open", "--kitchen-id", "k1", "--resume", "--detach", "--no-wait"], ["ls"],
            ["suspend", "--kitchen-id", "k2"], ["ls"],
        ])
    }

    // Open in Terminal opens a script that runs the team's attach command
    // with the kitchen the app found, even on a PATH without it; a team
    // with none opens nothing.
    @Test func openInTerminalRunsTheTeamsAttachCommand() async throws {
        let app = await app(try Runner())
        var opened: [URL] = []
        app.open = { opened.append($0) }
        let teams = try #require(app.teams)
        app.openInTerminal(teams[0])
        #expect(opened.isEmpty)
        app.openInTerminal(teams[1])
        let script = try #require(opened.first)
        defer { try? FileManager.default.removeItem(at: script) }
        let ran = try await LatchProcess(executable: script, arguments: [], environment: ["PATH": "/usr/bin:/bin"]).output()
        #expect(String(decoding: ran, as: UTF8.self) == "kitchen attach --kitchen-id=k2\n")
        #expect(!FileManager.default.fileExists(atPath: script.path))
    }

    // With no agents read and no teams read, the page shows only its
    // notices, each failure with its Try Again; so too with no agents and
    // a failed teams read, rather than saying there are none.
    @Test func failedReadsShowTheirNoticesNotAnEmptyPage() async throws {
        let failing = Kitchen(run: { _ in throw LatchError.unreachable("No kitchen.") }, program: { URL(filePath: "/") })
        func page(_ client: some LatchClient) async -> AgentsPage {
            let app = AppModel(client: client, kitchen: failing, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
            await app.enter(.account(.agents))
            return AgentsPage(app)
        }
        #expect(await page(Agents(error: .unreachable("No latch."))) == .failed)
        #expect(await page(NoAgents()) == .failed)
    }

    // New Agent's wait names the page the agent shows up on.
    @Test func newAgentSaysWhereTheAgentShowsUp() {
        #expect(NewAgent.waiting == "It shows up in Agent Teams once Plow sets it up.")
    }
}

/// An account with no agents.
private struct NoAgents: LatchClient {
    let stateDir = "/s"
    func agents(host: String?) async throws -> AgentsList { try Fixtures.decode(#"{"agents":[]}"#) }
}
