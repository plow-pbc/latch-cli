import AppKit
import Synchronization
import Testing
@testable import PlowLatchUI

/// The synthetic latch, recording each change the app asks of it, in
/// latch's words and on which host; or refusing every change.
final class ChangesClient: LatchClient, @unchecked Sendable {
    let synthetic = SyntheticLatchClient(SyntheticLatchClient.Spec("hosts=3,vault=5,agents=2,connectors=20")!, stateDir: "/s")
    private let state = Mutex((asked: [String](), refusal: LatchError?.none))
    /// Every change asked, refused or not.
    var asked: [String] { state.withLock { $0.asked } }
    func refuse(_ error: LatchError?) { state.withLock { $0.refusal = error } }
    /// Holds each `vault add` until opened.
    var addGate: Gate?

    private func change(_ words: String, on host: String? = nil) throws {
        try state.withLock { state in
            state.asked.append(words + (host.map { " --host \($0)" } ?? ""))
            if let refusal = state.refusal { throw refusal }
        }
    }

    var stateDir: String { synthetic.stateDir }
    func localStatus() async throws -> LocalStatus { try await synthetic.localStatus() }
    func statusFollow() -> AsyncThrowingStream<LocalStatus, Error> { AsyncThrowingStream { _ in } }
    func accountStatus() async throws -> AccountStatus { try await synthetic.accountStatus() }
    func hostStatus(_ host: String) async throws -> LocalStatus { try await synthetic.hostStatus(host) }
    func agents(host: String?) async throws -> AgentsList { try await synthetic.agents(host: host) }
    func rulesShow(host: String?) async throws -> RulesShow { try await synthetic.rulesShow(host: host) }
    func vaultList(host: String?) async throws -> VaultList { try await synthetic.vaultList(host: host) }
    func vaultShow(_ item: String, host: String?) async throws -> VaultShow { try await synthetic.vaultShow(item, host: host) }
    func vaultImportPreview(_ file: URL, vaults: [String], host: String?) async throws -> ImportPreview {
        try await synthetic.vaultImportPreview(file, vaults: vaults, host: host)
    }
    /// This Mac's host isn't running: Start Hosting starts it.
    func setupStatus() async throws -> SetupStatus { try Fixtures.decode(Fixtures.setup(on: [], google: Fixtures.googleConnected(["morgan@example.com"]))) }
    func devices() async throws -> DeviceList { try await synthetic.devices() }
    func agentCatalog() async throws -> AgentCatalog { try await synthetic.agentCatalog() }
    func agentStartByText() async throws -> AgentStartByText { try await synthetic.agentStartByText() }

    func vaultAdd(_ draft: VaultDraft, host: String?) async throws -> VaultList.Item {
        await addGate?.wait()
        try change("vault add \(draft.title)", on: host)
        var item = try await synthetic.vaultShow("v0", host: host).item
        item.title = draft.title
        return item
    }
    func vaultEdit(_ item: String, revision: Int, _ draft: VaultDraft, host: String?) async throws -> VaultList.Item {
        try change("vault edit \(item) --revision \(revision) \(draft.title)", on: host)
        return try await synthetic.vaultShow(item, host: host).item
    }
    func vaultRemove(_ item: String, revision: Int, host: String?) async throws {
        try change("vault remove \(item) --revision \(revision)", on: host)
    }
    func vaultImport(_ file: URL, picks: [Int], expect: String, vaults: [String], host: String?) async throws -> ImportResult {
        try change("vault import \(file.lastPathComponent) --pick \(picks.map(String.init).joined(separator: ","))", on: host)
        return try await synthetic.vaultImport(file, picks: picks, expect: expect, vaults: vaults, host: host)
    }
    func removeAgent(_ uid: String) async throws { try change("agents remove \(uid) --yes") }
    func removeDevice(_ name: String) async throws { try change("devices remove \(name) --yes") }
    func stop() async throws { try change("stop") }
    func perform(_ args: [String]) async throws { try change(args.joined(separator: " ")) }
    func signInGoogle(addAccount: Bool) -> AsyncThrowingStream<GoogleSignInEvent, Error> {
        do {
            try change("plugins enable google --events" + (addAccount ? " --add-account" : ""))
        } catch {
            return AsyncThrowingStream { $0.finish(throwing: error) }
        }
        return synthetic.signInGoogle(addAccount: addAccount)
    }
    func enable(_ plugin: String) async throws -> GoogleEnabled? { try await synthetic.enable(plugin) }
}

/// The window's sheets as a test has them: nothing shows; the test
/// answers in the person's place.
@MainActor final class SheetRecorder: SheetPresenting {
    private(set) var sheet: NSViewController?
    private(set) var alert: (alert: NSAlert, answered: (NSApplication.ModalResponse) -> Void)?
    private(set) var panel: (panel: NSSavePanel, over: NSWindow, chosen: (URL?) -> Void)?
    /// A sheet's view has a window, as AppKit's sheet would give it, but
    /// never on a display.
    private var sheetWindow: Offscreen?

    func present(_ sheet: NSViewController, over controller: NSViewController) {
        let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 100, height: 100), styleMask: [.titled],
                               backing: .buffered, defer: true)
        window.contentViewController = sheet
        sheetWindow = window
        self.sheet = sheet
    }

    func dismiss(_ sheet: NSViewController) {
        guard self.sheet === sheet else { return }
        self.sheet = nil
        sheetWindow = nil
    }

    func present(_ alert: NSAlert, over window: NSWindow, answered: @escaping (NSApplication.ModalResponse) -> Void) {
        self.alert = (alert, answered)
    }

    func choose(_ panel: NSSavePanel, over window: NSWindow, chosen: @escaping (URL?) -> Void) {
        self.panel = (panel, window, chosen)
    }

    func end(_ sheet: NSWindow, over window: NSWindow) {
        if let alert, alert.alert.window === sheet { answer(.abort) }
        if let panel, panel.panel === sheet { choose(nil) }
    }

    /// The person answers the alert: its first button, its action, or
    /// Cancel.
    func answer(_ response: NSApplication.ModalResponse) {
        guard let alert else { return }
        self.alert = nil
        alert.answered(response)
    }

    func choose(_ file: URL?) {
        guard let panel else { return }
        self.panel = nil
        panel.chosen(file)
    }

    /// The sheet's SwiftUI view, by its type's name.
    var sheetName: String? { sheet.map { String(describing: type(of: $0)) } }
}

/// Every sheet and question the main window shows: presented by the window
/// over itself, each completes on the host or item it was opened for,
/// cancels with nothing changed, and says latch's refusal.
@MainActor
struct SheetTests {
    private struct Opened {
        let app: AppModel
        let client: ChangesClient
        let sheets: SheetRecorder
        /// What presents them, and the window they're over.
        let presenting: WindowSheets
        let window: NSWindow
        let close: () -> Void
    }

    /// The model on `place`, with what that place reads read once (a still's
    /// model: nothing of its own runs, no status stream nor feed), and its
    /// sheets presented by the window's `WindowSheets` as the model changes.
    /// With `window`, inside the main window itself, for the menu's path
    /// to them and its close; otherwise over a bare view, sparing each test
    /// the window's screens (a real main window costs ~0.13 s of main-actor
    /// time to build and lay out).
    private func open(_ place: Place, host: String = "studio", window main: Bool = false) async throws -> Opened {
        let client = ChangesClient()
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), still: true)
        app.open = { _ in }
        await app.refreshStatus()
        await app.refreshAccount()
        app.showHost(host)
        app.place = place
        await app.enter(app.route)
        let sheets = SheetRecorder()
        if main {
            let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 1120, height: 700),
                                   styleMask: [.titled, .closable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let controller = MainWindowController(app: app, window: window, defaults: nil, presenter: sheets)
            window.setFrameOrigin(CGPoint(x: -4000, y: -4000))
            window.orderFrontRegardless()
            #expect(!NSScreen.screens.contains { $0.frame.intersects(window.frame) })
            return Opened(app: app, client: client, sheets: sheets, presenting: controller.sheets, window: window, close: controller.close)
        }
        let bare = BareWindow(app: app, presenter: sheets)
        return Opened(app: app, client: client, sheets: sheets, presenting: bare.sheets, window: bare.window, close: { bare.close() })
    }

    private func host(_ app: AppModel, _ name: String) throws -> HostEntry { try #require(app.hosts.first { $0.name == name }) }

    private func vaultItem(_ app: AppModel, _ id: String, on host: String) async throws -> VaultList.Item {
        await waitUntil { AppModel.held(app.summaries[host]?.vault) }
        guard case let .success(vault)? = app.summaries[host]?.vault else { throw LatchError.unreachable("no vault on \(host)") }
        return try #require(vault.items.first { $0.item == id })
    }

    // MARK: Questions

    /// Each question, as the window asks it, what its yes runs, and where
    /// its screen says latch's refusal.
    private static let questions: [(place: Place, ask: @MainActor (AppModel) async throws -> PlowLatchUI.Confirmation, latch: String,
                                     said: @MainActor (AppModel) -> LatchError?)] = [
        (.host(.home), { _ in .startHosting }, "serve -d --again", { $0.startHostError }),
        (.host(.settings), { _ in .stopHost }, "stop", { $0.hostActionError }),
        (.account(.agents), { app in
            await waitUntil { app.agents != nil }
            return .removeAgent(try #require(app.agents?.last), detail: "Its credential stops working at once.")
        }, "agents remove ", { $0.agentRemoveError }),
        (.host(.vault), { app in
            await waitUntil { AppModel.held(app.summaries["pi-kitchen"]?.vault) }
            guard case let .success(vault)? = app.summaries["pi-kitchen"]?.vault else { throw LatchError.unreachable("no vault") }
            return .removeVaultItem(try #require(vault.items.first { $0.item == "v2" }), on: try #require(app.host))
        }, "vault remove v2 --revision 1 --host pi-kitchen", { $0.vaultRemoveError }),
        (.account(.connections), { app in
            await waitUntil { app.loggedInDevices?.isEmpty == false }
            return .removeDevice(try #require(app.loggedInDevices?.first { $0.name == "laptop" }))
        }, "devices remove laptop --yes", { $0.deviceRemoveError }),
    ]

    enum Answer: CaseIterable { case yes, cancel, refused }

    // Remove…, Stop… and Start Hosting… ask over the window, in an alert
    // that names what it acts on. Its action runs on that, and only that;
    // Cancel (or Escape) asks nothing of latch; latch's refusal of a yes is
    // kept where the question's screen says it. Either way the question goes.
    @Test(arguments: 0..<5, Answer.allCases) func aQuestionIsAnswered(_ index: Int, answer: Answer) async throws {
        let question = Self.questions[index]
        let opened = try await open(question.place, host: question.place == .host(.vault) ? "pi-kitchen" : "studio")
        defer { opened.close() }
        let confirmation = try await question.ask(opened.app)
        if answer == .refused { opened.client.refuse(.failed(LatchFailure(code: "plow_unreachable", message: "Plow can't be reached"))) }
        opened.app.ask(confirmation)
        await waitUntil { opened.sheets.alert != nil }
        let alert = try #require(opened.sheets.alert?.alert)
        #expect(alert.messageText == confirmation.question)
        #expect(alert.informativeText == confirmation.detail)
        #expect(alert.buttons.map(\.title) == [confirmation.action, "Cancel"])
        #expect(alert.buttons[0].hasDestructiveAction == confirmation.destructive)
        opened.sheets.answer(answer == .cancel ? .alertSecondButtonReturn : .alertFirstButtonReturn)
        #expect(opened.app.sheet == nil && opened.sheets.alert == nil)
        switch answer {
        case .yes:
            await waitUntil { opened.client.asked.contains { $0.hasPrefix(question.latch) } }
            #expect(opened.client.asked.count == 1, "\(opened.client.asked)")
            #expect(question.said(opened.app) == nil)
        case .cancel:
            try await Task.sleep(for: .milliseconds(50))
            #expect(opened.client.asked.isEmpty)
        case .refused:
            await waitUntil { question.said(opened.app)?.code == "plow_unreachable" }
            #expect(opened.client.asked.count == 1, "\(opened.client.asked)")
        }
    }

    // The question goes with the window, unanswered.
    @Test func closingTheWindowTakesAQuestionAway() async throws {
        let opened = try await open(.host(.settings), window: true)
        opened.app.ask(.stopHost)
        await waitUntil { opened.sheets.alert != nil }
        opened.close()
        #expect(opened.sheets.alert == nil)
        #expect(opened.app.sheet == nil)
        try await Task.sleep(for: .milliseconds(100))
        #expect(opened.client.asked.isEmpty)
    }

    // MARK: Sheets

    // New Item (File › New Item…) on pi-kitchen's Vault: added there.
    // Cancel adds nothing; a refusal is said in the sheet, which stays.
    @Test func newItemAddsToTheHostItWasOpenedFor() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen", window: true)
        defer { opened.close() }
        let window = opened.window
        await waitUntil { MenuBridge.state(MenuBridge.newItem, in: window).enabled }
        func newItem() async throws -> VaultEditor {
            MenuBridge.send(MenuBridge.newItem, in: window)
            await waitUntil { opened.sheets.sheetName?.contains("VaultItemSheet") == true }
            guard case let .vaultItem(editor)? = opened.app.sheet else { throw LatchError.unreachable("no New Item") }
            return editor
        }
        // Cancel.
        _ = try await newItem()
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.client.asked.isEmpty)
        // Refused: said, kept open.
        var editor = try await newItem()
        editor.title = "Router"
        editor.sites = "router.example"
        opened.client.refuse(.failed(LatchFailure(code: "host_offline", message: "pi-kitchen is offline")))
        #expect(await !editor.save(app: opened.app))
        #expect(editor.error?.code == "host_offline")
        #expect(opened.sheets.sheet != nil)
        opened.app.sheet = nil
        // Added.
        opened.client.refuse(nil)
        await waitUntil { opened.sheets.sheet == nil }
        editor = try await newItem()
        editor.title = "Router"
        editor.sites = "router.example"
        #expect(await editor.save(app: opened.app))
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.client.asked.last == "vault add Router --host pi-kitchen")
        #expect(opened.app.selectedVaultItem?.host == "pi-kitchen")
    }

    // Cancelled while it saves, then another sheet opened: the save, once
    // done, closes nothing, and the sheet showing stays.
    @Test func aSaveFinishingAfterCancelLeavesTheNextSheet() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen")
        defer { opened.close() }
        let gate = Gate()
        opened.client.addGate = gate
        let editor = VaultEditor(on: try host(opened.app, "pi-kitchen"))
        editor.title = "Router"
        editor.sites = "router.example"
        opened.app.sheet = .vaultItem(editor)
        await waitUntil { opened.sheets.sheet != nil }
        let first = opened.sheets.sheet
        let saving = Task { await editor.save(app: opened.app) }
        await waitUntil { editor.saving }
        opened.app.sheet = nil
        let next = VaultEditor(on: try host(opened.app, "pi-kitchen"))
        opened.app.sheet = .vaultItem(next)
        await waitUntil { opened.sheets.sheet != nil && opened.sheets.sheet !== first }
        let shown = opened.sheets.sheet
        gate.open()
        #expect(await saving.value)
        #expect(opened.app.sheet == .vaultItem(next))
        #expect(opened.sheets.sheet === shown)
    }

    // An item's Edit… changes that item on its host.
    @Test func editChangesTheItemItWasOpenedFor() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen")
        defer { opened.close() }
        let item = try await vaultItem(opened.app, "v3", on: "pi-kitchen")
        await opened.app.beginVaultEdit(item, on: try host(opened.app, "pi-kitchen"))
        await waitUntil { opened.sheets.sheetName?.contains("VaultItemSheet") == true }
        guard case let .vaultItem(editor)? = opened.app.sheet else { Issue.record("no Edit"); return }
        editor.title = "Renamed"
        #expect(await editor.save(app: opened.app))
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.client.asked == ["vault edit v3 --revision 1 Renamed --host pi-kitchen"])
    }

    /// The import guide showing, once the window has presented it.
    private func guideShowing(_ opened: Opened) async -> ImportGuide? {
        await waitUntil { opened.sheets.sheetName?.contains("ImportGuideSheet") == true }
        guard case let .importGuide(guide)? = opened.app.sheet else { Issue.record("no import guide"); return nil }
        return guide
    }

    // File › Import… opens the guide at "where are your passwords now?".
    // Its Choose File… is the open panel over the guide's own sheet:
    // cancelled, the steps stay; a file chosen is previewed into the host
    // the guide was opened for and imported there; a refusal is said in
    // the sheet.
    @Test func importsChooseFileOpensOverTheSheetAndImportsIntoItsHost() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen", window: true)
        defer { opened.close() }
        let window = opened.window
        await waitUntil { MenuBridge.state(MenuBridge.importItems, in: window).enabled }
        MenuBridge.send(MenuBridge.importItems, in: window)
        guard let guide = await guideShowing(opened) else { return }
        #expect(guide.source == nil && guide.host.name == "pi-kitchen")
        guide.source = .chrome
        // Cancelled.
        opened.presenting.chooseExport(for: guide)
        await waitUntil { opened.sheets.panel != nil }
        let sheetWindow = try #require(opened.sheets.sheet?.view.window)
        #expect(opened.sheets.panel?.over === sheetWindow)
        #expect(opened.sheets.panel?.panel is NSOpenPanel)
        opened.sheets.choose(nil)
        #expect(guide.importer == nil)
        #expect(opened.sheets.sheet != nil)
        // Chosen.
        opened.presenting.chooseExport(for: guide)
        await waitUntil { opened.sheets.panel != nil }
        let export = URL(filePath: "/tmp/passwords.csv")
        opened.sheets.choose(export)
        let importer = try #require(guide.importer)
        #expect(importer.file == export && importer.host.name == "pi-kitchen")
        await waitUntil { importer.checkable }
        // Refused.
        opened.client.refuse(.failed(LatchFailure(code: "host_offline", message: "pi-kitchen is offline")))
        await importer.run(app: opened.app)
        guard case let .failure(error)? = importer.result else { Issue.record("no refusal: \(String(describing: importer.result))"); return }
        #expect(error.code == "host_offline")
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        // Imported, from a new guide.
        opened.client.refuse(nil)
        opened.app.beginImport(on: try host(opened.app, "pi-kitchen"), from: .chrome)
        guard let again = await guideShowing(opened) else { return }
        opened.presenting.chooseExport(for: again)
        await waitUntil { opened.sheets.panel != nil }
        opened.sheets.choose(export)
        let second = try #require(again.importer)
        await waitUntil { second.checkable }
        await second.run(app: opened.app)
        guard case .success? = second.result else { Issue.record("not imported: \(String(describing: second.result))"); return }
        #expect(opened.client.asked.last == "vault import passwords.csv --pick 1,2 --host pi-kitchen")
    }

    // An export dropped onto the guide's steps, as AppKit delivers a drag
    // from the Finder to the sheet's view, is previewed like one chosen.
    @Test func anExportDroppedOnTheGuideIsPreviewed() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen")
        defer { opened.close() }
        opened.app.beginImport(on: try host(opened.app, "pi-kitchen"), from: .onePassword)
        guard let guide = await guideShowing(opened) else { return }
        let view = try #require(opened.sheets.sheet?.view)
        let window = try #require(view.window)
        window.setContentSize(CGSize(width: 620, height: 640))
        view.layoutSubtreeIfNeeded()
        // Over the middle of the steps.
        let export = URL(filePath: "/tmp/1PasswordExport.1pux")
        let point = CGPoint(x: 310, y: 320)
        // AppKit's destination: the deepest view under the point that
        // takes dragged files.
        let content = try #require(window.contentView)
        let destination = try #require(views(in: content).last {
            !$0.registeredDraggedTypes.isEmpty && $0.bounds.contains($0.convert(point, from: nil))
        } as NSDraggingDestination?)
        // Two files at once: neither is taken.
        let two = Drag(files: [export, URL(filePath: "/tmp/other.csv")], at: point, in: window)
        _ = destination.draggingEntered?(two)
        _ = destination.performDragOperation?(two)
        try await Task.sleep(for: .milliseconds(50))
        #expect(guide.importer == nil)
        destination.draggingExited?(two)
        let drag = Drag(files: [export], at: point, in: window)
        #expect(destination.draggingEntered?(drag) != [])
        _ = destination.draggingUpdated?(drag)
        #expect(destination.performDragOperation?(drag) == true)
        await waitUntil { guide.importer != nil }
        #expect(guide.importer?.file == export && guide.importer?.host.name == "pi-kitchen")
        await waitUntil { guide.importer?.checkable == true }
        #expect(opened.client.asked.isEmpty)
    }

    // The bar's Import menu opens the guide at the source picked from it.
    @Test func theBarsImportMenuOpensTheGuideAtItsSource() async throws {
        let opened = try await open(.host(.vault), window: true)
        defer { opened.close() }
        await waitUntil { MenuBridge.state(MenuBridge.importItems, in: opened.window).enabled }
        let content = try #require(opened.window.contentView)
        let menu = try #require(views(in: content).compactMap { $0 as? NSPopUpButton }.first { $0.pullsDown }?.menu)
        #expect(menu.items.map(\.title) == ["Import"] + ImportSource.allCases.map { "From \($0.guide.name)…" })
        menu.performActionForItem(at: 1 + ImportSource.allCases.firstIndex(of: .chrome)!)
        guard let guide = await guideShowing(opened) else { return }
        #expect(guide.source == .chrome && guide.host.name == "studio")
    }

    // Cancel imports nothing, and takes the open panel with the sheet.
    @Test func importsCancelImportsNothing() async throws {
        let opened = try await open(.host(.vault), host: "pi-kitchen")
        defer { opened.close() }
        opened.app.beginImport(on: try host(opened.app, "pi-kitchen"), from: .apple)
        guard let guide = await guideShowing(opened) else { return }
        opened.presenting.chooseExport(for: guide)
        await waitUntil { opened.sheets.panel != nil }
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.sheets.panel == nil && guide.importer == nil)
        #expect(opened.client.asked.isEmpty)
    }

    // New Agent shows what to text Plow, and changes nothing itself: no
    // agent is created from this Mac.
    @Test func newAgentCreatesNothing() async throws {
        let opened = try await open(.account(.agents))
        defer { opened.close() }
        let flow = NewAgent()
        opened.app.sheet = .newAgent(flow)
        await waitUntil { opened.sheets.sheetName?.contains("NewAgentSheet") == true }
        await flow.load(app: opened.app)
        #expect(flow.picked?.phrase == "Create an agent for me")
        opened.app.sheet = nil
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.client.asked.isEmpty)
    }

    // Connect Google: the sign-in sheet over the window while latch waits,
    // gone once Google is on; Cancel stops the wait; a refusal is said in
    // the sheet.
    @Test func googleSignInShowsWhileItWaits() async throws {
        let opened = try await open(.account(.connections))
        defer { opened.close() }
        opened.app.connectGoogle(adding: true)
        await waitUntil { opened.sheets.sheetName?.contains("GoogleSignInSheet") == true }
        await waitUntil { opened.app.googleSignIn == nil }
        await waitUntil { opened.sheets.sheet == nil }
        #expect(opened.client.asked == ["plugins enable google --events --add-account"])
        // Cancel.
        opened.app.connectGoogle(adding: true)
        await waitUntil { opened.sheets.sheet != nil }
        opened.app.endGoogleSignIn()
        await waitUntil { opened.sheets.sheet == nil }
        // Refused.
        opened.client.refuse(.failed(LatchFailure(code: "plow_unreachable", message: "Plow can't be reached")))
        opened.app.connectGoogle(adding: false)
        await waitUntil { opened.app.googleSignIn?.failure != nil }
        #expect(opened.app.googleSignIn?.failure == GoogleSignIn.problem(.failed(LatchFailure(code: "plow_unreachable", message: "")), adding: false))
        #expect(opened.sheets.sheet != nil)
        opened.app.endGoogleSignIn()
        await waitUntil { opened.sheets.sheet == nil }
    }

    // One at a time: a sheet the model replaces goes before the next shows.
    @Test func aReplacedSheetGoesFirst() async throws {
        let opened = try await open(.host(.vault))
        defer { opened.close() }
        opened.app.sheet = .newAgent(NewAgent())
        await waitUntil { opened.sheets.sheetName?.contains("NewAgentSheet") == true }
        opened.app.ask(.stopHost)
        await waitUntil { opened.sheets.alert != nil }
        #expect(opened.sheets.sheet == nil)
    }
}

/// `WindowSheets` over a bare view in a window that never shows, updated
/// on each change of the model as the main window updates it.
@MainActor private final class BareWindow {
    let window = Offscreen(contentRect: CGRect(x: -4000, y: -4000, width: 200, height: 200), styleMask: [.titled],
                           backing: .buffered, defer: true)
    let sheets: WindowSheets
    private let host = NSViewController()
    private var closed = false

    init(app: AppModel, presenter: SheetRecorder) {
        sheets = WindowSheets(app: app, presenter: presenter)
        host.view = NSView()
        window.isReleasedWhenClosed = false
        window.contentViewController = host
        follow()
    }

    private func follow() {
        withObservationTracking { sheets.update(over: host) } onChange: { [weak self] in
            Task { @MainActor in
                guard let self, !self.closed else { return }
                self.follow()
            }
        }
    }

    func close() {
        closed = true
        sheets.end(over: window)
    }
}

/// A drag from the Finder as AppKit hands it to a view: files on a
/// pasteboard of its own, over a point in the window.
private final class Drag: NSObject, NSDraggingInfo {
    let draggingPasteboard: NSPasteboard
    let draggingLocation: NSPoint
    let draggingDestinationWindow: NSWindow?

    init(files: [URL], at point: CGPoint, in window: NSWindow) {
        draggingPasteboard = NSPasteboard(name: .init("latch-test-drag-\(UUID().uuidString)"))
        draggingPasteboard.clearContents()
        draggingPasteboard.writeObjects(files as [NSURL])
        draggingLocation = point
        draggingDestinationWindow = window
    }

    var draggingSourceOperationMask: NSDragOperation { .copy }
    var draggedImageLocation: NSPoint { draggingLocation }
    var draggedImage: NSImage? { nil }
    var draggingSource: Any? { nil }
    var draggingSequenceNumber: Int { 1 }
    func slideDraggedImage(to screenPoint: NSPoint) {}
    var draggingFormation: NSDraggingFormation = .default
    var animatesToDestination = false
    var numberOfValidItemsForDrop = 1
    func enumerateDraggingItems(options enumOpts: NSDraggingItemEnumerationOptions = [], for view: NSView?,
                                classes classArray: [AnyClass], searchOptions: [NSPasteboard.ReadingOptionKey: Any] = [:],
                                using block: (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void) {}
    var springLoadingHighlight: NSSpringLoadingHighlight { .none }
    func resetSpringLoading() {}
}
