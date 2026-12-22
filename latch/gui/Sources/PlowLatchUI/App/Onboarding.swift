import AppKit
import Observation
import ServiceManagement

/// The onboarding flow: which screen shows, each screen's state, and what
/// it asks latch. Views only draw it and call its intents.
@Observable
final class Onboarding {
    enum Login: Equatable {
        case starting
        case waiting(LoginCode)
        case expired(LoginCode)
        case failed(LatchError)
        /// Another of the owner's machines has this Mac's name, and when
        /// Plow last saw it. The text was received, so another name, or
        /// replacing that machine, logs in with no second text.
        case nameTaken(existing: String?, lastSeen: Date?)
        case verified(name: String)
    }

    enum Check: Equatable {
        case unknown
        case checking
        case done
        case needed(String)
        case failed(LatchError)

        var isNeeded: Bool { if case .needed = self { true } else { false } }
    }

    /// Connect Google, as the screen shows it.
    enum Google: Equatable {
        /// Asking latch: on arrival, on coming back, or Try again.
        case checking
        /// No Google account connected in Plow yet.
        case notConnected
        /// The person went to sign in; latch waits for the account.
        case waiting
        /// On here, with an account connected in Plow.
        case connected
        /// An account connected in Plow, Google off here: on only by the
        /// owner's Turn on.
        case off
        /// Plow didn't answer, so nobody can say whether Google is connected.
        case unreachable
        /// Latch couldn't check or turn Google on: why, in the app's words.
        case failed(String)
    }

    private(set) var step: Step
    private(set) var progress: Progress
    var login: Login = .starting
    /// A sign-in that just happened moves on to Privacy by itself.
    private(set) var advancing = false
    /// Verified, reading the status: Continue waits, so moving on can't
    /// cut the read short.
    var readingStatus: Bool { statusRead != nil }
    /// The sign-in whose read that is: an earlier one, gone Back from,
    /// finishing late can't end a newer one's wait.
    private var statusRead: UUID?
    private var advanceTask: Task<Void, Never>?
    /// "Use another name": what the person typed.
    var loginName = ""
    /// Whether this Mac is signed in to Plow, which judging the sample
    /// requests needs: nil until read, or when it couldn't be.
    private(set) var signedIn: Bool?
    // The gatekeeper screen.
    /// The message the samples are judged as citing: a demo, never saved.
    var sampleMessage = SampleRequest.message
    /// Each sample request's ruling against the message; nil until judged,
    /// or when it couldn't be.
    private(set) var verdicts = [Ruling?](repeating: nil, count: SampleRequest.all.count)
    private var judging: Task<Void, Never>?
    var judgeDelay: Duration = .milliseconds(800)
    // Connect Google.
    var google: Google = .checking
    var googleAccounts = GoogleAccounts(accounts: [])
    /// Why the last wait for a sign-in ended with no new account, in the
    /// app's words.
    var googleWaitEnded: String?
    /// The newest sign-in link latch gave, kept only to open again.
    private var googleSignInLink: URL?
    private(set) var googleTask: Task<Void, Never>?
    /// Try again's or a return's check, which leaving the screen stops.
    private(set) var googleCheck: Task<Void, Never>?
    /// One look at a time: a return to the app during a check adds none.
    private var lookingAtGoogle = false
    /// Turn on under way, and how many have begun: a look that overlaps
    /// one is older news than its answer, so it's dropped.
    private var turningOnGoogle = false
    private var googleTurnOns = 0
    // Contacts & Messages.
    var messages: Check = .unknown
    var contacts: Check = .unknown
    var waitingForAccess = false
    /// Whether Plow has Full Disk Access, as latch last said.
    var fullDiskAccess: String?
    var restarting = false
    /// Why Restart Latch failed, while it shows.
    var restartError: LatchError?
    // Keep Plow ready.
    var startAtLogin = true
    var starting = false
    var startError: LatchError?

    let app: AppModel
    private var loginTask: Task<Void, Never>?
    private(set) var accessTask: Task<Void, Never>?
    /// The Full Disk Access helper, while it floats.
    private var grantGuide: (any GrantGuide)?

    init(app: AppModel, step: Step, progress: Progress) {
        self.app = app
        self.step = step
        self.progress = progress
        // A rerun shows the login item as it is; a first run offers it on.
        if !app.loginItemOffered {
            startAtLogin = false
        } else if progress.rerun {
            startAtLogin = app.loginItemIsOn()
        }
    }

    private var client: any LatchClient { app.client }

    // MARK: Moving between screens

    /// Continue: records the screen as passed and shows the next one.
    func next() { leave(.continued) }

    /// While the last screen starts Plow, Back waits: its answer moves on
    /// from the screen it was asked on.
    var busy: Bool { starting }

    func back() {
        guard !busy, let index = Step.allCases.firstIndex(of: step), index > 0 else { return }
        show(Step.allCases[index - 1])
    }

    private func leave(_ how: Passed) {
        progress.passed[step] = how
        app.store.save(progress)
        guard let index = Step.allCases.firstIndex(of: step), index + 1 < Step.allCases.count else { return }
        show(Step.allCases[index + 1])
    }

    func show(_ next: Step) {
        stopWork()
        step = next
    }

    /// Leaving Keep Plow ready, texting an agent or not: onboarding is
    /// finished; the main window takes over.
    func finish() {
        progress.passed[.start] = .continued
        progress.finished = true
        app.store.save(progress)
        stopWork()
        app.finishOnboarding()
    }

    /// Stops what a screen started: leaving it, or closing the window.
    func stopWork() {
        // Closing the window drops a Start press still waiting on the
        // connections read: nothing starts, texts or opens a window after.
        if pressTask != nil { starting = false }
        pressTask?.cancel()
        pressTask = nil
        advanceTask?.cancel()
        advanceTask = nil
        advancing = false
        judging?.cancel()
        judging = nil
        loginTask?.cancel()
        loginTask = nil
        googleTask?.cancel()
        googleTask = nil
        googleCheck?.cancel()
        googleCheck = nil
        googleSignInLink = nil
        if google == .waiting { google = .notConnected }
        accessTask?.cancel()
        accessTask = nil
        grantGuide?.stop()
        grantGuide = nil
        waitingForAccess = false
    }

    /// The footer's main button on each screen: its title, whether it can
    /// be pressed now, and what it does.
    var primaryTitle: String {
        switch step {
        case .welcome: "Get started"
        case .login, .privacy, .gatekeeper, .access: "Continue"
        case .start: starting ? "Starting…" : readyTitle
        }
    }

    /// The last screen's button when it isn't busy: Text ‹agent›, as its
    /// line names it, else by its own name, or Start Plow.
    var readyTitle: String {
        textAgent.map { "Text \($0.line?.name ?? $0.name)" } ?? "Start Plow"
    }

    var primaryEnabled: Bool {
        switch step {
        case .login: verified && !readingStatus
        case .start: !starting
        default: true
        }
    }

    func primary() {
        guard primaryEnabled else { return }
        switch step {
        case .welcome, .login, .privacy, .gatekeeper: next()
        // Connections are optional: Continue moves on with or without them.
        case .access: leave(stepDone ? .continued : .skipped)
        case .start:
            // Busy at once, so a second press can't open a second draft.
            starting = true
            // Texting is the press's: the agent the button named, with the
            // starter for what is connected, once latch has said what is.
            let agent = textAgent
            if let read = connectionsRead {
                pressTask = Task {
                    // `startWait` at most: a status read that hangs is
                    // cancelled (stopping latch), and Start goes on with
                    // what the cards show. A group waits for every child,
                    // so the timer cancels the read itself; not when the
                    // press itself was dropped.
                    let wait = startWait
                    await withTaskGroup(of: Void.self) { group in
                        group.addTask { await read.value }
                        group.addTask {
                            try? await Task.sleep(for: wait)
                            if !Task.isCancelled { read.cancel() }
                        }
                        await group.next()
                        group.cancelAll()
                    }
                    guard !Task.isCancelled else { return }
                    pressTask = nil
                    go(texting: agent)
                }
            } else {
                go(texting: agent)
            }
        }
    }

    /// Start pressed: the draft to the agent, for what is connected now,
    /// then Plow started.
    private func go(texting agent: AgentsList.Agent?) {
        let link = agent?.line?.number.map { Self.smsLink(to: $0, body: starter) }
        Task { await startLatch(texting: link) }
    }

    /// The agent the last screen offers to text: the newest with a phone
    /// line that is past provisioning.
    var textAgent: AgentsList.Agent? {
        (app.agents ?? []).filter { $0.line?.number != nil && $0.status != "provisioning" }
            .max { ($0.createdAt ?? "") < ($1.createdAt ?? "") }
    }

    /// The first thing to ask an agent, by what is connected: Messages
    /// opens with it filled in, to the agent's line, unsent.
    static func starter(google: Bool, messages: Bool) -> String {
        switch (google, messages) {
        // Another option, pending confirmation: "Did I make any plans over
        // text that I forgot to put on my calendar?"
        case (true, true): "Help me get organized for tomorrow. What’s coming up, and what do I need to follow up on?"
        // Another option: "Catch me up on today’s emails. Anything I need to reply to?"
        case (true, false): "What’s on my calendar tomorrow?"
        // Another option: "What plans have I been texting about this week?"
        case (false, true): "What did I miss in my texts today?"
        case (false, false): #"Use Plow to say "hello world" out loud on my Mac."#
        }
    }

    /// The starter for what is connected now, as latch said at Keep Plow
    /// ready: Google on here with an account that works, Messages and
    /// Contacts both on. Without that answer, as the cards show it.
    var starter: String {
        guard let connected else {
            return Self.starter(google: google == .connected && googleAccounts.addsAccount, messages: accessDone)
        }
        let google = connected.step("google")
        return Self.starter(google: google?.state == "done" && GoogleAccounts(google)?.addsAccount == true,
                            messages: ["messages", "contacts"].allSatisfy { connected.step($0)?.state == "done" })
    }

    static func smsLink(to number: String, body: String) -> URL {
        // Only URL-unreserved characters stay as they are.
        let body = body.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-._~"))) ?? ""
        return URL(string: "sms:\(number)?&body=\(body)")!
    }

    var verified: Bool {
        if case .verified = login { true } else { false }
    }

    var accessDone: Bool { messages == .done && contacts == .done }
    /// latch found Full Disk Access already granted: turning the connectors
    /// on needs no trip to System Settings.
    var accessGranted: Bool { fullDiskAccess == "granted" }

    /// Connect has both connections on: leaving it is continuing, not
    /// skipping.
    var stepDone: Bool {
        switch step {
        case .access: accessDone && google == .connected
        default: false
        }
    }

    /// A connector failed for a reason other than access: System Settings
    /// won't help.
    var accessFailed: Bool {
        [messages, contacts].contains { if case .failed = $0 { true } else { false } }
    }

    // MARK: Log in to Plow

    /// Runs `latch login --events` until it ends or the screen goes. A Mac
    /// already logged in goes straight to verified. `name`, when given, is
    /// the name this Mac takes in Plow; `replace` takes it from the machine
    /// that has it, only ever on the person's choice.
    func startLogin(name: String? = nil, replace: Bool = false) {
        loginTask?.cancel()
        login = .starting
        let events = client.login(name: name, replace: replace)
        loginTask = Task {
            // Signed in just now, by the text or by settling a taken name;
            // not a Mac that was signed in already.
            var fresh = name != nil
            do {
                for try await event in events {
                    switch event {
                    case let .code(code):
                        fresh = true
                        login = .waiting(code)
                    case .waiting: break
                    case let .verified(name):
                        login = .verified(name: name)
                        // Read before moving on: moving on ends this task,
                        // which would cut the read short and leave the
                        // status logged out.
                        let read = UUID()
                        statusRead = read
                        await app.refreshStatus()
                        if statusRead == read { statusRead = nil }
                        if fresh && !Task.isCancelled { advanceAfterSignIn() }
                    case .expired:
                        if case let .waiting(code) = login { login = .expired(code) } else { login = .failed(.unreachable("This code expired.")) }
                    case let .error(failure) where failure.code == "conflict":
                        login = .nameTaken(existing: failure.existingName, lastSeen: failure.lastSeenAt)
                    case let .error(failure): login = .failed(.failed(failure))
                    }
                }
            } catch is CancellationError {
            } catch {
                switch login {
                case .verified, .expired, .nameTaken: return
                default: login = .failed(.from(error))
                }
            }
        }
    }

    /// The check holds about a second, after its 0.55 s morph, then
    /// Privacy; under Reduce Motion, Privacy at once.
    private func advanceAfterSignIn() {
        advancing = true
        advanceTask = Task {
            if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                try? await Task.sleep(for: .seconds(1.55))
            }
            guard !Task.isCancelled, step == .login else { return }
            next()
        }
    }

    /// "Use this name": logs in again under the name typed.
    func useAnotherName() {
        let name = loginName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        startLogin(name: name)
    }

    /// "Replace studio": that machine leaves the account, signed out of
    /// Plow, and this Mac takes its name.
    func replaceMachine() {
        guard case let .nameTaken(existing?, _) = login else { return }
        startLogin(name: existing, replace: true)
    }

    /// Open Messages: Messages opens with the sign-in text filled in, unsent.
    func openMessages() {
        switch login {
        case let .waiting(code), let .expired(code): app.open(code.smsLink)
        default: break
        }
    }

    // MARK: The gatekeeper screen

    /// Reads whether this Mac is signed in, then judges the samples.
    func loadGatekeeper() async {
        await checkSignedIn()
        judge(after: .zero)
    }

    /// Reads whether this Mac is signed in to Plow, as `setup --status` says.
    func checkSignedIn() async {
        signedIn = try? await client.setupStatus().step("login").map { $0.state == "done" }
    }

    /// The message changed: the samples are judged again once typing pauses.
    func messageChanged() { judge(after: judgeDelay) }

    /// Judges every sample with the real gate, as an agent's request citing
    /// the message. Signed out, there's no judge, and a blank message cites
    /// nothing (the gate would judge each as a request with no message), so
    /// no rulings.
    private func judge(after delay: Duration) {
        judging?.cancel()
        verdicts = verdicts.map { _ in nil }
        let message = sampleMessage
        guard signedIn == true, !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        judging = Task {
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await withTaskGroup(of: (Int, Ruling?).self) { group in
                for (index, sample) in SampleRequest.all.enumerated() {
                    group.addTask { [client] in
                        (index, try? await client.rulesTry(message: message, action: sample.action))
                    }
                }
                for await (index, ruling) in group where !Task.isCancelled {
                    verdicts[index] = ruling
                }
            }
        }
    }

    // MARK: Connect Google

    /// What latch says of Google now: on arrival, on every return to the
    /// app, and on Try again. Looking never turns Google on.
    func checkGoogle() async {
        // Turn on's own answer says what Google is.
        guard !lookingAtGoogle, !turningOnGoogle else { return }
        lookingAtGoogle = true
        defer { lookingAtGoogle = false }
        // Waiting, or already on, the screen keeps saying so until latch answers.
        if google != .waiting, google != .connected { google = .checking }
        let before = googleAccounts.working
        if let seen = await lookAtGoogle(turnOns: googleTurnOns) { google = seen }
        // A sign-in finished after the wait ended, adding an account or
        // signing one in again: its timeout no longer holds.
        if googleAccounts.working.contains(where: { !before.contains($0) }) { googleWaitEnded = nil }
    }

    /// Try again, or the app back in front: a check that leaving the
    /// screen stops. One already under way stands for it, and while latch
    /// waits for a sign-in, its answer does.
    func recheckGoogle() {
        guard step == .access, !lookingAtGoogle, google != .waiting else { return }
        googleCheck = Task { await checkGoogle() }
    }

    /// "Connect Google…", "Add Another Account…" or "Sign In Again…", as
    /// `googleAccounts` offers: latch gets a sign-in link from Plow, which
    /// opens in the browser, and waits (up to 5 minutes, while the screen
    /// shows) for the account, then turns Google on; only ever on a click.
    func connectGoogle() {
        let adding = googleAccounts.addsAccount
        googleWaitEnded = nil
        google = .waiting
        googleTask?.cancel()
        googleTask = Task {
            do {
                let enabled = try await app.signInWithGoogle(addAccount: adding) { googleSignInLink = $0 }
                guard !Task.isCancelled else { return }
                googleSignInLink = nil
                guard let enabled else {
                    // latch stopped before it answered: what is there now.
                    google = .checking
                    return await checkGoogle()
                }
                googleAccounts = GoogleAccounts(enabled)
                google = .connected
            } catch {
                guard !Task.isCancelled else { return }
                googleSignInLink = nil
                if let error = error as? LatchError, error.code == "sign_in_timeout" {
                    // Adding, the accounts already there still work.
                    google = adding ? .connected : .notConnected
                    googleWaitEnded = GoogleSignIn.problem(error, adding: adding)
                } else {
                    google = Self.googleProblem(error)
                }
            }
        }
    }

    /// "Open the sign-in page again": the newest link latch gave.
    func openGoogleSignInAgain() {
        if let googleSignInLink { app.open(googleSignInLink) }
    }

    var canOpenGoogleSignInAgain: Bool { googleSignInLink != nil }

    /// For snapshots: the sign-in as read, and the samples' marks.
    func stage(signedIn: Bool?, verdicts: [Ruling?]) {
        self.signedIn = signedIn
        self.verdicts = verdicts
    }

    /// For snapshots: the gatekeeper demonstration held at one moment.
    var stagedGate: GateDemo.Staged?

    /// For snapshots: a fresh sign-in moving on by itself.
    func stage(advancing: Bool) {
        self.advancing = advancing
    }

    /// For snapshots: latch has given a sign-in link.
    func stage(googleSignInLink: URL) {
        self.googleSignInLink = googleSignInLink
    }

    /// One look: `setup --status` reads what Plow says without changing
    /// anything. Nil when the screen went meanwhile.
    private func lookAtGoogle(turnOns: Int) async -> Google? {
        let setup: SetupStatus
        do {
            setup = try await client.setupStatus()
        } catch {
            return Task.isCancelled || googleTurnOns != turnOns ? nil : Self.googleProblem(error)
        }
        guard !Task.isCancelled, googleTurnOns == turnOns else { return nil }
        guard setup.step("login")?.state == "done" else { return .failed(Self.notLoggedIn) }
        guard let step = setup.step("google") else { return .failed(Self.couldNotCheck) }
        // Logged in as the owner, Google's step lacks accounts only when
        // Plow couldn't be asked.
        guard let accounts = GoogleAccounts(step) else { return .unreachable }
        googleAccounts = accounts
        if step.state == "done" { return .connected }
        // While latch waits for a sign-in, turning Google on is its to do.
        if google == .waiting { return .waiting }
        // None working: signing in again turns it on, as for none connected.
        return accounts.addsAccount ? .off : .notConnected
    }

    /// "Turn on": `plugins enable google` for the accounts already
    /// connected in Plow; only ever on the owner's click.
    func turnOnGoogle() {
        google = .checking
        googleTurnOns += 1
        let turnOn = googleTurnOns
        turningOnGoogle = true
        googleTask?.cancel()
        googleTask = Task {
            defer { if googleTurnOns == turnOn { turningOnGoogle = false } }
            do {
                let enabled = try await client.enable("google")
                guard !Task.isCancelled else { return }
                googleAccounts = enabled.map(GoogleAccounts.init) ?? googleAccounts
                google = .connected
            } catch {
                guard !Task.isCancelled else { return }
                google = Self.googleProblem(error)
            }
        }
    }

    static let notLoggedIn = "This Mac isn’t logged in to Plow. Go back to log in, then try again."
    static let couldNotCheck = "Plow couldn’t check Google just now. Try again."
    static let toolsMissing = "Plow’s Google tools are missing from this Mac. Install Plow again, then try again."

    /// latch's refusal, said plainly: decided on its code, never shown.
    private static func googleProblem(_ error: Error) -> Google {
        switch (error as? LatchError)?.code {
        case "plow_unreachable": .unreachable
        case "not_logged_in": .failed(notLoggedIn)
        case "plow_error": .failed("Plow couldn’t answer just now. Try again in a moment.")
        case "gog_not_configured": .failed(toolsMissing)
        // No connected account works until the owner signs in again:
        // Connect Google runs latch's sign-in, as for none connected.
        case "google_needs_sign_in": .notConnected
        default: .failed(couldNotCheck)
        }
    }

    // MARK: Contacts & Messages

    /// Opens System Settings at Full Disk Access with the helper floating
    /// under it, then checks every 2 s (`accessRecheck`) for up to 3 minutes
    /// while this screen shows, as `latch setup` does. The helper says when access lands, and
    /// goes when the checks stop.
    func requestAccess() {
        accessTask?.cancel()
        grantGuide?.stop()
        grantGuide = nil
        accessTask = Task {
            await waitForAccess()
            await readFullDiskAccess()
        }
    }

    private func waitForAccess() async {
        var opened = false
        var guide: (any GrantGuide)?
        waitingForAccess = true
        defer {
            waitingForAccess = false
            if accessDone { guide?.granted() } else { guide?.stop() }
        }
        let deadline = ContinuousClock.now + .seconds(180)
        while !Task.isCancelled {
            for plugin in ["messages", "contacts"] where check(plugin) != .done {
                let result = await enableAccess(plugin)
                // Left the screen meanwhile: a late answer changes nothing.
                guard !Task.isCancelled else { return }
                set(plugin, result.check)
                if let failure = result.failure, !opened, let settings = failure.settings.flatMap(URL.init(string:)) {
                    opened = true
                    app.open(settings)
                    if let grant = failure.grant {
                        guide = app.guideGrant(URL(filePath: grant))
                        grantGuide = guide
                    }
                }
            }
            if messages == .done && contacts == .done { return }
            if [messages, contacts].contains(where: { if case .failed = $0 { true } else { false } }) { return }
            guard ContinuousClock.now < deadline else { return }
            try? await Task.sleep(for: accessRecheck)
        }
    }

    var accessRecheck: Duration = .seconds(2)

    /// Arriving at Contacts & Messages: what latch says is on shows as on,
    /// and whether Full Disk Access is granted already. Looking never runs
    /// `plugins enable`; turning one on is the person's click.
    func accessAppeared() async {
        guard let setup = try? await client.setupStatusCheckingAccess() else { return }
        fullDiskAccess = setup.step("messages")?.access
        for plugin in ["messages", "contacts"] where setup.step(plugin)?.state == "done" {
            set(plugin, .done)
        }
    }

    /// One check of each connector not on yet, opening nothing.
    func checkAccess() {
        accessTask?.cancel()
        accessTask = Task {
            for plugin in ["messages", "contacts"] where check(plugin) != .done {
                set(plugin, .checking)
                let result = await enableAccess(plugin)
                guard !Task.isCancelled else { return }
                set(plugin, result.check)
            }
            await readFullDiskAccess()
        }
    }

    /// Full Disk Access as latch says it now, for its row: read again after
    /// each round of turning the connectors on, which granting it changes.
    private func readFullDiskAccess() async {
        guard !Task.isCancelled, let setup = try? await client.setupStatusCheckingAccess(), !Task.isCancelled else { return }
        fullDiskAccess = setup.step("messages")?.access
    }

    /// Whether access is missing while a host latch started in the
    /// background runs: macOS gives a running process no access granted
    /// after it started, so latch must restart to see it.
    var backgroundHostNeedsRestart: Bool {
        guard messages.isNeeded || contacts.isNeeded, let serve = app.status?.thisMachine.hosting else { return false }
        return serve.ready && serve.managed && serve.attached != true
    }

    /// The same, for a host held by a terminal: the person restarts it
    /// there; the app never does.
    var terminalHostNeedsRestart: Bool {
        guard messages.isNeeded || contacts.isNeeded, let serve = app.status?.thisMachine.hosting else { return false }
        return serve.ready && !backgroundHostNeedsRestart
    }

    /// The person's "Restart Latch": stops the background host and starts
    /// it again as latch says to, then checks access again. A failure stays
    /// on screen, with Try again, which starts it (stopping it first only
    /// if it is still running).
    func restartLatch() async {
        restarting = true
        defer { restarting = false }
        restartError = nil
        do {
            if app.status?.thisMachine.hosting.running == true { try await client.stop() }
            try await app.startHost()
            await app.refreshStatus()
            checkAccess()
        } catch {
            restartError = .from(error)
            await app.refreshStatus()
        }
    }

    private func enableAccess(_ plugin: String) async -> (check: Check, failure: LatchFailure?) {
        do {
            _ = try await client.enable(plugin)
            return (.done, nil)
        } catch let LatchError.failed(failure) where failure.code == "needs_setup" && failure.settings != nil {
            return (.needed("Waiting for access"), failure)
        } catch {
            return (.failed(.from(error)), nil)
        }
    }

    func check(_ plugin: String) -> Check { plugin == "messages" ? messages : contacts }

    private func set(_ plugin: String, _ check: Check) {
        if plugin == "messages" { messages = check } else { contacts = check }
    }

    // MARK: Keep Plow ready

    /// Text ‹agent› or Start Plow: starts the host in the background, sets
    /// the login item as its switch says, then finishes onboarding; texting
    /// opens Messages to the agent with the starter, unsent.
    func startLatch(texting link: URL?) async {
        starting = true
        defer { starting = false }
        startError = nil
        do {
            if app.status?.thisMachine.hosting.ready != true { try await app.startHost() }
            if app.loginItemOffered { try app.setLoginItem(startAtLogin) }
            await app.refreshStatus()
            if let link { app.open(link) }
            finish()
        } catch {
            startError = .from(error)
            await app.refreshStatus()
        }
    }

    /// Keep Plow ready showing: the agents, for Text ‹agent›, and this
    /// Mac's status, followed while the screen shows.
    func startAppeared() async {
        readConnections()
        _ = await app.refreshAgentList()
        await app.followStatus()
    }

    /// What latch says is connected, read beside the agents; a press made
    /// meanwhile waits for it.
    private(set) var connectionsRead: Task<Void, Never>?
    /// Its answer, which the starter counts; nil when latch didn't give one.
    private(set) var connected: SetupStatus?
    /// A press waiting on that read.
    private var pressTask: Task<Void, Never>?
    /// The longest a press waits on that read.
    var startWait: Duration = .seconds(3)

    func readConnections() {
        guard connectionsRead == nil else { return }
        connectionsRead = Task {
            connected = try? await client.setupStatus()
            connectionsRead = nil
        }
    }

    /// Start is waiting for the login item to be allowed in Login Items.
    var loginItemNeedsApproval: Bool { startError == LoginItem.needsApproval }

    /// "Open Login Items Settings…".
    func openLoginItemsSettings() {
        app.openLoginItems()
    }

    /// Puts the flow at a given point without running it, for snapshots.
    func stage(_ step: Step) {
        self.step = step
    }
}

/// "Start when you log in": the agent in the app's bundle that runs its
/// latch's `serve -d --again` at login (Contents/Library/LaunchAgents),
/// registered with ServiceManagement, so System Settings ▸ General ▸ Login
/// Items lists the app.
enum LoginItem {
    static var service: SMAppService {
        .agent(plistName: "\(Bundle.main.bundleIdentifier ?? "co.plow.latch.cli").login.plist")
    }

    static var isOn: Bool { service.status == .enabled }

    static func set(_ on: Bool) throws {
        try set(on, status: { service.status }, register: { try service.register() }, unregister: { try service.unregister() })
    }

    /// macOS can register the agent but hold it until the person allows it
    /// in Login Items (`requiresApproval`): then it hasn't started at login,
    /// so this throws `needsApproval` and leaves it registered, as Login
    /// Items lists it only while it is.
    static func set(_ on: Bool, status: () -> SMAppService.Status, register: () throws -> Void,
                    unregister: () throws -> Void) throws {
        switch (on, status()) {
        case (true, .enabled), (false, .notRegistered), (false, .notFound): return
        case (true, .requiresApproval): throw needsApproval
        case (true, _):
            do {
                try register()
            } catch where status() == .requiresApproval {
                throw needsApproval
            }
            if status() == .requiresApproval { throw needsApproval }
        case (false, _): try unregister()
        }
    }

    static let needsApproval = LatchError.unreachable(needsApproval(button: "Start Plow"))

    /// What to do about it, naming the button that tries again.
    static func needsApproval(button: String) -> String {
        "Plow is running now. To start it when you log in, allow \(AppName.shown) in Login Items & Extensions. Then click \(button), or turn off “Start Plow when you log in”."
    }

    static func openSettings() {
        SMAppService.openSystemSettingsLoginItems()
    }
}
