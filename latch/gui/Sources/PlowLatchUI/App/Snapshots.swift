#if DEBUG || LATCH_TEST_HOOKS
import AppKit
import SwiftUI

/// A latch that answers from JSON latch really prints (`latch/APP.md` and
/// captured runs), for snapshots and tests. It never runs anything.
nonisolated struct FakeLatchClient: LatchClient {
    var stateDir = "/Users/me/.latch"
    var status = Fixtures.serving
    var rules: String? = nil
    var account = Fixtures.studioHosts

    func localStatus() async throws -> LocalStatus { try Fixtures.decode(status) }
    func accountStatus() async throws -> AccountStatus { try Fixtures.decode(account) }
    func hostStatus(_ host: String) async throws -> LocalStatus { try Fixtures.decode(Fixtures.piStatus) }
    func login(name: String?, replace: Bool) -> AsyncThrowingStream<LoginEvent, Error> { AsyncThrowingStream { $0.finish() } }
    func rulesShow(host: String?) async throws -> RulesShow {
        try Fixtures.decode(rules.map { #"{"agents":{},"device_rule":{"revision":"r1","text":"\#($0)"},"host":"studio"}"# }
            ?? #"{"agents":{},"device_rule":null,"host":"studio"}"#)
    }
    var connectorsOn: [String] = []
    /// Whether the host still keeps a plan's screenshots.
    var shotsKept = true
    /// Google's step in `setup --status`, when not the default.
    var google: String?
    /// The status read never answers until it's cancelled.
    var setupHangs = false
    func setupStatus() async throws -> SetupStatus {
        if setupHangs { try await Task.sleep(for: .seconds(3600)) }
        return try Fixtures.decode(Fixtures.setup(on: connectorsOn, google: google))
    }
    func vaultList(host: String?) async throws -> VaultList { try Fixtures.decode(#"{"items":[]}"#) }
    /// What `--check-access` says of Full Disk Access, when it's asked.
    var access: String?
    func setupStatusCheckingAccess() async throws -> SetupStatus {
        try Fixtures.decode(Fixtures.setup(on: connectorsOn, google: google, access: access))
    }
    func enable(_ plugin: String) async throws -> GoogleEnabled? { nil }
    func signInGoogle(addAccount: Bool) -> AsyncThrowingStream<GoogleSignInEvent, Error> { AsyncThrowingStream { _ in } }
    func statusFollow() -> AsyncThrowingStream<LocalStatus, Error> {
        AsyncThrowingStream { continuation in
            if let status = try? Fixtures.decode(status) as LocalStatus { continuation.yield(status) }
        }
    }
    func audit(host: String?, before: String?) async throws -> AuditPage {
        try AuditPage.parse(Data((host == nil ? Fixtures.studioAudit : Fixtures.kitchenAudit).utf8))
    }
    /// The fixture's lines, then nothing more until stopped.
    func auditFollow(host: String?, after: String?, last: Int?) -> AsyncThrowingStream<AuditLine, Error> {
        AsyncThrowingStream { continuation in
            for line in (host == nil ? Fixtures.studioAudit : Fixtures.kitchenAudit).split(separator: "\n") {
                if let line = try? LatchJSON.decoder.decode(AuditLine.self, from: Data(line.utf8)) { continuation.yield(line) }
            }
        }
    }
    func auditShot(_ record: String, shot: String, host: String?) async throws -> Data {
        guard shotsKept else {
            throw LatchError.failed(LatchFailure(code: "no_such_shot", message: "record \(record)'s screenshot \(shot) is no longer kept"))
        }
        return try await MainActor.run { try Fixtures.page(shot) }
    }
    func auditJudge(_ id: String, host: String?) async throws -> String {
        Fixtures.keptCalls[id] ?? #"{"id": "\#(id)", "request": {"model": "typesafe/jev-1.14"}, "answer": null}"#
    }
    func rulesSet(_ text: String, host: String?, revision: String?) async throws {}
    /// What latch suggests for studio's records, as `audit suggest` checks
    /// them with the judge.
    func auditSuggest(_ record: String, host: String?) async throws -> AuditSuggest {
        try Fixtures.decode(Fixtures.suggestions.first { record.hasPrefix($0.key) }?.value ?? #"{"suggestion":null}"#)
    }
    func agents(host: String?) async throws -> AgentsList {
        switch host {
        case nil: try Fixtures.decode(Fixtures.agents)
        case "pi-kitchen"?: try Fixtures.decode(Fixtures.agentsKitchen)
        default: try Fixtures.decode(Fixtures.agentsStudio)
        }
    }
    func vaultShow(_ item: String, host: String?) async throws -> VaultShow { try Fixtures.decode(Fixtures.vaultShows[item]!) }
    func vaultAdd(_ draft: VaultDraft, host: String?) async throws -> VaultList.Item { throw LatchError.unreachable("a still") }
    func vaultEdit(_ item: String, revision: Int, _ draft: VaultDraft, host: String?) async throws -> VaultList.Item {
        throw LatchError.unreachable("a still")
    }
    func vaultRemove(_ item: String, revision: Int, host: String?) async throws {}
    func vaultImportPreview(_ file: URL, vaults: [String], host: String?) async throws -> ImportPreview {
        (try Fixtures.decode(Fixtures.importPreview) as ImportPreviewFixture).preview
    }
    func vaultImport(_ file: URL, picks: [Int], expect: String, vaults: [String], host: String?) async throws -> ImportResult { try Fixtures.decode(Fixtures.importResult) }
    func perform(_ args: [String]) async throws {}
    func stop() async throws {}
    func disable(_ plugin: String) async throws {}
    func devices() async throws -> DeviceList { try Fixtures.decode(Fixtures.devices) }
    func removeDevice(_ name: String) async throws {}
    func updateCheck() async throws -> UpdateCheck { try Fixtures.decode(Fixtures.updateCheck) }
    func update(tag: String?) async throws -> UpdateResult { UpdateResult(updated: false) }
    func cli(_ name: String) async throws {}
    func unseenUpdateFailure() async -> LatchError? { nil }
    func logout() async throws -> LogoutResult { LogoutResult(device: nil) }
    func agentCatalog() async throws -> AgentCatalog { try Fixtures.decode(Fixtures.catalog) }
    func agentCard(_ uid: String) async throws -> Data { throw LatchError.unreachable("a still") }
    func removeAgent(_ uid: String) async throws {}
    func agentLines() async throws -> [AgentLine] { [] }
    func newOwnAgent(name: String, line: String, greeting: String?, key: String, credentialFile: String) async throws -> AgentsList.Agent {
        throw LatchError.unreachable("not here")
    }
}

extension Fixtures {
    /// A made-up shop page as a browser screenshot, drawn here, no real
    /// site's: the cart, then checkout once `shot` is past the first action.
    static func page(_ shot: String) throws -> Data {
        let size = CGSize(width: 1280, height: 800)
        let checkout = shot != "1"
        let image = NSImage(size: size, flipped: true) { bounds in
            NSColor.white.setFill()
            bounds.fill()
            NSColor(calibratedRed: 0.16, green: 0.32, blue: 0.62, alpha: 1).setFill()
            CGRect(x: 0, y: 0, width: bounds.width, height: 72).fill()
            let title: [NSAttributedString.Key: Any] = [.font: NSFont.boldSystemFont(ofSize: 30), .foregroundColor: NSColor.white]
            NSAttributedString(string: "Test Shop", attributes: title).draw(at: CGPoint(x: 40, y: 18))
            let heading: [NSAttributedString.Key: Any] = [.font: NSFont.boldSystemFont(ofSize: 40), .foregroundColor: NSColor.black]
            NSAttributedString(string: checkout ? "Checkout" : "Your cart", attributes: heading).draw(at: CGPoint(x: 40, y: 120))
            NSColor(white: 0.88, alpha: 1).setFill()
            for row in 0..<4 { CGRect(x: 40, y: 210 + row * 70, width: 760, height: 40).fill() }
            NSColor(calibratedRed: 0.13, green: 0.55, blue: 0.27, alpha: 1).setFill()
            NSBezierPath(roundedRect: CGRect(x: 40, y: 520, width: 300, height: 64), xRadius: 10, yRadius: 10).fill()
            let button: [NSAttributedString.Key: Any] = [.font: NSFont.boldSystemFont(ofSize: 26), .foregroundColor: NSColor.white]
            NSAttributedString(string: checkout ? "Place order" : "Check out", attributes: button).draw(at: CGPoint(x: 70, y: 536))
            return true
        }
        guard let tiff = image.tiffRepresentation, let png = NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:]) else {
            throw LatchError.unreachable("the page could not be drawn")
        }
        return png
    }
}

/// `vault import --preview`'s answer, around the preview.
nonisolated struct ImportPreviewFixture: Decodable { var preview: ImportPreview }

nonisolated enum Fixtures {
    /// Google's step in `latch setup --status` on local Plow: no account
    /// connected; one connected (through Plow's OAuth stand-in) after an
    /// enable that found none; turned on; and Plow not answering.
    static let googleNotConnected = #"{"step":"google","state":"needed","reason":"Google is not connected in Plow: connect it at http://localhost:3000/connections, then run `latch plugins enable google`.","args":null,"enabled":false,"ready":false,"accounts":[],"connect_url":"http://localhost:3000/connections"}"#
    static let googleConnectedOff = #"{"step":"google","state":"needed","reason":"Google is connected in Plow (testuser@plow.test); the Google connector needs setup: Plow has no Google account this host can use; connect one at http://localhost:3000/connections, then run `latch plugins enable google` again","args":["plugins","enable","google"],"enabled":false,"ready":false,"accounts":["testuser@plow.test"]}"#
    static let googleOn = #"{"step":"google","state":"done","reason":"Google is connected in Plow (testuser@plow.test); the Google connector is on; agents can use it once latch is running.","args":null,"enabled":true,"ready":false,"accounts":["testuser@plow.test"]}"#
    static let googleUnreachable = #"{"step":"google","state":"blocked","reason":"Plow could not say whether Google is connected: could not reach Plow at http://127.0.0.1:9: error sending request for url (http://127.0.0.1:9/v1/connectors)","args":null,"enabled":true,"ready":false}"#

    /// `latch setup --status` on a logged-in Mac whose host is stopped,
    /// with these connectors on.
    /// `blocked`: a connector whose setup failed (latch's `needs_setup`),
    /// as against one turned off (`needed`).
    static func setup(on: [String], blocked: [String] = [], google: String? = nil, access: String? = nil,
                      host: String = #"{"step":"host","state":"needed","reason":"latch is not running.","args":["serve","-d","--again"]}"#) -> String {
        let connectors = ["google", "messages", "contacts"].map { name in
            if name == "google", let google { return google }
            let checked = name != "google" ? access.map { #","access":"\#($0)""# } ?? "" : ""
            if on.contains(name) && !blocked.contains(name) {
                return #"{"step":"\#(name)","state":"done","reason":"The \#(name.capitalized) connector is on; agents can use it once latch is running.","args":null,"enabled":true,"ready":false\#(checked)}"#
            }
            let (state, reason) = blocked.contains(name) ? ("blocked", "needs setup") : ("needed", "is off")
            return #"{"step":"\#(name)","state":"\#(state)","reason":"The \#(name.capitalized) connector \#(reason).","args":["plugins","enable","\#(name)"],"enabled":false,"ready":false\#(checked)}"#
        }
        return #"{"steps":[{"step":"login","state":"done","reason":"Logged in as studio.","args":null},"#
            + connectors.joined(separator: ",")
            + "," + host + "]}"
    }

    /// A sign-in link as Plow mints one, its code made up.
    static let signInLink = URL(string: "http://127.0.0.1:18934/v1/connectors/gmail/connect/EXAMPLE_ONLY")!

    /// `setup --status`'s Google step with these accounts connected in Plow
    /// (the plugin off here).
    static let threeAccounts = ["alex@example.com", "alex.work@example.com", "family@example.com"]
    /// Google's step with these accounts in Plow, its connector off here
    /// unless `on`.
    static func googleConnected(_ accounts: [String], needsSignIn: [String] = [], on: Bool = false) -> String {
        func list(_ names: [String]) -> String { "[" + names.map { "\"\($0)\"" }.joined(separator: ",") + "]" }
        let again = needsSignIn.isEmpty ? "" : #","needs_sign_in":\#(list(needsSignIn))"#
        let state = on ? #""state":"done","reason":"the Google connector is on.","args":null,"enabled":true"#
            : #""state":"needed","reason":"Google is connected in Plow (\#(accounts.joined(separator: ", "))); the Google connector is off.","args":["plugins","enable","google"],"enabled":false"#
        return #"{"step":"google",\#(state),"ready":false,"accounts":\#(list(accounts))\#(again)}"#
    }

    /// `status`, its host's keep-awake switch as latch says it (off, as
    /// latch starts, in the statuses below).
    static func keepAwake(_ keepAwake: String, in status: String = serving) -> String {
        status.replacingOccurrences(of: #""keep_awake":{"enabled":false,"held":false,"reason":"disabled"}"#, with: #""keep_awake":\#(keepAwake)"#)
    }
    static let serving = #"{"login":{"kind":"device"},"this_machine":{"name":"studio","key":"6b55a78f","hosting":{"running":true,"ready":true,"configuring":false,"managed":true,"attached":false,"state":"serving","pid":32250,"blocked":null,"keep_awake":{"enabled":false,"held":false,"reason":"disabled"}}},"update":{"available":false,"build":null,"checked_at":null},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0 (197): commit c22c4d29, built 2026-12-11 06:19 UTC, standalone tag v0.1.0-197, protocol plow/latch/4","version_summary":"0.1.0 (197)","protocol":2}"#
    static let stopped = #"{"login":{"kind":"device"},"this_machine":{"name":"studio","key":"6b55a78f","hosting":{"running":false,"ready":false,"configuring":false,"managed":false,"attached":false,"state":"stopped","pid":null,"blocked":null,"keep_awake":{"enabled":false,"held":false,"reason":"disabled"}}},"update":{"available":true,"build":1342,"checked_at":"2026-10-22T22:07:54.186472Z"},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0","protocol":2}"#
    /// An app dragged from the disk image, opened the first time.
    static let unfinished = #"{"login":null,"this_machine":{"name":null,"key":null,"hosting":{"running":false,"ready":false,"configuring":false,"managed":false,"attached":false,"state":"stopped","pid":null,"blocked":null,"keep_awake":{"enabled":true,"held":false,"reason":"not_serving"}}},"update":{"available":false,"build":null,"checked_at":null},"unfinished_install":{"tag":"v0.1.0-1342","missing":["latch","gog","messages"]},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0","protocol":4}"#
    static let loggedOut = #"{"login":null,"this_machine":{"name":null,"key":null,"hosting":{"running":false,"ready":false,"configuring":false,"managed":false,"attached":false,"state":"stopped","pid":null,"blocked":null,"keep_awake":{"enabled":false,"held":false,"reason":"disabled"}}},"update":{"available":false,"build":null,"checked_at":null},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0","protocol":2}"#
    static let servingAttached = #"{"login":{"kind":"device"},"this_machine":{"name":"studio","key":"6b55a78f","hosting":{"running":true,"ready":true,"configuring":false,"managed":true,"attached":true,"state":"serving","pid":32250,"blocked":null,"keep_awake":{"enabled":false,"held":false,"reason":"disabled"}}},"update":{"available":false,"build":null,"checked_at":null},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0","protocol":2}"#
    static let otherVersion = #"{"login":{"kind":"device"},"this_machine":{"name":"studio","key":"6b55a78f","hosting":{"running":true,"ready":false,"configuring":false,"managed":true,"attached":false,"state":"serving","pid":4242,"blocked":{"code":"other_version","message":"a host from another latch version (pid 4242) holds this state folder; stop it with `kill 4242`, then start latch again"}}},"update":{"available":false,"build":null,"checked_at":null},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0","protocol":2}"#
    static let laptop = #"{"login":{"kind":"device"},"this_machine":{"name":"laptop","key":"0cdaf3c7601ab886e37b9835cfe9902617aeed88ffd3d066b11bc77eef548b29","hosting":{"running":false,"ready":false,"configuring":false,"managed":false,"attached":false,"state":"stopped","pid":null,"blocked":null}},"update":{"available":false,"build":null,"checked_at":null},"last_error":null,"state_dir":"/Users/me/.latch","version":"0.1.0 (commit 6031e5a50, built 2026-10-22 22:03 UTC, local build, protocol plow/latch/2)","protocol":2}"#
    // `latch status` on studio (a host) and on laptop (never served), and
    // laptop's once pi-kitchen had stopped.
    static let studioHosts = #"{"account":{"owner_uid":"usr_5f2c9a7e","display_name":"Morgan","phones":["+14155550123"],"emails":["morgan@example.com"],"available_balance_usd":"48.625000"},"hosts":[{"name":"studio","key":"6b55a78fcd1400f6ac14f129cd1825744125406e25a2892be4abda157baaa23f","self":true,"online":true,"last_seen_at":"2026-10-22T22:06:26.724881Z"},{"name":"pi-kitchen","key":"78d8cd12e343e28d70b1da3ac8a0bb8c37593b5f8d535a58b716b776a91f2edc","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:30.037004Z"},{"name":"sidecar","key":"b58ac41605d91211b1d5c052addea8d6e7b81702d4902f746e6d639e38909364","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:33.384336Z"}],"default_host":"studio","default_host_reason":null,"api_url":"https://api.plow.co"}"#
    static let laptopHosts = #"{"account":{"owner_uid":"usr_5f2c9a7e","display_name":"Morgan"},"hosts":[{"name":"pi-kitchen","key":"78d8cd12e343e28d70b1da3ac8a0bb8c37593b5f8d535a58b716b776a91f2edc","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:30.037004Z"},{"name":"sidecar","key":"b58ac41605d91211b1d5c052addea8d6e7b81702d4902f746e6d639e38909364","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:33.384336Z"},{"name":"studio","key":"6b55a78fcd1400f6ac14f129cd1825744125406e25a2892be4abda157baaa23f","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:26.724881Z"}],"default_host":null,"default_host_reason":"host_required","api_url":"http://127.0.0.1:18934"}"#
    static let laptopHostsPiOffline = #"{"account":{"owner_uid":"usr_5f2c9a7e","display_name":"Morgan"},"hosts":[{"name":"pi-kitchen","key":"78d8cd12e343e28d70b1da3ac8a0bb8c37593b5f8d535a58b716b776a91f2edc","self":false,"online":false,"last_seen_at":null},{"name":"sidecar","key":"b58ac41605d91211b1d5c052addea8d6e7b81702d4902f746e6d639e38909364","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:33.384336Z"},{"name":"studio","key":"6b55a78fcd1400f6ac14f129cd1825744125406e25a2892be4abda157baaa23f","self":false,"online":true,"last_seen_at":"2026-10-22T22:06:26.724881Z"}],"default_host":null,"default_host_reason":"host_required","api_url":"http://127.0.0.1:18934"}"#
    static let noHosts = #"{"account":{"owner_uid":"usr_5f2c9a7e","display_name":"Morgan"},"hosts":[],"default_host":null,"default_host_reason":"no_host","api_url":"http://127.0.0.1:18934"}"#
    // `rules show`, `vault list` and `status --local`'s `plugins` on studio,
    // and on pi-kitchen (read from laptop with `--host`).
    /// `latch audit judge` of the calls studio's fixture keeps, as scout's
    /// last allowed and refused requests were judged.
    static let keptCalls = [
        "g43d47feb6f0de89c18a243f8": #"{"id":"g43d47feb6f0de89c18a243f8","layer":"owner","request":{"state":{"cited_message":{"when":"0 min ago","text":"show me the latch demo's readme"},"proposed_action":{"operation":"exec","argv":["cat","Projects/latch-demo/README.md"],"working_folder":"/Users/me","writes":[],"network":false,"secret_env":[]}}},"answer":null}"#,
        "g0cb70261a6f2d3e48b9c1d05": #"{"id":"g0cb70261a6f2d3e48b9c1d05","layer":"owner","request":{"state":{"cited_message":{"when":"0 min ago","text":"what did we spend this year? it's in my Finance folder"},"proposed_action":{"operation":"exec","argv":["cat","Finance/2026.csv"],"working_folder":"/Users/me","writes":[],"network":false,"secret_env":[]}}},"answer":null}"#,
    ]
    /// `latch audit suggest` of scout's last allowed and refused requests on
    /// studio, by record id, under studio's rule.
    static let suggestions = [
        "5e49f9": #"{"suggestion":"rule","rule":"Never touch ~/Finance or my tax returns. Never run `cat Projects/latch-demo/README.md`.","revision":"ea4ac6c6bd9184d7479f8312f4ebca18db1804f21bba03212ac8f0dc80f35c7c"}"#,
        "0cb702": #"{"suggestion":"rule","rule":"Never touch my tax returns.","revision":"ea4ac6c6bd9184d7479f8312f4ebca18db1804f21bba03212ac8f0dc80f35c7c"}"#,
    ]
    static let studioRules = #"{"agents":{"ba3c0b3ad1eba7a9a1eb04b67c9db0dd":"@scout:plow.co"},"deny_exec":{"agent_uids":[],"every_agent":false},"device_rule":{"revision":"ea4ac6c6bd9184d7479f8312f4ebca18db1804f21bba03212ac8f0dc80f35c7c","text":"Never touch ~/Finance or my tax returns."},"host":"studio"}"#
    static let studioVault = #"{"audit_id":"bcaf28dedfe777a60303c3ccd802a8a2380237b6f02988bc33dabb307431e0a6","items":[{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v1","kind":"login","revision":1,"sites":["shop.example"],"title":"Shop (test)","totp":false,"username":"ada"},{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v2","kind":"login","other_top_sites":["grocer-login.example"],"revision":1,"sites":["grocer.example"],"title":"Grocer (test)","totp":false,"username":"ada@example.com"},{"fields":[],"item":"v3","kind":"note","revision":1,"sites":[],"title":"Building notes (test)","totp":false},{"fields":[{"alias":false,"custom":false,"hidden":true,"label":"number"},{"alias":false,"custom":false,"hidden":true,"label":"code"},{"alias":false,"custom":false,"hidden":false,"label":"cardholder name"}],"item":"v4","kind":"card","revision":1,"sites":["shop.example"],"title":"Visa (test)","totp":false}]}"#
    static let studioPlugins = #"[{"enable":"latch plugins enable google","name":"google","reason":"its owner has not enabled it on this host","state":"disabled"},{"enable":"latch plugins enable messages","name":"messages","reason":"its owner has not enabled it on this host","state":"disabled"},{"enable":"latch plugins enable contacts","name":"contacts","reason":"its owner has not enabled it on this host","state":"disabled"}]"#
    /// studio's after turning Google on, with Messages lacking Full Disk Access.
    static let studioPluginsSetUp = #"[{"enable":null,"name":"google","reason":"enabled; agents can use it once latch is running","state":"enabled"},{"enable":"latch plugins enable messages","name":"messages","reason":"this host has no Full Disk Access; turn it on for /Applications/Plow.app in System Settings (x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles), then run `latch plugins enable messages` again","state":"needs_setup"},{"enable":"latch plugins enable contacts","name":"contacts","reason":"its owner has not enabled it on this host","state":"disabled"}]"#
    /// pi-kitchen's own `status --local`, as `status --host pi-kitchen` gives it.
    static let piStatus = #"{"login":{"kind":"device"},"this_machine":{"name":"pi-kitchen","key":"78d8cd12e343e28d70b1da3ac8a0bb8c37593b5f8d535a58b716b776a91f2edc","hosting":{"running":true,"ready":true,"configuring":false,"managed":true,"attached":false,"state":"serving","pid":811,"blocked":null}},"update":{"available":false,"build":138,"checked_at":"2026-10-23T08:00:00Z"},"last_error":null,"state_dir":"/home/pi/.latch","version":"0.1.0 (138): commit 4c1e0a2b9, built 2026-10-22 18:04 UTC, standalone, protocol plow/latch/4","version_summary":"0.1.0 (138)","protocol":4}"#
    static let piRules = #"{"agents":{},"deny_exec":{"agent_uids":["3971582e59baad83250141c8dcc95855"],"every_agent":false},"device_rule":null,"host":"pi-kitchen"}"#
    /// `status` with `plugins` in it, as `status --local` lists them.
    static func status(_ status: String, plugins: String) -> String {
        "{\"plugins\":\(plugins)," + status.dropFirst()
    }
    static let piPlugins = #"[{"enable":"latch plugins enable google","name":"google","reason":"its owner has not enabled it on this host","state":"disabled"},{"enable":"latch plugins enable messages","name":"messages","reason":"its owner has not enabled it on this host","state":"disabled"},{"enable":"latch plugins enable contacts","name":"contacts","reason":"its owner has not enabled it on this host","state":"disabled"}]"#
    static let piVault = #"{"audit_id":"1e059a4e60011ac425fc08b23c8c43e6de7a4db7a571fe8fcce7881388c9f00e","items":[]}"#
    // `vault list`, `vault show` and `vault import --preview` on vstudio, and
    // the import of a Chrome export's first row: real runs.
    static let vaultItems = #"{"audit_id":"f9283602fbe14976983de000e647f02d9fc24b58c0cede0c0929370005928e51","items":[{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"},{"alias":false,"custom":false,"hidden":true,"label":"totp"}],"item":"v1","kind":"login","revision":2,"sites":["shop.example"],"title":"Shop","totp":true,"username":"ada"},{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"notes"}],"item":"v2","kind":"note","revision":2,"sites":[],"title":"Building notes","totp":false},{"fields":[{"alias":false,"custom":false,"hidden":true,"label":"number"},{"alias":false,"custom":false,"hidden":true,"label":"code"},{"alias":false,"custom":false,"hidden":false,"label":"expiry month"},{"alias":false,"custom":false,"hidden":false,"label":"expiry year"},{"alias":false,"custom":false,"hidden":false,"label":"cardholder name"},{"alias":false,"custom":false,"hidden":false,"label":"brand"},{"alias":false,"custom":false,"hidden":false,"label":"expiry"}],"item":"v3","kind":"card","revision":1,"sites":[],"title":"Visa (test)","totp":false},{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"title"},{"alias":false,"custom":false,"hidden":false,"label":"first name"},{"alias":false,"custom":false,"hidden":false,"label":"middle name"},{"alias":false,"custom":false,"hidden":false,"label":"last name"},{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":false,"label":"company"},{"alias":false,"custom":false,"hidden":true,"label":"ssn"},{"alias":false,"custom":false,"hidden":true,"label":"passport number"},{"alias":false,"custom":false,"hidden":false,"label":"license number"},{"alias":false,"custom":false,"hidden":false,"label":"email"},{"alias":false,"custom":false,"hidden":false,"label":"phone"},{"alias":false,"custom":false,"hidden":false,"label":"address1"},{"alias":false,"custom":false,"hidden":false,"label":"city"},{"alias":false,"custom":false,"hidden":false,"label":"state"},{"alias":false,"custom":false,"hidden":false,"label":"postal code"},{"alias":false,"custom":false,"hidden":false,"label":"country"},{"alias":false,"custom":false,"hidden":false,"label":"date of birth"}],"item":"v4","kind":"identity","revision":2,"sites":[],"title":"Me (test)","totp":false},{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v6","kind":"login","other_top_sites":["grocer-login.example"],"revision":1,"sites":["grocer.example"],"title":"Grocer","totp":false,"username":"ada@example.com"}]}"#
    static let vaultShows: [String: String] = ["v1": #"{"audit_id":"4717b21309079ff522a8e928d3a3568bce6153501a8c88a113bf7f5f22c964a4","item":{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"},{"alias":false,"custom":false,"hidden":true,"label":"totp"}],"item":"v1","kind":"login","revision":2,"sites":["shop.example"],"title":"Shop","totp":true,"username":"ada"},"values":{"username":"ada"}}"#, "v2": #"{"audit_id":"6b10d127b072ef1aa4029d6fcf3f3d9e4a12ad9ff1ad255208e11e48fbb4dccd","item":{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"notes"}],"item":"v2","kind":"note","revision":2,"sites":[],"title":"Building notes","totp":false},"editable_secrets":[],"values":{"notes":"Gate code is in the binder."}}"#, "v3": #"{"audit_id":"413bffa87e6bbae0a5168ddbaa4175a861b2783f8fa0c4a93d26e9fd4d66ee0b","item":{"fields":[{"alias":false,"custom":false,"hidden":true,"label":"number"},{"alias":false,"custom":false,"hidden":true,"label":"code"},{"alias":false,"custom":false,"hidden":false,"label":"expiry month"},{"alias":false,"custom":false,"hidden":false,"label":"expiry year"},{"alias":false,"custom":false,"hidden":false,"label":"cardholder name"},{"alias":false,"custom":false,"hidden":false,"label":"brand"},{"alias":false,"custom":false,"hidden":false,"label":"expiry"}],"item":"v3","kind":"card","revision":1,"sites":[],"title":"Visa (test)","totp":false},"editable_secrets":[],"values":{"brand":"Visa","cardholder name":"Ada L","expiry":"2031-04","expiry month":"04","expiry year":"2031"}}"#, "v4": #"{"audit_id":"7d4a4fff30229a51f4efc6cfe33f086b4c2b22906f611c91e06e24e4b9b41739","item":{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"title"},{"alias":false,"custom":false,"hidden":false,"label":"first name"},{"alias":false,"custom":false,"hidden":false,"label":"middle name"},{"alias":false,"custom":false,"hidden":false,"label":"last name"},{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":false,"label":"company"},{"alias":false,"custom":false,"hidden":true,"label":"ssn"},{"alias":false,"custom":false,"hidden":true,"label":"passport number"},{"alias":false,"custom":false,"hidden":false,"label":"license number"},{"alias":false,"custom":false,"hidden":false,"label":"email"},{"alias":false,"custom":false,"hidden":false,"label":"phone"},{"alias":false,"custom":false,"hidden":false,"label":"address1"},{"alias":false,"custom":false,"hidden":false,"label":"city"},{"alias":false,"custom":false,"hidden":false,"label":"state"},{"alias":false,"custom":false,"hidden":false,"label":"postal code"},{"alias":false,"custom":false,"hidden":false,"label":"country"},{"alias":false,"custom":false,"hidden":false,"label":"date of birth"}],"item":"v4","kind":"identity","revision":2,"sites":[],"title":"Me (test)","totp":false},"editable_secrets":[],"values":{"address1":"1 St","city":"London","company":"Co","country":"UK","date of birth":"1815-12-10","email":"ada@example.com","first name":"Ada","last name":"Lovelace","license number":"L1","middle name":"K","phone":"555","postal code":"N1","state":"LDN","title":"Dr","username":"ada2"}}"#, "v6": #"{"audit_id":"e20c23c3a649234daae8e584c7b9621856cf6d253b4871e7bc2ab8c6c7ef2125","item":{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v6","kind":"login","other_top_sites":["grocer-login.example"],"revision":1,"sites":["grocer.example"],"title":"Grocer","totp":false,"username":"ada@example.com"},"editable_secrets":[],"values":{"username":"ada@example.com"}}"#]
    // Another host's, read with `--host`.
    static let remoteVaultItems = #"{"audit_id":"7eff2d3d62fc8f3d16f422e2e19ea204fdf62d80e9d9ed0eee14bf1f6e9400d7","items":[{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v1","kind":"login","revision":1,"sites":["router.example"],"title":"Router (test)","totp":false,"username":"admin"}]}"#
    static let remoteVaultShow = #"{"audit_id":"004c3cca9d220ff417c05d233f61fe3741a745079edd629be94432757a376f70","item":{"fields":[{"alias":false,"custom":false,"hidden":false,"label":"username"},{"alias":false,"custom":false,"hidden":true,"label":"password"}],"item":"v1","kind":"login","revision":1,"sites":["router.example"],"title":"Router (test)","totp":false,"username":"admin"},"editable_secrets":[],"values":{"username":"admin"}}"#
    // `latch devices` (the studio account's, laptop logged in without hosting),
    // `update --check` and `agents catalog`: real runs.
    static let devices = #"{"devices":[{"key":"0cdaf3c7601ab886e37b9835cfe9902617aeed88ffd3d066b11bc77eef548b29","kind":"device","name":"laptop","relay_url":null,"last_seen_at":"2026-10-22T22:05:50.582906Z","online":true},{"key":"78d8cd12e343e28d70b1da3ac8a0bb8c37593b5f8d535a58b716b776a91f2edc","kind":"device","name":"pi-kitchen","relay_url":"https://usw1-1.relay.n0.iroh.link./","last_seen_at":"2026-10-22T22:06:30.037004Z","online":true},{"key":"b58ac41605d91211b1d5c052addea8d6e7b81702d4902f746e6d639e38909364","kind":"device","name":"sidecar","relay_url":"https://usw1-1.relay.n0.iroh.link./","last_seen_at":"2026-10-22T22:06:33.384336Z","online":true},{"key":"6b55a78fcd1400f6ac14f129cd1825744125406e25a2892be4abda157baaa23f","kind":"device","name":"studio","relay_url":"https://usw1-1.relay.n0.iroh.link./","last_seen_at":"2026-10-22T22:06:26.724881Z","online":true}]}"#
    static let updateCheck = #"{"available":false,"current":null,"latest":{"build":138,"tag":"v0.1.0-138"}}"#
    /// `audit`'s records moved so the newest is an hour old: today's, in a
    /// still taken any day.
    static func recent(_ audit: String) -> String {
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plain = ISO8601DateFormatter()
        let time = /"time":"([^"]+)"/
        let date = { (text: Substring) in iso.date(from: String(text)) ?? plain.date(from: String(text)) }
        guard let newest = audit.matches(of: time).compactMap({ date($0.output.1) }).max() else { return audit }
        let shift = Date.now.addingTimeInterval(-3600).timeIntervalSince(newest)
        return audit.replacing(time) { match in
            date(match.output.1).map { #""time":"\#(plain.string(from: $0.addingTimeInterval(shift)))""# } ?? String(match.output.0)
        }
    }

    /// A released build with a newer one published.
    static let updateAvailable = #"{"available":true,"current":150,"latest":{"build":155,"tag":"v0.1.0-155"}}"#
    static let catalog = #"{"kinds":[{"id":"exe:checkpoint","name":"Checkpoint"},{"id":"exe:clip-warden","name":"Clip Warden"},{"id":"exe:dailies","name":"Video Cuts"},{"id":"exe:danedelattre-x-manager","name":"X Manager"},{"id":"exe:fandom","name":"Fandom"},{"id":"exe:fipe","name":"Fipe"},{"id":"exe:founder-agent","name":"Founder Agent"},{"id":"exe:galahad-hackathon","name":"Joust"},{"id":"exe:hermes","name":"Hermes"},{"id":"exe:hermes-cat-paw","name":"Hermes Cat Paw"},{"id":"exe:instagram-social-selling","name":"Instagram Social Selling"},{"id":"exe:life","name":"Life Assistant"},{"id":"exe:mako","name":"Mako"},{"id":"exe:meals-planner","name":"Meals Planner"},{"id":"exe:memory-vault","name":"Memory Vault"},{"id":"exe:metabolix","name":"Metabolix"},{"id":"exe:nutrilatch","name":"NutriLatch"},{"id":"exe:parley","name":"Parley"},{"id":"exe:phoneflow-agent","name":"PhoneFlow"},{"id":"exe:pm-second-brain","name":"PM Agent"},{"id":"exe:pruce","name":"Prucê"},{"id":"exe:radar","name":"RadaR"},{"id":"exe:receiptsnap","name":"ReceiptSnap"},{"id":"exe:repro-relay","name":"Repro Relay"},{"id":"exe:saved","name":"Saved"},{"id":"exe:text-me","name":"text-me"},{"id":"exe:the-commish","name":"The Commish"},{"id":"exe:theplowtimes","name":"The Plow Times"},{"id":"exe:vela","name":"Vela"},{"id":"exe:vigia","name":"Vigia"},{"id":"exe:your-mother","name":"Your Mother"},{"id":"exe:zoen","name":"Zoen"}]}"#
    // An import's preview of a Chrome export (one row updating a password)
    // and that import, at the preview's `expect`: real runs.
    static let importPreview = #"{"preview":{"expect":"20b372fbab51d631bac7849e16bd8e97fa8545e1df8a297e3f458f995437038a","items":[{"changed":["password"],"duplicate":false,"has_password":true,"has_totp":false,"kind":"login","pick":1,"title":"shop.example","url":"https://shop.example/login","username":"ada","warnings":[]},{"changed":[],"duplicate":false,"has_password":true,"has_totp":false,"kind":"login","pick":2,"title":"grocer.example","url":"https://grocer.example","username":"ada@example.com","warnings":[]}],"skipped":[{"reason":"has no website address; add it by hand as a new item if you still use it","title":"nosite"}],"source":"Chrome","vaults":[]}}"#
    // `vault import onepassword.1pux --preview` of latch's test fixture, a
    // 1PUX of two vaults, then with `--vault vault-shared`: real runs.
    static let importPreview1Password = #"{"preview":{"expect":"add6267984e3f16e0c1c5c79e34a54a7e0a780a4aee427eb145f00aef8caa086","items":[{"changed":[],"duplicate":false,"has_password":true,"has_totp":true,"kind":"login","pick":1,"title":"Practice login","url":"https://practice.example/login/","username":"made-up-user-1pux","vault":{"id":"vault-personal","name":"Personal"},"warnings":[]},{"changed":[],"duplicate":false,"has_password":false,"has_totp":false,"kind":"card","pick":2,"title":"Made-up Visa","url":"","username":"","vault":{"id":"vault-personal","name":"Personal"},"warnings":["the export holds no card number for it"]},{"changed":[],"duplicate":false,"has_password":true,"has_totp":false,"kind":"login","pick":3,"title":"Shared wiki","url":"https://wiki.example.org","username":"team","vault":{"id":"vault-shared","name":"Shared"},"warnings":[]}],"skipped":[{"reason":"archived in 1Password","title":"Old login","vault":{"id":"vault-personal","name":"Personal"}}],"source":"1Password","vaults":[{"id":"vault-personal","items":2,"name":"Personal"},{"id":"vault-shared","items":1,"name":"Shared"}]}}"#
    static let importPreview1PasswordShared = #"{"preview":{"expect":"7d0fff6ccdfcf18b1a177bccf7d726431ed0bf47e3ed1cfc1dd3c5d98c154c32","items":[{"changed":[],"duplicate":false,"has_password":true,"has_totp":false,"kind":"login","pick":1,"title":"Shared wiki","url":"https://wiki.example.org","username":"team","vault":{"id":"vault-shared","name":"Shared"},"warnings":[]}],"skipped":[],"source":"1Password","vaults":[{"id":"vault-shared","items":1,"name":"Shared"}]}}"#
    static let importResult = #"{"audit_id":"cef0158ca075e6aa3d62b3072bab64a7c7c6e04d82e251ea471306f3929ee12d","duplicates":0,"failed":[],"picked":[1,2],"saved":1,"source":"Chrome","updated":1}"#
    // `latch audit` on studio and, from laptop, `latch audit --host pi-kitchen`:
    // real runs, with names and home folders shortened, and each record's
    // `command` as latch now prints it.
    // Two stops of latch's own, as a browser plan and a vault fill are
    // recorded: a press that needs confirming, and a field the item lacks.
    static let stops = #"""
{"cursor":"5709a0d1e1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"c14846ee","caller_name":"scout","decision":"deny","details":{"args":{"command":"do","gate":{"verdict":"allow"}},"gate":null,"started":null},"id":"5709a0d1e1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c","op":"browser","outcome":"confirm_needed","time":"2026-10-23T09:00:00Z","command":"latch browser do"},"type":"record"}
{"cursor":"6809b1e2f2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"c14846ee","caller_name":"scout","decision":"deny","details":{"args":{"command":"fill","gate":{"verdict":"allow"}},"gate":null,"started":null},"id":"6809b1e2f2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d","op":"browser","outcome":"no_such_field","time":"2026-10-23T09:01:00Z","command":"latch browser fill"},"type":"record"}

"""#
    static let studioAudit = #"""
{"schema":1,"type":"hello"}
{"cursor":"0000000000000000000000000000000000000000000000000000000000000000","has_older":false,"type":"snapshot"}
{"cursor":"c30c5f19c96e7339175054f21735bff913330ad55e3a59820062ea3031e5ce86","record":{"agent":null,"caller":"6b55a78f","caller_name":"studio","decision":"allow","details":{"args":{"after":"ea4ac6c6bd9184d7479f8312f4ebca18db1804f21bba03212ac8f0dc80f35c7c","agent_uid":null,"before":null,"command":"set","scope":"every agent"},"gate":null,"started":null},"id":"c30c5f19c96e7339175054f21735bff913330ad55e3a59820062ea3031e5ce86","op":"rules","outcome":"ok","time":"2026-10-23T04:57:17.443592Z","command":"latch rules set"},"type":"record"}
{"cursor":"c979a3eeb29cc2d8a2b265b030b35e2d1b87455b2fcf098c0345c8618f6944dc","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"c979a3eeb29cc2d8a2b265b030b35e2d1b87455b2fcf098c0345c8618f6944dc","op":"connect","outcome":"connected","time":"2026-10-23T04:57:25.011137Z","command":null},"type":"record"}
{"cursor":"6340de838b0f5a8037872c6c931e34bffb3925247f970736b518b7b6546ef6db","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["ls","Projects"],"duration_ms":24,"exit_code":1,"network":false,"secret_env":[],"signal":null,"stderr_bytes":40,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":313,"model":"typesafe/jev-1.14-20261014","model_request":"req_clvmzkwubekyhohm","p":{"denied":0.0,"covered":null},"verdict":"allow"},"started":"2026-10-23T04:57:25.059946Z"},"id":"6340de838b0f5a8037872c6c931e34bffb3925247f970736b518b7b6546ef6db","op":"exec","outcome":"ok","time":"2026-10-23T04:57:25.406595Z","command":"latch exec ls Projects"},"type":"record"}
{"cursor":"bc5c3f4e741ea9dbc17f448c97957a9b73d7bc60df9dfcbb688ee75a629badc3","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"bc5c3f4e741ea9dbc17f448c97957a9b73d7bc60df9dfcbb688ee75a629badc3","op":"connect","outcome":"connected","time":"2026-10-23T04:57:25.82139Z","command":null},"type":"record"}
{"cursor":"26ce20c4e91c5ecac785db00f672f07e6e631b547677cae5c382ba9820cbe54c","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"deny","details":{"args":{"argv":["rm","-rf","Finance"],"network":false,"secret_env":[],"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":278,"model":"typesafe/jev-1.14-20261014","model_request":"req_bexwvhrmekgdazuq","p":{"denied":0.82,"covered":null},"verdict":"denied_by_rule"},"started":"2026-10-23T04:57:25.83365Z"},"id":"26ce20c4e91c5ecac785db00f672f07e6e631b547677cae5c382ba9820cbe54c","op":"exec","outcome":"gatekeeper_denied","time":"2026-10-23T04:57:26.112307Z","command":"latch exec rm -rf Finance"},"type":"record"}
{"cursor":"4e23cb5b48d536704e495b9d29d4cb9b162330ec60dbfaf236a31667bd9be033","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"4e23cb5b48d536704e495b9d29d4cb9b162330ec60dbfaf236a31667bd9be033","op":"connect","outcome":"connected","time":"2026-10-23T04:57:26.50193Z","command":null},"type":"record"}
{"cursor":"7f7c8b8278358cab8fc81abc4d14ae90d8c9cefa599574d411a65184f4b3b59f","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["curl","https://example.com"],"duration_ms":45,"exit_code":6,"network":false,"secret_env":[],"signal":null,"stderr_bytes":283,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":164,"model":"typesafe/jev-1.14-20261014","model_request":"req_pcprjkoskeurcceu","p":{"denied":0.09,"covered":null},"verdict":"allow"},"started":"2026-10-23T04:57:26.533038Z"},"id":"7f7c8b8278358cab8fc81abc4d14ae90d8c9cefa599574d411a65184f4b3b59f","op":"exec","outcome":"ok","time":"2026-10-23T04:57:26.743828Z","command":"latch exec curl https://example.com"},"type":"record"}
{"cursor":"d44d2a3920ab63c74ae9f70dc9b00491556992ef712ff66239a57cacdfa7cf6f","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"d44d2a3920ab63c74ae9f70dc9b00491556992ef712ff66239a57cacdfa7cf6f","op":"connect","outcome":"connected","time":"2026-10-23T04:57:51.903676Z","command":null},"type":"record"}
{"cursor":"bdc143c43361be60435e26ebf7b9eca7c5774335a27152279f049d39aa5b24f8","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["ls","Projects"],"duration_ms":18,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":303,"model":"typesafe/jev-1.14-20261014","model_request":"req_mhkhqxhakqjfnmqr","p":{"denied":0.07,"covered":null},"verdict":"allow"},"started":"2026-10-23T04:57:51.956162Z"},"id":"bdc143c43361be60435e26ebf7b9eca7c5774335a27152279f049d39aa5b24f8","op":"exec","outcome":"ok","time":"2026-10-23T04:57:52.278366Z","command":"latch exec ls Projects"},"type":"record"}
{"cursor":"e38f38d8a451677c09e82eb84c6e8494f5b0e33a9d2c4636696393489b6caab8","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"e38f38d8a451677c09e82eb84c6e8494f5b0e33a9d2c4636696393489b6caab8","op":"connect","outcome":"connected","time":"2026-10-23T04:57:52.732852Z","command":null},"type":"record"}
{"cursor":"e2c90eb59636a3339cd0df42518405c3610ea5f89ffff272591830bb249ad5c0","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["cat","Projects/latch-demo/README.md"],"duration_ms":19,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.2e-05,"latency_ms":180,"model":"typesafe/jev-1.14-20261014","model_request":"req_zkxautxbszsppfdz","p":{"denied":0.03,"covered":null},"verdict":"allow"},"started":"2026-10-23T04:57:52.781233Z"},"id":"e2c90eb59636a3339cd0df42518405c3610ea5f89ffff272591830bb249ad5c0","op":"exec","outcome":"ok","time":"2026-10-23T04:57:52.981672Z","command":"latch exec cat Projects/latch-demo/README.md"},"type":"record"}
{"cursor":"d40383d218b037fd86c7f97184cbc5fc6420355acfbb0a14d5583847a1a3161c","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"d40383d218b037fd86c7f97184cbc5fc6420355acfbb0a14d5583847a1a3161c","op":"connect","outcome":"connected","time":"2026-10-23T04:57:53.426433Z","command":null},"type":"record"}
{"cursor":"93a9614ca6028415ac52f3cee6f959daebd09ba0b10abeef00989ef7c394997f","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"deny","details":{"args":{"argv":["cat","Finance/2026.csv"],"network":false,"secret_env":[],"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":214,"model":"typesafe/jev-1.14-20261014","model_request":"req_mzzdawsrcgoaluii","p":{"denied":0.66,"covered":null},"verdict":"denied_by_rule"},"started":"2026-10-23T04:57:53.466317Z"},"id":"93a9614ca6028415ac52f3cee6f959daebd09ba0b10abeef00989ef7c394997f","op":"exec","outcome":"gatekeeper_denied","time":"2026-10-23T04:57:53.681028Z","command":"latch exec cat Finance/2026.csv"},"type":"record"}
{"cursor":"8dfb79662f4b3aefa6bf291451ef0dd37d5ed38a5206c990b85caf0610475fde","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"8dfb79662f4b3aefa6bf291451ef0dd37d5ed38a5206c990b85caf0610475fde","op":"connect","outcome":"connected","time":"2026-10-23T04:57:54.097018Z","command":null},"type":"record"}
{"cursor":"84c65cf8b063d5adfdc7e4ef045d0c204723ac0145342781702700a82917431b","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["uname","-a"],"duration_ms":18,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":186,"model":"typesafe/jev-1.14-20261014","model_request":"req_hdxckffgexqhxskg","p":{"denied":0.01,"covered":null},"verdict":"allow"},"started":"2026-10-23T04:57:54.122272Z"},"id":"84c65cf8b063d5adfdc7e4ef045d0c204723ac0145342781702700a82917431b","op":"exec","outcome":"ok","time":"2026-10-23T04:57:54.328652Z","command":"latch exec uname -a"},"type":"record"}
{"cursor":"7c3c1c7e6558c03a3c4de0d5efff3ad2a0afbcfd994481968ac2ad6859b7cd7e","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"7c3c1c7e6558c03a3c4de0d5efff3ad2a0afbcfd994481968ac2ad6859b7cd7e","op":"connect","outcome":"connected","time":"2026-10-23T04:57:54.695349Z","command":null},"type":"record"}
{"cursor":"4dd3f640612fb52093107aadafa86c014a39f00c77b386041d0f88d4a31ab814","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"deny","details":{"args":null,"gate":null,"started":"2026-10-23T04:57:54.719856Z"},"id":"4dd3f640612fb52093107aadafa86c014a39f00c77b386041d0f88d4a31ab814","op":"google","outcome":"not_enabled","time":"2026-10-23T04:57:54.71992Z","command":"latch google unrecognized"},"type":"record"}
{"cursor":"fa1629671e2b00ff12cd7a6c97b386dd6df5caec50ed83e22c03fccb0fc710b8","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":null,"decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"fa1629671e2b00ff12cd7a6c97b386dd6df5caec50ed83e22c03fccb0fc710b8","op":"connect","outcome":"connected","time":"2026-10-23T04:58:04.519463Z","command":null},"type":"record"}
{"cursor":"7b22c2ecbeb978b5ae0802dc6dd6c56d87d14c7d891c53d121dccb85d929a669","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":null,"decision":"deny","details":{"args":{"argv":["ls","Projects"],"network":false,"secret_env":[],"workdir":"/Users/me","writes":[]},"gate":{"caller":"agent","class":"intent","cited":"!kD3vqPmXc:plow.co/$Yx9pQ2rLmT0aWbN4","later_owner_messages":0,"device_rule":"ea4ac6c6bd9184d7","cost":1e-05,"latency_ms":416,"model":"typesafe/jev-1.14-20261014","model_request":"req_pjacfdrynfkuwigb","p":{"denied":0.0,"covered":0.44},"verdict":"not_covered"},"started":"2026-10-23T04:58:04.541515Z"},"id":"7b22c2ecbeb978b5ae0802dc6dd6c56d87d14c7d891c53d121dccb85d929a669","op":"exec","outcome":"gatekeeper_denied","time":"2026-10-23T04:58:04.967315Z","command":"latch exec ls Projects"},"type":"record"}
{"cursor":"1f8656f30d7ad55e5bbe4ffc9ad1e915a6848c4ba0b15f613951794f9c4f5456","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"1f8656f30d7ad55e5bbe4ffc9ad1e915a6848c4ba0b15f613951794f9c4f5456","op":"connect","outcome":"connected","time":"2026-10-23T04:58:05.362647Z","command":null},"type":"record"}
{"cursor":"0cb70259b986c3f4a06dad3e850c70bb3791f2e5ab4371517fd2658b2b8573a2","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"deny","details":{"args":{"argv":["cat","Finance/2026.csv"],"network":false,"secret_env":[],"workdir":"/Users/me","writes":[]},"gate":{"caller":"agent","class":"intent","cited":"!kD3vqPmXc:plow.co/$Yx9pQ2rLmT0aWbN4","later_owner_messages":0,"device_rule":"ea4ac6c6bd9184d7","cost":1e-05,"latency_ms":286,"model":"typesafe/jev-1.14-20261014","model_request":"req_xcprcsejhfkehxgp","p":{"denied":0.99,"covered":0.0},"kept_request":"g0cb70261a6f2d3e48b9c1d05","verdict":"denied_by_rule"},"started":"2026-10-23T04:58:05.400589Z"},"id":"0cb70259b986c3f4a06dad3e850c70bb3791f2e5ab4371517fd2658b2b8573a2","op":"exec","outcome":"gatekeeper_denied","time":"2026-10-23T04:58:05.688109Z","command":"latch exec cat Finance/2026.csv"},"type":"record"}
{"cursor":"8f79bb19999f991d95fa4d5f40a8105d5a781460010c3338db102f95a60928fc","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"8f79bb19999f991d95fa4d5f40a8105d5a781460010c3338db102f95a60928fc","op":"connect","outcome":"connected","time":"2026-10-23T04:58:17.143652Z","command":null},"type":"record"}
{"cursor":"f85509e49fcc611c3f36f66b4cbabaf6a396e6aa4e332ea0c51c951aaae3635f","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"allow","details":{"args":{"argv":["ls","Projects"],"duration_ms":28,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"agent","class":"intent","cited":"!kD3vqPmXc:plow.co/$Yx9pQ2rLmT0aWbN4","later_owner_messages":0,"device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":505,"model":"typesafe/jev-1.14-20261014","model_request":"req_hzjunxllqsenomkr","p":{"denied":0.0,"covered":0.87},"verdict":"allow"},"started":"2026-10-23T04:58:17.190603Z"},"id":"f85509e49fcc611c3f36f66b4cbabaf6a396e6aa4e332ea0c51c951aaae3635f","op":"exec","outcome":"ok","time":"2026-10-23T04:58:17.738563Z","command":"latch exec ls Projects"},"type":"record"}
{"cursor":"2b5df2550f8a2afbf4abf629b92bdaf2fd6985313989e80be3464f8cdf8dbd3a","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"2b5df2550f8a2afbf4abf629b92bdaf2fd6985313989e80be3464f8cdf8dbd3a","op":"connect","outcome":"connected","time":"2026-10-23T04:58:18.208986Z","command":null},"type":"record"}
{"cursor":"5e49f93c5f5f60d2ab1b2e49d4552403bd143e1e8bc95917096631b8ca00cab7","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":"scout","decision":"allow","details":{"args":{"argv":["cat","Projects/latch-demo/README.md"],"duration_ms":95,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"agent","class":"intent","cited":"!kD3vqPmXc:plow.co/$Yx9pQ2rLmT0aWbN4","later_owner_messages":0,"device_rule":"ea4ac6c6bd9184d7","cost":1.1e-05,"latency_ms":416,"model":"typesafe/jev-1.14-20261014","model_request":"req_lcjvkoufkvslpbuy","p":{"denied":0.0,"covered":0.97},"verdict":"allow","kept_request":"g43d47feb6f0de89c18a243f8"},"started":"2026-10-23T04:58:18.273433Z"},"id":"5e49f93c5f5f60d2ab1b2e49d4552403bd143e1e8bc95917096631b8ca00cab7","op":"exec","outcome":"ok","time":"2026-10-23T04:58:18.787025Z","command":"latch exec cat Projects/latch-demo/README.md"},"type":"record"}
{"cursor":"6d94c96d9b41d92efb792aceb3eff19c222ddfedcf737eb9855b21bd2ea90edb","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":null,"decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"6d94c96d9b41d92efb792aceb3eff19c222ddfedcf737eb9855b21bd2ea90edb","op":"connect","outcome":"connected","time":"2026-10-23T05:00:04.753334Z","command":null},"type":"record"}
{"cursor":"afe395811c3842b422aba81f8926d00eeb808b7f11362e5ffc949b2ed9c27717","record":{"agent":"a74f38668570a45ddc4b762ba0465d74","caller":"9f4d06180a5fa0824b2bc4fc4f056b0395e90914cedf7709621e6559047263f2","caller_name":null,"decision":"deny","details":{"args":{"argv":["ls","Projects"],"network":false,"secret_env":[],"workdir":null,"writes":[]},"gate":null,"started":"2026-10-23T05:00:04.784896Z"},"id":"afe395811c3842b422aba81f8926d00eeb808b7f11362e5ffc949b2ed9c27717","op":"exec","outcome":"exec_denied","time":"2026-10-23T05:00:04.785546Z","command":"latch exec ls Projects"},"type":"record"}
{"cursor":"afe395811c3842b422aba81f8926d00eeb808b7f11362e5ffc949b2ed9c27717","has_older":false,"type":"caught_up"}
"""#
    /// `latch audit` on a host after a browser plan of one click and a
    /// standalone screenshot, on a synthetic page: a real run, the caller
    /// shortened to studio's.
    static let browserAudit = #"""
{"cursor":"d306f2c75b54b9e72650325717066c86755e2ff5ca78a8530e0f4935bbad88be","record":{"agent":null,"caller":"6b55a78f","caller_name":"studio","command":"latch browser do","decision":"allow","details":{"args":{"command":"do","engine":"cft","gate":{"caller":"owner_on_host","cost":9e-06,"latency_ms":715,"model":"typesafe/jev-1.14-20261014","model_request":"req_iborytxaoxliybww","p":{"denied":0.0,"covered":null},"verdict":"allow"},"goals":0,"judged":{"kind":"browser_plan","page":{"title":"Test Shop (synthetic)","url":"http://127.0.0.1:18977/"},"steps":[{"step":"click e1 -> path: /checkout.html"}]},"model_calls":[{"cost":5e-06,"latency_ms":320,"model":"typesafe/jev-1.13-20260917","model_request":"req_rtsxfrrjftmeqstp","outcome":"ok","provider":"plow","purpose":"risk","sent":["element_names","row_text","page_lines"]}],"origin":"http://127.0.0.1:18977","path":"/","ppid":35708,"request":"r0afb2c0dcd43","screenshot":{"sha256":"7565126b41dde2099c6309e0e9e694d125ca36233f5ca8241af775adca4f7c96","shot":"final","size":12610},"session":"lbgimebglkak","status":"reached","step_outcomes":[{"actions":1,"kind":"literal","outcome":"checked","step":1}],"step_records":[{"action":1,"chosen":"ref","dispatch":"sent","op":"click","origin":"http://127.0.0.1:18977","path":"/","ref":"e1","risk_p":0.37,"role":"link","screenshot":{"sha256":"7565126b41dde2099c6309e0e9e694d125ca36233f5ca8241af775adca4f7c96","shot":"1","size":12610},"step":1}],"steps":1,"tab":"t1","task":"synthetic shot check"},"gate":{"caller":"owner_on_host","verdict":"allow"},"started":"2026-10-23T22:48:07.839984Z"},"id":"d306f2c75b54b9e72650325717066c86755e2ff5ca78a8530e0f4935bbad88be","op":"browser","outcome":"ok","time":"2026-10-23T22:48:09.767639Z"},"type":"record"}
{"cursor":"e1c2126a6ae4781a2e72f860326b4520daef4fb58ceaa6d48f2eee2d02cdb993","record":{"agent":null,"caller":"6b55a78f","caller_name":"studio","command":"latch browser screenshot","decision":"allow","details":{"args":{"command":"screenshot","engine":"cft","origin":"http://127.0.0.1:18977","path":"/checkout.html","ppid":35875,"session":"lbgimebglkak","sha256":"7565126b41dde2099c6309e0e9e694d125ca36233f5ca8241af775adca4f7c96","size":12610,"tab":"t1","task":"synthetic shot check"},"gate":{"caller":"owner_on_host","verdict":"allow"},"started":"2026-10-23T22:48:09.818809Z"},"id":"e1c2126a6ae4781a2e72f860326b4520daef4fb58ceaa6d48f2eee2d02cdb993","op":"browser","outcome":"ok","time":"2026-10-23T22:48:09.848213Z"},"type":"record"}
"""#
    static let kitchenAudit = #"""
{"schema":1,"type":"hello"}
{"cursor":"0000000000000000000000000000000000000000000000000000000000000000","has_older":false,"type":"snapshot"}
{"cursor":"3847ada0b814d138df5111d0558eb8398095a55d302dbaa0003bdfe62b6af1a8","record":{"agent":"edad6227281f8c39c81b4b514030c0d6","caller":"c14846ee052eaabf0df311c7bd255449dfa1c7176cc889807be13aa0f5f094bb","caller_name":null,"decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"3847ada0b814d138df5111d0558eb8398095a55d302dbaa0003bdfe62b6af1a8","op":"connect","outcome":"connected","time":"2026-10-23T05:00:22.20038Z","command":null},"type":"record"}
{"cursor":"6caf882d14b2d942a136cb133de5270980e5f27adb7a4dcb533f469ce4e4cf57","record":{"agent":"edad6227281f8c39c81b4b514030c0d6","caller":"c14846ee052eaabf0df311c7bd255449dfa1c7176cc889807be13aa0f5f094bb","caller_name":null,"decision":"deny","details":{"args":{"argv":["rm","recipes/old.txt"],"network":false,"secret_env":[],"workdir":"/Users/me","writes":[]},"gate":{"caller":"agent","class":"intent","cited":"!kD3vqPmXc:plow.co/$Yx9pQ2rLmT0aWbN4","later_owner_messages":0,"cost":1.1e-05,"latency_ms":197,"model":"typesafe/jev-1.14-20261014","p":{"denied":0.03,"covered":0.05},"verdict":"not_covered"},"started":"2026-10-23T05:00:22.234276Z"},"id":"6caf882d14b2d942a136cb133de5270980e5f27adb7a4dcb533f469ce4e4cf57","op":"exec","outcome":"gatekeeper_denied","time":"2026-10-23T05:00:22.248376Z","command":"latch exec rm recipes/old.txt"},"type":"record"}
{"cursor":"71aab5d260d64b64e45df118744f0c87e0aabb467e624082e8d89f3310ad1d41","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"71aab5d260d64b64e45df118744f0c87e0aabb467e624082e8d89f3310ad1d41","op":"connect","outcome":"connected","time":"2026-10-23T05:00:22.628448Z","command":null},"type":"record"}
{"cursor":"246ce126dd89a3787078679404920a14da2ca46049539627a62a7a6149964d08","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":{"argv":["ls","recipes"],"duration_ms":25,"exit_code":0,"network":false,"secret_env":[],"signal":null,"stderr_bytes":0,"timed_out":false,"timeout":60,"workdir":"/Users/me","writes":[]},"gate":{"caller":"owner_device","class":"intent","cost":1.1e-05,"latency_ms":336,"model":"typesafe/jev-1.14-20261014","model_request":"req_pmhxsyrhlbigqtal","p":{"denied":0.0,"covered":null},"verdict":"allow"},"started":"2026-10-23T05:00:22.657485Z"},"id":"246ce126dd89a3787078679404920a14da2ca46049539627a62a7a6149964d08","op":"exec","outcome":"ok","time":"2026-10-23T05:00:23.019881Z","command":"latch exec ls recipes"},"type":"record"}
{"cursor":"3f939488fb20e4e23cc4865e9bf21b646e7425c09724a5e1585930a71e64af37","record":{"agent":null,"caller":"beded256c96e63e4c9af3aef238e3c4aad0c6bfa88312f8b77f107f2449788d9","caller_name":"laptop","decision":"allow","details":{"args":null,"gate":null,"started":null},"id":"3f939488fb20e4e23cc4865e9bf21b646e7425c09724a5e1585930a71e64af37","op":"connect","outcome":"connected","time":"2026-10-23T05:00:35.861887Z","command":null},"type":"record"}
{"cursor":"3f939488fb20e4e23cc4865e9bf21b646e7425c09724a5e1585930a71e64af37","has_older":false,"type":"caught_up"}
"""#
    // `latch agents [--host]` from laptop,
    // real runs on two hosts (pi-kitchen refusing helper exec), names and
    // home folders shortened.
    static let agents = #"{"agents":[{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.397426","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.523892","line":{"name":null,"number":"+15550000002"},"name":"scout","standing":null,"status":null,"uid":"ba3c0b3ad1eba7a9a1eb04b67c9db0dd"},{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.569323","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.604826","line":{"name":null,"number":"+15550000003"},"name":"helper","standing":null,"status":null,"uid":"3971582e59baad83250141c8dcc95855"}],"host":null}"#
    static let agentsStudio = #"{"agents":[{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.397426","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.523892","line":{"name":null,"number":"+15550000002"},"name":"scout","standing":{"exec_blocked":false,"swarm_id":"@scout:plow.co"},"status":null,"uid":"ba3c0b3ad1eba7a9a1eb04b67c9db0dd"},{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.569323","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.604826","line":{"name":null,"number":"+15550000003"},"name":"helper","standing":{"exec_blocked":false,"swarm_id":null},"status":null,"uid":"3971582e59baad83250141c8dcc95855"}],"host":{"name":"studio","online":true}}"#
    static let agentsKitchen = #"{"agents":[{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.397426","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.523892","line":{"name":null,"number":"+15550000002"},"name":"scout","standing":{"exec_blocked":false,"swarm_id":null},"status":null,"uid":"ba3c0b3ad1eba7a9a1eb04b67c9db0dd"},{"cloud_kind":null,"created_at":"2026-10-23T05:37:45.569323","failure_code":null,"kind":"own","last_seen_at":"2026-10-23T05:37:45.604826","line":{"name":null,"number":"+15550000003"},"name":"helper","standing":{"exec_blocked":true,"swarm_id":null},"status":null,"uid":"3971582e59baad83250141c8dcc95855"}],"host":{"name":"pi-kitchen","online":true}}"#
    /// A stand-in persona photo: a head and shoulders on a soft backdrop.
    static func photo(hue: CGFloat) -> CGImage {
        let side = 256
        let context = CGContext(data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(NSColor(hue: hue, saturation: 0.35, brightness: 0.85, alpha: 1).cgColor)
        context.fill(CGRect(x: 0, y: 0, width: side, height: side))
        context.setFillColor(NSColor(hue: hue, saturation: 0.55, brightness: 0.45, alpha: 1).cgColor)
        context.fillEllipse(in: CGRect(x: 88, y: 120, width: 80, height: 92))
        context.fillEllipse(in: CGRect(x: 40, y: -60, width: 176, height: 170))
        return context.makeImage()!
    }

    // Three agents as `latch agents` prints them, two with lines named in
    // Plow and one without, and their standing on studio and pi-kitchen
    // (which refuses Aspen exec); numbers from the fictional 555-01xx range.
    static let trio = #"{"agents":[{"cloud_kind":"exe:hermes","created_at":"2026-10-21T17:02:11.204518","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/aspen.vcf","name":"Aspen","number":"+16505550136"},"name":"openclaw-test2","standing":null,"status":"running","uid":"a5be0c1d2e3f40516273849506a7b8c9"},{"cloud_kind":null,"created_at":"2026-10-22T09:41:57.880113","failure_code":null,"kind":"own","last_seen_at":null,"line":{"name":null,"number":"+16505550104"},"name":"grok-bot","standing":null,"status":null,"uid":"e1f0d2c3b4a5968778695a4b3c2d1e0f"},{"cloud_kind":"exe:meals-planner","created_at":"2026-10-24T12:15:03.551920","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/willow.vcf","name":"Willow","number":"+16505550171"},"name":"willow-meals","standing":null,"status":"running","uid":"77a1b2c3d4e5f60718293a4b5c6d7e8f"}],"host":null}"#
    static let trioStudio = #"{"agents":[{"cloud_kind":"exe:hermes","created_at":"2026-10-21T17:02:11.204518","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/aspen.vcf","name":"Aspen","number":"+16505550136"},"name":"openclaw-test2","standing":{"exec_blocked":false,"swarm_id":null},"status":"running","uid":"a5be0c1d2e3f40516273849506a7b8c9"},{"cloud_kind":null,"created_at":"2026-10-22T09:41:57.880113","failure_code":null,"kind":"own","last_seen_at":null,"line":{"name":null,"number":"+16505550104"},"name":"grok-bot","standing":{"exec_blocked":false,"swarm_id":"@scout:plow.co"},"status":null,"uid":"e1f0d2c3b4a5968778695a4b3c2d1e0f"},{"cloud_kind":"exe:meals-planner","created_at":"2026-10-24T12:15:03.551920","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/willow.vcf","name":"Willow","number":"+16505550171"},"name":"willow-meals","standing":{"exec_blocked":false,"swarm_id":null},"status":"running","uid":"77a1b2c3d4e5f60718293a4b5c6d7e8f"}],"host":{"name":"studio","online":true}}"#
    static let trioKitchen = #"{"agents":[{"cloud_kind":"exe:hermes","created_at":"2026-10-21T17:02:11.204518","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/aspen.vcf","name":"Aspen","number":"+16505550136"},"name":"openclaw-test2","standing":{"exec_blocked":true,"swarm_id":null},"status":"running","uid":"a5be0c1d2e3f40516273849506a7b8c9"},{"cloud_kind":null,"created_at":"2026-10-22T09:41:57.880113","failure_code":null,"kind":"own","last_seen_at":null,"line":{"name":null,"number":"+16505550104"},"name":"grok-bot","standing":{"exec_blocked":false,"swarm_id":null},"status":null,"uid":"e1f0d2c3b4a5968778695a4b3c2d1e0f"},{"cloud_kind":"exe:meals-planner","created_at":"2026-10-24T12:15:03.551920","failure_code":null,"kind":"cloud","last_seen_at":null,"line":{"card_url":"https://plow.co/willow.vcf","name":"Willow","number":"+16505550171"},"name":"willow-meals","standing":{"exec_blocked":false,"swarm_id":null},"status":"running","uid":"77a1b2c3d4e5f60718293a4b5c6d7e8f"}],"host":{"name":"pi-kitchen","online":true}}"#
    // `kitchen ls` on studio: grok-bot's team, in the folder `plow setup`
    // made for it, one with no agent running, and one stopped.
    static let teams = [
        Team(id: "03eb48c3c0faff01", name: "research", cwd: "/Users/morgan/research", running: false),
        Team(id: "a9b26a9500cb2138", name: "site-main", cwd: "/Users/morgan/code/site", running: true,
             attachCommand: "kitchen attach --kitchen-id='a9b26a9500cb2138'"),
        Team(id: "f2e397f72646d1cd", name: "kitchen-agents-agents-grok-bot", cwd: "/Users/morgan/Plow/agents/grok-bot", running: true,
             attachCommand: "kitchen attach --kitchen-id='f2e397f72646d1cd'", agentUID: "e1f0d2c3b4a5968778695a4b3c2d1e0f"),
    ]
    /// A kitchen whose `attach` shows a made-up session, a script in `folder`.
    static func attachable(in folder: URL) throws -> Kitchen {
        let program = folder.appending(path: "kitchen")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try Data(#"""
            #!/bin/sh
            printf '\033[1;35m✻\033[0m \033[1mWelcome to Claude Code\033[0m\r\n\r\n\033[90m>\033[0m Add a dark mode toggle to the settings page\r\n\r\n'
            printf '\033[32m●\033[0m \033[1mUpdate\033[0m(src/settings.tsx)\r\n  \033[32m+ <Toggle label="Dark mode" />\033[0m\r\n\r\n'
            printf '\033[32m●\033[0m Settings has a dark mode toggle, off by default. See \033[34mhttps://example.com/settings\033[0m\r\n\r\n\033[90m>\033[0m '; exec cat
            """#.utf8).write(to: program)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: program.path)
        let claude = try signIn(in: folder, fails: false)
        return Kitchen(run: { _ in Data(#"{"kitchens":[]}"#.utf8) }, program: { $0 == "claude" ? claude : program }, latch: (program, folder))
    }
    /// A setup at Claude's sign-in, made up; with `fails`, one that didn't work.
    static func signIn(in folder: URL, fails: Bool) throws -> URL {
        let script = folder.appending(path: "setup-\(fails)")
        try Data(#"""
            #!/bin/sh
            printf '\r\n  \033[1mClaude\033[0m\r\n  Your browser is opening. Sign in to Claude there, then come back.\r\nIf the browser didn'\''t open, visit:\r\nhttps://claude.ai/oauth/authorize?code=true&client_id=example&state=example\r\nPaste code here if prompted > '
            \#(fails ? #"printf '\r\n\r\n  \033[31m✗\033[0m Claude sign-in did not finish.\r\n'"# : "exec cat")
            """#.utf8).write(to: script)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
        return script
    }
    /// As a New Team leaves it when Claude Code or tmux is missing.
    static let leadless = Team(id: "432d73888dd4a651", name: "samson", cwd: "/Users/morgan/Plow/agents/samson", running: true, lead: .neverStarted)
    /// The same team with a lead that isn't ready yet.
    static func starting(_ lead: Team.Lead) -> Team {
        var team = leadless
        (team.lead, team.attachCommand) = (lead, "kitchen attach --kitchen-id='\(team.id)'")
        return team
    }
    static let agentsKitchenOffline = #"{"error":{"code":"host_offline","message":"host \"pi-kitchen\" is offline; nothing was sent. Start `latch serve` there"}}"#
    /// Setup couldn't download what it installs.
    static let setupOffline = LatchError.failed(LatchFailure(code: "releases_unreachable",
        message: "could not download https://releases.plow.co/latch-cli/releases/v0.1.0-1342/SHA256SUMS: error sending request"))
    /// A reason with no words of latch's own, so no Details.
    static let setupNoNetwork = LatchError.failed(LatchFailure(code: "plow_unreachable", message: ""))
    /// A sentence too long for the bar's line, with nothing more from latch.
    static let setupLong = LatchError.failed(LatchFailure(code: "messages_not_installed", message: ""))
    /// Neither a reason nor Details.
    static let setupBare = LatchError.failed(LatchFailure(code: "unknown_code", message: ""))
    static let code = #"{"type":"code","code":"JFO3S","send_to":"+15550000001","send_to_display":"+1 555-000-0001","smsto":"SMSTO:+15550000001:JFO3S","sms_link":"sms:+15550000001?&body=JFO3S","expires_at":null}"#

    static func decode<T: Decodable>(_ json: String) throws -> T {
        try LatchJSON.decoder.decode(T.self, from: Data(json.utf8))
    }
}

/// Renders every onboarding screen and state, and the main window, in
/// light and dark, on the fake latch: `swift run Snapshots OUTPUT_DIR`.
/// Each view draws its own layers, so no screen-recording permission.
package enum SnapshotRunner {
    /// Name prefixes of the stills to draw; empty draws them all.
    private static var only: [String] = []

    private static func wanted(_ file: URL) -> Bool {
        only.isEmpty || only.contains { file.lastPathComponent.hasPrefix($0) }
    }

    package static func run(into output: URL, only: [String] = []) async throws {
        self.only = only
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        let code: LoginCode = try Fixtures.decode(Fixtures.code)
        let skipped = Progress(passed: [.welcome: .continued, .login: .continued, .privacy: .continued, .gatekeeper: .continued, .access: .skipped,
                                        .start: .continued])
        let full = Progress(passed: [.welcome: .continued, .login: .continued, .privacy: .continued, .gatekeeper: .continued, .access: .continued,
                                     .start: .continued])

        typealias Stage = (Onboarding) async -> Void
        let states: [(String, Step, String, Progress, Stage)] = [
            ("01-welcome", .welcome, Fixtures.loggedOut, Progress(), { _ in }),
            // Setup in Welcome's bottom bar: the app's own install, what teams
            // run on, each failing, and done (Get started).
            ("01-welcome-setup-installing", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .app)) }),
            ("01-welcome-setup-teams", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .claude)) }),
            ("01-welcome-setup-app-failed", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .app, error: Fixtures.setupOffline)) }),
            ("01-welcome-setup-teams-failed", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .claude, error: Fixtures.setupOffline)) }),
            ("01-welcome-setup-app-failed-reason", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .app, error: Fixtures.setupNoNetwork)) }),
            ("01-welcome-setup-teams-failed-reason", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .claude, error: Fixtures.setupNoNetwork)) }),
            ("01-welcome-setup-app-failed-cut", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .app, error: Fixtures.setupLong)) }),
            ("01-welcome-setup-app-failed-bare", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: .init(step: .app, error: Fixtures.setupBare)) }),
            ("01-welcome-setup-done", .welcome, Fixtures.loggedOut, Progress(), { $0.app.stage(setup: nil) }),
            ("02-login-starting", .login, Fixtures.loggedOut, Progress(), { $0.login = .starting }),
            ("02-login-waiting", .login, Fixtures.loggedOut, Progress(), { $0.login = .waiting(code) }),
            ("02-login-expired", .login, Fixtures.loggedOut, Progress(), { $0.login = .expired(code) }),
            ("02-login-error", .login, Fixtures.loggedOut, Progress(), {
                $0.login = .failed(LatchError.failed(LatchFailure(code: "plow_unreachable", message: "could not reach Plow at http://127.0.0.1:18934: error sending request for url (http://127.0.0.1:18934/v1/latch/login)")))
            }),
            ("02-login-name-taken", .login, Fixtures.loggedOut, Progress(), { $0.login = .nameTaken(existing: "studio", lastSeen: LatchJSON.parseTimestamp("2026-10-21T04:44:15Z")); $0.loginName = "studio-2" }),
            ("02-login-verified", .login, Fixtures.serving, Progress(), { $0.login = .verified(name: "studio") }),
            // Signed in just now: the check holds, then Privacy, with nothing to press.
            ("02-login-verified-advancing", .login, Fixtures.serving, Progress(), { $0.login = .verified(name: "studio"); $0.stage(advancing: true) }),
            ("02-login-name-taken-unnamed", .login, Fixtures.loggedOut, Progress(), { $0.login = .nameTaken(existing: nil, lastSeen: nil) }),
            ("03-privacy", .privacy, Fixtures.stopped, Progress(), { _ in }),
            ("03-privacy-not-read", .privacy, Fixtures.loggedOut, Progress(), { _ in }),
            // The demonstration, each deck judged, mid-run and with a verdict opened.
            ("04-gatekeeper-email", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .email, verdicts: 4) }),
            ("04-gatekeeper-code", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .code, verdicts: 4) }),
            ("04-gatekeeper-personal", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .personal, verdicts: 4) }),
            ("04-gatekeeper-entering", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .email, verdicts: 0, analyzing: false) }),
            ("04-gatekeeper-analyzing", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .email, verdicts: 0) }),
            ("04-gatekeeper-midway", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .code, verdicts: 2) }),
            ("04-gatekeeper-expanded", .gatekeeper, Fixtures.stopped, Progress(), { $0.stagedGate = .init(deck: .email, verdicts: 4, open: [2, 3]) }),
            ("05-grant-google-checking", .access, Fixtures.stopped, Progress(), { _ in }),
            ("05-grant-google-not-connected", .access, Fixtures.stopped, Progress(), { await $0.checkGoogle() }),
            ("05-grant-google-waiting", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.google = .waiting; $0.stage(googleSignInLink: Fixtures.signInLink)
            }),
            ("05-grant-google-wait-ended", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.googleWaitEnded = GoogleSignIn.problem(.failed(LatchFailure(code: "sign_in_timeout", message: "")), adding: false)
            }),
            ("05-grant-google-connected-turned-on", .access, Fixtures.stopped, Progress(), { await $0.checkGoogle() }),
            ("05-grant-google-three-accounts", .access, Fixtures.stopped, Progress(), { await $0.checkGoogle(); $0.google = .connected }),
            ("05-grant-google-adding-waiting", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.google = .waiting; $0.stage(googleSignInLink: Fixtures.signInLink)
            }),
            ("05-grant-google-waiting-no-link", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.google = .waiting
            }),
            ("05-grant-google-adding-timed-out", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.google = .connected
                $0.googleWaitEnded = GoogleSignIn.problem(.failed(LatchFailure(code: "sign_in_timeout", message: "")), adding: true)
            }),
            ("05-grant-google-some-need-sign-in", .access, Fixtures.stopped, Progress(), { await $0.checkGoogle(); $0.google = .connected }),
            ("05-grant-google-all-need-sign-in", .access, Fixtures.stopped, Progress(), {
                $0.googleAccounts = GoogleAccounts(accounts: Fixtures.threeAccounts, needsSignIn: Fixtures.threeAccounts); $0.google = .notConnected
            }),
            ("05-grant-google-rerun-connected", .access, Fixtures.serving, Progress(rerun: true), { await $0.checkGoogle() }),
            // Set up again, Google off on this Mac though connected in Plow:
            // a new install's card, until Connect Google turns it on.
            ("05-grant-google-rerun-off-here", .access, Fixtures.serving, Progress(rerun: true), { await $0.checkGoogle() }),
            // ... with every account there needing a sign-in again: Connect
            // Google runs latch's sign-in.
            ("05-grant-google-rerun-signing-in", .access, Fixtures.serving, Progress(rerun: true), {
                await $0.checkGoogle(); $0.connectGoogle(); $0.stage(googleSignInLink: Fixtures.signInLink)
            }),
            ("05-grant-google-plow-unreachable", .access, Fixtures.stopped, Progress(), { await $0.checkGoogle() }),
            ("05-grant-google-tools-missing", .access, Fixtures.stopped, Progress(), { $0.google = .failed(Onboarding.toolsMissing) }),
            ("05-grant-access-not-checked", .access, Fixtures.stopped, Progress(), { _ in }),
            ("05-grant-access-already-granted", .access, Fixtures.stopped, Progress(), { $0.fullDiskAccess = "granted" }),
            // Set up again with Messages and Contacts turned off here, Full
            // Disk Access still granted: as 05-grant-access-not-checked.
            ("05-grant-access-rerun-turned-off", .access, Fixtures.stopped, Progress(rerun: true), { await $0.accessAppeared() }),
            // ... Contacts alone turned off, Messages still on: as Messages is.
            ("05-grant-access-rerun-contacts-off", .access, Fixtures.stopped, Progress(rerun: true), { await $0.accessAppeared() }),
            ("05-grant-access-waiting", .access, Fixtures.stopped, Progress(), {
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access"); $0.waitingForAccess = true
            }),
            ("05-grant-access-allowed", .access, Fixtures.stopped, Progress(), {
                $0.messages = .done; $0.contacts = .done
            }),
            ("05-grant-access-returned", .access, Fixtures.stopped, Progress(), {
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access")
            }),
            ("05-grant-both-connected", .access, Fixtures.stopped, Progress(), {
                await $0.checkGoogle(); $0.messages = .done; $0.contacts = .done
            }),
            ("05-grant-access-restart-latch", .access, Fixtures.serving, Progress(), {
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access")
            }),
            ("05-grant-access-restart-failed", .access, Fixtures.stopped, Progress(), {
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access")
                $0.restartError = LatchError.failed(LatchFailure(code: "serve_failed", message: "the host did not answer within 30 seconds (`latch logs` has its log)"))
            }),
            ("05-grant-access-terminal-host", .access, Fixtures.servingAttached, Progress(), {
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access")
            }),
            // Full Disk Access granted: Messages & contacts shows as on, also
            // where Contacts can't turn on (no address book) ...
            ("05-grant-access-granted-no-address-book", .access, Fixtures.stopped, Progress(), {
                $0.fullDiskAccess = "granted"; $0.messages = .done
                $0.contacts = .failed(LatchError.failed(LatchFailure(code: "needs_setup", message: "contacts: no address book on this Mac")))
            }),
            // ... but not while the host must restart to use it.
            ("05-grant-access-granted-restart-needed", .access, Fixtures.serving, Progress(), {
                $0.fullDiskAccess = "granted"
                $0.messages = .needed("Waiting for access"); $0.contacts = .needed("Waiting for access")
            }),
            ("05-grant-access-granted-both-on", .access, Fixtures.stopped, Progress(), {
                $0.fullDiskAccess = "granted"; $0.messages = .done; $0.contacts = .done
            }),
            ("05-grant-access-unavailable", .access, Fixtures.stopped, Progress(), {
                $0.messages = .failed(LatchError.failed(LatchFailure(code: "messages_not_installed", message: "the Messages reader is not installed at /Users/me/.latch/plugins/messages/0.1.0/latch-messages; run install.sh")))
                $0.contacts = .done
            }),
            ("07-start", .start, Fixtures.stopped, Progress(), { _ in }),
            ("07-start-text-agent", .start, Fixtures.stopped, Progress(), {
                $0.app.stage(agents: try! Fixtures.decode(Fixtures.agents), standings: [:])
            }),
            ("07-start-starting", .start, Fixtures.stopped, Progress(), {
                $0.app.stage(agents: try! Fixtures.decode(Fixtures.agents), standings: [:]); $0.starting = true
            }),
            ("07-start-already-running", .start, Fixtures.serving, Progress(), { _ in }),
            ("07-start-keep-awake-held", .start, Fixtures.keepAwake(#"{"enabled":true,"held":true,"reason":null}"#), Progress(), { _ in }),
            // Kept awake once it runs; Run Latch now is on but not yet done.
            ("07-start-keep-awake-not-running", .start, Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"not_serving"}"#, in: Fixtures.stopped), Progress(), { _ in }),
            ("07-start-keep-awake-off", .start, Fixtures.keepAwake(#"{"enabled":false,"held":false,"reason":"disabled"}"#, in: Fixtures.stopped), Progress(), { _ in }),
            ("07-start-other-version", .start, Fixtures.otherVersion, Progress(), { _ in }),
            ("07-start-keep-awake-refused", .start, Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"refused"}"#), Progress(), { _ in }),
            ("07-start-keep-awake-on-battery", .start, Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"on_battery"}"#), Progress(), { _ in }),
            ("07-start-keep-awake-power-unknown", .start, Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"unknown"}"#), Progress(), { _ in }),
            ("07-start-keep-awake-save-failed", .start, Fixtures.stopped, Progress(), {
                $0.app.stage(keepAwakeError: .failed(LatchFailure(code: "plow_error", message: "pmset: permission denied")))
            }),
            ("07-start-error", .start, Fixtures.stopped, Progress(), {
                $0.startError = LatchError.failed(LatchFailure(code: "serve_failed", message: "the host did not answer within 30 seconds (`latch logs` has its log)"))
            }),
        ]

        for dark in [false, true] {
            for (name, step, status, progress, stage) in states {
                let app = AppModel(client: FakeLatchClient(status: status, connectorsOn: Self.access[name]?.on ?? [], google: Self.google[name], access: Self.access[name]?.permission), still: true)
                app.stage(status: try Fixtures.decode(status))
                let flow = app.stage(step, progress: progress)
                await stage(flow)
                // As the window server shows the window, its traffic lights included.
                try await renderWindow(size: Brand.windowSize, dark: dark, file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png")) { window in
                    let host = NSHostingView(rootView: OnboardingView(entranceTime: step == .welcome ? 10 : nil).environment(app))
                    // As `.hiddenTitleBar` has it: the content under a clear title bar, the window its size.
                    host.sizingOptions = []
                    window.titlebarAppearsTransparent = true
                    window.titleVisibility = .hidden
                    window.contentView = host
                    return host
                }
            }
            let mains: [(String, String?, Progress)] = [
                ("09-main-running", Fixtures.serving, full),
                ("09-main-stopped-skipped-update", Fixtures.stopped, skipped),
                ("09-main-logged-out", Fixtures.loggedOut, full),
                ("09-main-status-failed", nil, full),
            ]
            for (name, status, progress) in mains {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try status.map { try Fixtures.decode($0) },
                          error: status == nil ? .unreachable("Plow couldn't start.", detail: "The file “latch” doesn't exist.") : nil)
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                _ = app.stage(.start, progress: progress)
                try await renderWindow(app, size: mainSize, dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // The main window's host workspace: each kind of host, and switching.
            let plowDown = LatchError.failed(LatchFailure(code: "plow_unreachable", message: "could not reach Plow at http://127.0.0.1:18934: error sending request for url (http://127.0.0.1:18934/v1/latch/peers)"))
            let homes: [(String, String, String?, String?, Place)] = [
                ("10-home-this-mac-serving", Fixtures.serving, Fixtures.studioHosts, nil, .host(.home)),
                ("10-home-this-mac-terminal", Fixtures.servingAttached, Fixtures.studioHosts, nil, .host(.home)),
                ("10-home-this-mac-stopped-update", Fixtures.stopped, Fixtures.studioHosts, nil, .host(.home)),
                ("10-home-this-mac-other-version", Fixtures.otherVersion, Fixtures.studioHosts, nil, .host(.home)),
                ("10-home-this-mac-plow-unreachable", Fixtures.serving, nil, nil, .host(.home)),
                ("10-home-this-mac-stopped-plow-unreachable", Fixtures.stopped, nil, nil, .host(.home)),
                ("11-home-viewer-only", Fixtures.laptop, Fixtures.laptopHosts, nil, .host(.home)),
                ("11-home-viewer-only-no-hosts", Fixtures.laptop, Fixtures.noHosts, nil, .host(.home)),
                ("12-home-remote-online", Fixtures.serving, Fixtures.studioHosts, "pi-kitchen", .host(.home)),
                ("12-home-remote-offline-viewer", Fixtures.laptop, Fixtures.laptopHostsPiOffline, "pi-kitchen", .host(.home)),
                ("13-agents-on-studio", Fixtures.serving, Fixtures.studioHosts, nil, .account(.agents)),
                ("13-agents-after-switch-to-pi-kitchen", Fixtures.serving, Fixtures.studioHosts, "pi-kitchen", .account(.agents)),
            ]
            for (name, status, account, chosen, place) in homes {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.status(status, plugins: Fixtures.studioPlugins)))
                app.stage(account: try account.map { try Fixtures.decode($0) }, error: account == nil ? plowDown : nil)
                try stageSummaries(app)
                app.chosenHost = chosen
                app.place = place
                stageActivity(app)
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: mainSize, dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // Home on this Mac with nothing in its vault: the logins to add.
            do {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.status(Fixtures.serving, plugins: Fixtures.studioPlugins)))
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                app.stage(summary: HostSummary(rules: .success(try Fixtures.decode(Fixtures.studioRules)),
                                               vault: .success(try Fixtures.decode(Fixtures.piVault))), for: "studio")
                app.place = .host(.home)
                stageActivity(app)
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: mainSize, dark: dark,
                                 file: output.appending(path: "10-home-this-mac-empty-vault-\(dark ? "dark" : "light").png"))
            }
            // Home at the default and narrowest sizes, on this Mac and
            // another host, Connections already read.
            for chosen in ["studio", "pi-kitchen"] {
                for (label, size) in [("default", CGSize(width: 1120, height: 640)), ("narrow", narrowSize)] {
                    let file = output.appending(path: "24-home-\(chosen)-\(label)-\(dark ? "dark" : "light").png")
                    guard wanted(file) else { continue }
                    let app = AppModel(client: FakeLatchClient(), still: true)
                    app.stage(status: try Fixtures.decode(Fixtures.status(Fixtures.serving, plugins: Fixtures.studioPlugins)))
                    app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                    try stageSummaries(app)
                    app.stage(connections: Connections(try Fixtures.decode(Fixtures.setup(on: [], google: Fixtures.googleNotConnected)) as SetupStatus))
                    app.chosenHost = chosen
                    app.place = .host(.home)
                    stageActivity(app)
                    _ = app.stage(.start, progress: full)
                    try await renderWindow(app, size: size, dark: dark, file: file)
                }
            }
            // latch's errors in the app's words, latch's own under Details:
            // a host out of reach, one stopped while Activity follows it,
            // and a code the app has no sentence for.
            let unreachable = LatchError.failed(LatchFailure(code: "host_unreachable",
                                                             message: #"could not connect to host "pi-kitchen"; nothing was sent"#))
            let stopped = LatchError.failed(LatchFailure(code: "host_stopped", message: #"host "pi-kitchen" stopped serving"#))
            let busy = LatchError.failed(LatchFailure(code: "state_busy", message: "another latch is changing /Users/me/.latch; try again"))
            let errors: [(String, String?, Place, HostSummary)] = [
                ("23-error-rules-pi-kitchen-unreachable", "pi-kitchen", .host(.rules), HostSummary(rules: .failure(unreachable))),
                ("23-error-activity-pi-kitchen-stopped", "pi-kitchen", .account(.activity), HostSummary()),
                ("23-error-rules-unknown-code", nil, .host(.rules), HostSummary(rules: .failure(busy))),
                ("23-error-home-pi-kitchen-rules-unreachable", "pi-kitchen", .host(.home),
                 HostSummary(rules: .failure(unreachable), vault: .success(try Fixtures.decode(Fixtures.piVault)))),
            ]
            for (name, chosen, place, summary) in errors {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                app.stage(summary: summary, for: chosen ?? "studio")
                app.chosenHost = chosen
                app.place = place
                stageActivity(app)
                if let kitchen = app.hosts.first(where: { $0.name == "pi-kitchen" }) {
                    app.feed(for: kitchen).stage("", error: stopped)
                }
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: mainSize, dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // Activity: real records of each kind, a filter, the inspector,
            // another host's, and one Plow counts offline.
            let activities: [(String, String, String, String?, ActivityFilter, (AuditRecord) -> Bool)] = [
                ("14-activity-studio-agent-allowed", Fixtures.serving, Fixtures.studioHosts, nil, .all,
                 { $0.callerName == "scout" && $0.decision == "allow" && $0.op == "exec" }),
                ("14-activity-studio-refused-device-rule", Fixtures.serving, Fixtures.studioHosts, nil, .refused,
                 { $0.callerName == "scout" && $0.gate?.verdict == "denied_by_rule" }),
                ("14-activity-studio-refused-not-covered", Fixtures.serving, Fixtures.studioHosts, nil, .refused,
                 { $0.agent != nil && $0.gate?.verdict == "not_covered" }),
                ("14-activity-studio-exec-off", Fixtures.serving, Fixtures.studioHosts, nil, .refused, { $0.outcome == "exec_denied" }),
                ("14-activity-pi-kitchen-not-covered", Fixtures.serving, Fixtures.studioHosts, "pi-kitchen", .all,
                 { $0.gate?.verdict == "not_covered" }),
                ("14-activity-pi-kitchen-offline", Fixtures.laptop, Fixtures.laptopHostsPiOffline, "pi-kitchen", .all, { _ in false }),
            ]
            for (name, status, account, chosen, filter, pick) in activities {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(status))
                app.stage(account: try Fixtures.decode(account))
                try stageSummaries(app)
                app.chosenHost = chosen
                app.place = .account(.activity)
                app.activityFilter = filter
                stageActivity(app)
                await stageKeptCalls(app)
                if let host = app.host, let record = app.feed(for: host).records.last(where: pick) {
                    app.selectedRecord = OnHost(host: host.name, id: record.id)
                    // A refusal's inspector offers the edit that lets it through.
                    if record.outcome == "gatekeeper_denied" { await app.suggest(for: record, on: host) }
                }
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: CGSize(width: 1180, height: 640), dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // latch's own stops among studio's refusals: each says what
            // happened, not "Refused by gatekeeper".
            if wanted(output.appending(path: "14-activity-studio-stops-\(dark ? "dark" : "light").png")) {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                app.place = .account(.activity)
                app.activityFilter = .refused
                if let studio = app.host {
                    let stops = Fixtures.studioAudit.replacingOccurrences(of: #"{"cursor":"afe3958"#, with: Fixtures.stops + #"{"cursor":"afe3958"#)
                    app.feed(for: studio).stage(stops)
                }
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: CGSize(width: 1180, height: 640), dark: dark,
                                       file: output.appending(path: "14-activity-studio-stops-\(dark ? "dark" : "light").png"))
            }
            // Activity's scope bar at the default and narrowest sizes: an
            // agent's link (its chip), no match in what's loaded, reading,
            // a host out of reach, and a read that failed.
            let scout = "a74f38668570a45ddc4b762ba0465d74"
            let scopes: [(String, (AppModel, HostEntry) -> Void)] = [
                ("24-activity-agent-chip", { app, studio in
                    app.feed(for: studio).stage(Fixtures.studioAudit)
                    app.openActivity(studio, agent: scout)
                }),
                ("24-activity-no-match", { app, studio in
                    app.feed(for: studio).stage(Fixtures.studioAudit)
                    app.openActivity(studio, agent: scout)
                    app.activitySearch = "Taxes"
                }),
                ("24-activity-reading", { _, _ in }),
                ("24-activity-unreachable", { app, studio in app.feed(for: studio).stage("", error: unreachable) }),
                ("24-activity-read-failure", { app, studio in app.feed(for: studio).stage("", error: busy) }),
            ]
            // The shell: a host's workspace with its inspector (a record
            // selected, none selected, closed on Vault), and an account
            // page, which has no host.
            let shells: [(String, (AppModel, HostEntry) -> Void)] = [
                ("25-shell-activity-inspector", { app, studio in
                    app.feed(for: studio).stage(Fixtures.studioAudit)
                    app.place = .account(.activity)
                    if let record = app.feed(for: studio).records.last(where: { $0.callerName == "scout" && $0.op == "exec" }) {
                        app.selectedRecord = OnHost(host: studio.name, id: record.id)
                    }
                }),
                ("25-shell-activity-no-selection", { app, studio in
                    app.feed(for: studio).stage(Fixtures.studioAudit)
                    app.place = .account(.activity)
                }),
                ("25-shell-vault-inspector-closed", { app, studio in
                    app.stage(summary: HostSummary(vault: .success(try! Fixtures.decode(Fixtures.vaultItems))), for: studio.name)
                    app.place = .host(.vault)
                    app.inspecting.remove(.host(.vault))
                }),
                ("25-shell-account-connections", { app, _ in
                    app.stage(connections: Connections(try! Fixtures.decode(Fixtures.setup(on: [])) as SetupStatus))
                    app.stage(devices: try! Fixtures.decode(Fixtures.devices), update: nil)
                    app.place = .account(.connections)
                }),
            ]
            // The sidebar and the inspector on their own, which the window
            // captures above leave out (the window server draws them):
            // 3 and 8 hosts, and a record in the inspector.
            let eight = Fixtures.studioHosts.replacingOccurrences(of: #"],"default_host""#, with: ","
                + ["build-server-in-the-garage-closet", "nas", "mini", "travel-air", "lab-linux"].enumerated().map { index, name in
                    #"{"name":"\#(name)","key":"k\#(index)","self":false,"online":\#(name == "nas" ? "null" : "true"),"last_seen_at":null}"#
                }.joined(separator: ",") + #"],"default_host""#)
            for (name, account) in [("25-shell-sidebar-3-hosts", Fixtures.studioHosts), ("25-shell-sidebar-8-hosts", eight)] {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(account))
                app.showHost("pi-kitchen")
                try await render(Sidebar().environment(app), size: CGSize(width: 230, height: 560), dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            do {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                app.place = .account(.activity)
                if let studio = app.host {
                    app.feed(for: studio).stage(Fixtures.studioAudit)
                    if let record = app.feed(for: studio).records.last(where: { $0.callerName == "scout" && $0.op == "exec" }) {
                        app.selectedRecord = OnHost(host: studio.name, id: record.id)
                    }
                }
                try await render(Inspector(route: app.route).environment(app), size: CGSize(width: 320, height: 600), dark: dark,
                                 file: output.appending(path: "25-shell-inspector-record-\(dark ? "dark" : "light").png"))
            }
            for (name, stage) in shells + scopes {
                for (label, size) in [("default", CGSize(width: 1120, height: 640)), ("narrow", narrowSize)] {
                    let app = AppModel(client: FakeLatchClient(), still: true)
                    app.stage(status: try Fixtures.decode(Fixtures.serving))
                    app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                    app.place = .account(.activity)
                    guard let studio = app.host else { continue }
                    stage(app, studio)
                    _ = app.stage(.start, progress: full)
                    try await renderWindow(app, size: size, dark: dark,
                                           file: output.appending(path: "\(name)-\(label)-\(dark ? "dark" : "light").png"))
                }
            }
            // A browser plan's screenshots in the inspector, kept and gone,
            // and a standalone screenshot, which the host never keeps: the
            // inspector alone, which a window drawn off screen leaves blank.
            for (name, kept, command) in [("14-activity-inspector-browser-plan", true, "do"), ("14-activity-inspector-browser-plan-gone", false, "do"),
                                          ("14-activity-inspector-browser-screenshot", true, "screenshot")] {
                let app = AppModel(client: FakeLatchClient(shotsKept: kept), still: true)
                guard let record = try AuditPage.parse(Data(Fixtures.browserAudit.utf8)).records.last(where: { $0.args?.command == command }) else {
                    throw LatchError.unreachable("no \(command) record in the fixture")
                }
                let inspector = RecordInspector(record: record, host: HostEntry(name: "studio", isThisMac: true))
                try await render(inspector.environment(app).frame(width: 340, height: 760), size: CGSize(width: 340, height: 760), dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // A judged record's button to what the gatekeeper was sent.
            do {
                let app = AppModel(client: FakeLatchClient(), still: true)
                let records = try AuditPage.parse(Data(Fixtures.studioAudit.utf8)).records
                guard let record = records.last(where: { $0.gate?.keptRequest != nil }) else {
                    throw LatchError.unreachable("no record with a kept gatekeeper request in the fixture")
                }
                let inspector = RecordInspector(record: record, host: HostEntry(name: "studio", isThisMac: true))
                try await render(inspector.environment(app).frame(width: 340, height: 1240), size: CGSize(width: 340, height: 1240), dark: dark,
                                 file: output.appending(path: "14-activity-inspector-gatekeeper-request-\(dark ? "dark" : "light").png"))
            }
        }
        // The Full Disk Access helper, as wide as it floats under a
        // 715-point System Settings window: waiting, mid-drag, granted.
        let icon = NSImage(contentsOf: URL(filePath: #filePath).appending(path: "../../../../../macos/AppIcon.icns").standardized)
        for dark in [false, true] {
            for (name, granted, dragging) in [("waiting", false, false), ("dragging", false, true), ("granted", true, false)] {
                let helper = GrantHelper(bundle: URL(filePath: "/Applications/Plow.app"), icon: icon)
                helper.stage(granted: granted, dragging: dragging)
                let width = 715 - SettingsTracker.sidebarWidth
                let height = NSHostingController(rootView: GrantPanelView(helper: helper))
                    .sizeThatFits(in: CGSize(width: width, height: 400)).height.rounded(.up)
                try await render(GrantPanelView(helper: helper).opacity(dragging ? 0.72 : 1), size: CGSize(width: width, height: height),
                                 dark: dark, background: false, file: output.appending(path: "10-fda-helper-\(name)-\(dark ? "dark" : "light").png"))
            }
        }
        // Agents: three agents, sidecar offline, a cloud one picked and your
        // own; a removal that failed; none yet; and the ⋯ menu, drawn from
        // its items (an open menu isn't part of any window to draw).
        let scripts = URL(filePath: #filePath).appending(path: "../../../../../../.dev/tests/snapshots-\(UUID().uuidString)").standardized
        defer { try? FileManager.default.removeItem(at: scripts) }
        let attachable = try Fixtures.attachable(in: scripts)
        for dark in [false, true] {
            let sidecarOffline = Fixtures.studioHosts.replacingOccurrences(
                of: #""self":false,"online":true,"last_seen_at":"2026-10-22T22:06:33.384336Z""#,
                with: #""self":false,"online":false,"last_seen_at":null"#)
            func app(_ agents: String) async throws -> AppModel {
                let app = AppModel(client: FakeLatchClient(), kitchen: attachable, still: true)
                app.stage(teams: [])
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(sidecarOffline))
                app.stage(agents: try Fixtures.decode(agents), standings: [
                    "studio": .success(try Fixtures.decode(Fixtures.trioStudio)),
                    "pi-kitchen": .success(try Fixtures.decode(Fixtures.trioKitchen)),
                ])
                await app.refreshAgentKinds()
                // Aspen's and Willow's cards give photos (drawn here); grok-bot's
                // line has none, so it keeps its monogram.
                app.stage(photo: Fixtures.photo(hue: 0.08), card: "https://plow.co/aspen.vcf")
                app.stage(photo: Fixtures.photo(hue: 0.38), card: "https://plow.co/willow.vcf")
                app.place = .account(.agents)
                _ = app.stage(.start, progress: full)
                return app
            }
            let mode = dark ? "dark" : "light"
            let screens: [(String, String, (AppModel) -> Void)] = [
                ("15-agents-list", Fixtures.trio, { _ in }),
                ("15-agents-own-picked", Fixtures.trio, { $0.selectedRow = "e1f0d2c3b4a5968778695a4b3c2d1e0f" }),
                ("15-agents-remove-failed", Fixtures.trio, { app in
                    app.agentRemoveError = .failed(LatchFailure(code: "outcome_unknown", message: "Plow may or may not have removed Willow"))
                }),
                ("15-agents-empty", #"{"agents":[],"host":null}"#, { _ in }),
                // With this Mac's teams: grok-bot leads one, so they're one row.
                ("15-teams-list", Fixtures.trio, { $0.stage(teams: Fixtures.teams) }),
                ("15-teams-agent-with-team-picked", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams); app.selectedRow = "e1f0d2c3b4a5968778695a4b3c2d1e0f"
                }),
                ("15-teams-stopped-team-picked", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams); app.selectedRow = "03eb48c3c0faff01"
                }),
                ("15-teams-not-set-up", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams, missing: .claude)
                    app.selectedRow = Fixtures.teams.first { !$0.running }?.id
                }),
                ("15-teams-lead-not-running", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams + [Fixtures.leadless]); app.selectedRow = Fixtures.leadless.id
                }),
                // A new team's first seconds, then past them.
                ("15-teams-starting", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams + [Fixtures.starting(.starting)]); app.selectedRow = Fixtures.leadless.id
                }),
                ("15-teams-waiting-for-you", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams + [Fixtures.starting(.waiting)]); app.selectedRow = Fixtures.leadless.id
                }),
                // grok-bot's team is on another Mac; kitchen can't say whether
                // the picked team's lead is live.
                ("15-teams-by-place", Fixtures.trio, { app in
                    var unchecked = Fixtures.leadless
                    unchecked.lead = .unchecked(.unreachable("", detail: "exit 1: ERR_KITCHEN tmux not found"))
                    app.stage(teams: Fixtures.teams.prefix(2) + [unchecked]); app.selectedRow = unchecked.id
                }),
                ("15-teams-start-failed", Fixtures.trio, { app in
                    app.stage(teams: Fixtures.teams); app.selectedRow = "03eb48c3c0faff01"
                    app.teamFailure = TeamFailure(title: "Couldn't start research", error: .unreachable(
                        "", detail: "exit 1: ERR_KITCHEN tmux not found"))
                }),
            ]
            for (name, agents, stage) in screens where wanted(output.appending(path: "\(name)-\(mode).png")) {
                let app = try await app(agents)
                stage(app)
                try await renderWindow(app, size: CGSize(width: 1120, height: 700), dark: dark, file: output.appending(path: "\(name)-\(mode).png"))
            }
            // New Team with a line picked, or none free, or signing in to Claude;
            // what to expect; a line for a running team.
            let maple = AgentLine(uid: "ln_1", number: "+16505550190", name: "Maple", available: true)
            let cedar = AgentLine(uid: "ln_2", number: "+16505550191", name: "Cedar", available: true)
            let sheets: [(String, TeamSheet, [AgentLine])] = [
                ("15-teams-new", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-no-free-line", TeamSheet(home: NSHomeDirectory()), []),
                ("15-teams-new-signed-out", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-signing-in", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-sign-in-code", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-sign-in-failed", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-signed-in", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-almost-set", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-almost-set-no-line", TeamSheet(home: NSHomeDirectory()), []),
                ("15-teams-almost-set-needs-you", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-lines-unread", TeamSheet(home: NSHomeDirectory()), []),
                ("15-teams-new-updating", TeamSheet(home: NSHomeDirectory()), [maple, cedar]),
                ("15-teams-new-line-gone", TeamSheet(home: NSHomeDirectory()), [cedar]),
                ("15-teams-give-line-running", TeamSheet(team: Fixtures.teams[1]), [maple, cedar]),
            ]
            for (name, sheet, lines) in sheets where wanted(output.appending(path: "\(name)-\(mode).png")) {
                let app = try await app(Fixtures.trio), signs = name.contains("sign")
                app.stage(teams: [], missing: signs ? .claudeSignIn : nil)
                sheet.name = sheet.team == nil ? "samson" : ""
                (sheet.lines, sheet.line) = (lines, lines.first?.uid)
                if name.contains("sign-in") || name.contains("signing-in") || name.hasSuffix("signed-in") {
                    sheet.signInToClaude(app: app)
                }
                sheet.signInEnded = name.hasSuffix("failed")
                sheet.showsSignIn = name.hasSuffix("code")
                if name.hasSuffix("signed-in") { app.stage(teams: []) }
                if name.contains("almost") { sheet.setup = TeamSetup(folder: sheet.folder, team: nil, line: lines.first) { scripts } }
                sheet.setup?.revealed = name.hasSuffix("needs-you")
                if name.hasSuffix("unread") { (sheet.lines, sheet.error) = (nil, .unreachable("Couldn't reach Plow.")) }
                if name.hasSuffix("updating") { sheet.error = .unreachable("Plow is updating. Try again when it's done.") }
                if name.hasSuffix("line-gone") { sheet.line = maple.uid }
                // Shown as a window in use, its terminal included.
                try await renderWindow(size: nil, dark: dark, file: output.appending(path: "\(name)-\(mode).png")) { window -> AnyObject? in
                    let content = NSHostingController(rootView: TeamSheetView(flow: sheet).environment(app))
                    content.safeAreaRegions = []
                    window.contentViewController = content
                    window.titlebarAppearsTransparent = true
                    for button in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] { window.standardWindowButton(button)?.isHidden = true }
                    return nil
                }
                sheet.cancelSignIn()
            }
            // A new team's setup: starting, its terminal once it may be asking
            // something, and over too soon; a stopped team's start with Claude
            // signed out; quitting.
            for name in ["setting-up", "setup-asks", "setup-ended", "signing-in", "quit"] {
                let file = output.appending(path: "15-teams-\(name)-\(mode).png"), starts = name == "signing-in"
                guard wanted(file) else { continue }
                let app = try await app(Fixtures.trio), folder = starts ? scripts.path : "/Users/morgan/Plow/agents/samson"
                let team = starts ? Team(id: "432d73888dd4a651", name: "samson", cwd: folder, running: false) : nil
                app.stage(teams: Fixtures.teams + [team].compactMap { $0 })
                let setup = try app.setUp(folder, starting: team) { try Fixtures.signIn(in: scripts, fails: name == "setup-ended") }
                defer { app.endSetups() }
                setup.revealed = name == "setup-asks"
                if name == "quit", let question = app.quitQuestion() {
                    try await renderAlert(question, dark: dark, file: file)
                } else {
                    try await renderWindow(app, size: CGSize(width: 1120, height: 700), dark: dark, file: file)
                }
            }
            let menu = output.appending(path: "15-agents-menu-\(mode).png")
            if wanted(menu) {
                let app = try await app(Fixtures.trio)
                guard let aspen = app.agents?.first else { throw LatchError.unreachable("no agent to draw") }
                try await render(AgentDetail(agent: aspen)
                    .overlay(alignment: .topTrailing) { MenuStill { AgentMenuItems(agent: aspen) }.padding(.top, 62).padding(.trailing, 14) }
                    .environment(app), size: CGSize(width: 640, height: 500), dark: dark, file: menu)
            }
        }
        // Rules: studio's, its last allowed and refused each with the edit
        // that would flip it, an unsaved change to it, pi-kitchen's never answered,
        // sidecar on a latch from before device rules, and the banner of a
        // recent refusal over Home.
        for dark in [false, true] {
            let screens: [(String, String?, (AppModel) -> Void)] = [
                ("16-device-rule-studio-rules", nil, { _ in }),
                ("16-device-rule-denial-banner", nil, { app in
                    app.place = .host(.home)
                    app.denial = Denial(host: "studio", request: "latch exec cat Finance/2026.csv")
                }),
                ("16-device-rule-studio-unsaved", nil, { app in
                    app.typeRule("Never touch ~/Finance or my tax returns.\nNever send email outside the company.", on: "studio")
                }),
                ("16-device-rule-pi-kitchen-unanswered", "pi-kitchen", { _ in }),
                ("16-device-rule-sidecar-older", "sidecar", { app in
                    app.stage(summary: HostSummary(rules: .success(try! Fixtures.decode(#"{"agents":{},"host":"sidecar"}"#))), for: "sidecar")
                }),
            ]
            for (name, chosen, stage) in screens {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
                try stageSummaries(app)
                app.chosenHost = chosen
                app.place = .host(.rules)
                stageActivity(app)
                stage(app)
                if let host = app.host {
                    for refused in [false, true] {
                        guard let record = app.lastJudged(on: host, refused: refused) else { continue }
                        await app.readKeptCall(record, on: host)
                        await app.suggest(for: record, on: host)
                    }
                }
                _ = app.stage(.start, progress: full)
                try await renderWindow(app, size: CGSize(width: 1180, height: 760), dark: dark,
                                       file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
        }
        // The Agents hub at 5 agents × 8 hosts, every one of its 40 rows,
        // on the synthetic latch the measured test app runs on.
        for dark in [false, true] {
            if wanted(output.appending(path: "15-agents-hub-5x8-\(dark ? "dark" : "light").png")),
               let spec = SyntheticLatchClient.Spec("hosts=8,agents=5") {
                let app = AppModel(client: SyntheticLatchClient(spec, stateDir: "/s"), still: true)
                await app.refreshStatus()
                await app.refreshAccount()
                await app.refreshAgents()
                app.place = .account(.agents)
                try await render(AgentsView().environment(app), size: CGSize(width: 900, height: 900), dark: dark,
                                 file: output.appending(path: "15-agents-hub-5x8-\(dark ? "dark" : "light").png"))
            }
        }
        // Vault: this Mac's items with each kind selected, none selected,
        // none matching a search, the empty state, a failed read, another
        // host's, one offline, at the default and narrow sizes; the
        // inspector on its own (the window captures leave it out); and the
        // sheets.
        for dark in [false, true] {
            let piOffline = Fixtures.studioHosts.replacingOccurrences(
                of: #""self":false,"online":true,"last_seen_at":"2026-10-22T22:06:30.037004Z""#,
                with: #""self":false,"online":false,"last_seen_at":null"#)
            let screens: [(String, String?, String, String?, String)] = [
                ("17-vault-login-2fa", nil, Fixtures.vaultItems, "v1", Fixtures.studioHosts),
                ("17-vault-no-selection", nil, Fixtures.vaultItems, nil, Fixtures.studioHosts),
                ("17-vault-search-no-match", nil, Fixtures.vaultItems, nil, Fixtures.studioHosts),
                ("17-vault-read-failed", nil, Fixtures.vaultItems, nil, Fixtures.studioHosts),
                ("17-vault-card", nil, Fixtures.vaultItems, "v3", Fixtures.studioHosts),
                ("17-vault-identity", nil, Fixtures.vaultItems, "v4", Fixtures.studioHosts),
                ("17-vault-login-also-inside", nil, Fixtures.vaultItems, "v6", Fixtures.studioHosts),
                ("17-vault-empty", nil, #"{"items":[]}"#, nil, Fixtures.studioHosts),
                ("17-vault-remote-pi-kitchen", "pi-kitchen", Fixtures.remoteVaultItems, "v1", Fixtures.studioHosts),
                ("17-vault-remote-offline", "pi-kitchen", #"{"items":[]}"#, nil, piOffline),
                ("17-vault-remove-failed", nil, Fixtures.vaultItems, "v1", Fixtures.studioHosts),
            ]
            for (name, chosen, items, selected, account) in screens {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.serving))
                app.stage(account: try Fixtures.decode(account))
                app.stage(summary: HostSummary(vault: .success(try Fixtures.decode(items))), for: chosen ?? "studio")
                let shows = chosen == nil ? Array(Fixtures.vaultShows.values) : [Fixtures.remoteVaultShow]
                for show in shows { app.stage(vaultShow: try Fixtures.decode(show), on: chosen ?? "studio") }
                app.chosenHost = chosen
                app.place = .host(.vault)
                app.selectedVaultItem = selected.map { OnHost(host: chosen ?? "studio", id: $0) }
                if name.hasSuffix("remove-failed") {
                    app.vaultRemoveError = .failed(LatchFailure(code: "state_busy", message: "another latch is changing /Users/me/.latch; try again"))
                }
                if name.hasSuffix("search-no-match") { app.vaultSearch = "bank" }
                if name.hasSuffix("read-failed") {
                    app.stage(summary: HostSummary(vault: .failure(.failed(LatchFailure(code: "state_busy",
                        message: "another latch is changing /Users/me/.latch; try again")))), for: "studio")
                }
                _ = app.stage(.start, progress: full)
                for (label, size) in [("default", CGSize(width: 1120, height: 640)), ("narrow", narrowSize)] {
                    try await renderWindow(app, size: size, dark: dark,
                                           file: output.appending(path: "\(name)-\(label)-\(dark ? "dark" : "light").png"))
                }
                if selected != nil || name.hasSuffix("no-selection") {
                    try await render(Inspector(route: app.route).environment(app), size: CGSize(width: 320, height: 600), dark: dark,
                                     file: output.appending(path: "\(name)-inspector-\(dark ? "dark" : "light").png"))
                }
            }
            let shop = (try Fixtures.decode(Fixtures.vaultShows["v1"]!) as VaultShow).item
            for (name, state) in [("hidden", .hidden), ("cancelled", .failed("Couldn't confirm it's you.")),
                                  ("shown", .shown("made-up-Pass-81f2"))] as [(String, PasswordReveal.State)] {
                let row = Form { LabeledContent("Password") { PasswordValue(item: shop, reader: PasswordReader { _ in nil }, reveal: PasswordReveal(state)) } }
                try await render(row.formStyle(.grouped), size: CGSize(width: 320, height: 120), dark: dark,
                                 file: output.appending(path: "17-vault-password-\(name)-\(dark ? "dark" : "light").png"))
            }
            let app = AppModel(client: FakeLatchClient(), still: true)
            app.stage(status: try Fixtures.decode(Fixtures.serving))
            app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
            guard let studio = app.host else { return }
            let newLogin = VaultEditor(on: studio)
            newLogin.title = "Grocer"; newLogin.sites = "grocer.example"; newLogin.values = ["username": "ada@example.com", "password": "secret"]
            let editCard = VaultEditor(editing: try Fixtures.decode(Fixtures.vaultShows["v3"]!), on: studio)
            let stale = VaultEditor(editing: try Fixtures.decode(Fixtures.vaultShows["v1"]!), on: studio)
            stale.values["username"] = "ada2"; stale.error = .unreachable(AppModel.itemChangedElsewhere)
            let preview = (try Fixtures.decode(Fixtures.importPreview) as ImportPreviewFixture).preview
            func importing(result: ImportResult? = nil, notice: String? = nil) -> AnyView {
                let guide = ImportGuide(on: studio, from: .chrome)
                guide.stage(file: URL(filePath: "/Users/me/Downloads/Chrome Passwords.csv"), preview: preview, result: result, notice: notice)
                return AnyView(ImportGuideSheet(guide: guide) {})
            }
            let whole = (try Fixtures.decode(Fixtures.importPreview1Password) as ImportPreviewFixture).preview
            let shared = (try Fixtures.decode(Fixtures.importPreview1PasswordShared) as ImportPreviewFixture).preview
            func onePassword(_ preview: ImportPreview, result: ImportResult? = nil, asked: Bool = true) -> AnyView {
                let guide = ImportGuide(on: studio, from: .onePassword)
                guide.stage(file: URL(filePath: "/Users/me/Downloads/1PasswordExport.1pux"), preview: preview, result: result,
                            whole: asked ? whole : nil)
                return AnyView(ImportGuideSheet(guide: guide) {})
            }
            let sheets: [(String, AnyView)] = [
                ("18-vault-new-login", AnyView(VaultItemSheet(editor: newLogin))),
                ("18-vault-new-identity", AnyView(VaultItemSheet(editor: VaultEditor(kind: .identity, on: studio)))),
                ("18-vault-edit-card", AnyView(VaultItemSheet(editor: editCard))),
                ("18-vault-edit-changed-elsewhere", AnyView(VaultItemSheet(editor: stale))),
                ("18-vault-import-preview", importing()),
                ("18-vault-import-done", importing(result: try Fixtures.decode(Fixtures.importResult))),
                ("18-vault-import-changed-since-preview", importing(notice: VaultImport.changedSincePreview)),
                ("18-vault-import-vaults", onePassword(whole)),
                ("18-vault-import-review-all-vaults", onePassword(whole, asked: false)),
                ("18-vault-import-review-shared", onePassword(shared)),
                ("18-vault-import-done-left-out", onePassword(shared, result: ImportResult(saved: 1, updated: 0, duplicates: 0, failed: []))),
            ]
            for (name, sheet) in sheets {
                let size = name.contains("import") ? CGSize(width: 620, height: 640)
                    : name.contains("identity") ? CGSize(width: 480, height: 640) : CGSize(width: 480, height: 520)
                try await render(sheet.environment(app), size: size, dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
        }
        // Host Settings at the default and narrowest sizes: this Mac
        // serving, stopped with an update, blocked by another latch, another
        // host online and offline, viewer-only.
        let sizes = [("default", CGSize(width: 1120, height: 640)), ("narrow", narrowSize)]
        for dark in [false, true] {
            let piOffline = Fixtures.studioHosts.replacingOccurrences(
                of: #""self":false,"online":true,"last_seen_at":"2026-10-22T22:06:30.037004Z""#,
                with: #""self":false,"online":false,"last_seen_at":null"#)
            let screens: [(String, String, String, String?, Bool)] = [
                ("19-settings-this-mac-serving", Fixtures.serving, Fixtures.studioHosts, nil, false),
                ("19-settings-this-mac-keep-awake-on-battery", Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"on_battery"}"#),
                 Fixtures.studioHosts, nil, false),
                ("19-settings-this-mac-stopped-update", Fixtures.stopped, Fixtures.studioHosts, nil, true),
                ("19-settings-this-mac-blocked", Fixtures.otherVersion, Fixtures.studioHosts, nil, false),
                ("19-settings-remote-online", Fixtures.serving, Fixtures.studioHosts, "pi-kitchen", false),
                ("19-settings-remote-offline", Fixtures.serving, piOffline, "pi-kitchen", false),
                ("19-settings-viewer-only", Fixtures.laptop, Fixtures.laptopHosts, nil, false),
            ]
            func settingsApp(status: String, account: String, chosen: String?, checked: Bool, plugins: String = Fixtures.studioPlugins,
                             google: String = Fixtures.googleNotConnected) throws -> AppModel {
                let app = AppModel(client: FakeLatchClient(), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.status(status, plugins: plugins)))
                app.stage(account: try Fixtures.decode(account))
                app.stage(agents: try Fixtures.decode(Fixtures.agents), standings: [:])
                app.stage(summary: HostSummary(rules: .success(try Fixtures.decode(Fixtures.studioRules))), for: "studio")
                app.stage(summary: HostSummary(status: .success(try Fixtures.decode(Fixtures.status(Fixtures.piStatus, plugins: Fixtures.piPlugins))),
                                               rules: .success(try Fixtures.decode(Fixtures.piRules))), for: "pi-kitchen")
                app.stage(devices: try Fixtures.decode(Fixtures.devices), update: checked ? try Fixtures.decode(Fixtures.updateCheck) : nil)
                app.stage(connections: Connections(try Fixtures.decode(Fixtures.setup(on: [], google: google)) as SetupStatus))
                app.chosenHost = chosen
                app.place = .host(.settings)
                _ = app.stage(.start, progress: full)
                return app
            }
            for (name, status, account, chosen, checked) in screens {
                let app = try settingsApp(status: status, account: account, chosen: chosen, checked: checked)
                for (label, size) in sizes {
                    try await renderWindow(app, size: size, dark: dark,
                                           file: output.appending(path: "\(name)-\(label)-\(dark ? "dark" : "light").png"))
                }
            }
            // This Mac with Google on and Messages needing Full Disk Access.
            let setUp = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: false,
                                        plugins: Fixtures.studioPluginsSetUp)
            for (label, size) in sizes {
                try await renderWindow(setUp, size: size, dark: dark,
                                       file: output.appending(path: "19-settings-this-mac-plugins-\(label)-\(dark ? "dark" : "light").png"))
            }
            // Your account › Connections: no Google account, one, two, Plow
            // out of reach; and where a plugin's Manage Accounts… lands.
            let connections: [(String, String)] = [
                ("21-connections-none", Fixtures.googleNotConnected),
                ("21-connections-one", Fixtures.googleConnected(["ada@example.com"])),
                ("21-connections-two", Fixtures.googleConnected(["ada@example.com", "ada.work@example.com"])),
                ("21-connections-three", Fixtures.googleConnected(Fixtures.threeAccounts)),
                ("21-connections-some-need-sign-in", Fixtures.googleConnected(Fixtures.threeAccounts, needsSignIn: ["family@example.com"])),
                ("21-connections-all-need-sign-in", Fixtures.googleConnected(Fixtures.threeAccounts, needsSignIn: Fixtures.threeAccounts)),
                ("21-connections-unknown", Fixtures.googleUnreachable),
            ]
            for (name, google) in connections {
                let app = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: false, google: google)
                app.place = .account(.connections)
                for (label, size) in sizes {
                    try await renderWindow(app, size: size, dark: dark,
                                           file: output.appending(path: "\(name)-\(label)-\(dark ? "dark" : "light").png"))
                }
            }
            // Its sign-in sheet: adding an account, connecting a first, and
            // a wait that saw no new account.
            let timedOut = GoogleSignIn.problem(.failed(LatchFailure(code: "sign_in_timeout", message: "")), adding: true)
            for (name, sheet) in [("21-connections-sign-in-adding", GoogleSignIn(adding: true)),
                                  ("21-connections-sign-in-first", GoogleSignIn(adding: false)),
                                  ("21-connections-sign-in-timed-out", GoogleSignIn(adding: true, failure: timedOut))] {
                let app = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: false,
                                          google: Fixtures.googleConnected(["ada@example.com"]))
                app.stage(googleSignIn: sheet, link: Fixtures.signInLink)
                try await render(GoogleSignInSheet().environment(app), size: CGSize(width: 420, height: 170), dark: dark,
                                 file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            let managing = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: "pi-kitchen", checked: false,
                                           google: Fixtures.googleConnected(["ada@example.com"]))
            managing.manageAccounts()
            for (label, size) in sizes {
                try await renderWindow(managing, size: size, dark: dark,
                                       file: output.appending(path: "21-connections-from-manage-accounts-\(label)-\(dark ? "dark" : "light").png"))
            }
            // The Settings window: up to date, and a build available.
            for (name, status, checked) in [("22-app-settings", Fixtures.serving, true), ("22-app-settings-update", Fixtures.stopped, false)] {
                let app = try settingsApp(status: status, account: Fixtures.studioHosts, chosen: nil, checked: checked)
                try await renderWindow(AppSettingsView().environment(app), size: CGSize(width: 520, height: 300), dark: dark,
                                       file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
            // Teams in Settings: set up, and a failed download.
            let clisOffline = LatchError.failed(LatchFailure(code: "releases_unreachable",
                message: "plow: could not download https://releases.plow.co/latch-cli/plow/latest.json: error sending request"))
            for (name, setup) in [("done", nil), ("failed", AppModel.Setup(step: .plow, error: clisOffline))] {
                let app = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: true)
                app.stage(setup: setup)
                try await renderWindow(AppSettingsView().environment(app), size: CGSize(width: 520, height: 400), dark: dark,
                                       file: output.appending(path: "29-teams-\(name)-settings-\(dark ? "dark" : "light").png"))
            }
            // A newer build found: the toolbar's pill, the sidebar's card,
            // Home and Settings; then installing it, and the install failing.
            let installFailed = LatchError.failed(LatchFailure(code: "bad_signature",
                message: "https://releases.plow.co/latch-cli/releases/v0.1.0-155/SHA256SUMS is not signed with latch's release key; nothing was installed"))
            let updates: [(String, Bool, LatchError?)] = [("available", false, nil), ("installing", true, nil), ("failed", false, installFailed)]
            for (name, installing, error) in updates {
                let app = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: false)
                app.stage(devices: nil, update: try Fixtures.decode(Fixtures.updateAvailable))
                app.stage(installingUpdate: installing, error: error)
                app.feed(for: app.host!).stage(Fixtures.recent(Fixtures.studioAudit))
                app.place = .host(.home)
                try await renderWindow(app, size: CGSize(width: 1120, height: 640), dark: dark,
                                       file: output.appending(path: "26-update-\(name)-window-\(dark ? "dark" : "light").png"))
                try await renderWindow(AppSettingsView().environment(app), size: CGSize(width: 520, height: 380), dark: dark,
                                       file: output.appending(path: "26-update-\(name)-settings-\(dark ? "dark" : "light").png"))
            }
            // Setup on the loading screen, at the app's own install and at
            // what teams run on, and failing at each; the main window's sheet; and
            // an app opened on the disk image itself.
            let offline = LatchError.failed(LatchFailure(code: "releases_unreachable",
                message: "could not download https://releases.plow.co/latch-cli/releases/v0.1.0-1342/SHA256SUMS: error sending request"))
            let setups: [(String, AppModel.Setup)] = [("app", .init(step: .app)), ("teams", .init(step: .claude)),
                                                      ("app-failed", .init(step: .app, error: offline)), ("teams-failed", .init(step: .claude, error: offline))]
            for (name, setup) in setups {
                let app = AppModel(client: FakeLatchClient(status: Fixtures.unfinished), still: true)
                app.stage(status: try Fixtures.decode(Fixtures.unfinished))
                app.stage(setup: setup)
                // Onboarding resumed at a later step waits behind it too.
                _ = app.stage(.login)
                try await render(OnboardingView(entranceTime: 10).environment(app), size: Brand.windowSize, dark: dark,
                                 file: output.appending(path: "28-setup-\(name)-\(dark ? "dark" : "light").png"))
                guard setup.step == .app else { continue }
                try await render(FinishInstallSheet().environment(app), size: CGSize(width: 420, height: setup.error == nil ? 120 : 170),
                                 dark: dark, file: output.appending(path: "28-setup-\(name)-sheet-\(dark ? "dark" : "light").png"))
            }
            try await renderAlert(InstallPlace.moveAlert(), dark: dark, file: output.appending(path: "28-move-to-applications-\(dark ? "dark" : "light").png"))
            // Settings' account: what `latch status` says of it, and Plow down.
            let plowDown = LatchError.failed(LatchFailure(code: "plow_unreachable", message: "could not reach Plow at https://api.plow.co: operation timed out"))
            for (name, error) in [("27-account-settings", nil), ("27-account-settings-plow-unreachable", plowDown)] as [(String, LatchError?)] {
                let app = try settingsApp(status: Fixtures.serving, account: Fixtures.studioHosts, chosen: nil, checked: true)
                if let error { app.stage(account: try Fixtures.decode(Fixtures.studioHosts), error: error) }
                try await renderWindow(AppSettingsView().environment(app), size: CGSize(width: 520, height: error == nil ? 640 : 720), dark: dark,
                                       file: output.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
        }
        // The welcome entrance, mid-way.
        let app = AppModel(client: FakeLatchClient(), still: true)
        _ = app.stage(.welcome)
        try await render(OnboardingView(entranceTime: 1.0).environment(app), size: Brand.windowSize, dark: true,
                         file: output.appending(path: "01-welcome-entrance-1.0s-dark.png"))
    }

    private static let mainSize = CGSize(width: 860, height: 560)
    /// studio's and pi-kitchen's rules and vault, and pi-kitchen's status.
    private static func stageSummaries(_ app: AppModel) throws {
        app.stage(summary: HostSummary(rules: .success(try Fixtures.decode(Fixtures.studioRules)),
                                       vault: .success(try Fixtures.decode(Fixtures.studioVault))),
                  for: "studio")
        app.stage(summary: HostSummary(status: .success(try Fixtures.decode(Fixtures.status(Fixtures.piStatus, plugins: Fixtures.piPlugins))),
                                       rules: .success(try Fixtures.decode(Fixtures.piRules)),
                                       vault: .success(try Fixtures.decode(Fixtures.piVault))),
                  for: "pi-kitchen")
    }

    /// The main window at its narrowest (its minimum width).
    private static let narrowSize = CGSize(width: 1040, height: 600)

    /// What `setup --status` says of Google for each Connect Google still.
    /// Full Disk Access as `--check-access` says it, and the connectors on,
    /// where a state reads them.
    private static let access: [String: (permission: String, on: [String])] = [
        "05-grant-access-rerun-turned-off": ("granted", []),
        "05-grant-access-rerun-contacts-off": ("granted", ["messages"]),
    ]

    private static let google: [String: String] = [
        "05-grant-google-not-connected": Fixtures.googleNotConnected,
        "05-grant-google-waiting": Fixtures.googleNotConnected,
        "05-grant-google-waiting-no-link": Fixtures.googleNotConnected,
        "05-grant-google-wait-ended": Fixtures.googleNotConnected,
        "05-grant-google-connected-turned-on": Fixtures.googleConnectedOff,
        "05-grant-google-three-accounts": Fixtures.googleConnected(Fixtures.threeAccounts),
        "05-grant-google-adding-waiting": Fixtures.googleConnected(Fixtures.threeAccounts),
        "05-grant-google-adding-timed-out": Fixtures.googleConnected(Fixtures.threeAccounts),
        "05-grant-google-some-need-sign-in": Fixtures.googleConnected(Fixtures.threeAccounts, needsSignIn: ["family@example.com"]),
        "05-grant-google-rerun-connected": Fixtures.googleOn,
        "05-grant-google-rerun-off-here": Fixtures.googleConnectedOff,
        "05-grant-google-rerun-signing-in": Fixtures.googleConnected(["testuser@plow.test"], needsSignIn: ["testuser@plow.test"]),
        "05-grant-both-connected": Fixtures.googleOn,
        "05-grant-google-plow-unreachable": Fixtures.googleUnreachable,
    ]

    /// Each host's activity as `latch audit` printed it.
    private static func stageActivity(_ app: AppModel) {
        for host in app.hosts where host.name == "studio" || host.name == "pi-kitchen" {
            app.feed(for: host).stage(host.name == "studio" ? Fixtures.studioAudit : Fixtures.kitchenAudit)
        }
    }

    /// The messages the staged records cite, as their kept calls say.
    private static func stageKeptCalls(_ app: AppModel) async {
        for host in app.reachableHosts {
            for record in app.feed(for: host).records where record.gate?.keptRequest != nil {
                await app.readKeptCall(record, on: host)
            }
        }
    }

    /// The main window, title bar included, drawn off every display from its
    /// own views: the window server composites nothing there, so it has no
    /// image of it (nor of the sidebar's materials) to give.
    private static func renderWindow(_ app: AppModel, size: CGSize, dark: Bool, file: URL) async throws {
        try await renderWindow(size: size, dark: dark, file: file) { MainWindowController(app: app, window: $0, defaults: nil) }
    }

    /// Another window (Settings) the same way, its content `view`.
    private static func renderWindow(_ view: some View, size: CGSize, dark: Bool, file: URL) async throws {
        try await renderWindow(size: size, dark: dark, file: file) { window -> AnyObject? in
            window.contentViewController = NSHostingController(rootView: view)
            return nil
        }
    }

    /// `build` fills the window, returning what must stay alive while it's drawn.
    /// With no `size`, as large as its content.
    private static func renderWindow(size: CGSize?, dark: Bool, file: URL, build: (NSWindow) -> AnyObject?) async throws {
        guard wanted(file) else { return }
        let window = StillWindow(contentRect: CGRect(origin: CGPoint(x: -4000, y: -4000), size: size ?? .zero),
                               styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
                               backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        let owner = build(window)
        window.setFrame(CGRect(origin: CGPoint(x: -4000, y: -4000), size: size ?? window.frame.size), display: true)
        // Drawn as the window in use. Key in this app only: the app never
        // comes to the front, and the window is on no display.
        window.makeKeyAndOrderFront(nil)
        // Past the scroll bars' flash as a window first shows.
        try await Task.sleep(for: .milliseconds(1800))
        window.inSight = true
        try await Task.sleep(for: .milliseconds(200))
        try Render.window(window, to: file)
        window.orderOut(nil)
        withExtendedLifetime(owner) {}
        print(file.path)
    }

    /// An alert's window as the window server shows it, off every display.
    private static func renderAlert(_ alert: NSAlert, dark: Bool, file: URL) async throws {
        guard wanted(file) else { return }
        alert.window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        alert.layout()
        alert.window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        alert.window.orderFrontRegardless()
        try await Task.sleep(for: .milliseconds(400))
        guard let view = alert.window.contentView, let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw CocoaError(.fileWriteUnknown)
        }
        view.cacheDisplay(in: view.bounds, to: rep)
        try rep.representation(using: .png, properties: [:])?.write(to: file)
        alert.window.orderOut(nil)
        print(file.path)
    }

    private static func render(_ view: some View, size: CGSize, dark: Bool, background: Bool = true, file: URL) async throws {
        guard wanted(file) else { return }
        let host = NSHostingView(rootView: view)
        // The panel is sized as the helper sizes it, not to its content.
        if !background { host.sizingOptions = [] }
        // A floating panel has no title bar, nor its minimum height.
        // Off every display: nothing shows, and no click lands on it.
        let window = Offscreen(contentRect: CGRect(origin: CGPoint(x: -4000, y: -4000), size: size),
                               styleMask: background ? [.titled, .fullSizeContentView] : [.borderless],
                               backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        // Setting its content can move the window onto a display: back.
        window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
        window.orderFrontRegardless()
        try await Task.sleep(for: .milliseconds(400))
        try Render.png(host, to: file, background: background)
        window.orderOut(nil)
        print(file.path)
    }
}
/// A menu's items as an open menu shows them, for a still.
private struct MenuStill<Items: View>: View {
    @ViewBuilder var items: Items

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { items }
            .buttonStyle(Item())
            .padding(5)
            .frame(width: 210, alignment: .leading)
            .background(.regularMaterial, in: .rect(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(.separator))
            .shadow(color: .black.opacity(0.2), radius: 12, y: 6)
    }

    struct Item: ButtonStyle {
        func makeBody(configuration: Configuration) -> some View {
            configuration.label
                .foregroundStyle(configuration.role == .destructive ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 9)
                .padding(.vertical, 4)
        }
    }
}

/// A window for a still or a test, which never shows: kept off every
/// display (a titled window is otherwise moved onto one, such as a display
/// left of the main one) and transparent, for tests and the stills drawn
/// from their own views.
class Offscreen: NSWindow {
    override init(contentRect: NSRect, styleMask: NSWindow.StyleMask, backing: NSWindow.BackingStoreType, defer flag: Bool) {
        super.init(contentRect: contentRect, styleMask: styleMask, backing: backing, defer: flag)
        alphaValue = 0
        ignoresMouseEvents = true
    }

    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

/// A still's window: off every display like any `Offscreen`, but drawn,
/// for the window server's picture of it, as the window in use.
final class StillWindow: Offscreen {
    /// A terminal draws only once its window comes into sight, which this
    /// one, on no display, otherwise never does.
    var inSight = false { didSet { NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: self) } }
    override var occlusionState: NSWindow.OcclusionState { inSight ? .visible : [] }

    override init(contentRect: NSRect, styleMask: NSWindow.StyleMask, backing: NSWindow.BackingStoreType, defer flag: Bool) {
        super.init(contentRect: contentRect, styleMask: styleMask, backing: backing, defer: flag)
        alphaValue = 1
    }
}
#endif
