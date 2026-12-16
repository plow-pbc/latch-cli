import Foundation

/// A team: a kitchen on this Mac, as `kitchen ls` lists it.
nonisolated struct Team: Decodable, Equatable, Identifiable {
    var id: String
    var name: String
    /// Its folder.
    var cwd: String
    var running: Bool
    /// The shell command that shows its lead in a terminal; nil while it's
    /// stopped or has no session to show.
    var attachCommand: String?
    /// The agent its lead speaks as, for a folder, wherever it is, with
    /// an agent's credential in its `.plow`.
    var agentUID: String? = nil

    /// The uid on the `# plow-agent-uid:` line of the folder's
    /// `.plow/agent.env`, which latch writes with the credential; no other
    /// line of it (its token) is kept.
    static func agentUID(in folder: String) async -> String? {
        let mark = "# plow-agent-uid: "
        let lines = URL(filePath: folder).appending(path: ".plow/agent.env").lines
        let line = try? await lines.first { $0.hasPrefix(mark) }
        return line.map { String($0.dropFirst(mark.count)) }
    }
}

/// Everything the app asks of kitchen, through `run`: kitchen's arguments,
/// then its stdout, or its error as a `LatchError`.
nonisolated struct Kitchen: Sendable {
    var run: @Sendable ([String]) async throws -> Data
    /// Where kitchen is, for Terminal to run it by.
    var program: @Sendable () throws -> URL
    /// Where Terminal's scripts are written.
    var scripts = FileManager.default.temporaryDirectory

    private struct Listed: Decodable { var kitchens: [Team] }

    /// `kitchen ls`: every team on this Mac, running or not, each with
    /// the agent its lead speaks as.
    func teams() async throws -> [Team] {
        var teams = try decode(Listed.self, try await run(["ls"]), program: "Kitchen").kitchens
        for i in teams.indices { teams[i].agentUID = await Team.agentUID(in: teams[i].cwd) }
        return teams
    }

    /// Starts a stopped team in the background, back with its saved
    /// conversations and queued work; it returns once the lead starts, not
    /// once it's ready, so a question Claude asks waits for Open in Terminal.
    func start(_ team: Team) async throws {
        _ = try await run(["open", "--kitchen-id", team.id, "--resume", "--detach", "--no-wait"])
    }

    /// Stops a team, keeping its conversations and queued work for `start`.
    func stop(_ team: Team) async throws {
        _ = try await run(["suspend", "--kitchen-id", team.id])
    }

    /// Where installers put programs, then `environment`'s PATH (a
    /// LaunchServices launch has a minimal one).
    private static func path(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        let home = NSHomeDirectory()
        return ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin",
                environment["PATH"] ?? ""].joined(separator: ":")
    }

    /// The kitchen found first on `path`.
    private static func locate() throws -> URL {
        guard let kitchen = path().split(separator: ":").map({ URL(filePath: String($0)).appending(path: "kitchen") })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("Plow couldn't find Kitchen on this Mac.")
        }
        return kitchen
    }

    /// The app's environment for kitchen: `path`, and none of the Plow
    /// credentials, latch state folder or kitchen it may have been started
    /// inside, as `plow setup` runs it.
    static func environment(_ inherited: [String: String]) -> [String: String] {
        var environment = inherited.filter { key, _ in
            !["PLOW_AGENT_TOKEN", "PLOW_TOKEN_FILE", "PLOW_API_BASE", "PLOW_API_URL", "PLOW_HOME", "LATCH_STATE_DIR", "KITCHEN_INSTANCE"].contains(key)
        }
        environment["PATH"] = path(inherited)
        return environment
    }

    /// The kitchen `locate` finds, run in `environment`.
    static let live = Kitchen(run: { arguments in
        let kitchen = try locate()
        do {
            return try await LatchProcess(executable: kitchen, arguments: arguments,
                                          environment: environment(ProcessInfo.processInfo.environment)).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's errors are a line of text on stderr, which the
            // process gives as the detail; the notice's title says what failed.
            throw LatchError.unreachable("", detail: detail)
        }
    }, program: locate)

    /// A script Terminal runs on opening it: `command`, a team's attach
    /// command, with its bare `kitchen` as `program`, since Terminal's
    /// PATH may not have it. It removes itself once started.
    func terminalScript(_ command: String, team: String) throws -> URL {
        let file = scripts.appending(path: "\(team).command")
        let quoted = "'" + (try program()).path.replacingOccurrences(of: "'", with: #"'\''"#) + "'"
        let line = command.hasPrefix("kitchen ") ? quoted + command.dropFirst("kitchen".count) : command
        try Data("#!/bin/sh\nrm -f \"$0\"\nexec \(line)\n".utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }
}
