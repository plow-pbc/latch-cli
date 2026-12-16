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
    /// The uid of the account's agent its lead speaks as; nil for a team
    /// with no agent, or none known. `kitchen ls` doesn't say.
    var lead: String?

    private enum CodingKeys: String, CodingKey { case id, name, cwd, running, attachCommand }
}

/// Everything the app asks of kitchen, through `run`: kitchen's arguments,
/// then its stdout, or its error as a `LatchError`.
nonisolated struct Kitchen: Sendable {
    var run: @Sendable ([String]) async throws -> Data

    private struct Listed: Decodable { var kitchens: [Team] }

    /// `kitchen ls`: every team on this Mac, running or not.
    func teams() async throws -> [Team] {
        let data = try await run(["ls"])
        do {
            return try LatchJSON.decoder.decode(Listed.self, from: data).kitchens
        } catch {
            throw LatchError.unreachable("Kitchen returned an unreadable response.")
        }
    }

    /// Starts a stopped team in the background, back with its saved
    /// conversations and queued work; it returns once the lead starts, not
    /// once it's ready, so Claude's first-run screens wait for an attach.
    func start(_ team: Team) async throws {
        _ = try await run(["open", "--kitchen-id", team.id, "--detach", "--no-wait", "--resume"])
    }

    /// Stops a team, keeping its conversations and queued work for `start`.
    func stop(_ team: Team) async throws {
        _ = try await run(["suspend", "--kitchen-id", team.id])
    }

    /// The folders installers put programs in, ahead of the app's own PATH
    /// (a LaunchServices launch has a minimal one): kitchen, and the tmux
    /// and claude it runs.
    static func installed(home: String) -> [String] {
        ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin"]
    }

    /// The kitchen found in those folders, then the app's PATH, run with
    /// that PATH and without what would make it act for another kitchen or
    /// agent: argv only, never a shell.
    static let live = Kitchen { arguments in
        let inherited = ProcessInfo.processInfo.environment
        let dirs = installed(home: NSHomeDirectory())
        let path = (dirs + (inherited["PATH"] ?? "").split(separator: ":").map(String.init).filter { !$0.isEmpty && !dirs.contains($0) })
            .joined(separator: ":")
        let found = path.split(separator: ":").map { URL(filePath: String($0)).appending(path: "kitchen") }
            .first { FileManager.default.isExecutableFile(atPath: $0.path) }
        guard let kitchen = found else {
            throw LatchError.unreachable("Kitchen, which runs teams, isn't installed on this Mac.", detail: "Looked in \(path)")
        }
        let dropped = ["KITCHEN_INSTANCE", "LATCH_STATE_DIR", "PLOW_AGENT_TOKEN", "PLOW_TOKEN_FILE", "PLOW_API_BASE", "PLOW_API_URL"]
        var environment = inherited.filter { !dropped.contains($0.key) }
        environment["PATH"] = path
        do {
            return try await LatchProcess(executable: kitchen, arguments: arguments, environment: environment).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's errors are a line of text on stderr, which the
            // process gives as the detail.
            throw LatchError.unreachable("Kitchen couldn't do that.", detail: detail)
        }
    }

    /// A script Terminal runs on opening it: `command` (a team's attach
    /// command), with the installers' folders on PATH; it removes itself
    /// once started.
    static func terminalScript(_ command: String, team: String, in folder: URL = FileManager.default.temporaryDirectory) throws -> URL {
        let path = installed(home: NSHomeDirectory()).joined(separator: ":")
        let script = """
            #!/bin/sh
            rm -f "$0"
            unset KITCHEN_INSTANCE
            PATH='\(path)':"$PATH"
            export PATH
            exec \(command)

            """
        let file = folder.appending(path: "\(team).command")
        try Data(script.utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }
}
