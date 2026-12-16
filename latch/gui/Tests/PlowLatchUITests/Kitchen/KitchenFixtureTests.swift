import Foundation
import Testing
@testable import PlowLatchUI

/// Stop, then Start, through the app on a real kitchen: a kitchen checkout
/// built with its test host (`cargo build --features test-host`), whose
/// `tests/agent.py` stands in for Claude, in a throwaway KITCHEN_HOME. Built
/// only when asked for:
/// `LATCH_KITCHEN_TESTS=1 LATCH_TEST_KITCHEN_SOURCE=<kitchen checkout> swift test --filter KitchenFixtureTests`.
@MainActor
final class KitchenFixtureTests {
    let home: URL
    let runtime: URL
    let kitchen: URL
    let environment: [String: String]

    init() throws {
        let source = try #require(ProcessInfo.processInfo.environment["LATCH_TEST_KITCHEN_SOURCE"].map { URL(filePath: $0) },
                                  "set LATCH_TEST_KITCHEN_SOURCE to a kitchen checkout built with --features test-host")
        kitchen = source.appending(path: "target/debug/kitchen")
        try #require(FileManager.default.isExecutableFile(atPath: kitchen.path), "no kitchen at \(kitchen.path)")
        home = FileManager.default.temporaryDirectory.appending(path: "kitchen-fixture-\(UUID().uuidString.prefix(8))")
        // kitchen's sockets need a short folder of their own.
        runtime = URL(filePath: "/tmp/kr-\(UUID().uuidString.prefix(8))")
        try FileManager.default.createDirectory(at: home.appending(path: "team"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: runtime, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        environment = [
            "PATH": ProcessInfo.processInfo.environment["PATH"] ?? "/usr/bin:/bin",
            "HOME": home.path, "KITCHEN_HOME": home.path, "KITCHEN_RUNTIME_DIR": runtime.path,
            "KITCHEN_TEST_AGENT": source.appending(path: "tests/agent.py").path,
        ]
    }

    deinit {
        // agent.py exits once its KITCHEN_HOME is gone.
        try? FileManager.default.removeItem(at: home)
        try? FileManager.default.removeItem(at: runtime)
    }

    /// kitchen run as the app runs it.
    private var app: AppModel {
        let (kitchen, environment) = (kitchen, environment)
        return AppModel(client: FakeLatchClient(), kitchen: Kitchen { try await Kitchen.process(kitchen, $0, environment: environment) },
                        store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
    }

    /// kitchen in the team's folder, as a person would run it there.
    @discardableResult
    private func run(_ arguments: [String]) throws -> [String: Any] {
        let process = Process()
        process.executableURL = kitchen
        process.arguments = arguments
        process.environment = environment
        process.currentDirectoryURL = home.appending(path: "team")
        let out = Pipe()
        process.standardOutput = out
        try process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        try #require(process.terminationStatus == 0, "kitchen \(arguments) failed")
        return try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    /// `status --full` once `check` holds of it, within 15 seconds.
    private func status(until check: ([String: Any]) -> Bool) async throws -> [String: Any] {
        for _ in 0..<150 {
            if let status = try? run(["status", "--full"]), check(status) { return status }
            try await Task.sleep(for: .milliseconds(100))
        }
        Issue.record("kitchen never got there")
        return try run(["status", "--full"])
    }

    private func sessions(_ status: [String: Any]) -> [String: String] {
        let agents = status["agents"] as? [[String: Any]] ?? []
        return Dictionary(uniqueKeysWithValues: agents.compactMap { entry in
            (entry["agent"] as? [String: Any]).flatMap { agent in
                (agent["name"] as? String).map { ($0, agent["session"] as? String ?? "") }
            }
        })
    }

    private func ticket(_ status: [String: Any], _ id: String) -> String? {
        (status["tickets"] as? [[String: Any]])?.first { ($0["id"] as? String)?.hasPrefix(id) == true }?["status"] as? String
    }

    // A team stopped with a cook busy and a ticket queued behind it comes
    // back on Start with its conversations, and the queued ticket is done.
    @Test func stopThenStartBringsBackItsConversationsAndQueuedWork() async throws {
        try run(["open", "--detach"])
        try run(["hire", "claude"])
        _ = try await status { sessions($0).count == 2 }
        try run(["ticket", "claude", "sleep=4 busy"])
        let queued = try #require(try run(["ticket", "claude", "queued before stop"])["ticket"] as? String)
        let before = try await status { ticket($0, queued) == "queued" }

        let app = app
        await app.refreshTeams()
        let team = try #require(app.teams?.first)
        #expect(team.running)
        await app.setRunning(team, false)
        #expect(app.teams?.first?.running == false)
        await app.setRunning(try #require(app.teams?.first), true)
        #expect(app.teamFailure == nil)
        #expect(app.teams?.first?.running == true)

        let after = try await status { ticket($0, queued) == "completed" }
        #expect(sessions(after) == sessions(before))
        try run(["close"])
    }
}
