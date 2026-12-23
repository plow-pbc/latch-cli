import Foundation

/// Everything the app asks of latch.
nonisolated protocol LatchClient: Sendable {
    /// The state folder every run is given.
    var stateDir: String { get }
    func localStatus() async throws -> LocalStatus
    /// `latch status --host NAME`: another host's own `status --local`.
    func hostStatus(_ host: String) async throws -> LocalStatus
    /// `latch status`: the account's hosts, from Plow.
    func accountStatus() async throws -> AccountStatus
    /// `latch login --events [--name NAME] [--replace]`: the code to text,
    /// then how it ends. Stopping the iteration cancels the login.
    func login(name: String?, replace: Bool) -> AsyncThrowingStream<LoginEvent, Error>
    /// `latch rules show`, on this Mac's host or, with `host`, another.
    func rulesShow(host: String?) async throws -> RulesShow
    /// `latch setup --status`: what's set up, read from the state folder.
    func setupStatus() async throws -> SetupStatus
    /// The same, with `--check-access`: whether Plow has Full Disk
    /// Access, which takes a moment.
    func setupStatusCheckingAccess() async throws -> SetupStatus
    /// `latch rules set --file -`: a host's device rule, the text on stdin,
    /// only if it is still at `revision` (nil: there was none); otherwise
    /// latch refuses with `stale_revision` and nothing changes. An empty
    /// text is saved too: nothing is denied, and the question is answered.
    func rulesSet(_ text: String, host: String?, revision: String?) async throws
    /// `latch rules try --draft - --message TEXT`, with a blank draft: how
    /// the gate would rule on `action` (an action as the gatekeeper is
    /// shown it) as an agent's request citing `message`. Judged here;
    /// nothing is saved or audited.
    func rulesTry(message: String, action: String) async throws -> Ruling
    /// `latch audit suggest RECORD [--host NAME]`: the checked edit of a
    /// host's rule that would rule one of its judgments the other way.
    func auditSuggest(_ record: String, host: String?) async throws -> AuditSuggest
    /// `latch agents [--host NAME]`.
    func agents(host: String?) async throws -> AgentsList
    /// `latch vault list`, on this Mac's host or, with `host`, another.
    func vaultList(host: String?) async throws -> VaultList
    /// `latch vault show ITEM`: its non-secret values.
    func vaultShow(_ item: String, host: String?) async throws -> VaultShow
    /// `latch vault add --stdin`, every value on stdin, never in argv.
    func vaultAdd(_ draft: VaultDraft, host: String?) async throws -> VaultList.Item
    /// `latch vault edit ITEM --revision R --stdin`: the title, the sites,
    /// and the values that changed (an empty one clears it), on stdin.
    func vaultEdit(_ item: String, revision: Int, _ draft: VaultDraft, host: String?) async throws -> VaultList.Item
    /// `latch vault remove ITEM --revision R`.
    func vaultRemove(_ item: String, revision: Int, host: String?) async throws
    /// `latch vault import FILE --preview [--vault ID]...`: what it holds,
    /// only those 1Password vaults' rows if any are named; nothing is saved.
    func vaultImportPreview(_ file: URL, vaults: [String], host: String?) async throws -> ImportPreview
    /// `latch vault import FILE --pick ROWS --expect TOKEN [--vault ID]...`:
    /// saves those rows of the preview, only if they still mean what it showed.
    func vaultImport(_ file: URL, picks: [Int], expect: String, vaults: [String], host: String?) async throws -> ImportResult
    /// `latch plugins enable NAME`; Google answers with its accounts.
    func enable(_ plugin: String) async throws -> GoogleEnabled?
    /// `latch plugins enable google --events [--add-account]`: each sign-in
    /// link latch gets from Plow while it waits for a new Google account,
    /// then Google on. Ends with no `enabled` only when stopped. Stopping
    /// the iteration ends the wait.
    func signInGoogle(addAccount: Bool) -> AsyncThrowingStream<GoogleSignInEvent, Error>
    /// `latch status --local --follow`: this Mac's state, again whenever it
    /// changes. Stopping the iteration ends it.
    func statusFollow() -> AsyncThrowingStream<LocalStatus, Error>
    /// `latch audit [--before ID]`: a page of a host's audit, this Mac's or,
    /// with `host`, another's.
    func audit(host: String?, before: String?) async throws -> AuditPage
    /// `latch audit --follow`: the newest `last` records (latch's page
    /// without it), then each new record; `after` picks up after that record
    /// instead, every record since. Stopping the iteration ends it.
    func auditFollow(host: String?, after: String?, last: Int?) -> AsyncThrowingStream<AuditLine, Error>
    /// `latch audit shot ID SHOT`: the PNG a browser record names, from
    /// this Mac's host or, with `host`, another's. Only its bytes come
    /// back; no copy is left on disk.
    func auditShot(_ record: String, shot: String, host: String?) async throws -> Data
    /// `latch --pretty audit judge ID`: what the gatekeeper sent Plow for
    /// one call and what it answered, as indented JSON, credential-looking
    /// values hidden, from this Mac's host or, with `host`, another's.
    func auditJudge(_ id: String, host: String?) async throws -> String
    /// A setup step, as `setup --status` gives its words after `latch`.
    func perform(_ args: [String]) async throws
    /// `latch stop`: stops the host on this state folder.
    func stop() async throws
    /// `latch plugins disable NAME` on this Mac's host.
    func disable(_ plugin: String) async throws
    /// `latch devices`: the account's logged-in machines.
    func devices() async throws -> DeviceList
    /// `latch devices remove NAME --yes`.
    func removeDevice(_ name: String) async throws
    /// `latch update --check`.
    func updateCheck() async throws -> UpdateCheck
    /// `latch update [TAG]`: installs the newest build, or the one `tag`
    /// names. The installer stops and restarts this Mac's host, and quits
    /// this window and opens it again on the new version; installing this
    /// very build again changes neither.
    func update(tag: String?) async throws -> UpdateResult
    /// `latch clis NAME`: a program teams run on, installed if missing;
    /// kitchen and plow updated if a newer release is out.
    func cli(_ name: String) async throws
    /// How an update this app started and didn't see end failed, once: a
    /// window the installer quit, or one quit while it ran.
    func unseenUpdateFailure() async -> LatchError?
    /// `latch logout`: this Mac leaves the account; its vault stays.
    func logout() async throws -> LogoutResult
    /// `latch agents catalog`.
    func agentCatalog() async throws -> AgentCatalog
    /// `latch agents card UID --output FILE`: its line's contact card, a vCard.
    func agentCard(_ uid: String) async throws -> Data
    /// `latch agents remove UID --yes`: its credential stops working and
    /// its line is freed. Always by uid: names need not be unique.
    func removeAgent(_ uid: String) async throws
    /// `latch agents lines`: Plow's phone lines, free or held.
    func agentLines() async throws -> [AgentLine]
    /// `latch agents new --own`: an agent you run, on `line`, its
    /// credential written to `credentialFile`; `greeting` is its first text
    /// to its owner. With `key`, latch asks
    /// again itself when Plow's answer is lost or slow.
    func newOwnAgent(name: String, line: String, greeting: String?, key: String, credentialFile: String) async throws -> AgentsList.Agent
}

extension LatchClient {
    func update() async throws -> UpdateResult { try await update(tag: nil) }
}

/// The bundle's own latch, by absolute path, always with `--state-dir`.
nonisolated struct LiveLatchClient: LatchClient {
    let executable: URL
    let stateDir: String
    /// How long `update` waits for latch to install a build: a download
    /// may take minutes, and an install that hasn't ended by then won't.
    var updateWithin: Duration = .seconds(20 * 60)

    func localStatus() async throws -> LocalStatus {
        try decode(LocalStatus.self, try await run(["status", "--local"]))
    }

    func accountStatus() async throws -> AccountStatus {
        try decode(AccountStatus.self, try await run(["status"]))
    }

    func hostStatus(_ host: String) async throws -> LocalStatus {
        try decode(LocalStatus.self, try await run(["status", "--host", host]))
    }

    func login(name: String?, replace: Bool) -> AsyncThrowingStream<LoginEvent, Error> {
        let arguments = ["login", "--events"] + (name.map { ["--name", $0] } ?? []) + (replace ? ["--replace"] : [])
        return stream(arguments) { try decode(LoginLine.self, $0).event }
    }

    func statusFollow() -> AsyncThrowingStream<LocalStatus, Error> {
        stream(["status", "--local", "--follow"]) { data -> LocalStatus? in
            guard case let .status(status) = try decode(StatusLine.self, data) else { return nil }
            return status
        }
    }

    func audit(host: String?, before: String?) async throws -> AuditPage {
        let data = try await run(["audit"] + (before.map { ["--before", $0] } ?? []) + on(host))
        do {
            return try AuditPage.parse(data)
        } catch {
            throw LatchError.unreachable("Plow returned an unreadable response.")
        }
    }

    func auditFollow(host: String?, after: String?, last: Int?) -> AsyncThrowingStream<AuditLine, Error> {
        let from = after.map { ["--after", $0] } ?? last.map { ["--last", String($0)] } ?? []
        return stream(["audit", "--follow"] + from + on(host)) { try decode(AuditLine.self, $0) }
    }

    /// latch saves it, readable only by this user, into a folder of its own
    /// that is removed once the bytes are read.
    func auditShot(_ record: String, shot: String, host: String?) async throws -> Data {
        let folder = try ShotFolder.make()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appending(path: "shot.png")
        _ = try await run(["audit", "shot", record, shot, "--output", file.path] + on(host))
        return try Data(contentsOf: file)
    }

    func auditJudge(_ id: String, host: String?) async throws -> String {
        String(decoding: try await run(["--pretty", "audit", "judge", id] + on(host)), as: UTF8.self)
    }

    /// Runs latch and yields each JSON line it prints (skipping those
    /// `decodeLine` gives nil for), then latch's error if it failed.
    /// Stopping the iteration stops latch.
    private func stream<T: Sendable>(_ arguments: [String], _ decodeLine: @escaping @Sendable (Data) throws -> T?)
        -> AsyncThrowingStream<T, Error> {
        let process = LatchProcess(executable: executable, arguments: withState(arguments), environment: Self.environment)
        return AsyncThrowingStream { continuation in
            let reader = Task.detached {
                do {
                    for await line in try process.lines() {
                        guard let value = try decodeLine(Data(line.utf8)) else { continue }
                        continuation.yield(value)
                    }
                    if Task.isCancelled { return continuation.finish() }
                    continuation.finish(throwing: await process.failure())
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in
                reader.cancel()
                process.terminate()
            }
        }
    }

    func rulesShow(host: String?) async throws -> RulesShow {
        try decode(RulesShow.self, try await run(["rules", "show"] + on(host)))
    }

    func setupStatus() async throws -> SetupStatus {
        try decode(SetupStatus.self, try await run(["setup", "--status"]))
    }

    func setupStatusCheckingAccess() async throws -> SetupStatus {
        try decode(SetupStatus.self, try await run(["setup", "--status", "--check-access"]))
    }

    func rulesSet(_ text: String, host: String?, revision: String?) async throws {
        _ = try await run(["rules", "set", "--revision", revision ?? "none", "--file", "-"] + on(host), input: Data(text.utf8))
    }

    func rulesTry(message: String, action: String) async throws -> Ruling {
        let tried = try decode(RulesTry.self, try await run(["rules", "try", "--draft", "-", "--message", message, action], input: Data()))
        guard let ruling = tried.verdicts.first else { throw LatchError.unreachable("Plow returned an unreadable response.") }
        return ruling
    }

    func auditSuggest(_ record: String, host: String?) async throws -> AuditSuggest {
        try decode(AuditSuggest.self, try await run(["audit", "suggest", record] + on(host)))
    }

    func agents(host: String?) async throws -> AgentsList {
        try decode(AgentsList.self, try await run(["agents"] + on(host)))
    }

    func vaultList(host: String?) async throws -> VaultList {
        try decode(VaultList.self, try await run(["vault", "list", "--all"] + on(host)))
    }

    func vaultShow(_ item: String, host: String?) async throws -> VaultShow {
        try decode(VaultShow.self, try await run(["vault", "show", item] + on(host)))
    }

    func vaultAdd(_ draft: VaultDraft, host: String?) async throws -> VaultList.Item {
        let arguments = ["vault", "add", "--kind", draft.kind, "--title", draft.title]
            + draft.sites.flatMap { ["--site", $0] } + draft.otherTopSites.flatMap { ["--other-top-site", $0] }
        let given = draft.values.filter { !$0.value.isEmpty }
        return try decode(VaultItemAnswer.self, try await run(arguments + ["--stdin"] + on(host), input: try Self.values(given))).item
    }

    func vaultEdit(_ item: String, revision: Int, _ draft: VaultDraft, host: String?) async throws -> VaultList.Item {
        var arguments = ["vault", "edit", item, "--revision", String(revision), "--title", draft.title]
        arguments += draft.sites.isEmpty ? ["--no-sites"] : draft.sites.flatMap { ["--site", $0] }
        if draft.kind == "login" {
            arguments += draft.otherTopSites.isEmpty ? ["--no-other-top-sites"] : draft.otherTopSites.flatMap { ["--other-top-site", $0] }
        }
        return try decode(VaultItemAnswer.self, try await run(arguments + ["--stdin"] + on(host), input: try Self.values(draft.values))).item
    }

    func vaultRemove(_ item: String, revision: Int, host: String?) async throws {
        _ = try await run(["vault", "remove", item, "--revision", String(revision)] + on(host))
    }

    func vaultImportPreview(_ file: URL, vaults: [String], host: String?) async throws -> ImportPreview {
        try decode(ImportPreviewAnswer.self, try await run(["vault", "import", file.path, "--preview"] + kept(vaults) + on(host))).preview
    }

    func vaultImport(_ file: URL, picks: [Int], expect: String, vaults: [String], host: String?) async throws -> ImportResult {
        let rows = picks.map(String.init).joined(separator: ",")
        return try decode(ImportResult.self, try await run(["vault", "import", file.path, "--pick", rows, "--expect", expect] + kept(vaults) + on(host)))
    }

    private func kept(_ vaults: [String]) -> [String] { vaults.flatMap { ["--vault", $0] } }

    /// Field values as `--stdin` takes them: one JSON object of strings.
    private static func values(_ values: [String: String]) throws -> Data {
        try JSONSerialization.data(withJSONObject: values)
    }

    func enable(_ plugin: String) async throws -> GoogleEnabled? {
        let data = try await run(["plugins", "enable", plugin])
        return plugin == "google" ? try decode(GoogleEnabled.self, data) : nil
    }

    func signInGoogle(addAccount: Bool) -> AsyncThrowingStream<GoogleSignInEvent, Error> {
        stream(["plugins", "enable", "google", "--events"] + (addAccount ? ["--add-account"] : [])) {
            try decode(GoogleSignInLine.self, $0).event
        }
    }

    func perform(_ args: [String]) async throws {
        _ = try await run(args)
    }

    func stop() async throws {
        _ = try await run(["stop"])
    }

    func disable(_ plugin: String) async throws {
        _ = try await run(["plugins", "disable", plugin])
    }

    func devices() async throws -> DeviceList {
        try decode(DeviceList.self, try await run(["devices"]))
    }

    func removeDevice(_ name: String) async throws {
        _ = try await run(["devices", "remove", name, "--yes"])
    }

    func updateCheck() async throws -> UpdateCheck {
        try decode(UpdateCheck.self, try await run(["update", "--check"]))
    }

    /// Detached, its output in the state folder's `app-update/`: the
    /// installer quits this app, and the update must outlive it. One that
    /// hasn't ended in `updateWithin` fails, and the next stops it.
    func update(tag: String?) async throws -> UpdateResult {
        let folder = updateFolder
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let out = try await LatchProcess.detached(executable: executable, arguments: withState(["update"] + (tag.map { [$0] } ?? [])), environment: Self.environment,
                                                  out: folder.appending(path: "out.json"), err: folder.appending(path: "err.log"),
                                                  record: folder.appending(path: "pid"), within: updateWithin)
        return try decode(UpdateResult.self, out)
    }

    /// Looks for it where the app's teams do.
    func cli(_ name: String) async throws {
        _ = try await run(["clis", name], environment: Kitchen.environment(Self.environment))
    }

    /// `latch clis check`: what a team lacks here, by `environment`'s PATH.
    func teamsMissing(environment: [String: String] = Kitchen.environment(Self.environment)) async throws -> Kitchen.Missing? {
        struct Checked: Decodable { var missing: Kitchen.Missing? }
        return try decode(Checked.self, try await run(["clis", "check"], environment: environment)).missing
    }

    func unseenUpdateFailure() async -> LatchError? {
        LatchProcess.leftFailure(out: updateFolder.appending(path: "out.json"), err: updateFolder.appending(path: "err.log"))
    }

    private var updateFolder: URL { URL(filePath: stateDir).appending(path: "app-update") }

    func logout() async throws -> LogoutResult {
        try decode(LogoutResult.self, try await run(["logout", "--yes"]))
    }

    func agentCatalog() async throws -> AgentCatalog {
        try decode(AgentCatalog.self, try await run(["agents", "catalog"]))
    }

    func agentCard(_ uid: String) async throws -> Data {
        let folder = try ShotFolder.make()
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appending(path: "card.vcf")
        _ = try await run(["agents", "card", uid, "--output", file.path])
        return try Data(contentsOf: file)
    }

    func removeAgent(_ uid: String) async throws {
        _ = try await run(["agents", "remove", uid, "--yes"])
    }

    func agentLines() async throws -> [AgentLine] {
        try decode(AgentLines.self, try await run(["agents", "lines"])).lines
    }

    func newOwnAgent(name: String, line: String, greeting: String?, key: String, credentialFile: String) async throws -> AgentsList.Agent {
        let arguments = ["agents", "new", "--own", "--name", name, "--line", line, "--credential-file", credentialFile, "--idempotency-key", key]
            + (greeting.map { ["--greeting", $0] } ?? [])
        return try decode(NewAgentAnswer.self, try await run(arguments)).agent
    }

    private func run(_ arguments: [String], input: Data? = nil, environment: [String: String] = Self.environment) async throws -> Data {
        try await LatchProcess(executable: executable, arguments: withState(arguments), input: input, environment: environment).output()
    }

    /// The app's environment, less what would pick a target for latch: the
    /// host and chat are always given as arguments, so an inherited
    /// `LATCH_HOST` (a terminal launch, `launchctl setenv`) can't redirect
    /// a read meant for this Mac.
    private static let environment = childEnvironment(ProcessInfo.processInfo.environment)
    static let targets = ["LATCH_HOST", "LATCH_PLOW_CHAT"]

    static func childEnvironment(_ inherited: [String: String]) -> [String: String] {
        inherited.filter { !targets.contains($0.key) }
    }

    private func on(_ host: String?) -> [String] {
        host.map { ["--host", $0] } ?? []
    }

    private func withState(_ arguments: [String]) -> [String] {
        ["--state-dir", stateDir] + arguments
    }
}

/// `vault add`'s and `vault edit`'s answer: the item as saved.
nonisolated private struct VaultItemAnswer: Decodable { var item: VaultList.Item }
nonisolated private struct AgentLines: Decodable { var lines: [AgentLine] }
nonisolated private struct NewAgentAnswer: Decodable { var agent: AgentsList.Agent }
nonisolated private struct ImportPreviewAnswer: Decodable { var preview: ImportPreview }

nonisolated func decode<T: Decodable>(_ type: T.Type, _ data: Data, program: String = "Plow") throws -> T {
    do {
        return try LatchJSON.decoder.decode(type, from: data)
    } catch {
        throw LatchError.unreachable("\(program) returned an unreadable response.")
    }
}
