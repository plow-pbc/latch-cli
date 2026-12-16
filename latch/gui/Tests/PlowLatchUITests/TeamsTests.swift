import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// Agent Teams: this Mac's teams from `kitchen ls`, beside the account's
/// agents, and Start, Stop and Open in Terminal running the right kitchen.
@MainActor
struct TeamsTests {
    /// scout (your own, with no team), Willow (a cloud agent) and Robin
    /// (your own, whose team `plow setup` made).
    struct Agents: LatchClient {
        let stateDir = "/s"
        func agents(host: String?) async throws -> AgentsList {
            try Fixtures.decode(#"""
                {"agents":[
                  {"kind":"own","line":{"number":"+15550000002"},"name":"scout","uid":"u1"},
                  {"kind":"cloud","line":{"name":"Willow","number":"+15550000003"},"name":"willow","uid":"u2"},
                  {"kind":"own","line":{"name":"Robin","number":"+15550000004"},"name":"Robin","uid":"u3"}
                ]}
                """#)
        }
    }

    /// A kitchen that records each run's arguments and answers `ls` as
    /// kitchen does.
    nonisolated final class Runner: @unchecked Sendable {
        private let ran = Mutex<[[String]]>([])
        var runs: [[String]] { ran.withLock { $0 } }
        static let listed = #"""
            {"kitchens": [
              {"attach_command": null, "cwd": "/Users/me/zeta", "id": "k1", "name": "zeta", "running": false},
              {"attach_command": "kitchen attach --kitchen-id='k2'", "cwd": "/Users/me/Plow/agents/robin", "id": "k2", "name": "kitchen-agents-agents-robin", "running": true}
            ]}
            """#

        var kitchen: Kitchen {
            Kitchen { arguments in
                self.ran.withLock { $0.append(arguments) }
                return Data((arguments == ["ls"] ? Self.listed : "{}").utf8)
            }
        }
    }

    private func app(_ runner: Runner) async -> AppModel {
        let app = AppModel(client: Agents(), kitchen: runner.kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.home = "/Users/me"
        await app.enter(.account(.agents))
        return app
    }

    // Robin and the team in the folder `plow setup` made for it are one
    // row; the agents come first, then the teams with no agent.
    @Test func aTeamWhoseLeadIsAnAgentIsOneRow() async throws {
        let app = await app(Runner())
        #expect(app.rows.map { $0.agent?.name } == ["scout", "willow", "Robin", nil])
        #expect(app.rows.map { $0.team?.name } == [nil, nil, "kitchen-agents-agents-robin", "zeta"])
    }

    // Start resumes the team in the background; Stop suspends it. Each
    // reads the teams again.
    @Test func startAndStopRunKitchenOnTheTeamsIdThenListAgain() async throws {
        let runner = Runner()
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

    // Open in Terminal opens a script that runs the team's attach command;
    // a team with none opens nothing.
    @Test func openInTerminalRunsTheTeamsAttachCommand() async throws {
        let app = await app(Runner())
        var opened: [URL] = []
        app.open = { opened.append($0) }
        let teams = try #require(app.teams)
        app.openInTerminal(teams[0])
        #expect(opened.isEmpty)
        app.openInTerminal(teams[1])
        let script = try #require(opened.first)
        defer { try? FileManager.default.removeItem(at: script) }
        #expect(FileManager.default.isExecutableFile(atPath: script.path))
        #expect(try String(contentsOf: script, encoding: .utf8) == "#!/bin/sh\nrm -f \"$0\"\nexec kitchen attach --kitchen-id='k2'\n")
    }
}
