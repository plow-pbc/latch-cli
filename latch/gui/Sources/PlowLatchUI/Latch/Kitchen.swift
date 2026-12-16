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
    /// The agent its lead speaks as, when `plow setup` made its folder.
    var agentUID: String? = nil

    /// The uid on the `# plow-agent-uid:` line of the folder's
    /// `.plow/agent.env`, which `plow setup` writes; no other line of it
    /// (its token) is kept.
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

    private struct Listed: Decodable { var kitchens: [Team] }

    /// `kitchen ls`: every team on this Mac, running or not, each with
    /// the agent its lead speaks as.
    func teams() async throws -> [Team] {
        let data = try await run(["ls"])
        var teams: [Team]
        do {
            teams = try LatchJSON.decoder.decode(Listed.self, from: data).kitchens
        } catch {
            throw LatchError.unreachable("Kitchen returned an unreadable response.")
        }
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

    /// Where installers put programs, then the app's PATH (a LaunchServices
    /// launch has a minimal one).
    private static var path: String {
        let home = NSHomeDirectory()
        return ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin",
                ProcessInfo.processInfo.environment["PATH"] ?? ""].joined(separator: ":")
    }

    /// The kitchen found first on `path`.
    private static func locate() throws -> URL {
        guard let kitchen = path.split(separator: ":").map({ URL(filePath: String($0)).appending(path: "kitchen") })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("Kitchen, which runs teams, isn't installed on this Mac.")
        }
        return kitchen
    }

    /// The kitchen `locate` finds, run with `path` and without what would
    /// make it act for another kitchen.
    static let live = Kitchen(run: { arguments in
        let kitchen = try locate()
        var environment = ProcessInfo.processInfo.environment
        environment["KITCHEN_INSTANCE"] = nil
        environment["PATH"] = path
        do {
            return try await LatchProcess(executable: kitchen, arguments: arguments, environment: environment).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's errors are a line of text on stderr, which the
            // process gives as the detail.
            throw LatchError.unreachable("Kitchen couldn't do that.", detail: detail)
        }
    }, program: locate)

    /// A script Terminal runs on opening it: `command`, a team's attach
    /// command, with its bare `kitchen` as `program`, since Terminal's
    /// PATH may not have it. It removes itself once started.
    static func terminalScript(_ command: String, program: URL, team: String) throws -> URL {
        let file = FileManager.default.temporaryDirectory.appending(path: "\(team).command")
        let quoted = "'" + program.path.replacingOccurrences(of: "'", with: #"'\''"#) + "'"
        let line = command.hasPrefix("kitchen ") ? quoted + command.dropFirst("kitchen".count) : command
        try Data("#!/bin/sh\nrm -f \"$0\"\nexec \(line)\n".utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }
}
