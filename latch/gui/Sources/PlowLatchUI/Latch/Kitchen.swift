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
    /// Where kitchen is, for Terminal to run it by.
    var program: @Sendable () throws -> URL
    /// Where Terminal's scripts are written.
    var scripts = FileManager.default.temporaryDirectory

    private struct Listed: Decodable { var kitchens: [Team] }

    /// `kitchen ls`: every team on this Mac, running or not, each with
    /// the agent its lead speaks as.
    func teams() async throws -> [Team] {
        var teams = try decode(Listed.self, try await run(ToolRun(arguments: ["ls"])), program: "Kitchen").kitchens
        for i in teams.indices { teams[i].agentUID = await Team.agentUID(in: teams[i].cwd) }
        return teams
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
    /// own PLOW_HOME, and returns the plugin's folder. The agent, just made
    /// there, gets in its first session what was said to it since.
    func writePlugin(in folder: String) async throws -> String {
        try decode(Plugin.self, try await run(pluginRun(in: folder)), program: "plow").pluginDir
    }

    /// Fails as `writePlugin` would for a plow missing or too old to take
    /// its arguments, writing nothing: for before an agent is made.
    func checkPlugin(in folder: String) async throws { _ = try await run(pluginRun(in: folder, ["--help"])) }

    private func pluginRun(in folder: String, _ more: [String] = []) -> ToolRun {
        ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", folder] + more,
                environment: ["PLOW_HOME": "\(folder)/.plow"])
    }

    /// The folder's `.kitchen.json`, as `plow setup` writes it: the lead
    /// gets plow's plugin and the agent's PLOW_HOME, so it speaks as the
    /// agent; teammates get plow turned off and a PLOW_HOME with no
    /// credential. What the file held (`settings(in:)`) is kept, under these;
    /// the lead's renderer is `default` unless the file chose one.
    static func writeSettings(in folder: String, plugin: String, over kept: [String: Any]) throws {
        func pinned(_ home: String) -> [String: Any] {
            ["PLOW_HOME": home, "PLOW_AGENT_TOKEN": "", "PLOW_TOKEN_FILE": "", "PLOW_API_BASE": "", "PLOW_API_URL": ""]
        }
        let home = "\(folder)/.plow", cooks = "\(folder)/.plow/cooks"
        var cooksEnv = pinned(cooks)
        cooksEnv["LATCH_STATE_DIR"] = "\(cooks)/latch"
        let ours: [String: Any] = [
            "sous": ["claude": ["pluginDirs": [plugin], "settings": ["env": pinned(home)]]],
            "cooks": ["claude": ["settings": ["enabledPlugins": ["plow@plow": false], "deniedMcpServers": [["serverName": "plow"]],
                                              "env": cooksEnv]]],
        ]
        let file = URL(filePath: folder).appending(path: ".kitchen.json")
        try JSONSerialization.data(withJSONObject: merged(merged(["sous": ["claude": ["settings": ["tui": "default"]]]], kept), ours), options: [.prettyPrinted, .sortedKeys]).write(to: file, options: .atomic)
    }

    /// The folder's `.kitchen.json`, or nothing if it has none; one that
    /// can't be read, isn't a JSON object or is a link is an error.
    static func settings(in folder: String) throws -> [String: Any] {
        let file = URL(filePath: folder).appending(path: ".kitchen.json")
        let unreadable = LatchError.unreachable("\(file.path) can't be read as settings. Fix or move it, then try again.")
        let data: Data
        do { data = try Data(contentsOf: file) } catch CocoaError.fileReadNoSuchFile { return [:] } catch { throw unreadable }
        guard (try? file.resourceValues(forKeys: [.isSymbolicLinkKey]))?.isSymbolicLink != true,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw unreadable }
        return object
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

    /// Where installers put programs, then `environment`'s PATH (a
    /// LaunchServices launch has a minimal one).
    private static func path(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        let home = NSHomeDirectory()
        return ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin",
                environment["PATH"] ?? ""].joined(separator: ":")
    }

    /// The program (kitchen, plow) found first on `path`.
    private static func locate(_ program: String) throws -> URL {
        guard let found = path().split(separator: ":").map({ URL(filePath: String($0)).appending(path: program) })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("Plow couldn't find \(program == "kitchen" ? "Kitchen" : "the \(program) command") on this Mac.")
        }
        return found
    }

    /// The app's environment for kitchen and plow: `path`, and none of the
    /// Plow credentials, latch state folder or kitchen it may have been
    /// started inside, as `plow setup` runs them.
    static func environment(_ inherited: [String: String]) -> [String: String] {
        var environment = inherited.filter { key, _ in
            !["PLOW_AGENT_TOKEN", "PLOW_TOKEN_FILE", "PLOW_API_BASE", "PLOW_API_URL", "PLOW_HOME", "LATCH_STATE_DIR", "KITCHEN_INSTANCE"].contains(key)
        }
        environment["PATH"] = path(inherited)
        return environment
    }

    /// The program `locate` finds, run in `environment` with what the run adds.
    static let live = Kitchen(run: { run in
        let program = try locate(run.program)
        let environment = environment(ProcessInfo.processInfo.environment).merging(run.environment) { _, given in given }
        do {
            return try await LatchProcess(executable: program, arguments: run.arguments, environment: environment,
                                          directory: run.folder.map { URL(filePath: $0) }).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's and plow's errors are a line of text on stderr, which
            // the process gives as the detail; the notice's title says what failed.
            throw LatchError.unreachable("", detail: detail)
        }
    }, program: { try locate("kitchen") })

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
