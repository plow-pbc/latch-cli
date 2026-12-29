import Foundation
import ServiceManagement
import SwiftUI
import Synchronization
import Testing
@testable import PlowLatchUI

nonisolated private let notGranted = LatchFailure(code: "needs_setup", message: "no Full Disk Access", grant: "/Applications/Plow.app",
                                      settings: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")

struct ResumeTests {
    @Test func aFreshMacStartsAtWelcome() {
        #expect(Progress().destination(loggedIn: false) == .onboarding(.welcome))
    }

    @Test func notLoggedInAfterWelcomeResumesAtLogIn() {
        let progress = Progress(passed: [.welcome: .continued])
        #expect(progress.destination(loggedIn: false) == .onboarding(.login))
    }

    @Test func loggedInResumesAtTheFirstScreenNotPassed() {
        #expect(Progress().destination(loggedIn: true) == .onboarding(.privacy))
        // Saved when the gatekeeper screen asked for a rule: still passed.
        // Every screen passed but not finished resumes at the last one.
        let memory = ProgressStore.Memory()
        let store = ProgressStore(memory: memory, stateDir: "/Users/me/.latch")
        memory.all[store.stateDir] = ["passed": ["welcome": "continued", "login": "continued", "privacy": "continued",
                                                 "rules": "continued", "access": "skipped", "start": "continued"]]
        #expect(store.load().destination(loggedIn: true) == .onboarding(.start))
        let allPassed = Progress(passed: [.privacy: .continued, .gatekeeper: .continued, .access: .skipped, .start: .continued])
        #expect(allPassed.destination(loggedIn: true) == .onboarding(.start))
    }

    @Test func finishedOpensTheMainWindow() {
        #expect(Progress(finished: true).destination(loggedIn: true) == .main)
    }

    @Test func notLoggedInBeatsFinished() {
        let loggedOut = Progress(passed: [.welcome: .continued, .login: .continued], finished: true)
        #expect(loggedOut.destination(loggedIn: false) == .onboarding(.login))
    }

    /// Logged in is what latch's `login` says: a Mac latch reports signed
    /// out opens onboarding at Log in, though its setup was finished.
    @MainActor @Test func aSignedOutMacOpensOnboardingAtLogIn() async {
        let client = ScriptedClient { _ in nil }
        client.status = Fixtures.loggedOut
        let store = ProgressStore(memory: .init(), stateDir: client.stateDir)
        store.save(Progress(passed: [.welcome: .continued, .login: .continued], finished: true))
        let signedOut = AppModel(client: client, store: store, still: true)
        await signedOut.resumeOnboarding()
        #expect(signedOut.onboarding?.step == .login)
        client.status = Fixtures.serving
        let signedIn = AppModel(client: client, store: store, still: true)
        await signedIn.resumeOnboarding()
        #expect(signedIn.onboarding == nil)
    }

    @Test func setUpAgainWalksEveryScreen() {
        let all = Progress(passed: [.welcome: .continued, .login: .continued, .privacy: .continued, .gatekeeper: .continued, .access: .skipped,
                                    .start: .continued], finished: true)
        let again = all.settingUpAgain()
        #expect(again.destination(loggedIn: true) == .onboarding(.welcome))
        #expect(again.passed.isEmpty)
        #expect(!again.finished)
        // Quit midway through: the next launch carries on from there.
        var midway = again
        for step in [Step.welcome, .login, .privacy, .gatekeeper] { midway.passed[step] = .continued }
        #expect(midway.destination(loggedIn: true) == .onboarding(.access))
    }

    @Test func progressIsKeptPerStateFolder() {
        let memory = ProgressStore.Memory()
        let home = ProgressStore(memory: memory, stateDir: "/Users/me/.latch")
        let dev = ProgressStore(memory: memory, stateDir: "/Users/me/dev/.dev/state")
        let progress = Progress(passed: [.welcome: .continued, .access: .skipped], finished: true)
        home.save(progress)
        #expect(home.load() == progress)
        #expect(dev.load() == Progress())
    }
}

struct DecodingTests {
    @Test func loginEventsDecodeAsLatchPrintsThem() throws {
        let code: LoginLine = try Fixtures.decode(Fixtures.code)
        guard case let .code(login) = code.event else { Issue.record("not a code"); return }
        #expect(login.code == "JFO3S")
        #expect(login.smsto == "SMSTO:+15550000001:JFO3S")
        #expect(login.expiresAt == nil)
        let verified: LoginLine = try Fixtures.decode(#"{"type":"verified","peer":{"name":"studio","key":"d9438ef1","kind":"device"}}"#)
        #expect(verified.event == .verified(name: "studio"))
        let error: LoginLine = try Fixtures.decode(#"{"type":"error","error":{"code":"code_expired","message":"the code expired"}}"#)
        #expect(error.event == .error(LatchFailure(code: "code_expired", message: "the code expired")))
    }

    @Test func aLoginSkipsHelloAndEventsItDoesNotKnow() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let latch = folder.appending(path: "latch")
        let lines = [#"{"type":"hello","schema":1}"#, Fixtures.code, #"{"type":"progress","step":"texted"}"#,
                     #"{"type":"verified","peer":{"name":"studio"}}"#]
        try ("#!/bin/sh\ncat <<'EOF'\n" + lines.joined(separator: "\n") + "\nEOF\n").write(to: latch, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: latch.path)
        var events: [LoginEvent] = []
        for try await event in LiveLatchClient(executable: latch, stateDir: folder.path).login(name: nil, replace: false) {
            events.append(event)
        }
        #expect(events.count == 2)
        guard case .code = events.first else { Issue.record("not a code first"); return }
        #expect(events.last == .verified(name: "studio"))
    }

    @Test func localStatusDecodes() throws {
        let serving: LocalStatus = try Fixtures.decode(Fixtures.serving)
        #expect(serving.loggedInAs == "studio")
        #expect(serving.thisMachine.hosting.state == "serving")
        let blocked: LocalStatus = try Fixtures.decode(Fixtures.otherVersion)
        #expect(blocked.thisMachine.hosting.blocked?.code == "other_version")
        let loggedOut: LocalStatus = try Fixtures.decode(Fixtures.loggedOut)
        #expect(loggedOut.login == nil && loggedOut.loggedInAs == nil)
    }

    @Test func timestampsKeepUpToMilliseconds() {
        #expect(LatchJSON.parseTimestamp("2026-10-22T22:05:50.582906Z") != nil)
        #expect(LatchJSON.parseTimestamp("2026-10-22T23:59:00Z") != nil)
    }
}

@MainActor
struct OnboardingFlowTests {
    private func gatekeeper(_ client: ScriptedClient) -> Onboarding {
        AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true).stage(.gatekeeper)
    }

    /// The gatekeeper screen only explains: Continue goes to Grant access,
    /// and onboarding leaves this Mac's device rule as it was (never
    /// answered, nothing denied) until it's set in Rules.
    @Test func theGatekeeperScreenSavesNoRule() async {
        let client = ScriptedClient { _ in nil }
        let flow = gatekeeper(client)
        #expect(flow.primaryTitle == "Continue")
        flow.primary()
        #expect(flow.step == .access)
        #expect(client.saved.isEmpty)
    }

    /// Start Plow starts the host, sets the login item as its switch
    /// says, and finishes onboarding.
    @Test func startPlowSetsTheLoginItemAsItsSwitchSays() async {
        let app = AppModel(client: FakeLatchClient(status: Fixtures.stopped), store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        var loginItem: [Bool] = []
        app.setLoginItem = { loginItem.append($0) }
        let flow = app.stage(.start)
        #expect(flow.primaryTitle == "Start Plow")
        flow.startAtLogin = false
        await flow.startLatch(texting: nil)
        #expect(loginItem == [false])
        #expect(flow.progress.finished)
        let again = app.stage(.start)
        await again.startLatch(texting: nil)
        #expect(loginItem == [false, true])
    }

    /// A press after the connections read answered starts a stopped host
    /// as latch says at the press, not as that earlier read did: its host
    /// flags may have changed since.
    @Test func startReadsAgainToStartTheHost() async {
        let client = ScriptedClient { _ in nil }
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.setLoginItem = { _ in }
        await app.refreshStatus()
        let flow = app.stage(.start)
        flow.readConnections()
        flow.primary()
        await waitUntil { flow.progress.finished }
        #expect(client.looked == 2)
        #expect(client.performed == [["serve", "-d", "--again"]])
    }

    /// macOS may register the login item yet hold it for the person to
    /// allow in Login Items: Start still finishes, says nothing about it,
    /// and leaves it registered so Login Items lists it.
    @Test func startFinishesWhileTheLoginItemAwaitsApproval() async {
        let app = AppModel(client: FakeLatchClient(status: Fixtures.stopped), store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        var status = SMAppService.Status.notRegistered
        var calls: [String] = []
        app.setLoginItem = { on in
            try LoginItem.set(on, status: { status }, register: { calls.append("register"); status = .requiresApproval },
                              unregister: { calls.append("unregister") })
        }
        let flow = app.stage(.start)
        flow.startAtLogin = true
        await flow.startLatch(texting: nil)
        #expect(flow.progress.finished)
        #expect(flow.startError == nil)
        // Left registered: Login Items lists it only while it is.
        #expect(calls == ["register"] && status == .requiresApproval)
        // Asked again before it's allowed: nothing re-registered.
        try? LoginItem.set(true, status: { status }, register: { calls.append("register") }, unregister: {})
        #expect(calls == ["register"])
    }

    /// Starting the host can take most of a minute: the button shows a
    /// spinner for as long as it does.
    @Test func startShowsASpinnerWhileTheHostStarts() async {
        let app = AppModel(client: FakeLatchClient(status: Fixtures.stopped), still: true)
        let flow = app.stage(.start)
        let button = NSHostingView(rootView: OnboardingPrimaryButton(flow: flow))
        func shown() -> Bool { button.layoutSubtreeIfNeeded(); return views(in: button).contains { $0 is NSProgressIndicator } }
        #expect(!shown())
        flow.starting = true
        await waitUntil(within: .seconds(10), shown)
        flow.starting = false
        await waitUntil(within: .seconds(10)) { !shown() }
    }

    /// Registering can also refuse outright while macOS waits for approval:
    /// that's the same wait, not a failure.
    @Test func aRegistrationRefusedForApprovalIsNotAFailure() {
        var status = SMAppService.Status.notRegistered
        struct Refused: Error {}
        #expect(throws: Never.self) {
            try LoginItem.set(true, status: { status }, register: { status = .requiresApproval; throw Refused() }, unregister: {})
        }
        status = .notRegistered
        #expect(throws: Refused.self) {
            try LoginItem.set(true, status: { status }, register: { throw Refused() }, unregister: {})
        }
    }

    /// Waiting for approval counts as on, so Set up again's switch starts
    /// on and finishing leaves the waiting item registered.
    @Test func aLoginItemAwaitingApprovalIsOn() {
        #expect(LoginItem.isOn(.enabled) && LoginItem.isOn(.requiresApproval))
        #expect(!LoginItem.isOn(.notRegistered) && !LoginItem.isOn(.notFound))
        var unregistered = false
        try? LoginItem.set(LoginItem.isOn(.requiresApproval), status: { .requiresApproval },
                           register: {}, unregister: { unregistered = true })
        #expect(!unregistered)
    }

    @Test func googleNotConnectedCarriesLatchsConnectURL() throws {
        struct Line: Decodable { var error: LatchFailure }
        let json = #"{"error":{"code":"google_not_connected","message":"connect Google in Plow","connect_url":"https://plow.co/connect/google"}}"#
        let line = try LatchJSON.decoder.decode(Line.self, from: Data(json.utf8))
        #expect(line.error.connectUrl == URL(string: "https://plow.co/connect/google"))
    }

    @Test func onlyMissingAccessIsAccessNeeded() {
        #expect(Onboarding.Check.needed("Waiting for access").isNeeded)
        #expect(!Onboarding.Check.failed(.unreachable("the Messages reader is missing")).isNeeded)
    }
}

/// The Full Disk Access helper, as calls made to it.
final class FakeGuide: GrantGuide {
    private(set) var calls: [String] = []
    func granted() { calls.append("granted") }
    func stop() { calls.append("stop") }
}

/// A latch whose `plugins enable` answers as a test says and counts its
/// calls. A call answers at once unless the test holds it (`holds`): the
/// nth `enable N`, the nth `look N` of `setup --status`, `save` of
/// `rules set`, or a command it performs, by its
/// words (`settings set --keep-awake on`).
final class ScriptedClient: LatchClient, @unchecked Sendable {
    let stateDir = "/Users/me/.latch"
    var status = Fixtures.stopped
    private(set) var stopped = 0
    /// The setup steps run, as `setup --status` gave them.
    private(set) var performed: [[String]] = []
    /// Connectors `setup --status` says are on, and whose setup failed.
    var connectorsOn: [String] = []
    var connectorsBlocked: [String] = []
    /// Names `login --events --name` was given.
    private(set) var loginNames: [String?] = []
    /// Whether each login was given `--replace`.
    private(set) var replaced: [Bool] = []
    /// How `login --events` ends.
    var loginEvents: [LoginEvent] = []
    let enableAnswer: @Sendable (String) throws -> GoogleEnabled?
    private(set) var enabled: [String] = []
    var holds: [String: Gate] = [:]

    init(enable: @escaping @Sendable (String) throws -> GoogleEnabled?) {
        self.enableAnswer = enable
    }

    private func held(_ call: String) async {
        await holds[call]?.wait()
    }

    /// The number of `status --local` reads.
    private(set) var statusReads = 0
    /// `status --local`, held while the test holds `status`, or
    /// `status <n>` for the nth read alone.
    func localStatus() async throws -> LocalStatus {
        statusReads += 1
        let read = statusReads
        await held("status")
        await held("status \(read)")
        try Task.checkCancellation()
        return try Fixtures.decode(status)
    }
    func accountStatus() async throws -> AccountStatus { try Fixtures.decode(Fixtures.studioHosts) }
    func vaultList(host: String?) async throws -> VaultList { try Fixtures.decode(#"{"items":[]}"#) }
    /// What `status --local --follow` sends, then it stays open; nil ends it at once.
    var followed: [String]?
    func statusFollow() -> AsyncThrowingStream<LocalStatus, Error> {
        AsyncThrowingStream { continuation in
            guard let followed else { return continuation.finish() }
            for line in followed { if let status = try? Fixtures.decode(line) as LocalStatus { continuation.yield(status) } }
        }
    }
    func audit(host: String?, before: String?) async throws -> AuditPage { AuditPage(records: [], hasOlder: false) }
    func auditFollow(host: String?, after: String?, last: Int?) -> AsyncThrowingStream<AuditLine, Error> { AsyncThrowingStream { $0.finish() } }
    func login(name: String?, replace: Bool) -> AsyncThrowingStream<LoginEvent, Error> {
        loginNames.append(name)
        replaced.append(replace)
        let events = loginEvents
        return AsyncThrowingStream { continuation in
            for event in events { continuation.yield(event) }
            continuation.finish()
        }
    }
    /// The Google and host steps `setup --status` gives, when not the default.
    var google: String?
    var host: String?
    /// How many times `setup --status` was read.
    private(set) var looked = 0
    func setupStatus() async throws -> SetupStatus {
        looked += 1
        await held("look \(looked)")
        let setup = host.map { Fixtures.setup(on: connectorsOn, google: google, host: $0) } ?? Fixtures.setup(on: connectorsOn, google: google)
        return try Fixtures.decode(setup)
    }
    /// What `--check-access` says of Full Disk Access.
    var access: String?
    func setupStatusCheckingAccess() async throws -> SetupStatus {
        try Fixtures.decode(Fixtures.setup(on: connectorsOn, blocked: connectorsBlocked, google: google, access: access))
    }
    func rulesShow(host: String?) async throws -> RulesShow { try Fixtures.decode(#"{"agents":{},"device_rule":null}"#) }
    /// The device rules `rules set` was asked to save.
    func rulesSet(_ text: String, host: String?, revision: String?) async throws { saved.append(text) }
    private(set) var saved: [String] = []
    /// How a setup step (`serve -d`) fails, if it does.
    var serveFailure: LatchFailure?
    func perform(_ args: [String]) async throws {
        performed.append(args)
        await held(args.joined(separator: " "))
        if let serveFailure { throw LatchError.failed(serveFailure) }
    }
    func stop() async throws {
        stopped += 1
        status = Fixtures.stopped
    }
    func enable(_ plugin: String) async throws -> GoogleEnabled? {
        enabled.append(plugin)
        await held("enable \(enabled.count)")
        return try enableAnswer(plugin)
    }
}

@MainActor
struct ClosingTests {
    /// Off the main actor, which the suite's other tests keep busy: the
    /// time is latch stopping, not this test waiting its turn.
    @Test nonisolated func cancellingARunStopsLatch() async throws {
        let started = FileManager.default.temporaryDirectory.appending(path: "started-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: started) }
        let process = LatchProcess(executable: URL(filePath: "/bin/sh"), arguments: ["-c", "touch '\(started.path)'; exec sleep 30"])
        let run = Task { try await process.output() }
        // Running, not merely asked to start.
        await waitUntil { FileManager.default.fileExists(atPath: started.path) }
        let cancelled = ContinuousClock.now
        run.cancel()
        let result = await run.result
        #expect(throws: CancellationError.self) { try result.get() }
        #expect(ContinuousClock.now - cancelled < .seconds(3))
    }

    @Test func leavingContactsAndMessagesStopsItsChecks() async throws {
        let client = ScriptedClient { _ in throw LatchError.failed(notGranted) }
        let reply = Gate()
        client.holds["enable 1"] = reply
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        var opened: [URL] = []
        app.open = { opened.append($0) }
        app.guideGrant = { opened.append($0); return FakeGuide() }
        let flow = app.stage(.access)
        flow.requestAccess()
        await waitUntil { client.enabled == ["messages"] }
        let checks = flow.accessTask
        flow.primary()
        // Messages' refusal arrives after the screen went.
        reply.open()
        await checks?.value
        #expect(flow.step == .start)
        #expect(opened.isEmpty)
        #expect(flow.messages == .unknown)
        #expect(client.enabled == ["messages"])
    }

    @Test func theHelperFloatsUntilAccessLands() async throws {
        let calls = Mutex(0)
        let client = ScriptedClient { _ in
            // Messages and Contacts both wait for the grant once, then have it.
            if calls.withLock({ $0 += 1; return $0 }) <= 2 { throw LatchError.failed(notGranted) }
            return nil
        }
        // The next check's first answer waits for the test.
        let granted = Gate()
        client.holds["enable 3"] = granted
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        var opened: [URL] = []
        app.open = { opened.append($0) }
        let guide = FakeGuide()
        var guided: [URL] = []
        app.guideGrant = { guided.append($0); return guide }
        let flow = app.stage(.access)
        flow.accessRecheck = .zero
        flow.requestAccess()
        await waitUntil { client.enabled.count == 3 }
        #expect(flow.messages.isNeeded && flow.contacts.isNeeded)
        #expect(opened == [URL(string: notGranted.settings!)!])
        #expect(guided == [URL(filePath: "/Applications/Plow.app")])
        #expect(guide.calls.isEmpty)
        granted.open()
        await flow.accessTask?.value
        #expect(flow.accessDone)
        #expect(guide.calls == ["granted"])
        // Leaving afterwards stops it at once, granted or not.
        flow.next()
        #expect(guide.calls == ["granted", "stop"])
    }

    @Test func leavingContactsAndMessagesTakesTheHelperAway() async throws {
        let client = ScriptedClient { _ in throw LatchError.failed(notGranted) }
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.open = { _ in }
        let guide = FakeGuide()
        app.guideGrant = { _ in guide }
        let flow = app.stage(.access)
        flow.requestAccess()
        await waitUntil { flow.messages.isNeeded && flow.contacts.isNeeded }
        let checks = flow.accessTask
        flow.back()
        #expect(guide.calls == ["stop"])
        // The checks end too, and their ending stops it again, never "granted".
        await checks?.value
        #expect(guide.calls == ["stop", "stop"])
    }

    @Test func aRerunShowsTheLoginItemAsItIs() {
        let app = AppModel(client: FakeLatchClient(), store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.loginItemIsOn = { false }
        #expect(app.stage(.start, progress: Progress(rerun: true)).startAtLogin == false)
        #expect(app.stage(.start, progress: Progress()).startAtLogin == true)
        app.loginItemIsOn = { true }
        #expect(app.stage(.start, progress: Progress(rerun: true)).startAtLogin == true)
        #expect(Progress().settingUpAgain().rerun)
    }

    @Test func aLaunchOnAnotherStateFolderLeavesTheLoginItemAlone() async {
        // The login item starts the default state folder only.
        let app = AppModel(client: FakeLatchClient(), store: ProgressStore(memory: .init(), stateDir: "/tmp/dev-state"), still: true,
                           loginItemOffered: false)
        var set: [Bool] = []
        app.setLoginItem = { set.append($0) }
        app.loginItemIsOn = { true }
        let flow = app.stage(.start, progress: Progress(rerun: true))
        #expect(!flow.startAtLogin)
        await flow.startLatch(texting: nil)
        #expect(set.isEmpty)
    }

    /// Contacts & Messages refused for want of Full Disk Access, on a host
    /// this Mac runs in the background or in a terminal (`attached`), and
    /// checked once: both wait for access until `granted` says so.
    private func accessFlow(attached: Bool, granted: @escaping @Sendable () -> Bool = { false }) async -> (ScriptedClient, AppModel, Onboarding) {
        let notGranted = LatchFailure(code: "needs_setup", message: "no Full Disk Access; restart the host",
                                      grant: "/Applications/Plow.app", settings: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        let client = ScriptedClient { _ in
            if granted() { return nil }
            throw LatchError.failed(notGranted)
        }
        client.status = attached ? Fixtures.servingAttached : Fixtures.serving
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.open = { _ in }
        app.guideGrant = { _ in FakeGuide() }
        await app.refreshStatus()
        let flow = app.stage(.access)
        flow.checkAccess()
        await waitUntil { flow.messages.isNeeded && flow.contacts.isNeeded }
        return (client, app, flow)
    }

    @Test func aBackgroundHostRestartsOnlyWhenAsked() async throws {
        let (client, _, flow) = await accessFlow(attached: false)
        #expect(flow.backgroundHostNeedsRestart)
        #expect(!flow.terminalHostNeedsRestart)
        // Never by itself: only the person's Restart Latch stops and starts it.
        #expect(client.stopped == 0 && client.performed.isEmpty)
        await flow.restartLatch()
        #expect(client.stopped == 1)
        #expect(client.performed == [["serve", "-d", "--again"]])
        await waitUntil { client.enabled.count >= 4 }
        #expect(client.enabled == ["messages", "contacts", "messages", "contacts"])
    }

    /// Granted in System Settings, then both readers on: the Full Disk
    /// Access row reads latch's answer again, whether System Settings was
    /// opened or the readers were only checked.
    @Test(arguments: [true, false])
    func grantingAccessShowsOnItsRow(opened: Bool) async {
        let client = ScriptedClient { _ in nil }
        client.access = "not_granted"
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.access)
        await flow.accessAppeared()
        #expect(flow.fullDiskAccess == "not_granted")
        client.access = "granted"
        if opened { flow.requestAccess() } else { flow.checkAccess() }
        await waitUntil { flow.accessDone && flow.fullDiskAccess == "granted" }
        #expect(flow.fullDiskAccess == "granted")
    }

    @Test func aTerminalHostIsLeftToLatchsWords() async {
        let (client, _, flow) = await accessFlow(attached: true)
        #expect(flow.terminalHostNeedsRestart)
        #expect(!flow.backgroundHostNeedsRestart)
        #expect(client.stopped == 0)
    }

    /// Connect: both connections are optional, so Continue always moves
    /// on; with both on it continues, otherwise it is recorded as skipped.
    @Test func continueMovesOnWithOrWithoutConnections() async {
        let client = ScriptedClient { _ in nil }
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        for state: Onboarding.Google in [.checking, .notConnected, .waiting, .unreachable, .failed(Onboarding.couldNotCheck)] {
            let flow = app.stage(.access)
            flow.google = state
            #expect(flow.primaryTitle == "Continue")
            #expect(flow.primaryEnabled)
            flow.primary()
            #expect(flow.step == .start)
            #expect(flow.progress.passed[.access] == .skipped)
        }
        let connected = app.stage(.access)
        connected.messages = .done
        connected.contacts = .done
        connected.google = .connected
        #expect(connected.stepDone)
        connected.primary()
        #expect(connected.step == .start)
        #expect(connected.progress.passed[.access] == .continued)
    }

    /// Back goes to the screen before, from Sign in on.
    @Test func backOnEveryScreen() {
        let order: [Step] = [.welcome, .login, .privacy, .gatekeeper, .access, .start]
        #expect(Step.allCases == order)
        let app = AppModel(client: ScriptedClient { _ in nil }, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        for (index, step) in order.enumerated() {
            let back = app.stage(step)
            back.back()
            #expect(back.step == (index > 0 ? order[index - 1] : step), "Back from \(step)")
        }
    }

    @Test func googleTurnsOnOnceAnAccountIsConnected() async {
        let client = ScriptedClient { _ in GoogleEnabled(accounts: ["testuser@plow.test"]) }
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.open = { Issue.record("opened \($0)") }

        client.google = Fixtures.googleNotConnected
        let notConnected = app.stage(.access)
        await notConnected.checkGoogle()
        #expect(notConnected.google == .notConnected)

        client.google = Fixtures.googleUnreachable
        let unreachable = app.stage(.access)
        await unreachable.checkGoogle()
        #expect(unreachable.google == .unreachable)
        #expect(client.enabled.isEmpty)

        // Connected in Plow, off here: on with no press.
        client.google = Fixtures.googleConnectedOff
        let off = app.stage(.access)
        await off.checkGoogle()
        #expect(off.google == .connected)
        #expect(off.googleAccounts.accounts == ["testuser@plow.test"])
        #expect(client.enabled == ["google"])

        // Already on: nothing to run.
        client.google = Fixtures.googleOn
        let on = app.stage(.access, progress: Progress(rerun: true))
        await on.checkGoogle()
        #expect(on.google == .connected)
        #expect(client.enabled == ["google"])

        // Turned on once, then disconnected in Plow: not connected.
        client.google = #"{"step":"google","state":"needed","reason":"Google is not connected in Plow.","args":null,"enabled":true,"ready":false,"accounts":[],"connect_url":"http://localhost:3000/connections"}"#
        let disconnected = app.stage(.access, progress: Progress(rerun: true))
        await disconnected.checkGoogle()
        #expect(disconnected.google == .notConnected)
    }

    @Test func aCheckStillAnsweringWhenGoogleIsSkippedTurnsNothingOn() async {
        let client = ScriptedClient { _ in GoogleEnabled(accounts: ["testuser@plow.test"]) }
        client.google = Fixtures.googleConnectedOff
        let look = Gate()
        client.holds["look 1"] = look
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.access)
        flow.google = .unreachable
        // Try again, then Continue before latch answers.
        let check = Task { await flow.checkGoogle() }
        await waitUntil { client.looked == 1 }
        flow.primary()
        look.open()
        await check.value
        #expect(flow.step == .start)
        #expect(client.enabled.isEmpty)
    }

    @Test func leavingGoogleStopsTryAgain() async {
        let client = ScriptedClient { _ in GoogleEnabled(accounts: ["testuser@plow.test"]) }
        client.google = Fixtures.googleConnectedOff
        let look = Gate()
        client.holds["look 1"] = look
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.access)
        flow.google = .unreachable
        flow.recheckGoogle()
        await waitUntil { client.looked == 1 }
        let check = flow.googleCheck
        flow.back()
        // latch answers after the screen went.
        look.open()
        await check?.value
        #expect(flow.step == .gatekeeper)
        #expect(client.enabled.isEmpty)
        // Elsewhere, a return to the app checks nothing.
        flow.recheckGoogle()
        #expect(client.looked == 1)
    }

    @Test func comingBackChecksAGoogleAlreadyOn() async {
        let client = ScriptedClient { _ in nil }
        client.google = Fixtures.googleOn
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.access)
        await flow.checkGoogle()
        #expect(flow.google == .connected)
        // Disconnected in Plow meanwhile; the app comes back to the front.
        client.google = #"{"step":"google","state":"needed","reason":"Google is not connected in Plow.","args":null,"enabled":true,"ready":false,"accounts":[],"connect_url":"http://localhost:3000/connections"}"#
        flow.recheckGoogle()
        #expect(flow.google == .connected)
        await waitUntil { flow.google == .notConnected }
        #expect(flow.google == .notConnected)
    }

    @Test func googleProblemsAreSaidPlainly() async {
        let answers: [(String, Onboarding.Google)] = [
            ("plow_unreachable", .unreachable),
            ("gog_not_configured", .failed(Onboarding.toolsMissing)),
            ("google_needs_sign_in", .notConnected),
            ("something_new", .failed(Onboarding.couldNotCheck)),
        ]
        for (code, shown) in answers {
            let refusal = LatchFailure(code: code, message: "could not reach Plow at http://127.0.0.1:9; run `latch plugins enable google`")
            let client = ScriptedClient { _ in throw LatchError.failed(refusal) }
            client.google = Fixtures.googleConnectedOff
            let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
            let flow = app.stage(.access)
            await flow.checkGoogle()
            #expect(flow.google == shown)
            if case let .failed(why) = flow.google {
                #expect(!why.contains("latch ") && !why.contains("http") && !why.contains("`"))
            }
        }
    }

    /// Full Disk Access already granted: arriving turns Messages and
    /// Contacts on, with no press and no trip to System Settings. Until
    /// both answer the card waits, and Continue then would skip.
    @Test func accessAlreadyGrantedTurnsOnWithoutSystemSettings() async {
        let client = ScriptedClient { _ in nil }
        client.access = "granted"
        client.holds["enable 1"] = Gate()
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.open = { Issue.record("opened \($0)") }
        let flow = app.stage(.access)
        await flow.accessAppeared()
        await waitUntil { flow.messages == .checking }
        #expect(flow.accessGranted && !flow.accessOn && flow.messagesStatus == "Waiting for access")
        client.holds["enable 1"]?.open()
        await waitUntil { flow.accessDone }
        #expect(flow.accessOn && flow.messagesStatus == "Enabled")
        #expect(client.enabled == ["messages", "contacts"])
    }

    /// Connect on Set up again, Full Disk Access granted; nothing may open.
    private func rerunAccessFlow(_ client: ScriptedClient) -> Onboarding {
        client.access = "granted"
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: client.stateDir), still: true)
        app.open = { Issue.record("opened \($0)") }
        return app.stage(.access, progress: Progress(rerun: true))
    }

    /// Set up again, Full Disk Access still granted: arriving turns on
    /// nothing turned off here, and the card never says access is off while
    /// a connector is on.
    /// - Both off: a new install's card before the grant; Grant access turns
    ///   them on, opening neither System Settings nor its helper.
    /// - Contacts off: Enabled, as Messages is; Contacts stays off.
    /// - Both on: Enabled.
    @Test(arguments: [[String](), ["messages"], ["messages", "contacts"]])
    func settingUpAgainTurnsOnAccessOnlyOnThePress(stillOn: [String]) async {
        let client = ScriptedClient { _ in nil }
        client.connectorsOn = stillOn
        let flow = rerunAccessFlow(client)
        var helped: [URL] = []
        flow.app.guideGrant = { helped.append($0); return FakeGuide() }
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(client.enabled.isEmpty && flow.accessGranted)
        guard stillOn.isEmpty else {
            #expect(flow.accessOn && flow.accessShownGranted && flow.messagesStatus == "Enabled")
            return
        }
        #expect(!flow.accessShownGranted && !flow.accessOn && flow.messagesStatus == "Not enabled")
        flow.requestAccess()
        await flow.accessTask?.value
        #expect(client.enabled == ["messages", "contacts"])
        #expect(flow.accessShownGranted && flow.accessOn && flow.messagesStatus == "Enabled")
        #expect(helped.isEmpty)
    }

    /// Set up again, Grant access pressed before Connect's own read answers:
    /// that late read, still saying both are off, neither holds them off
    /// again nor stops the press, which turns both on.
    @Test func aPressBeforeTheArrivalReadTurnsBothOn() async {
        let client = ScriptedClient { _ in nil }
        let first = Gate()
        client.holds["enable 1"] = first
        let flow = rerunAccessFlow(client)
        flow.requestAccess()
        let press = flow.accessTask
        await waitUntil { client.enabled.count == 1 }
        await flow.accessAppeared()
        #expect(!flow.accessOn && flow.messagesStatus == "Waiting for access")
        first.open()
        await press?.value
        #expect(Set(client.enabled) == ["messages", "contacts"])
        #expect(flow.accessDone && flow.accessOn && flow.messagesStatus == "Enabled")
    }

    /// Set up again with both off, then Messages turned on elsewhere (the
    /// CLI), then off again: coming back to Connect shows each as latch says,
    /// and turns on nothing.
    @Test func settingUpAgainShowsAConnectorTurnedOnOrOffElsewhere() async {
        let client = ScriptedClient { _ in nil }
        let flow = rerunAccessFlow(client)
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(!flow.accessOn && flow.messagesStatus == "Not enabled")
        client.connectorsOn = ["messages"]
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(flow.messages == .done && flow.contacts == .heldOff)
        #expect(flow.accessOn && flow.accessShownGranted && flow.messagesStatus == "Enabled")
        client.connectorsOn = []
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(flow.messages == .heldOff && !flow.accessOn && flow.messagesStatus == "Not enabled")
        #expect(client.enabled.isEmpty)
    }

    /// Set up again with no address book: Grant access turns Messages on and
    /// Contacts can't, which latch saves as needing setup (`blocked`).
    /// Coming back to Connect keeps that outcome, asking Contacts again.
    /// Turned off through the CLI meanwhile (`needed`), Contacts is held off
    /// instead: not asked again, even once an address book exists.
    @Test(arguments: [false, true])
    func settingUpAgainWithNoAddressBookKeepsItsOutcomeOnBack(turnedOff: Bool) async {
        let addressBook = Mutex(false)
        let client = ScriptedClient { plugin in
            guard plugin == "contacts", !addressBook.withLock({ $0 }) else { return nil }
            throw LatchError.failed(LatchFailure(code: "contacts_unavailable", message: "no address book on this Mac"))
        }
        let flow = rerunAccessFlow(client)
        await flow.accessAppeared()
        await flow.accessTask?.value
        flow.requestAccess()
        await flow.accessTask?.value
        #expect(flow.accessOn && Set(client.enabled) == ["messages", "contacts"])
        let asked = client.enabled.count
        client.connectorsOn = ["messages"]
        client.connectorsBlocked = turnedOff ? [] : ["contacts"]
        addressBook.withLock { $0 = turnedOff }
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(flow.accessOn && flow.messagesStatus == "Enabled")
        #expect(Array(client.enabled.dropFirst(asked)) == (turnedOff ? [] : ["contacts"]))
        #expect((flow.contacts == .heldOff) == turnedOff)
    }

    /// Set up again, host stopped: Grant access pressed, Continue while Full
    /// Disk Access is pending, Messages turned off through the CLI, access
    /// granted, then back to Connect. Messages is held off, not turned back
    /// on; Contacts, still blocked by the press's failed setup, is asked again.
    @Test func settingUpAgainHoldsOffWhatWasTurnedOffWhileWaitingForAccess() async {
        let granted = Mutex(false)
        let client = ScriptedClient { _ in
            guard granted.withLock({ $0 }) else { throw LatchError.failed(notGranted) }
            return nil
        }
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: client.stateDir), still: true)
        app.open = { _ in }
        app.guideGrant = { _ in FakeGuide() }
        let flow = app.stage(.access, progress: Progress(rerun: true))
        await flow.accessAppeared()
        flow.requestAccess()
        await waitUntil { flow.messages.isNeeded && flow.contacts.isNeeded }
        client.connectorsBlocked = ["messages", "contacts"]
        flow.primary()
        #expect(flow.step == .start)
        client.connectorsBlocked = ["contacts"]
        granted.withLock { $0 = true }
        client.access = "granted"
        let asked = client.enabled.count
        flow.back()
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(flow.messages == .heldOff && flow.contacts == .done)
        #expect(Array(client.enabled.dropFirst(asked)) == ["contacts"])
    }

    /// Full Disk Access granted is all Messages & contacts needs: the card
    /// shows as on even where Contacts can't turn on (no address book), and
    /// leaving Connect with Google on is continuing.
    @Test func grantedAccessShowsAsOnWithoutAnAddressBook() async {
        let app = AppModel(client: FakeLatchClient(status: Fixtures.stopped), still: true)
        await app.refreshStatus()
        let flow = app.stage(.access)
        flow.messages = .done
        flow.contacts = .failed(LatchError.failed(LatchFailure(code: "contacts_unavailable", message: "no address book on this Mac")))
        #expect(!flow.accessOn)
        flow.fullDiskAccess = "granted"
        #expect(flow.accessOn && !flow.accessDone)
        // Still turning Contacts on: not yet, and leaving now is skipping.
        flow.contacts = .checking
        flow.google = .connected
        #expect(!flow.accessOn && !flow.stepDone)
        #expect(flow.messagesStatus == "Waiting for access")
        flow.contacts = .failed(LatchError.failed(LatchFailure(code: "contacts_unavailable", message: "no address book on this Mac")))
        #expect(flow.stepDone)
    }

    /// Granted, but the host must restart to use it: not on, so the card
    /// keeps its Restart Plow; nor after a restart that failed.
    @Test(arguments: [false, true])
    func grantedAccessIsntOnWhileTheHostMustRestart(attached: Bool) async throws {
        let (_, _, flow) = await accessFlow(attached: attached)
        flow.fullDiskAccess = "granted"
        #expect(flow.backgroundHostNeedsRestart != attached && flow.terminalHostNeedsRestart == attached)
        #expect(!flow.accessOn && flow.messagesStatus == "Not enabled")
        flow.messages = .done; flow.contacts = .done
        #expect(flow.accessOn)
        flow.messages = .unknown; flow.contacts = .unknown
        flow.restartError = LatchError.failed(LatchFailure(code: "serve_failed", message: "the host did not answer"))
        #expect(!flow.accessOn)
    }

    @Test func arrivingAtAccessOnlyReadsWhatsOn() async throws {
        let client = ScriptedClient { _ in nil }
        client.connectorsOn = ["messages"]
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        app.open = { Issue.record("opened \($0)") }
        let flow = app.stage(.access)
        await flow.accessAppeared()
        await flow.accessTask?.value
        #expect(flow.messages == .done)
        #expect(flow.contacts == .unknown)
        // Full Disk Access not granted: looking turns nothing on.
        #expect(client.enabled.isEmpty)
    }

    @Test func aBlockedHostNeitherMovesOnNorSetsTheLoginItem() async {
        let client = ScriptedClient { _ in nil }
        client.host = #"{"step":"host","state":"blocked","reason":"a host from another latch version (pid 4242) holds this state folder; stop it with `kill 4242`, then start latch again","args":null}"#
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        var loginItem: [Bool] = []
        app.setLoginItem = { loginItem.append($0) }
        let flow = app.stage(.start)
        await flow.startLatch(texting: nil)
        #expect(flow.step == .start)
        #expect(loginItem.isEmpty)
        #expect(client.performed.isEmpty)
        #expect(flow.startError?.message == "Plow can't start on this Mac right now.")
        #expect(flow.startError?.details?.hasPrefix("a host from another latch version (pid 4242)") == true)
    }

    @Test func aTakenNameAsksForAnotherOrReplacesThatMachine() async throws {
        let line: LoginLine = try Fixtures.decode(#"{"type":"error","error":{"code":"conflict","message":"a machine named \"studio\" already exists","existing_name":"studio","last_seen_at":"2026-10-21T04:44:15Z"}}"#)
        let client = ScriptedClient { _ in nil }
        client.loginEvents = [try #require(line.event)]
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.login)
        flow.startLogin()
        let taken = Onboarding.Login.nameTaken(existing: "studio", lastSeen: LatchJSON.parseTimestamp("2026-10-21T04:44:15Z"))
        await waitUntil { flow.login == taken }
        #expect(flow.login == taken)
        client.loginEvents = [.verified(name: "studio-2")]
        flow.loginName = " studio-2 "
        flow.useAnotherName()
        await waitUntil { flow.login == .verified(name: "studio-2") }
        #expect(client.loginNames == [nil, "studio-2"])
        // Replacing is the person's choice, under the name that's taken.
        #expect(client.replaced == [false, false])
        client.loginEvents = [line.event!]
        flow.startLogin()
        await waitUntil { flow.login == taken }
        client.loginEvents = [.verified(name: "studio")]
        flow.replaceMachine()
        await waitUntil { flow.login == .verified(name: "studio") }
        #expect(client.loginNames.last == "studio")
        #expect(client.replaced == [false, false, false, true])
    }

    /// A sign-in made here moves on to Privacy by itself, with nothing to
    /// press meanwhile; Back from Privacy finds it signed in and stays, and
    /// a Mac signed in already stays too.
    @Test func aFreshSignInMovesOnByItself() async throws {
        let code: LoginCode = try Fixtures.decode(Fixtures.code)
        let client = ScriptedClient { _ in nil }
        client.loginEvents = [.code(code), .verified(name: "studio")]
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.login)
        flow.startLogin()
        await waitUntil { flow.login == .verified(name: "studio") }
        // Once the status is read, the check holds, then Privacy.
        await waitUntil { flow.advancing || flow.step == .privacy }
        await waitUntil { flow.step == .privacy }
        #expect(!flow.advancing)
        flow.back()
        #expect(flow.step == .login && flow.login == .verified(name: "studio") && !flow.advancing)
        #expect(flow.primaryEnabled)

        client.loginEvents = [.verified(name: "studio")]
        let already = app.stage(.login)
        already.startLogin()
        await waitUntil { already.login == .verified(name: "studio") }
        #expect(!already.advancing && already.step == .login)
    }

    /// A slow status read after signing in finishes before the flow moves
    /// on: moving on can't cut it short and leave the status logged out.
    @Test func aSlowStatusReadFinishesBeforeMovingOn() async throws {
        let code: LoginCode = try Fixtures.decode(Fixtures.code)
        let client = ScriptedClient { _ in nil }
        client.status = Fixtures.serving
        client.loginEvents = [.code(code), .verified(name: "studio")]
        let read = Gate()
        client.holds["status"] = read
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.login)
        flow.startLogin()
        await waitUntil { flow.login == .verified(name: "studio") }
        try await Task.sleep(for: .milliseconds(50))
        // Still reading: nothing has moved on to cut the read short, and
        // Continue waits.
        #expect(!flow.advancing && flow.step == .login)
        #expect(!flow.primaryEnabled)
        flow.primary()
        #expect(flow.step == .login)
        read.open()
        await waitUntil { flow.step == .privacy }
        #expect(app.status?.login != nil)
        #expect(app.statusError == nil)
    }

    /// Back during that read, then signing in again: the first read
    /// finishing late doesn't let Continue past the second.
    @Test func anEarlierSignInsLateReadDoesntEndANewOnesWait() async throws {
        let code: LoginCode = try Fixtures.decode(Fixtures.code)
        let client = ScriptedClient { _ in nil }
        client.status = Fixtures.serving
        client.loginEvents = [.code(code), .verified(name: "studio")]
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.login)
        let first = Gate(), second = Gate()
        let before = client.statusReads
        client.holds["status \(before + 1)"] = first
        client.holds["status \(before + 2)"] = second
        flow.startLogin()
        await waitUntil { client.statusReads == before + 1 }
        flow.back()
        flow.show(.login)
        flow.startLogin()
        await waitUntil { client.statusReads == before + 2 }
        first.open()
        try await Task.sleep(for: .milliseconds(50))
        #expect(flow.readingStatus)
        #expect(!flow.primaryEnabled)
        second.open()
        await waitUntil { flow.step == .privacy }
    }

    @Test func aRelaunchWithNoArgumentsKeepsTheStateFolder() throws {
        try withScratchDefaults { defaults in
            #expect(StateFolder.choose(given: "/Users/me/.latch", launched: .unnamed, defaults: defaults) == ("/Users/me/.latch", true))
            #expect(StateFolder.choose(given: "/tmp/dev", launched: .other, defaults: defaults) == ("/tmp/dev", false))
            // Quit & Reopen: no arguments, the same folder, and no login item.
            #expect(StateFolder.choose(given: "/Users/me/.latch", launched: .unnamed, defaults: defaults) == ("/tmp/dev", false))
            // Naming the default folder goes back to it for good.
            #expect(StateFolder.choose(given: "/Users/me/.latch", launched: .defaultFolder, defaults: defaults) == ("/Users/me/.latch", true))
            #expect(StateFolder.choose(given: "/Users/me/.latch", launched: .unnamed, defaults: defaults) == ("/Users/me/.latch", true))
        }
    }

    @Test func aFailedRestartSaysTheHostIsStoppedAndWhyAndRetries() async {
        let (client, app, flow) = await accessFlow(attached: false)
        client.serveFailure = LatchFailure(code: "serve_failed", message: "the host did not answer within 30 s; see serve.log")
        await flow.restartLatch()
        #expect(flow.restartError?.details == "the host did not answer within 30 s; see serve.log")
        #expect(app.status?.thisMachine.hosting.state == "stopped")
        // Try again: the host is stopped already, so it is only started.
        // While it starts, the failure stays up as Restarting…, and
        // granted access isn't on.
        client.serveFailure = nil
        flow.fullDiskAccess = "granted"
        let start = Gate()
        client.holds["serve -d --again"] = start
        let retry = Task { await flow.restartLatch() }
        await waitUntil { client.performed.count == 2 }
        #expect(flow.restarting && flow.restartError != nil && !flow.accessOn)
        start.open()
        await retry.value
        #expect(client.stopped == 1)
        #expect(client.performed == [["serve", "-d", "--again"], ["serve", "-d", "--again"]])
        #expect(flow.restartError == nil)
    }

    /// Try again after a restart that failed and left the host stopped:
    /// neither restart flag holds and the error is cleared, but the card
    /// isn't on until the restart has turned both on.
    @Test func grantedAccessIsntOnWhileRestarting() async {
        let app = AppModel(client: FakeLatchClient(status: Fixtures.stopped), still: true)
        await app.refreshStatus()
        let flow = app.stage(.access)
        flow.fullDiskAccess = "granted"
        flow.messages = .needed("Waiting for access"); flow.contacts = .needed("Waiting for access")
        #expect(!flow.backgroundHostNeedsRestart && !flow.terminalHostNeedsRestart)
        flow.restarting = true
        #expect(!flow.accessOn && flow.messagesStatus == "Not enabled")
        // Nor with both on: a restart running, or one that failed, holds.
        flow.messages = .done; flow.contacts = .done
        #expect(flow.accessDone && !flow.accessOn)
        flow.restarting = false
        flow.restartError = LatchError.failed(LatchFailure(code: "serve_failed", message: "the host did not answer"))
        #expect(!flow.accessOn && flow.messagesStatus == "Not enabled")
    }

    /// Restart Plow while the wait for access still runs: the wait stops,
    /// so it can't turn both on with no host meanwhile.
    @Test func restartingStopsTheWaitForAccess() async {
        nonisolated final class Grant: @unchecked Sendable { var on = false }
        let grant = Grant()
        let (client, _, flow) = await accessFlow(attached: false) { grant.on }
        flow.accessRecheck = .milliseconds(10)
        flow.requestAccess()
        await waitUntil { flow.waitingForAccess }
        let start = Gate()
        client.holds["serve -d --again"] = start
        let restart = Task { await flow.restartLatch() }
        await waitUntil { client.performed.count == 1 }
        #expect(flow.accessTask == nil)
        await waitUntil { !flow.waitingForAccess }
        let asked = client.enabled.count
        grant.on = true
        try? await Task.sleep(for: .milliseconds(100))
        #expect(client.enabled.count == asked && !flow.accessDone && !flow.accessOn)
        start.open()
        await restart.value
        await waitUntil { flow.accessDone }
        #expect(flow.accessOn)
    }

    @Test func checkAgainAfterATerminalRestartTurnsBothOn() async {
        nonisolated final class Grant: @unchecked Sendable { var on = false }
        let grant = Grant()
        let (client, _, flow) = await accessFlow(attached: true) { grant.on }
        #expect(flow.terminalHostNeedsRestart)
        // The person restarts latch in their terminal, then Check again.
        grant.on = true
        flow.checkAccess()
        await waitUntil { flow.accessDone }
        #expect(flow.accessDone)
        #expect(client.stopped == 0 && client.performed.isEmpty)
    }
}
