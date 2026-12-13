import Foundation
import ImageIO
import Synchronization
import Testing
@testable import PlowLatchUI

/// Agents' Remove… and Rules buttons: a removal names the agent by uid, and
/// a request for an agent's rules is taken only by that host's editor. And
/// how Agents names an agent, writes its number and says its standing on
/// each host.
@MainActor
struct AgentsHubTests {
    /// Two agents both called scout; records each removal's uid.
    final class TwinsClient: LatchClient, @unchecked Sendable {
        let stateDir = "/s"
        private let removed = Mutex<[String]>([])
        var removals: [String] { removed.withLock { $0 } }
        var refuse: LatchError?
        var listing: LatchError?
        static let twins = #"{"agents":[{"kind":"own","line":{"name":null,"number":"+15550000002"},"name":"scout","standing":null,"status":null,"uid":"00000000000000000000000000000001"},{"kind":"own","line":{"name":null,"number":"+15550000003"},"name":"scout","standing":null,"status":null,"uid":"00000000000000000000000000000002"}]}"#

        func agents(host: String?) async throws -> AgentsList {
            if let listing { throw listing }
            let listed: AgentsList = try Fixtures.decode(Self.twins)
            return AgentsList(agents: listed.agents.filter { !removals.contains($0.uid) })
        }
        func removeAgent(_ uid: String) async throws {
            if let refuse { throw refuse }
            removed.withLock { $0.append(uid) }
        }
        func agentRemoval(_ uid: String) async throws -> String {
            if let refuse { throw refuse }
            return "What removing \(uid) does."
        }
    }

    private func app(_ client: TwinsClient) async throws -> AppModel {
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.stage(status: try Fixtures.decode(Fixtures.serving))
        app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
        await app.refreshAgentList()
        return app
    }

    // Removed, then listed again, or the list can't be read again: either
    // way the removed agent isn't still shown with its buttons.
    @Test(arguments: [false, true])
    func removingAnAgentNamesItsUidAndRemovesIt(_ listingFails: Bool) async throws {
        let client = TwinsClient()
        let app = try await app(client)
        client.listing = listingFails ? .unreachable("Plow didn't answer") : nil
        await app.removeAgent(try #require(app.agents?.last))
        #expect(client.removals == ["00000000000000000000000000000002"])
        #expect(app.agents?.map(\.uid) == ["00000000000000000000000000000001"])
        #expect(app.agentRemoveError == nil)
    }

    @Test func aRefusedRemovalIsKeptToBeShownAndTheAgentStays() async throws {
        let client = TwinsClient()
        client.refuse = .failed(LatchFailure(code: "outcome_unknown", message: "Plow may or may not have removed scout"))
        let app = try await app(client)
        await app.removeAgent(try #require(app.agents?.first))
        #expect(app.agentRemoveError?.code == "outcome_unknown")
        #expect(app.agents?.count == 2)
    }

    // Remove… asks with what latch says removing the agent does, and
    // removes nothing; a refusal to say is kept as a removal's is.
    @Test func removeAsksWithWhatLatchSaysRemovingDoes() async throws {
        let client = TwinsClient()
        let app = try await app(client)
        let agent = try #require(app.agents?.last)
        await app.askToRemove(agent)
        #expect(app.sheet == .confirm(.removeAgent(agent, detail: "What removing 00000000000000000000000000000002 does.")))
        #expect(client.removals.isEmpty)
        // A sheet opened while latch was asked stays.
        app.sheet = .choosingExport(try #require(app.hosts.first))
        await app.askToRemove(agent)
        #expect(app.sheet == .choosingExport(try #require(app.hosts.first)))
        app.sheet = nil
        client.refuse = .failed(LatchFailure(code: "plow_unreachable", message: "Plow can't be reached"))
        await app.askToRemove(agent)
        #expect(app.sheet == nil)
        #expect(app.agentRemoveError?.code == "plow_unreachable")
    }

    // latch is asked without --yes, so it says rather than removes, and its
    // refusal's detail is the question's; any other refusal is the app's.
    @Test(arguments: [true, false])
    func theRemovalDetailIsLatchsConfirmationRefusal(_ asks: Bool) async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let latch = folder.appending(path: "latch")
        let error = asks
            ? #"{"error":{"detail":"It stops; cd ~/Plow/agents/cypress && kitchen close","code":"confirmation_required","message":"m","exit":2}}"#
            : #"{"error":{"code":"not_logged_in","message":"log in first","exit":2}}"#
        try """
            #!/bin/sh
            printf '%s\\n' "$@" > "\(folder.path)/argv"
            echo '\(error)' >&2
            exit 2
            """.write(to: latch, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: latch.path)
        let said = await AppModel.result { try await LiveLatchClient(executable: latch, stateDir: folder.path).agentRemoval("u1") }
        if asks {
            #expect(try said?.get() == "It stops; cd ~/Plow/agents/cypress && kitchen close")
        } else {
            guard case let .failure(error)? = said else { Issue.record("\(String(describing: said))"); return }
            #expect(error.code == "not_logged_in")
        }
        let argv = try String(contentsOf: folder.appending(path: "argv"), encoding: .utf8).split(separator: "\n")
        #expect(Array(argv.suffix(3)) == ["agents", "remove", "u1"])
    }

    // The one picked stays picked on a return to Agents; with none picked,
    // or the picked one gone, the first is shown.
    @Test func agentsShowsThePickedAgentWhileItsListed() async throws {
        let client = TwinsClient()
        let app = try await app(client)
        #expect(app.shownAgent?.uid == "00000000000000000000000000000001")
        app.selectedAgent = "00000000000000000000000000000002"
        app.place = .host(.home)
        app.place = .account(.agents)
        #expect(app.shownAgent?.uid == "00000000000000000000000000000002")
        await app.removeAgent(try #require(app.shownAgent))
        #expect(app.shownAgent?.uid == "00000000000000000000000000000001")
    }

    // A line's name in Plow, else the handle, else the number (nil: as
    // this Mac's region writes it).
    @Test(arguments: [
        (#"{"name":"Aspen","number":"+16505550136"}"#, "openclaw-test2", "Aspen"),
        (#"{"name":"  ","number":"+16505550136"}"#, "openclaw-test2", "openclaw-test2"),
        (#"{"name":null,"number":"+16505550136"}"#, "", nil),
    ])
    func anAgentIsCalledByItsLinesNameThenItsHandleThenItsNumber(_ line: String, _ handle: String, _ shown: String?) throws {
        let agent: AgentsList.Agent = try Fixtures.decode(#"{"uid":"u1","name":"\#(handle)","kind":"cloud","line":\#(line)}"#)
        #expect(agent.displayName == shown ?? PhoneNumber("+16505550136")?.formatted())
    }

    @Test func phoneNumbersAreWrittenAsTheirRegionWritesThem() {
        #expect(PhoneNumber("+16505550136")?.formatted(region: "US") == "(650) 555-0136")
        #expect(PhoneNumber("+16505550136")?.formatted(region: "GB") == "+1 650-555-0136")
        #expect(PhoneNumber("+442079460958")?.formatted(region: "US") == "+44 20 7946 0958")
        #expect(PhoneNumber("+442079460958")?.formatted(region: "GB") == "020 7946 0958")
        #expect(PhoneNumber("+5511987654321")?.formatted(region: "US") == "+55 11 98765-4321")
        #expect(PhoneNumber("+5511987654321")?.sms == URL(string: "sms:+5511987654321"))
        #expect(PhoneNumber("agent@plow.co") == nil)
        #expect(PhoneNumber("16505550136") == nil)
    }

    // Each host's row says what's known of the agent there: offline (this
    // Mac never is), not read yet, unreadable, or whether it may cite your
    // messages and run programs.
    @Test func eachHostRowSaysTheAgentsStandingThere() throws {
        let agent: AgentsList.Agent = try Fixtures.decode(#"{"uid":"u1","name":"scout","kind":"own"}"#)
        let pi = HostEntry(name: "pi", isThisMac: false, online: true), mac = HostEntry(name: "mac", isThisMac: true, online: false)
        func standing(mapped: Bool, blocked: Bool) -> Result<[String: AgentsList.Agent.Standing], LatchError> {
            .success(["u1": .init(swarmId: mapped ? "@scout:plow.co" : nil, execBlocked: blocked)])
        }
        let cites = "Acts on your messages it cites", unmapped = "No Swarm account mapped, so it can cite only your Plow messages"
        #expect(agent.standing(on: HostEntry(name: "pi", isThisMac: false, online: false), standing(mapped: true, blocked: false))
            == "Offline, so its standing there can't be checked")
        #expect(agent.standing(on: pi, nil) == "Checking…")
        #expect(agent.standing(on: mac, standing(mapped: true, blocked: false)) == cites)
        #expect(agent.standing(on: pi, standing(mapped: false, blocked: false)) == unmapped)
        #expect(agent.standing(on: pi, standing(mapped: true, blocked: true)) == "\(cites) · can't run programs")
        #expect(agent.standing(on: pi, .success([:])) == unmapped)
        #expect(agent.standing(on: pi, .failure(.unreachable("no answer"))) == ErrorCopy.said(.unreachable("no answer"), host: "pi"))
    }
}

/// New Agent starts an agent by text, elsewhere: the sheet reads the
/// account's agents until a new one appears, then closes on it.
@MainActor
struct NewAgentWaitTests {
    /// scout, then also a texted-for agent once it has been listed `after`
    /// times; counts the reads of the list (not of a host's standing).
    final class TextedClient: LatchClient, @unchecked Sendable {
        let stateDir = "/s"
        let after: Int
        private let reads = Mutex(0)
        var listed: Int { reads.withLock { $0 } }
        init(after: Int) { self.after = after }

        func agents(host: String?) async throws -> AgentsList {
            let count = host != nil ? listed : reads.withLock { $0 += 1; return $0 }
            let scout = #"{"kind":"own","line":{"name":null,"number":"+15550000002"},"name":"scout","uid":"00000000000000000000000000000001"}"#
            let willow = #"{"kind":"cloud","line":{"name":"Willow","number":"+15550000003"},"name":"willow","status":"provisioning","uid":"00000000000000000000000000000009"}"#
            return try Fixtures.decode(#"{"agents":[\#(scout)\#(count > after ? "," + willow : "")]}"#)
        }
        func agentStartByText() async throws -> AgentStartByText { try Fixtures.decode(Fixtures.startByText) }
    }

    private func app(_ client: TextedClient) async throws -> AppModel {
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.stage(status: try Fixtures.decode(Fixtures.serving))
        app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
        await app.refreshAgentList()
        return app
    }

    // A new agent listed on the fourth read after Agents' own: the sheet
    // closes on it once its standings are read (one more read). None: the
    // sheet stays open and the reads stop with the schedule.
    @Test(arguments: [(4, 10, 6, true), (Int.max, 3, 4, false)])
    func watchingStopsWithTheExpectedSelection(_ after: Int, _ polls: Int, _ reads: Int, _ found: Bool) async throws {
        let client = TextedClient(after: after)
        let app = try await app(client)
        let flow = NewAgent()
        app.sheet = .newAgent(flow)
        await flow.watch(app: app, waits: Array(repeating: .zero, count: polls))
        #expect(app.sheet == (found ? nil : .newAgent(flow)))
        #expect(app.selectedAgent == (found ? "00000000000000000000000000000009" : nil))
        #expect(app.shownAgent?.displayName == (found ? "Willow" : "scout"))
        #expect(client.listed == reads)
    }

    // Plow's own choice is offered first; the phrase and links are latch's.
    @Test func plowsDefaultKindIsPicked() async throws {
        let app = try await app(TextedClient(after: .max))
        let flow = NewAgent()
        await flow.load(app: app)
        #expect(flow.picked?.id == "exe:openclaw")
        flow.kind = "exe:life"
        #expect(flow.picked?.smsLink == "sms:+16504359440?&body=Set%20this%20up%20for%20me%3A%20aiworthusing.com%2Fagent-index%2Flife")
    }

    @Test func theWaitBacksOffAndEnds() {
        #expect(NewAgent.waits.first == .seconds(3) && NewAgent.waits.last == .seconds(10))
        #expect(NewAgent.waits.reduce(.zero, +) == .seconds(600))
    }
}

/// A persona's photo from its line's contact card: read once a session per
/// card, drawn small; none (or one that can't be read) leaves the monogram.
@MainActor
struct AgentPhotoTests {
    /// A vCard with a 600-pixel photo, as plow.co's cards carry one.
    static func card() -> Data {
        let side = 600
        let context = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        let png = NSMutableData()
        let destination = CGImageDestinationCreateWithData(png, "public.png" as CFString, 1, nil)!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        CGImageDestinationFinalize(destination)
        let photo = (png as Data).base64EncodedString()
        return Data("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Willow by Plow\r\nPHOTO;ENCODING=b;TYPE=PNG:\(photo)\r\nEND:VCARD\r\n".utf8)
    }

    final class CardClient: LatchClient, @unchecked Sendable {
        let stateDir = "/s"
        private let asked = Mutex<[String]>([])
        var cards: [String] { asked.withLock { $0 } }
        var answer: Data?
        func agentCard(_ uid: String) async throws -> Data {
            asked.withLock { $0.append(uid) }
            guard let answer else { throw LatchError.failed(LatchFailure(code: "plow_unreachable", message: "could not reach Plow")) }
            return answer
        }
    }

    private func agent(_ uid: String, card: String?) throws -> AgentsList.Agent {
        try Fixtures.decode(#"{"uid":"\#(uid)","name":"\#(uid)","kind":"cloud","line":{"number":"+15550000002","card_url":\#(card.map { "\"\($0)\"" } ?? "null")}}"#)
    }

    @Test func aCardsPhotoIsReadOnceAndDrawnSmall() async throws {
        let client = CardClient()
        client.answer = Self.card()
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        let willow = try agent("willow", card: "https://plow.co/willow.vcf")
        await app.loadPhoto(of: willow)
        await app.loadPhoto(of: willow)
        await app.loadPhoto(of: try agent("unnamed", card: nil))
        #expect(client.cards == ["willow"])
        let photo = try #require(app.agentPhotos["https://plow.co/willow.vcf"])
        #expect(photo.width == AgentPhoto.side && photo.height == AgentPhoto.side)
    }

    @Test func anUnreadableCardIsntAskedAgain() async throws {
        let client = CardClient()
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        let aspen = try agent("aspen", card: "https://plow.co/aspen.vcf")
        await app.loadPhoto(of: aspen)
        await app.loadPhoto(of: aspen)
        #expect(client.cards == ["aspen"])
        #expect(app.agentPhotos.isEmpty)
        // A card with no photo, likewise.
        #expect(AgentPhoto.image(fromCard: Data("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Elm\r\nEND:VCARD\r\n".utf8)) == nil)
    }
}
