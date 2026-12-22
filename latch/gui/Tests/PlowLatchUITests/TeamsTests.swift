import Foundation
import SwiftUI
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
        /// What `status` says of a running kitchen, its lead live unless
        /// changed; these runs aren't recorded.
        var status: @Sendable () throws -> String = { #"{"agents":[{"name":"sous","state":"idle"}]}"# }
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
              {"attach_command": null, "cwd": "\#(folder.path)/Plow/agents/zeta", "id": "k1", "name": "zeta", "running": false},
              {"attach_command": null, "cwd": "\#(folder.path)/Plow/agents/scout-copy", "id": "k3", "name": "scout-copy", "running": false},
              {"attach_command": "kitchen attach --kitchen-id='k2'", "cwd": "\#(folder.path)/Plow/agents/scout", "id": "k2", "name": "kitchen-agents-agents-scout", "running": true}
            ]}
            """#
        }

        var kitchen: Kitchen {
            Kitchen(run: { run in
                if run.arguments == ["status", "--metadata", "--kitchen-id", "k2"] { return Data(try self.status().utf8) }
                self.ran.withLock { $0.append(run.arguments) }
                guard run.arguments == ["ls"] else { return Data("{}".utf8) }
                try await self.listing()
                return Data(self.listed.utf8)
            }, program: { self.program }, scripts: folder)
        }
    }

    private func app(_ kitchen: Kitchen, client: Agents = Agents()) async -> AppModel {
        let app = AppModel(client: client, kitchen: kitchen, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.agentsFolder = kitchen.scripts.appending(path: "Plow/agents").path
        await app.enter(.account(.agents))
        return app
    }

    // The team in the folder `plow setup` made for an agent is that
    // agent's row, by the uid its agent.env records, not by name; of two
    // with its uid, the lower kitchen id, the other its own row. This
    // Mac's teams come first, those with an agent leading, then cloud
    // agents, then your own that lead none here. The first row shows
    // until one is picked; a team picked stays picked in its agent's row.
    // Coming back reads the teams again.
    @Test func aTeamWhoseLeadIsAnAgentIsOneRow() async throws {
        let runner = try Runner()
        let app = await app(runner.kitchen)
        #expect(app.rows.map { $0.agent?.uid } == ["u3", nil, nil, "u2", "u1"])
        #expect(app.rows.map { $0.team?.id } == ["k2", "k3", "k1", nil, nil])
        #expect(app.rows.map(\.place) == [.thisMac, .thisMac, .thisMac, .cloud, .other])
        #expect(app.shownRow?.id == "u3")
        await app.enter(.account(.agents))
        #expect(runner.runs == [["ls"], ["ls"]])
        // Another agent's team, first once the agents are reversed.
        app.stage(teams: try #require(app.teams) + [Team(id: "k4", name: "second", cwd: "/s", running: false, agentUID: "u1")])
        app.selectedRow = "k2"
        app.stage(agents: .init(agents: try #require(app.agents).reversed()), standings: [:])
        #expect(app.shownRow?.id == "u3")
        app.selectedRow = nil
        #expect(app.shownRow?.id == "u1")
    }

    // `kitchen ls` lists every kitchen on this Mac, other tools' too: only
    // one in Plow's agents folder, or led by one of the account's agents,
    // is a team here, and no other is watched as it starts.
    @Test func anotherToolsKitchenIsNotATeam() async {
        let app = AppModel(client: Agents(), store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.agentsFolder = "/Users/me/Plow/agents"
        await app.refreshAgentList()
        let review = "20261205T015600Z-17ba"
        app.stage(teams: [
            Team(id: "k1", name: review, cwd: "/Users/me/.knightwatch/repos/acme/site/pr-6/4f1c2d/\(review)", running: true, lead: .waiting),
            Team(id: "k2", name: "gone", cwd: "/Users/me/code/gone", running: false, agentUID: "not-in-the-account"),
            Team(id: "k3", name: "beside", cwd: "/Users/me/Plow/agents-old/beside", running: false),
            Team(id: "k4", name: "research", cwd: "/Users/me/Plow/agents/research", running: false),
            Team(id: "k5", name: "site", cwd: "/Users/me/code/site", running: false, agentUID: "u1"),
            Team(id: "k6", name: "site-copy", cwd: "/Users/me/code/site-copy", running: false, agentUID: "u1"),
        ])
        #expect(app.rows.compactMap { $0.team?.id } == ["k5", "k4", "k6"])
        #expect(!app.teamsStarting)
    }

    // `kitchen ls` says running for a kitchen whose supervisor is up, though
    // its lead never started (as with Claude Code or tmux missing) or has
    // exited, or can't be checked: only a live lead shows running, and
    // Start is what's offered.
    @Test func aTeamRunsOnlyWhileItsLeadIsLive() async throws {
        let runner = try Runner()
        let missing = LatchError.unreachable("", detail: "ERR_KITCHEN tmux not found in PATH")
        let cases: [(Result<String, LatchError>, String, Team.Lead)] = [
            (.success(#"{"agents":[],"sous":null}"#), "Not running", .neverStarted),
            (.success(#"{"agents":[{"name":"ada","state":"idle"},{"name":"sous","state":"exited"}]}"#), "Not running", .exited),
            (.failure(missing), "Not running", .unchecked(missing)),
            (.success(#"{"agents":[{"name":"sous","state":"starting"}]}"#), "Starting…", .starting),
            (.success(#"{"agents":[{"name":"sous","state":"blocked"}]}"#), "Waiting for you", .waiting),
            (.success(#"{"agents":[{"name":"sous","state":"busy"}]}"#), "Running", .ready),
        ]
        for (status, state, lead) in cases {
            runner.status = { try status.get() }
            let app = await app(runner.kitchen)
            let team = try #require(app.shownRow?.team)
            #expect(team.id == "k2" && team.state == state && team.lead == lead)
            #expect(team.running && team.leadLive == (state != "Not running"))
            #expect(app.teams?.first?.state == "Stopped")
        }
    }

    // While a team starts or waits, Agent Teams reads it again by itself,
    // and stops once it's running.
    @Test func aStartIsWatchedUntilItsRunning() async throws {
        let runner = try Runner(), states = Mutex(["idle", "blocked", "starting"])
        runner.status = { #"{"agents":[{"name":"sous","state":"\#(states.withLock { $0.popLast() ?? "exited" })"}]}"# }
        let app = await app(runner.kitchen)
        #expect(app.teamsStarting)
        await app.watchStarts(every: .milliseconds(1))
        #expect(app.teams?.last?.state == "Running" && states.withLock { $0.isEmpty })
    }

    // Whatever a team's state, its agent's number is drawn whole: just as
    // it is with no team, at the width the list gives a row.
    @Test func aTeamsStateNeverCutsItsNumber() throws {
        let agent = AgentsList.Agent(uid: "u1", name: "scout", kind: "own", line: .init(number: "+16505550104"))
        let app = AppModel(client: Agents(), store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        // The row's lower half, from past its picture to the number's end.
        func number(_ team: Team?) throws -> Data {
            let row = Row(row: .account(agent, team)).environment(app).frame(width: 208)
            let image = try #require(ImageRenderer(content: row).cgImage)
            let number = try #require(image.cropping(to: CGRect(x: 40, y: image.height / 2, width: 95, height: image.height / 2)))
            return try #require(NSBitmapImageRep(cgImage: number).tiffRepresentation)
        }
        let whole = try number(nil)
        let states: [(Bool, Team.Lead)] = [(true, .ready), (false, .ready), (true, .starting), (true, .waiting), (true, .neverStarted), (true, .exited),
                                           (true, .unchecked(.unreachable("")))]
        for (running, lead) in states {
            let team = Team(id: "k1", name: "scout", cwd: "/s", running: running, lead: lead)
            #expect(try number(team) == whole, "\(team.state)")
        }
    }

    // An agent that leads a team here is named as a team; one that
    // doesn't, by who runs it.
    @Test func anAgentThatLeadsATeamIsNamedAsATeam() async throws {
        let app = await app(try Runner().kitchen)
        let kinds = app.rows.compactMap { row in row.agent?.kindName(team: row.team, kinds: nil) }
        #expect(kinds == ["Your team", "Cloud agent", "Your own agent"])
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
        #expect(!app.rows.contains { $0.team?.leadLive == true })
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
}
