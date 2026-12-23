import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// What the main window shows over itself, one at a time: New Team or a
/// team's line, a vault item's New Item or Edit, Import's guide, or a
/// question before an action. The model keeps it; the window presents it.
enum MainSheet: Equatable {
    /// New Team, or a line for a team.
    case team(TeamSheet)
    case vaultItem(VaultEditor)
    /// Import, walked through from where the passwords are now.
    case importGuide(ImportGuide)
    case confirm(Confirmation)

    /// The same sheet: the same flow, whatever it holds by now.
    static func == (a: MainSheet, b: MainSheet) -> Bool {
        switch (a, b) {
        case let (.team(a), .team(b)): a === b
        case let (.vaultItem(a), .vaultItem(b)): a === b
        case let (.importGuide(a), .importGuide(b)): a === b
        case let (.confirm(a), .confirm(b)): a == b
        default: false
        }
    }
}

/// An action asked about before it's taken, naming what it acts on.
enum Confirmation: Equatable {
    case startHosting
    case stopHost
    case removeAgent(AgentsList.Agent)
    case closeTeam(Team, agent: AgentsList.Agent?)
    case removeVaultItem(VaultList.Item, on: HostEntry)
    case removeDevice(DeviceList.Device)

    var question: String {
        switch self {
        case .startHosting: "Start hosting on this Mac?"
        case .stopHost: "Stop Plow on this Mac?"
        case let .removeAgent(agent): "Remove \(agent.name)?"
        case let .closeTeam(team, _): "Close \(team.name)?"
        case let .removeVaultItem(item, host): "Remove “\(item.title)” from \(host.name)?"
        case let .removeDevice(device): "Remove “\(device.name)” from your account?"
        }
    }

    var detail: String {
        switch self {
        case .startHosting: "Plow runs in the background, and your agents can reach this Mac, judged by the gatekeeper."
        case .stopHost: "Your agents can't reach this Mac until you start it again."
        case let .removeAgent(agent):
            "\(agent.phone ?? "Its line") is freed, its credential stops working at once and its chats are closed."
                + (agent.kind == "cloud" ? "" : " The program you run for it keeps running until you stop it.")
        case let .closeTeam(team, agent):
            "The team stops running"
                + (agent.map { $0.phone.map { " and gives up its iMessage number, \(Self.unbroken($0)). Chats close" } ?? ", chats close" } ?? "")
                + ", and \(agent == nil ? "" : "its agent, ")teammates, tickets, and notes are deleted. \(Self.kept(team))"
        case .removeVaultItem: "Agents can no longer fill it. This can't be undone."
        case let .removeDevice(device): "\(device.name) is logged out of Plow and can no longer send requests as you."
        }
    }

    /// What closing `team` leaves. Kitchen may remove a folder it made as a
    /// worktree, so only one where New Team and `plow setup` make theirs is
    /// said to stay.
    private static func kept(_ team: Team) -> String {
        let folder = Row.folder(team)
        return (folder as NSString).deletingLastPathComponent == "~/Plow/agents" ? "\(folder) remains." : "Work in its folder isn't lost."
    }

    /// `phone` with no-break spaces and hyphens, so it stays on one line.
    private static func unbroken(_ phone: String) -> String {
        phone.replacing(" ", with: "\u{A0}").replacing("-", with: "\u{2011}")
    }

    var action: String {
        switch self {
        case .startHosting: "Start Hosting"
        case .stopHost: "Stop"
        case .removeAgent, .removeVaultItem, .removeDevice: "Remove"
        case .closeTeam: "Close"
        }
    }

    var destructive: Bool { self != .startHosting }
}

/// How the window puts a sheet over itself and takes it away: AppKit's
/// way, or a test's, which shows nothing and answers in the person's place.
@MainActor protocol SheetPresenting {
    func present(_ sheet: NSViewController, over controller: NSViewController)
    func dismiss(_ sheet: NSViewController)
    func present(_ alert: NSAlert, over window: NSWindow, answered: @escaping (NSApplication.ModalResponse) -> Void)
    /// An open or save panel, over the window or over a sheet: the file
    /// chosen, or nil.
    func choose(_ panel: NSSavePanel, over window: NSWindow, chosen: @escaping (URL?) -> Void)
    /// An alert or panel taken away before it was answered.
    func end(_ sheet: NSWindow, over window: NSWindow)
}

struct AppKitSheets: SheetPresenting {
    func present(_ sheet: NSViewController, over controller: NSViewController) { controller.presentAsSheet(sheet) }
    func dismiss(_ sheet: NSViewController) { sheet.presentingViewController?.dismiss(sheet) }
    func present(_ alert: NSAlert, over window: NSWindow, answered: @escaping (NSApplication.ModalResponse) -> Void) {
        alert.beginSheetModal(for: window, completionHandler: answered)
    }
    func choose(_ panel: NSSavePanel, over window: NSWindow, chosen: @escaping (URL?) -> Void) {
        panel.beginSheetModal(for: window) { chosen($0 == .OK ? panel.url : nil) }
    }
    func end(_ sheet: NSWindow, over window: NSWindow) { window.endSheet(sheet, returnCode: .abort) }
}

/// The main window's sheets: the app finishing its install, the model's
/// `sheet`, or Connections' Google sign-in while it waits. A sheet is SwiftUI
/// in AppKit's sheet; a question is an alert; Import's Choose File… is the
/// open panel over Import's sheet. Each goes when the model's goes, or when
/// it's answered.
@MainActor final class WindowSheets {
    private enum Shown: Equatable {
        case sheet(MainSheet)
        case googleSignIn
        case finishInstall
    }

    let app: AppModel
    let presenter: any SheetPresenting
    private var shown: (what: Shown, controller: NSViewController?, window: NSWindow?)?
    /// Import's open panel, over its sheet.
    private var choosing: (panel: NSOpenPanel, over: NSWindow)?

    init(app: AppModel, presenter: any SheetPresenting) {
        self.app = app
        self.presenter = presenter
    }

    /// Over `controller`'s window, what the model asks for now.
    func update(over controller: NSViewController) {
        let wanted: Shown? = app.finishing != nil ? .finishInstall
            : app.googleSignIn != nil ? .googleSignIn : app.sheet.map(Shown.sheet)
        guard wanted != shown?.what, let window = controller.view.window else { return }
        end(over: window)
        guard let wanted else { return }
        switch wanted {
        case .googleSignIn: present(GoogleSignInSheet(), wanted, over: controller)
        case .finishInstall: present(FinishInstallSheet(), wanted, over: controller)
        case let .sheet(.team(flow)): present(TeamSheetView(flow: flow), wanted, over: controller)
        case let .sheet(.vaultItem(editor)): present(VaultItemSheet(editor: editor), wanted, over: controller)
        case let .sheet(.importGuide(guide)):
            present(ImportGuideSheet(guide: guide) { [weak self, weak guide] in
                if let guide { self?.chooseExport(for: guide) }
            }, wanted, over: controller)
        case let .sheet(.confirm(confirmation)): ask(confirmation, wanted, over: window)
        }
    }

    /// Import's Choose File…: the open panel over the guide's sheet; the
    /// file chosen goes to the guide.
    func chooseExport(for guide: ImportGuide) {
        guard choosing == nil, shown?.what == .sheet(.importGuide(guide)), let sheet = shown?.controller?.view.window else { return }
        let panel = NSOpenPanel()
        panel.message = "Choose the \(guide.source?.guide.export ?? "export") to import into \(guide.host.name)'s vault."
        panel.prompt = "Choose"
        panel.allowedContentTypes = [.commaSeparatedText, .json, .data]
        choosing = (panel, sheet)
        presenter.choose(panel, over: sheet) { [weak self] file in
            guard let self, self.choosing?.panel === panel else { return }
            self.choosing = nil
            if let file { guide.chose(file, app: self.app) }
        }
    }

    /// Whatever shows goes, unanswered.
    func end(over window: NSWindow) {
        if let choosing {
            self.choosing = nil
            presenter.end(choosing.panel, over: choosing.over)
        }
        guard let shown else { return }
        self.shown = nil
        if let controller = shown.controller { presenter.dismiss(controller) }
        if let sheet = shown.window { presenter.end(sheet, over: window) }
    }

    private func present(_ view: some View, _ what: Shown, over controller: NSViewController) {
        let sheet = NSHostingController(rootView: view.environment(app))
        sheet.sceneBridgingOptions = []
        shown = (what, sheet, nil)
        presenter.present(sheet, over: controller)
    }

    private func ask(_ confirmation: Confirmation, _ what: Shown, over window: NSWindow) {
        let alert = NSAlert()
        alert.messageText = confirmation.question
        alert.informativeText = confirmation.detail
        alert.addButton(withTitle: confirmation.action).hasDestructiveAction = confirmation.destructive
        alert.addButton(withTitle: "Cancel")
        shown = (what, nil, alert.window)
        presenter.present(alert, over: window) { [weak self] response in
            guard let self, self.answered(what) else { return }
            if response == .alertFirstButtonReturn { Task { await self.app.confirmed(confirmation) } }
        }
    }

    /// An alert answered: it went by itself, and so does the
    /// model's sheet. False if something else had taken its place.
    private func answered(_ what: Shown) -> Bool {
        guard shown?.what == what else { return false }
        shown = nil
        if case let .sheet(sheet) = what { app.close(sheet) }
        return true
    }
}
