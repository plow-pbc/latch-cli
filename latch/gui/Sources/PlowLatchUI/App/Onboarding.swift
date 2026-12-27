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
        /// Set up again: turned off on this Mac when Connect first read it.
        /// Only Grant access turns it on.
        case heldOff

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
        // A read from this visit is this visit's alone.
        connectionsRead?.cancel()
        connectionsRead = nil
        connected = nil
        advanceTask?.cancel()
        advanceTask = nil
        advancing = false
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
        // A check cut short is unknown again, as it was before it began.
        for plugin in Self.accessPlugins where check(plugin) == .checking { set(plugin, .unknown) }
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
            // With no agent to text there is no starter to wait for.
            let agent = textAgent
            if agent != nil, let read = connectionsRead {
                pressTask = Task {
                    // `startWait` at most: a status read that hangs is
                    // cancelled (stopping latch), and Start goes on with
                    // what the cards show. A group waits for every child,
                    // so the timer cancels the read itself; not when the
                    // press itself was dropped.
                    let wait = startWait
                    await withTaskGroup(of: Void.self) { group in
                        group.addTask { _ = await read.value }
                        group.addTask {
                            try? await Task.sleep(for: wait)
                            if !Task.isCancelled { read.cancel() }
                        }
                        await group.next()
                        group.cancelAll()
                    }
                    guard !Task.isCancelled else { return }
                    // Ended by now: its answer, or nil when it was cut short.
                    connected = await read.value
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
                            messages: Self.accessPlugins.allSatisfy { connected.step($0)?.state == "done" })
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

    /// The connectors Full Disk Access serves, in the order they're asked.
    private static let accessPlugins = ["messages", "contacts"]

    /// Full Disk Access shows as granted: not while both connectors are
    /// held off, whose card is then a new install's before the grant.
    var accessShownGranted: Bool { accessGranted && [messages, contacts].contains { $0 != .heldOff } }

    /// Messages & contacts shows as on: both are, or Full Disk Access is
    /// granted, all they need, even where one can't turn on yet (a Mac
    /// with no address book), once turning them on has settled: leaving
    /// before then is skipping. Not while the host must restart to use it,
    /// couldn't, or is restarting: the restart is the way on then.
    var accessOn: Bool {
        !restarting && restartError == nil
            && (accessDone || (accessShownGranted && accessSettled && !backgroundHostNeedsRestart && !terminalHostNeedsRestart))
    }

    /// The Messages & contacts card's pill. Granted but still turning on
    /// is waiting too, until it settles.
    var messagesStatus: String {
        if accessOn { return "Enabled" }
        if waitingForAccess || (accessShownGranted && !accessSettled) { return "Waiting for access" }
        return "Not enabled"
    }

    /// Both have been asked to turn on and answered.
    private var accessSettled: Bool {
        !waitingForAccess && [messages, contacts].allSatisfy { $0 != .unknown && $0 != .checking }
    }

    /// Connect has both connections on: leaving it is continuing, not
    /// skipping.
    var stepDone: Bool { accessOn && google == .connected }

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

    // MARK: Connect Google

    /// What latch says of Google now: on arrival, on every return to the
    /// app, and on Try again. An account connected in Plow turns Google on
    /// here, with no press, except when setting up again: then only the
    /// press does.
    func checkGoogle() async {
        guard !lookingAtGoogle else { return }
        lookingAtGoogle = true
        defer { lookingAtGoogle = false }
        // Waiting, or already on, the screen keeps saying so until latch answers.
        if google != .waiting, google != .connected { google = .checking }
        let before = googleAccounts.working
        if let seen = await lookAtGoogle() { google = seen }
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
    ///
    /// Set up again shows no accounts while Google is off here, so its
    /// Connect Google is the plain sign-in: latch turns Google on at once
    /// when an account in Plow works, and signs in otherwise.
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
    /// anything; an account there and Google off here runs `plugins enable
    /// google`. Nil when the screen went meanwhile.
    private func lookAtGoogle() async -> Google? {
        let setup: SetupStatus
        do {
            setup = try await client.setupStatus()
        } catch {
            return Task.isCancelled ? nil : Self.googleProblem(error)
        }
        guard !Task.isCancelled else { return nil }
        guard setup.step("login")?.state == "done" else { return .failed(Self.notLoggedIn) }
        guard let step = setup.step("google") else { return .failed(Self.couldNotCheck) }
        // Logged in as the owner, Google's step lacks accounts only when
        // Plow couldn't be asked.
        guard let accounts = GoogleAccounts(step) else { return .unreachable }
        // Setting up again with Google off here: a new install's card, and
        // nothing turns on until Connect Google.
        if progress.rerun, step.enabled == false, step.state != "done", google != .waiting {
            googleAccounts = GoogleAccounts(accounts: [])
            return .notConnected
        }
        googleAccounts = accounts
        if step.state == "done" { return .connected }
        // While latch waits for a sign-in, turning Google on is its to do.
        if google == .waiting { return .waiting }
        // Only a working account turns on unasked: latch would save a refused
        // enable as Google turned off here. With none, the card offers the
        // sign-in.
        guard accounts.addsAccount else { return .notConnected }
        // Turning Google on is this screen's alone: not once it was left.
        guard !Task.isCancelled, self.step == .access else { return nil }
        do {
            googleAccounts = try await client.enable("google").map(GoogleAccounts.init) ?? accounts
            return .connected
        } catch {
            return Task.isCancelled ? nil : Self.googleProblem(error)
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
        // Asked at once, so Connect's own read, if it answers later, holds
        // none of them off again.
        for plugin in Self.accessPlugins where check(plugin) != .done { set(plugin, .checking) }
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
            for plugin in Self.accessPlugins where check(plugin) != .done {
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
    /// and whether Full Disk Access is granted already. Granted, the
    /// connectors not on yet turn on with no press, as they would once
    /// Grant access saw it land.
    ///
    /// Setting up again, as with Google: one turned off here stays off
    /// until Grant access (with access granted, that turns it on). Both off,
    /// the card is a new install's before access is granted; one, the other
    /// shows as it is. Coming back to Connect keeps what this visit found;
    /// one turned on meanwhile, as latch says, shows as on.
    func accessAppeared() async {
        // As before this read. One on, or one that failed, that latch now
        // says was turned off (`needed`, not `blocked` by its failed setup)
        // was turned off since; one that changed during the read keeps it.
        let before = Self.accessPlugins.map(check)
        guard let setup = try? await client.setupStatusCheckingAccess() else { return }
        fullDiskAccess = setup.step("messages")?.access
        for (plugin, was) in zip(Self.accessPlugins, before) {
            let step = setup.step(plugin)
            let failedThenOff = if case .failed = was { step?.state == "needed" } else { false }
            let unasked = was == .unknown || was == .done || failedThenOff
            if step?.state == "done" {
                set(plugin, .done)
            } else if progress.rerun && unasked && check(plugin) == was && step?.enabled == false {
                set(plugin, .heldOff)
            }
        }
        // A press already under way stands for it.
        if accessGranted && !accessDone && !waitingForAccess { checkAccess() }
    }

    /// One check of each connector not on yet and not held off, opening
    /// nothing.
    func checkAccess() {
        accessTask?.cancel()
        accessTask = Task {
            for plugin in Self.accessPlugins where check(plugin) != .done && check(plugin) != .heldOff {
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
    /// if it is still running); it stays, as Restarting…, while that runs.
    func restartLatch() async {
        restarting = true
        defer { restarting = false }
        // A wait for access still running would turn both on with no host
        // meanwhile; the restart checks again once the host is up.
        accessTask?.cancel()
        accessTask = nil
        do {
            if app.status?.thisMachine.hosting.running == true { try await client.stop() }
            try await app.startHost()
            restartError = nil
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
            // Started as latch says now, never from the screen's earlier read:
            // its flags may be stale.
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
    /// meanwhile waits for it. Leaving the screen cancels it.
    private(set) var connectionsRead: Task<SetupStatus?, Never>?
    /// Its answer, as the press took it, which the starter counts and
    /// starting the host reuses; nil when latch didn't give one.
    private(set) var connected: SetupStatus?
    /// A press waiting on that read.
    private var pressTask: Task<Void, Never>?
    /// The longest a press waits on that read.
    var startWait: Duration = .seconds(3)

    func readConnections() {
        guard connectionsRead == nil else { return }
        connectionsRead = Task { [client] in try? await client.setupStatus() }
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

    static var isOn: Bool { isOn(service.status) }

    /// Registered, whether or not the person has allowed it yet: Set up
    /// again starts its switch on, so finishing doesn't unregister an item
    /// still waiting in Login Items.
    static func isOn(_ status: SMAppService.Status) -> Bool {
        status == .enabled || status == .requiresApproval
    }

    static func set(_ on: Bool) throws {
        try set(on, status: { service.status }, register: { try service.register() }, unregister: { try service.unregister() })
    }

    /// macOS can register the agent but hold it until the person allows it
    /// in Login Items (`requiresApproval`). That isn't a failure: it stays
    /// registered, so Login Items lists it for them to allow, and Start goes
    /// on. Settings shows whether it's on.
    static func set(_ on: Bool, status: () -> SMAppService.Status, register: () throws -> Void,
                    unregister: () throws -> Void) throws {
        guard on != isOn(status()) else { return }
        guard on else { return try unregister() }
        do {
            try register()
        } catch where status() == .requiresApproval {
            return
        }
    }
}
