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
    /// Its lead, while its supervisor is running.
    var lead: Lead = .ready
    var leadLive: Bool { running && [.ready, .starting, .waiting].contains(lead) }

    private enum CodingKeys: CodingKey { case id, name, cwd, running, attachCommand }

    enum Lead: Equatable {
        case ready, starting
        /// Not ready 30 seconds into its start: Claude is likely asking something.
        case waiting
        /// Its supervisor is up with no lead, as when Claude Code or tmux
        /// was missing as it opened.
        case neverStarted
        case exited
        /// Kitchen couldn't say whether its lead is live.
        case unchecked(LatchError)
    }

    /// Its state in a few words.
    var state: String {
        guard running else { return "Stopped" }
        return switch lead {
        case .ready: "Running"
        case .starting: "Starting…"
        case .waiting: "Waiting for you"
        case .neverStarted, .exited, .unchecked: "Not running"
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

/// One run of a program teams need (kitchen, plow).
nonisolated struct ToolRun: Equatable, Sendable {
    var program = "kitchen"
    var arguments: [String]
}

/// Everything the app asks of kitchen and plow for teams, through `run`:
/// each program's stdout, or its error as a `LatchError`.
nonisolated struct Kitchen: Sendable {
    var run: @Sendable (ToolRun) async throws -> Data
    /// Where kitchen or plow is, for Terminal to run the one the app does.
    var program: @Sendable (String) throws -> URL
    /// The app's own latch and state folder, for setup to use the app's login.
    var latch: (program: URL, state: URL)
    /// The app's, which Terminal's scripts look for programs and settings in.
    var environment = Kitchen.environment(ProcessInfo.processInfo.environment)
    /// Where Terminal's scripts are written.
    var scripts = FileManager.default.temporaryDirectory
    /// Where the leads' credentials are kept, by `plow setup` too: the app's
    /// own folder in Application Support, out of a host's workers' reach.
    var credentials = URL.applicationSupportDirectory.appending(path: "Plow/agents")
    /// What this Mac lacks for kitchen to start a team; nil when nothing.
    var missing: @Sendable () async throws -> Missing? = { nil }

    /// What kitchen needs to start a team's lead, when this Mac lacks it.
    enum Missing: String, Decodable {
        /// kitchen, plow or tmux.
        case tools
        case claude
        /// Claude Code isn't signed in: New Team does that, or a team's start.
        case claudeSignIn = "claude_sign_in"
    }

    private struct Listed: Decodable { var kitchens: [Team] }

    private struct Status: Decodable {
        struct Agent: Decodable { var name: String; var state: String }
        var agents: [Agent]
    }

    /// What `close` did; an older kitchen doesn't say whether it deleted the team.
    private struct Closed: Decodable { var deleted: Bool?; var warnings: [String]? }

    /// `kitchen ls`: every team on this Mac, running or not, each with
    /// the agent its lead speaks as, and whether that lead is live.
    func teams() async throws -> [Team] {
        var teams = try decode(Listed.self, try await run(ToolRun(arguments: ["ls"])), program: "Kitchen").kitchens
        for i in teams.indices { teams[i].agentUID = await Team.agentUID(in: "\(teams[i].cwd)/.plow/agent.env") }
        // At once: a busy supervisor takes seconds to answer.
        try await withThrowingTaskGroup(of: (Int, Team.Lead).self) { group in
            for (i, team) in teams.enumerated() where team.running {
                group.addTask { (i, try await lead(of: team)) }
            }
            for try await (i, lead) in group { teams[i].lead = lead }
        }
        return teams
    }

    /// What `kitchen status` says of the lead (kitchen's `sous`) of a team
    /// whose supervisor is running.
    func lead(of team: Team) async throws -> Team.Lead {
        do {
            let status = try decode(Status.self, try await run(ToolRun(arguments: ["status", "--metadata", "--kitchen-id", team.id])), program: "Kitchen")
            guard let lead = status.agents.first(where: { $0.name == "sous" }) else { return .neverStarted }
            return switch lead.state {
            case "exited": .exited
            case "starting": .starting
            // Of a lead, kitchen says this only once its start is 30 seconds
            // old, counted afresh each time it starts.
            case "blocked": .waiting
            default: .ready
            }
        } catch let error as LatchError {
            return .unchecked(error)
        }
    }

    /// Starts a stopped team in the background, back with its saved
    /// conversations and queued work; it returns once the lead starts, not
    /// once it's ready, so a question Claude asks waits for Open in Terminal.
    /// plow's refusal of its latch folders stops that; an older plow, or one gone since `missing` looked, doesn't.
    func start(_ team: Team) async throws {
        do { _ = try await run(ToolRun(program: "plow", arguments: ["check-latch", "--team", team.cwd])) } catch let error as LatchError {
            if error.code == "failed" { throw error }
        }
        _ = try await run(ToolRun(arguments: ["open", "--kitchen-id", team.id, "--resume", "--detach", "--no-wait"]))
    }

    /// Stops a team, keeping its conversations and queued work for `start`.
    func stop(_ team: Team) async throws {
        _ = try await run(ToolRun(arguments: ["suspend", "--kitchen-id", team.id]))
    }

    /// Stops a team and deletes its teammates, tickets and notes; its folder
    /// and wiki stay. Kitchen keeps a team whose agents take over 3 seconds to
    /// exit, and still succeeds, so that is tried again.
    func close(_ team: Team) async throws {
        var warnings: [String]?
        for attempt in 0..<3 {
            if attempt > 0 { try await Task.sleep(for: .seconds(1)) }
            let reply = try await run(ToolRun(arguments: ["close", "--kitchen-id", team.id]))
            let said = try? LatchJSON.decoder.decode(Closed.self, from: reply)
            guard said?.deleted == false else { return }
            warnings = said?.warnings
        }
        throw LatchError.unreachable("", detail: warnings?.joined(separator: "\n"))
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

    /// Where installers put programs, as a PATH.
    private static let installed = ["\(NSHomeDirectory())/.local/bin", "\(NSHomeDirectory())/.pixi/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        .joined(separator: ":")

    /// `installed`, then `environment`'s PATH (a LaunchServices launch has a
    /// minimal one), less what depends on the folder it's read in.
    private static func path(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> String {
        ([installed] + (environment["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin").split(separator: ":").filter { $0.hasPrefix("/") }.map(String.init)).joined(separator: ":")
    }

    /// The program (kitchen, plow) found first on `path`.
    private static func locate(_ program: String) throws -> URL {
        guard let found = path().split(separator: ":").map({ URL(filePath: String($0)).appending(path: program) })
            .first(where: { FileManager.default.isExecutableFile(atPath: $0.path) }) else {
            throw LatchError.unreachable("Teams aren't set up on this Mac.")
        }
        return found
    }

    /// The Plow credentials, latch and kitchen a program may be started inside.
    private static let session = ["PLOW_AGENT_TOKEN", "PLOW_TOKEN_FILE", "PLOW_API_BASE", "PLOW_API_URL", "PLOW_HOME", "LATCH_STATE_DIR", "KITCHEN_INSTANCE"] + LiveLatchClient.targets

    /// The app's environment for kitchen and plow: `path`, and none of
    /// `session`, as `plow setup` runs them.
    static func environment(_ inherited: [String: String]) -> [String: String] {
        var environment = inherited.filter { !session.contains($0.key) }
        environment["PATH"] = path(inherited)
        return environment
    }

    /// The program `locate` finds, run in `environment`.
    static func live(latch: (program: URL, state: URL)) -> Kitchen { Kitchen(run: { run in
        let program = try locate(run.program)
        do {
            return try await LatchProcess(executable: program, arguments: run.arguments, environment: environment(ProcessInfo.processInfo.environment)).output()
        } catch let LatchError.unreachable(_, detail) {
            // kitchen's and plow's errors are a line of text on stderr, which
            // the process gives as the detail; the notice's title says what failed.
            throw LatchError.unreachable("", detail: detail)
        }
    }, program: { try locate($0) }, latch: latch) }

    /// `kitchen attach` for the team's lead, for a terminal in the app. Unnamed,
    /// it would show whichever agent was shown last, a cook too.
    func attach(_ team: Team) throws -> TerminalCommand {
        TerminalCommand(program: try program("kitchen"), arguments: ["attach", "sous", "--kitchen-id=\(team.id)"], environment: environment)
    }

    /// Claude's own sign-in, for a terminal in the app.
    func claudeSignIn() throws -> TerminalCommand {
        TerminalCommand(program: try program("claude"), arguments: ["auth", "login"], environment: environment)
    }

    /// A script for Terminal: `kitchen attach` for the team, with `signingIn`
    /// after Claude's own sign-in, then what `start` does, plow's check of the
    /// folder included: it may have changed during the sign-in.
    func terminalScript(_ team: Team, signingIn: Bool = false) throws -> URL {
        let kitchen = Self.quote(try program("kitchen").path), id = "--kitchen-id=\(Self.quote(team.id))", attach = "exec \(kitchen) attach sous \(id)"
        // With no plow, the shell's `:`, which passes any folder.
        let plow = (try? program("plow")).map { Self.quote($0.path) } ?? ":"
        return try script(!signingIn ? attach : """
        claude auth login || exit
        said=$(\(plow) check-latch --team \(Self.quote(team.cwd)) 2>&1 >/dev/null)
        [ $? = 1 ] && [ "$said" ] && { printf '%s' "$said" | /usr/bin/plutil -extract error.message raw - || printf '%s\\n' "$said"; exit 1; } >&2
        \(kitchen) open \(id) --resume --detach --no-wait >/dev/null && \(attach)
        """)
    }

    /// A script for the app's terminal: `plow setup` for a new team in `folder`, named
    /// after it, its lead on the line with uid `line`, or on none.
    func setupScript(folder: String, line: String?) throws -> URL {
        // Joined by `=`, as a name can start with a dash.
        let line = line.map { "--line=\(Self.quote($0))" } ?? "--no-line"
        return try script("""
        PATH=\(Self.quote(latch.program.deletingLastPathComponent().path)):"$PATH"
        exec \(Self.quote(try program("plow").path)) setup --folder=\(Self.quote(folder)) --name=\(Self.quote((folder as NSString).lastPathComponent)) \(line) --latch-state-dir=\(Self.quote(latch.state.path)) --credentials-dir=\(Self.quote(credentials.path)) --yes --tools-as-is
        """)
    }

    /// `body` as a script for Terminal that finds the app's programs, logins and
    /// teams, whatever a shell profile sets. Started, it removes only itself.
    private func script(_ body: String) throws -> URL {
        let shared = ["HOME", "CLAUDE_CONFIG_DIR", "KITCHEN_HOME", "KITCHEN_RUNTIME_DIR"]
        let given = (shared + ["PATH"]).compactMap { name in environment[name].map { "\(name)=\(Self.quote($0))" } }.joined(separator: " ")
        let file = scripts.appending(path: "plow-\(UUID().uuidString).command")
        try Data("#!/bin/sh\nunset \((Self.session + shared).joined(separator: " "))\nexport \(given)\nrm -f \"$0\"\n\(body)\n".utf8).write(to: file, options: .atomic)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
        return file
    }

    private static func quote(_ value: String) -> String { "'" + value.replacingOccurrences(of: "'", with: #"'\''"#) + "'" }
}
