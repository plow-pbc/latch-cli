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
    /// once it's ready, so a question Claude asks waits for Open in Terminal.
    func start(_ team: Team) async throws {
        _ = try await run(["open", "--kitchen-id", team.id, "--resume", "--detach", "--no-wait"])
    }

    /// Stops a team, keeping its conversations and queued work for `start`.
    func stop(_ team: Team) async throws {
        _ = try await run(["suspend", "--kitchen-id", team.id])
    }

    /// The kitchen found where installers put programs, then on the app's
    /// PATH (a LaunchServices launch has a minimal one), run with that PATH
    /// and without what would make it act for another kitchen.
    static let live = Kitchen { arguments in
        var environment = ProcessInfo.processInfo.environment
        environment["KITCHEN_INSTANCE"] = nil
        let home = NSHomeDirectory()
        let path = ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin", environment["PATH"] ?? ""]
            .joined(separator: ":")
        environment["PATH"] = path
        guard let kitchen = path.split(separator: ":").map({ URL(filePath: String($0)).appending(path: "kitchen") })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("Kitchen, which runs teams, isn't installed on this Mac.")
        }
        do {
            return try await LatchProcess(executable: kitchen, arguments: arguments, environment: environment).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's errors are a line of text on stderr, which the
            // process gives as the detail.
            throw LatchError.unreachable("Kitchen couldn't do that.", detail: detail)
        }
    }

    /// A script Terminal runs on opening it: `command`, a team's attach
    /// command. It removes itself once started.
    static func terminalScript(_ command: String, team: String) throws -> URL {
        let file = FileManager.default.temporaryDirectory.appending(path: "\(team).command")
        try Data("#!/bin/sh\nrm -f \"$0\"\nexec \(command)\n".utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }
}
