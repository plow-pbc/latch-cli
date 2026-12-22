import Foundation

/// A team: a kitchen on this Mac, as `kitchen ls` lists it.
nonisolated struct Team: Decodable, Equatable, Identifiable {
    var id: String
    var name: String
    /// Its folder.
    var cwd: String
    /// Its supervisor is running, whether or not its lead is.
    var running: Bool
    /// The shell command that shows its lead in a terminal; nil while it's
    /// stopped or has no session to show.
    var attachCommand: String?
    /// The agent its lead speaks as, for a folder, wherever it is, with
    /// an agent's credential in its `.plow`.
    var agentUID: String? = nil
    /// Why its lead isn't known to be live though its supervisor is running.
    var problem: Problem? = nil
    var leadLive: Bool { running && problem == nil }

    private enum CodingKeys: CodingKey { case id, name, cwd, running, attachCommand }

    enum Problem: Equatable {
        /// Its supervisor is up with no lead, as when Claude Code or tmux
        /// was missing as it opened.
        case neverStarted
        case exited
        /// Kitchen couldn't say whether its lead is live.
        case unchecked(LatchError)
    }

    /// Its state in a word or two.
    var state: String {
        switch problem {
        case nil: running ? "Running" : "Stopped"
        case .neverStarted?, .exited?: "Not running"
        case .unchecked?: "Can't tell"
        }
    }

    /// The uid on the `# plow-agent-uid:` line of credential `file` (a
    /// folder's `.plow/agent.env`), which latch writes with the credential;
    /// no other line of it (its token) is kept.
    static func agentUID(in file: String) async -> String? {
        let mark = "# plow-agent-uid: "
        let line = try? await URL(filePath: file).lines.first { $0.hasPrefix(mark) }
        return line.map { String($0.dropFirst(mark.count)) }
    }
}

/// One run of a program teams need (kitchen, plow): its arguments and the
/// folder it runs in.
nonisolated struct ToolRun: Equatable, Sendable {
    var program = "kitchen"
    var arguments: [String]
    var folder: String? = nil
}

/// Everything the app asks of kitchen and plow for teams, through `run`:
/// each program's stdout, or its error as a `LatchError`.
nonisolated struct Kitchen: Sendable {
    var run: @Sendable (ToolRun) async throws -> Data
    /// Where kitchen is, for Terminal to run it by.
    var program: @Sendable () throws -> URL
    /// Where Terminal's scripts are written.
    var scripts = FileManager.default.temporaryDirectory
    /// Where the leads' credentials are kept: the app's own folder in
    /// Application Support, out of a host's workers' reach.
    var credentials = URL.applicationSupportDirectory.appending(path: "Plow/agents")
    /// What this Mac lacks for kitchen to start a team; nil when nothing.
    var missing: @Sendable () async -> Missing? = { nil }

    /// What kitchen needs to start a team's lead, when this Mac lacks it.
    enum Missing: String, Sendable {
        case tmux, claude
        /// Claude Code is there, but not signed in.
        case claudeSignIn
    }

    private struct Listed: Decodable { var kitchens: [Team] }

    private struct Status: Decodable {
        struct Agent: Decodable { var name: String; var state: String }
        var agents: [Agent]
    }

    /// `kitchen ls`: every team on this Mac, running or not, each with
    /// the agent its lead speaks as, and whether that lead is live.
    func teams() async throws -> [Team] {
        var teams = try decode(Listed.self, try await run(ToolRun(arguments: ["ls"])), program: "Kitchen").kitchens
        for i in teams.indices { teams[i].agentUID = await Team.agentUID(in: "\(teams[i].cwd)/.plow/agent.env") }
        // At once: a busy supervisor takes seconds to answer.
        try await withThrowingTaskGroup(of: (Int, Team.Problem?).self) { group in
            for (i, team) in teams.enumerated() where team.running {
                group.addTask { (i, try await problem(of: team)) }
            }
            for try await (i, problem) in group { teams[i].problem = problem }
        }
        return teams
    }

    /// What `kitchen status` says is wrong with the lead (kitchen's `sous`)
    /// of a team whose supervisor is running; nil when it's live.
    private func problem(of team: Team) async throws -> Team.Problem? {
        do {
            let status = try decode(Status.self, try await run(ToolRun(arguments: ["status", "--metadata", "--kitchen-id", team.id])), program: "Kitchen")
            guard let lead = status.agents.first(where: { $0.name == "sous" }) else { return .neverStarted }
            return lead.state == "exited" ? .exited : nil
        } catch let error as LatchError {
            return .unchecked(error)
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

    /// For the agent just made in `folder`, its credential in the folder's
    /// `.plow`: plow writes the folder's settings and plugin, as `plow setup`
    /// does, so the lead speaks as the agent and its first session gets what
    /// was said to it since. With `check`, for before an agent is made, plow
    /// writes nothing, and fails only if missing or too old.
    func prepare(_ folder: String, check: Bool = false) async throws {
        _ = try await run(ToolRun(program: "plow", arguments: ["install", "claude", "--files-only", "--new-agent-folder", folder]
                                    + (check ? ["--check"] : [])))
    }

    /// Where installers put programs, then `environment`'s PATH (a
    /// LaunchServices launch has a minimal one).
    private static func path(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        let home = NSHomeDirectory()
        return ["\(home)/.local/bin", "\(home)/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin",
                environment["PATH"] ?? ""].joined(separator: ":")
    }

    /// The program (kitchen, plow, tmux, claude) found first on `path`.
    private static func locate(_ program: String, path: String = path()) throws -> URL {
        guard let found = path.split(separator: ":").map({ URL(filePath: String($0)).appending(path: program) })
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

    /// The program `locate` finds, run in `environment`.
    static let live = Kitchen(run: { run in
        let program = try locate(run.program)
        do {
            return try await LatchProcess(executable: program, arguments: run.arguments, environment: environment(ProcessInfo.processInfo.environment),
                                          directory: run.folder.map { URL(filePath: $0) }).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's and plow's errors are a line of text on stderr, which
            // the process gives as the detail; the notice's title says what failed.
            throw LatchError.unreachable("", detail: detail)
        }
    }, program: { try locate("kitchen") }, missing: { await missing(path: path()) })

    /// As kitchen checks before it starts a lead: tmux and claude on `path`,
    /// and `claude auth status` saying it's signed in, within 30 seconds.
    static func missing(path: String) async -> Missing? {
        guard (try? locate("tmux", path: path)) != nil else { return .tmux }
        guard let claude = try? locate("claude", path: path) else { return .claude }
        struct Status: Decodable { var loggedIn: Bool }
        let said = try? await withThrowingTaskGroup(of: Data?.self) { group in
            group.addTask {
                try await LatchProcess(executable: claude, arguments: ["auth", "status"],
                                       environment: environment(ProcessInfo.processInfo.environment)).output()
            }
            group.addTask { try await Task.sleep(for: .seconds(30)); return nil }
            defer { group.cancelAll() }
            return try await group.next() ?? nil
        }
        return said.flatMap { try? JSONDecoder().decode(Status.self, from: $0) }?.loggedIn == true ? nil : .claudeSignIn
    }

    /// A script Terminal runs on opening it: `kitchen attach` for the team,
    /// by the kitchen `program` finds, since Terminal's PATH may not have it.
    /// It removes itself once started.
    func terminalScript(team: String) throws -> URL {
        try script(named: team, "exec \(Self.quote(try program().path)) attach --kitchen-id=\(Self.quote(team))")
    }

    /// A script Terminal runs to give this Mac only what a team lacks, on
    /// the PATH kitchen is given: tmux from Homebrew (or where to get
    /// Homebrew), Claude Code from its installer, downloaded whole before
    /// it runs, then its sign-in.
    func setupScript() throws -> URL {
        try script(named: "plow-team-setup", """
            export PATH=\(Self.quote(Self.path()))
            if ! command -v tmux >/dev/null; then
              if ! command -v brew >/dev/null; then
                echo "Teams need tmux, which Homebrew installs. Install Homebrew from https://brew.sh, then press Set Up in Plow again."
                exit 1
              fi
              brew install tmux || exit
            fi
            if ! command -v claude >/dev/null; then
              # Run only once all of it has arrived.
              dir=$(mktemp -d) || exit
              trap 'rm -rf "$dir"' EXIT
              curl -fsSL --proto '=https' --proto-redir '=https' https://claude.ai/install.sh -o "$dir/install.sh" || exit
              bash "$dir/install.sh" || exit
            fi
            claude auth status >/dev/null 2>&1 || claude auth login || exit
            echo "Done. Switch back to Plow."
            """)
    }

    private static func quote(_ value: String) -> String { "'" + value.replacingOccurrences(of: "'", with: #"'\''"#) + "'" }

    private func script(named name: String, _ body: String) throws -> URL {
        let file = scripts.appending(path: "\(name).command")
        try Data("#!/bin/sh\nrm -f \"$0\"\n\(body)\n".utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }
}
