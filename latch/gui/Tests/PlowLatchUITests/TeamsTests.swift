import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// Agent Teams: this Mac's teams from `kitchen ls`, beside the account's
/// agents, and Start, Stop and Open in Terminal running the right kitchen.
@MainActor
struct TeamsTests {
    nonisolated static let scout = "00000000000000000000000000000001", willow = "00000000000000000000000000000009", robin = "0000000000000000000000000000000r"

    /// scout (your own, with no team), Willow (a cloud agent) and Robin
    /// (your own, whose team `plow setup` made), as `latch agents` lists them.
    struct Agents: LatchClient {
        let stateDir = "/s"
        func agents(host: String?) async throws -> AgentsList {
            try Fixtures.decode(#"""
                {"agents":[
                  {"kind":"own","line":{"name":null,"number":"+15550000002"},"name":"scout","uid":"\#(scout)"},
                  {"kind":"cloud","line":{"name":"Willow","number":"+15550000003"},"name":"willow","uid":"\#(willow)"},
                  {"kind":"own","line":{"name":"Robin","number":"+15550000004"},"name":"Robin","uid":"\#(robin)"}
                ]}
                """#)
        }
    }

    /// A kitchen that records each run's arguments and answers `ls` with
    /// `listed`, as kitchen prints it; `refuse` fails every other run.
    nonisolated final class Runner: @unchecked Sendable {
        private let ran = Mutex<[[String]]>([])
        var runs: [[String]] { ran.withLock { $0 } }
        var listed = #"""
            {
              "kitchens": [
                {"attach_command": null, "cwd": "/Users/me/zeta", "id": "03eb48c3c0faff01", "name": "zeta", "running": false},
                {"attach_command": "kitchen attach --kitchen-id='4e63597996af1ff7'", "cwd": "/Users/me/Plow/agents/robin", "id": "4e63597996af1ff7", "name": "kitchen-agents-agents-robin", "running": true},
                {"attach_command": null, "cwd": "/Users/me/alpha", "id": "8d8f4cde4edd8b7c", "name": "alpha", "running": true}
              ]
            }
            """#
        var refuse: LatchError?

        var kitchen: Kitchen {
            Kitchen { arguments in
                self.ran.withLock { $0.append(arguments) }
                if arguments == ["ls"] { return Data(self.listed.utf8) }
                if let refuse = self.refuse { throw refuse }
                return Data("{}".utf8)
            }
        }
    }

    private func app(_ runner: Runner) async -> AppModel {
        let app = AppModel(client: Agents(), kitchen: runner.kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.home = "/Users/me"
        await app.enter(.account(.agents))
        return app
    }

    private func row(_ app: AppModel, _ id: String) throws -> TeamRow { try #require(app.rows.first { $0.id == id }) }

    @Test func kitchenListsEveryTeamWithItsFolderStateAndAttachCommand() async throws {
        let runner = Runner()
        let app = await app(runner)
        #expect(runner.runs == [["ls"]])
        let teams = try #require(app.teams)
        #expect(teams.map(\.name) == ["zeta", "kitchen-agents-agents-robin", "alpha"])
        #expect(teams[1] == Team(id: "4e63597996af1ff7", name: "kitchen-agents-agents-robin", cwd: "/Users/me/Plow/agents/robin", running: true,
                                 attachCommand: "kitchen attach --kitchen-id='4e63597996af1ff7'"))
        #expect(teams[0].attachCommand == nil && !teams[0].running)
    }

    // An own agent and the team in the folder `plow setup` made for it are
    // one row; the agents come first in Plow's order, then the teams with
    // no agent, by name.
    @Test func aTeamWhoseLeadIsAnAgentIsOneRow() async throws {
        let app = await app(Runner())
        let rows = app.rows
        #expect(rows.map { $0.agent?.name } == ["scout", "willow", "Robin", nil, nil])
        #expect(rows.map { $0.team?.name } == [nil, nil, "kitchen-agents-agents-robin", "alpha", "zeta"])
        #expect(rows.map(\.id) == [Self.scout, Self.willow, Self.robin, "8d8f4cde4edd8b7c", "03eb48c3c0faff01"])
    }

    // Your own agent with no team here, a cloud agent and an agent with its
    // team each keep the account's actions on it, and each does what it
    // did on Agents.
    @Test(arguments: [TeamsTests.scout, TeamsTests.willow, TeamsTests.robin])
    func everyAgentKeepsItsAccountActions(_ uid: String) async throws {
        let runner = Runner()
        let app = await app(runner)
        var opened: [URL] = [], copied: [String] = []
        app.open = { opened.append($0) }
        app.copy = { copied.append($0) }
        let row = try row(app, uid)
        let agent = try #require(row.agent)
        let account: [RowAction] = [.message, .copyPhone, .copyHandle, .removeAgent]
        #expect(Array(row.actions.suffix(4)) == account)
        for action in account { app.perform(action, on: row) }
        #expect(opened == [try #require(agent.number?.sms)])
        #expect(copied == [try #require(agent.line?.number), agent.name])
        #expect(app.sheet == .confirm(.removeAgent(agent)))
        #expect(runner.runs == [["ls"]])
    }

    // Start for a stopped team; Stop for a running one, with Open in
    // Terminal only when kitchen gives it a command to attach with.
    @Test func aTeamsActionsFollowItsState() async throws {
        let app = await app(Runner())
        #expect(try row(app, "03eb48c3c0faff01").actions == [.start])
        #expect(try row(app, "8d8f4cde4edd8b7c").actions == [.stop])
        #expect(try row(app, Self.robin).actions == [.openInTerminal, .stop, .message, .copyPhone, .copyHandle, .removeAgent])
    }

    // Start resumes the team by id in the background, returning once its
    // lead starts; Stop suspends it. Each reads the teams again.
    @Test func startAndStopRunKitchenOnTheTeamsIdThenListAgain() async throws {
        let runner = Runner()
        let app = await app(runner)
        let teams = try #require(app.teams)
        await app.setRunning(teams[0], true)
        await app.setRunning(teams[1], false)
        #expect(runner.runs == [
            ["ls"],
            ["open", "--kitchen-id", "03eb48c3c0faff01", "--resume", "--detach", "--no-wait"], ["ls"],
            ["suspend", "--kitchen-id", "4e63597996af1ff7"], ["ls"],
        ])
        #expect(app.teamFailure == nil)
        #expect(app.teamsBusy.isEmpty)
    }

    @Test func aRefusedStartIsKeptToBeShown() async throws {
        let runner = Runner()
        let app = await app(runner)
        runner.refuse = .unreachable("Kitchen couldn't do that.", detail: "exit 1: ERR_KITCHEN unknown kitchen id: 03eb48c3c0faff01; kitchen ls lists them")
        await app.setRunning(try #require(app.teams?.first), true)
        #expect(app.teamFailure == TeamFailure(title: "Couldn't start zeta", error: try #require(runner.refuse)))
        #expect(runner.runs.last == ["ls"])
    }

    @Test func kitchenThatCantListShowsWhyAndTheAgentsStay() async throws {
        let runner = Runner()
        runner.listed = "ERR"
        let app = await app(runner)
        #expect(app.teams == nil)
        #expect(app.teamsError == .unreachable("Kitchen returned an unreadable response."))
        #expect(app.rows.map { $0.agent?.name } == ["scout", "willow", "Robin"])
    }

    // Open in Terminal opens a script that runs the team's attach command
    // as kitchen gave it, with the installers' folders on PATH; a team with
    // nothing to show opens nothing.
    @Test func openInTerminalRunsTheTeamsAttachCommand() async throws {
        let runner = Runner()
        let app = await app(runner)
        var opened: [URL] = []
        app.open = { opened.append($0) }
        app.perform(.openInTerminal, on: try row(app, "8d8f4cde4edd8b7c"))
        #expect(opened.isEmpty)
        app.perform(.openInTerminal, on: try row(app, Self.robin))
        let script = try #require(opened.first)
        defer { try? FileManager.default.removeItem(at: script) }
        #expect(script.pathExtension == "command")
        #expect(FileManager.default.isExecutableFile(atPath: script.path))
        let text = try String(contentsOf: script, encoding: .utf8)
        #expect(text.hasPrefix("#!/bin/sh\nrm -f \"$0\"\n"))
        #expect(text.contains("PATH='\(NSHomeDirectory())/.local/bin:"))
        #expect(text.hasSuffix("exec kitchen attach --kitchen-id='4e63597996af1ff7'\n"))
        #expect(runner.runs == [["ls"]])
    }
}
