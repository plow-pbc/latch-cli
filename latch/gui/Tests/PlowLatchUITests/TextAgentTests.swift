import Foundation
import Testing
@testable import PlowLatchUI

/// Keep Plow ready offers to text an agent with a phone line: once Plow
/// starts, Messages opens through the app's opener, which a test holds, so
/// it never launches, with a starter by what is connected, unsent.
@MainActor
struct TextAgentTests {
    private func agent(_ name: String, number: String?, status: String? = nil, created: String) -> String {
        let line = number.map { #"{"name":null,"number":"\#($0)"}"# } ?? "null"
        let status = status.map { "\"\($0)\"" } ?? "null"
        return #"{"name":"\#(name)","uid":"\#(name)-uid","kind":"cloud","line":\#(line),"status":\#(status),"created_at":"\#(created)"}"#
    }

    private func start(_ agents: [String], client: FakeLatchClient? = nil) throws -> (Onboarding, () -> [URL]) {
        let memory = ProgressStore.Memory()
        let status = Fixtures.status(Fixtures.serving, plugins: Fixtures.studioPlugins)
        var client = client ?? FakeLatchClient()
        client.status = status
        let app = AppModel(client: client, store: ProgressStore(memory: memory, stateDir: "/Users/me/.latch"), still: true)
        var opened: [URL] = []
        app.open = { opened.append($0) }
        app.setLoginItem = { _ in }
        app.stage(status: try Fixtures.decode(status))
        app.stage(agents: try Fixtures.decode(#"{"agents":[\#(agents.joined(separator: ","))]}"#), standings: [:])
        return (app.stage(.start, progress: Progress()), { opened })
    }

    /// The button press, to its end.
    private func press(_ flow: Onboarding) async {
        flow.primary()
        await waitUntil { !flow.starting }
    }

    private static let scout = #"{"name":"scout","uid":"scout-uid","kind":"cloud","line":{"name":null,"number":"+15550000002"},"status":"active","created_at":"2026-10-23T05:37:45"}"#

    /// The button names the agent as its texts arrive: its line's name,
    /// else the agent's own.
    @Test func theButtonNamesTheAgentAsItsLineDoes() throws {
        let named = #"{"name":"openclaw-test2","uid":"a-uid","kind":"cloud","line":{"name":"Aspen","number":"+15550000002"},"status":"running","created_at":"2026-10-23T05:37:45"}"#
        let (flow, _) = try start([named])
        #expect(flow.primaryTitle == "Text Aspen")
    }

    @Test func anAgentWithALineIsTextedWithTheStarter() async throws {
        let (flow, opened) = try start([Self.scout])
        #expect(flow.primaryTitle == "Text scout")
        await press(flow)
        #expect(opened() == [URL(string: "sms:+15550000002?&body=Use%20Plow%20to%20say%20%22hello%20world%22%20out%20loud%20on%20my%20Mac.")!])
        // Texting finishes onboarding: the main window is up on coming back from Messages.
        #expect(flow.progress.finished)
    }

    /// A double press opens one draft: the first makes the button busy at once.
    @Test func aDoublePressOpensOneDraft() async throws {
        let (flow, opened) = try start([Self.scout])
        flow.primary()
        flow.primary()
        await waitUntil { !flow.starting }
        #expect(opened().count == 1)
    }

    /// Without latch's answer, the starter follows the cards as Text is
    /// pressed: Google on with an account that works, and Messages and
    /// Contacts both on.
    @Test(arguments: [
        (true, false, "What’s on my calendar tomorrow?"),
        (false, true, "What did I miss in my texts today?"),
        (true, true, "Help me get organized for tomorrow. What’s coming up, and what do I need to follow up on?"),
        (false, false, #"Use Plow to say "hello world" out loud on my Mac."#),
    ])
    func theStarterFollowsWhatCompleted(google: Bool, access: Bool, starter: String) async throws {
        let (flow, opened) = try start([Self.scout])
        if google { flow.googleAccounts = GoogleAccounts(accounts: ["ada@example.com"]); flow.google = .connected }
        if access { flow.messages = .done; flow.contacts = .done }
        #expect(flow.starter == starter)
        await press(flow)
        #expect(opened().count == 1)
        #expect(opened().first?.absoluteString.removingPercentEncoding?.hasSuffix("body=" + starter) == true)
    }

    /// Messages alone, without Contacts, isn't Messages & contacts.
    @Test func messagesAloneIsntMessagesAndContacts() throws {
        let (flow, _) = try start([Self.scout])
        flow.messages = .done
        #expect(flow.starter == #"Use Plow to say "hello world" out loud on my Mac."#)
    }

    /// The starter counts Messages & contacts only when both are on: Full
    /// Disk Access granted, which the card shows as Enabled, isn't enough
    /// when one of them couldn't turn on.
    @Test func grantedAccessAloneIsntMessagesAndContacts() async throws {
        var client = FakeLatchClient()
        client.google = Fixtures.googleConnectedOff
        client.connectorsOn = ["messages"]
        let (flow, opened) = try start([Self.scout], client: client)
        flow.messages = .done
        flow.contacts = .failed(LatchError.failed(LatchFailure(code: "contacts_unavailable", message: "no address book on this Mac")))
        #expect(flow.starter == #"Use Plow to say "hello world" out loud on my Mac."#)
        flow.fullDiskAccess = "granted"
        #expect(flow.accessOn)
        #expect(flow.starter == #"Use Plow to say "hello world" out loud on my Mac."#)
        flow.readConnections()
        _ = await flow.connectionsRead?.value
        await press(flow)
        #expect(opened().first?.absoluteString.removingPercentEncoding?.hasSuffix(#"body=Use Plow to say "hello world" out loud on my Mac."#) == true)
    }

    /// Keep Plow ready counts what latch says is connected, whatever the
    /// cards show (a relaunch resumes here with none read): Google on here
    /// with a working account, and Messages and Contacts both on. Accounts
    /// in Plow with Google off here aren't Google.
    @Test(arguments: [
        (Fixtures.googleOn, ["messages", "contacts"], "Help me get organized for tomorrow. What’s coming up, and what do I need to follow up on?"),
        (Fixtures.googleConnectedOff, ["messages", "contacts"], "What did I miss in my texts today?"),
        (Fixtures.googleConnectedOff, ["messages"], #"Use Plow to say "hello world" out loud on my Mac."#),
    ])
    func theDraftCountsWhatLatchSaysIsConnected(google: String, on: [String], starter: String) async throws {
        var client = FakeLatchClient()
        client.google = google
        client.connectorsOn = on
        let (flow, opened) = try start([Self.scout], client: client)
        flow.readConnections()
        _ = await flow.connectionsRead?.value
        await press(flow)
        #expect(opened().first?.absoluteString.removingPercentEncoding?.hasSuffix("body=" + starter) == true)
    }

    /// Text pressed while those connections are still being read waits
    /// for them: the draft has the starter for what is connected.
    @Test func aPressDuringTheReadWaitsForIt() async throws {
        var client = FakeLatchClient()
        client.google = Fixtures.googleOn
        client.connectorsOn = ["messages", "contacts"]
        let (flow, opened) = try start([Self.scout], client: client)
        flow.readConnections()
        flow.primary()
        #expect(flow.starting)
        await waitUntil { flow.progress.finished }
        #expect(opened().count == 1)
        #expect(opened().first?.absoluteString.removingPercentEncoding?.hasSuffix(
            "body=Help me get organized for tomorrow. What’s coming up, and what do I need to follow up on?") == true)
    }

    /// A status read that hangs (here, an hour) holds Start only up to
    /// the cap: the read is cancelled and Start goes on with what the
    /// cards show. Without the cancel this waits out the hour.
    @Test func aHungReadHoldsStartOnlyUpToTheCap() async throws {
        var client = FakeLatchClient()
        client.setupHangs = true
        let (flow, opened) = try start([Self.scout], client: client)
        flow.startWait = .milliseconds(200)
        flow.readConnections()
        flow.primary()
        #expect(flow.starting)
        await waitUntil { flow.progress.finished }
        #expect(opened().count == 1)
        #expect(flow.connectionsRead == nil)
    }

    /// With no agent to text, Start Plow has no starter to pick, so a
    /// status read still answering doesn't hold it.
    @Test func startPlowDoesntWaitOnTheRead() async throws {
        var client = FakeLatchClient()
        client.setupHangs = true
        let (flow, opened) = try start([], client: client)
        flow.startWait = .seconds(600)
        flow.readConnections()
        #expect(flow.primaryTitle == "Start Plow")
        flow.primary()
        await waitUntil(within: .seconds(10)) { flow.progress.finished }
        #expect(opened().isEmpty)
    }

    /// Leaving Keep Plow ready cancels its read and drops it: a later
    /// visit reads again rather than take the earlier visit's answer.
    @Test func leavingDropsTheRead() async throws {
        var client = FakeLatchClient()
        client.setupHangs = true
        let (flow, _) = try start([Self.scout], client: client)
        flow.readConnections()
        let first = try #require(flow.connectionsRead)
        flow.stopWork()
        #expect(flow.connectionsRead == nil)
        #expect(await first.value == nil)
        flow.readConnections()
        #expect(flow.connectionsRead != nil)
        #expect(flow.connected == nil)
    }

    /// Closing the window while a press waits on that read drops it.
    @Test func closingDuringTheReadDropsThePress() async throws {
        let (flow, opened) = try start([Self.scout])
        flow.readConnections()
        flow.primary()
        flow.stopWork()
        #expect(!flow.starting)
        try await Task.sleep(for: .milliseconds(50))
        #expect(opened().isEmpty && !flow.progress.finished)
    }

    /// A Google account that needs signing in again doesn't count.
    @Test func anAccountNeedingSignInIsntGoogle() throws {
        let (flow, _) = try start([Self.scout])
        flow.googleAccounts = GoogleAccounts(accounts: ["ada@example.com"], needsSignIn: ["ada@example.com"])
        flow.google = .connected
        #expect(flow.starter == #"Use Plow to say "hello world" out loud on my Mac."#)
    }

    @Test(arguments: [[String](), ["provisioning"], ["no line"]])
    func noAgentToTextLeavesStartPlow(cases: [String]) async throws {
        let agents = cases.map { $0 == "provisioning"
            ? agent("new", number: "+15550000004", status: "provisioning", created: "2026-10-23T06:00:00")
            : agent("own", number: nil, created: "2026-10-23T06:00:00") }
        let (flow, opened) = try start(agents)
        #expect(flow.textAgent == nil)
        #expect(flow.primaryTitle == "Start Plow")
        await press(flow)
        #expect(opened().isEmpty)
        #expect(flow.progress.finished)
    }

    /// The newest agent that can be texted, past a newer one still
    /// provisioning and one with no line.
    @Test func theNewestQualifyingAgentWins() async throws {
        let (flow, opened) = try start([
            agent("old", number: "+15550000002", status: "active", created: "2026-10-20T09:00:00"),
            agent("newer", number: "+15550000003", status: "active", created: "2026-10-22T09:00:00.5"),
            agent("newest", number: "+15550000004", status: "provisioning", created: "2026-10-23T09:00:00"),
            agent("lineless", number: nil, status: "active", created: "2026-10-23T10:00:00"),
        ])
        #expect(flow.primaryTitle == "Text newer")
        await press(flow)
        #expect(opened().map(\.absoluteString).allSatisfy { $0.hasPrefix("sms:+15550000003?&body=") })
        #expect(opened().count == 1)
    }
}
