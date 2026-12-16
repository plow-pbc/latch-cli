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

/// One run of a program teams need (kitchen, plow): its arguments, the
/// folder it runs in, and what it adds to the app's environment.
nonisolated struct ToolRun: Equatable, Sendable {
    var program = "kitchen"
    var arguments: [String]
    var folder: String? = nil
    var environment: [String: String] = [:]
}

/// Everything the app asks of kitchen and plow for teams, through `run`:
/// each program's stdout, or its error as a `LatchError`.
nonisolated struct Kitchen: Sendable {
    var run: @Sendable (ToolRun) async throws -> Data

    private struct Listed: Decodable { var kitchens: [Team] }

    /// `kitchen ls`: every team on this Mac, running or not.
    func teams() async throws -> [Team] {
        let data = try await run(ToolRun(arguments: ["ls"]))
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
        _ = try await run(ToolRun(arguments: ["open", "--kitchen-id", team.id, "--resume", "--detach", "--no-wait"]))
    }

    /// Stops a team, keeping its conversations and queued work for `start`.
    func stop(_ team: Team) async throws {
        _ = try await run(ToolRun(arguments: ["suspend", "--kitchen-id", team.id]))
    }

    /// Makes a team in `folder` and starts it in the background.
    func open(_ folder: String) async throws {
        _ = try await run(ToolRun(arguments: ["open", "--detach", "--no-wait"], folder: folder))
    }

    /// Stops a team and deletes its teammates, tickets and notes; its folder
    /// and wiki stay.
    func close(_ team: Team) async throws {
        _ = try await run(ToolRun(arguments: ["close", "--kitchen-id", team.id]))
    }

    private struct Plugin: Decodable { var pluginDir: String }

    /// Writes plow's Claude Code plugin into `folder`'s `.plow`, the agent's
    /// own PLOW_HOME, and returns the plugin's folder.
    func writePlugin(in folder: String) async throws -> String {
        let data = try await run(ToolRun(program: "plow", arguments: ["install", "claude", "--files-only"],
                                         environment: ["PLOW_HOME": "\(folder)/.plow"]))
        do {
            return try LatchJSON.decoder.decode(Plugin.self, from: data).pluginDir
        } catch {
            throw LatchError.unreachable("plow returned an unreadable response.")
        }
    }

    /// The folder's `.kitchen.json`, as `plow setup` writes it: the lead
    /// gets plow's plugin and the agent's PLOW_HOME, so it speaks as the
    /// agent; teammates get plow turned off and a PLOW_HOME with no
    /// credential. What the file already holds is kept, under these.
    static func writeSettings(in folder: String, plugin: String) throws {
        func pinned(_ home: String) -> [String: Any] {
            ["PLOW_HOME": home, "PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "", "PLOW_API_BASE": "", "PLOW_API_URL": ""]
        }
        let home = "\(folder)/.plow", cooks = "\(folder)/.plow/cooks"
        var cooksEnv = pinned(cooks)
        cooksEnv["LATCH_STATE_DIR"] = "\(cooks)/latch"
        let ours: [String: Any] = [
            "sous": ["claude": ["pluginDirs": [plugin], "settings": ["env": pinned(home), "tui": "default"]]],
            "cooks": ["claude": ["settings": ["enabledPlugins": ["plow@plow": false], "deniedMcpServers": [["serverName": "plow"]],
                                              "env": cooksEnv]]],
        ]
        let file = URL(filePath: folder).appending(path: ".kitchen.json")
        var kept: [String: Any] = [:]
        if let data = try? Data(contentsOf: file) {
            guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw LatchError.unreachable("\(file.path) isn't JSON. Fix or move it, then try again.")
            }
            kept = object
        }
        try JSONSerialization.data(withJSONObject: merged(kept, ours), options: [.prettyPrinted, .sortedKeys]).write(to: file, options: .atomic)
    }

    /// `ours` laid over `kept`, object by object; a list gains what it lacks.
    private static func merged(_ kept: Any?, _ ours: Any) -> Any {
        switch (kept, ours) {
        case let (kept as [String: Any], ours as [String: Any]):
            kept.merging(ours) { old, new in merged(old, new) }
        case let (kept as [Any], ours as [Any]):
            kept + ours.filter { new in !kept.contains { ($0 as AnyObject).isEqual(new) } }
        default: ours
        }
    }

    /// The programs found where installers put them, then on the app's PATH
    /// (a LaunchServices launch has a minimal one), run with that PATH and
    /// without what would make kitchen act for another kitchen.
    static let live = Kitchen { run in
        var environment = ProcessInfo.processInfo.environment
        environment["KITCHEN_INSTANCE"] = nil
        let home = NSHomeDirectory()
        let path = ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin", environment["PATH"] ?? ""]
            .joined(separator: ":")
        environment["PATH"] = path
        environment.merge(run.environment) { _, given in given }
        let name = run.program.capitalized
        guard let program = path.split(separator: ":").map({ URL(filePath: String($0)).appending(path: run.program) })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("\(name), which runs teams, isn't installed on this Mac.")
        }
        do {
            return try await LatchProcess(executable: program, arguments: run.arguments, environment: environment,
                                          directory: run.folder.map { URL(filePath: $0) }).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's errors are a line of text on stderr, which the
            // process gives as the detail.
            throw LatchError.unreachable("\(name) couldn't do that.", detail: detail)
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
