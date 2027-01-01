import Observation
import os
import SwiftUI

/// The app's state: this Mac's latch as `status --local` last said, and the
/// onboarding flow while it runs. The only owner of the client.
@Observable
final class AppModel {
    let client: any LatchClient
    /// kitchen, which runs this Mac's teams; nil lists none.
    let kitchen: Kitchen?
    /// Whichever read sets it (the status stream, a one-off read, Start
    /// Latch's own), a serving status lets this Mac's activity follow if it
    /// stopped because nothing was hosted here.
    private(set) var status: LocalStatus? {
        didSet {
            if status?.thisMachine.hosting.state == "serving", let name = status?.thisMachine.name { feeds[name]?.retry() }
            // Logged out, here or in Terminal, or in as another login:
            // the agents were the last login's.
            if let was = Self.login(oldValue), Self.login(status) != was {
                agents = nil
                agentsReadAt = nil
                standings = [:]
            }
        }
    }
    private(set) var statusError: LatchError?
    /// The onboarding flow, while the onboarding window is open.
    private(set) var onboarding: Onboarding?
    /// How the app hands a link to the system (Messages, System Settings);
    /// only ever on a person's click. A test build records them instead, so
    /// a run never opens anything.
    var open: (URL) -> Void = { NSWorkspace.shared.open($0) }
    /// Shows a file selected in a Finder window; only on a click. A test
    /// build records it.
    var reveal: (URL) -> Void = { NSWorkspace.shared.activateFileViewerSelecting([$0]) }
    /// Puts text on the clipboard (a number, a handle, a message to send);
    /// only on a click. A test build records it.
    var copy: (String) -> Void = { text in
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
    /// Reads this Mac's saved passwords; only the signed app has it.
    var passwords: PasswordReader?
    /// Floats the Full Disk Access helper under System Settings, with this
    /// app to drag into the list.
    var guideGrant: (URL) -> any GrantGuide = { GrantHelper.show(dragging: $0) }
    /// Turns "Start when you log in" on or off; a test build records it.
    var setLoginItem: (Bool) throws -> Void = { try LoginItem.set($0) }
    var loginItemIsOn: () -> Bool = { LoginItem.isOn }
    /// The login item starts latch's default state folder, so it's offered
    /// only when the app runs on that folder, never on a `--state-dir` one.
    let loginItemOffered: Bool
    /// The windows SwiftUI opens and closes, set by the app's scenes.
    var openWindow: ((String) -> Void)?
    var dismissWindow: ((String) -> Void)?

    static let onboardingWindow = "onboarding"
    static let mainWindow = "main"

    /// A still, for snapshots: screens start nothing of their own.
    let still: Bool

    /// Onboarding progress for this state folder, in the app's preferences.
    let store: ProgressStore

    /// Where the app's own choices are kept; none for a still.
    private let preferences: UserDefaults?

    init(client: any LatchClient, kitchen: Kitchen? = nil, store: ProgressStore? = nil, still: Bool = false, loginItemOffered: Bool = true,
         preferences: UserDefaults? = .standard) {
        self.client = client
        self.kitchen = kitchen
        self.still = still
        self.loginItemOffered = loginItemOffered
        self.store = store ?? ProgressStore(defaults: .standard, stateDir: client.stateDir)
        self.preferences = still ? nil : preferences
        checksForUpdates = self.preferences?.object(forKey: Self.checksForUpdatesKey) as? Bool ?? true
    }

    var progress: Progress { onboarding?.progress ?? store.load() }

    /// The account's hosts as `latch status` last said; it asks Plow, so it
    /// can fail where `status --local` doesn't.
    private(set) var account: AccountStatus?
    private(set) var accountError: LatchError?
    /// When `latch status` last answered.
    private(set) var accountReadAt: Date?

    func refreshAccount() async {
        do {
            account = try await client.accountStatus()
            accountError = nil
            accountReadAt = .now
        } catch {
            accountError = .from(error)
        }
    }

    /// Settings opening: the account and its agents, each unless read in
    /// the last minute.
    func refreshAccountIfStale(now: Date = .now) async {
        let fresh = { (read: Date?) in read.map { now.timeIntervalSince($0) < 60 } == true }
        if !fresh(accountReadAt) { await refreshAccount() }
        if !fresh(agentsReadAt) { await refreshAgentList() }
    }

    /// What Home and the sidebar say while `latch status` fails.
    var plowNotice: PlowNotice? { accountError.map { PlowNotice(error: $0, listed: account != nil) } }

    /// The main window's place: an account page, or a screen of the host
    /// workspace, which keeps its screen while an account page shows and
    /// as hosts change.
    var place: Place {
        get { page.map(Place.account) ?? .host(screen) }
        set {
            switch newValue {
            case let .account(page): self.page = page
            case let .host(screen): (page, self.screen) = (nil, screen)
            }
        }
    }
    private var page: AccountPage?
    private(set) var screen: HostScreen = .home
    /// The host the workspace shows, as the sidebar picked it; nil until
    /// one is picked.
    var chosenHost: String?

    /// What the main window shows over itself, until it's answered or
    /// closed; nil for nothing.
    var sheet: MainSheet?

    /// Closes `sheet`, if it's still the one showing: a flow that ends
    /// after the person left it never closes what came next.
    func close(_ sheet: MainSheet) {
        if self.sheet == sheet { self.sheet = nil }
    }

    /// Asks the person to confirm an action, over the main window.
    func ask(_ confirmation: Confirmation) {
        sheet = .confirm(confirmation)
    }

    /// The person's yes: the action, on what the question named.
    func confirmed(_ confirmation: Confirmation) async {
        switch confirmation {
        case .startHosting: await startHosting()
        case .stopHost: await stopHost()
        case let .removeAgent(agent): await removeAgent(agent)
        case let .closeTeam(team, agent): await closeTeam(team, agent: agent)
        case let .removeVaultItem(item, host): await removeVaultItem(item, on: host)
        case let .removeDevice(device): await removeDevice(device.name)
        }
    }

    /// A sidebar host row's click: that host's workspace, on the screen it
    /// was last on.
    /// Settings' way into the account: the main window, at `place`.
    /// Opened first: a window it makes restores the place it last saved.
    func showInMainWindow(_ place: Place) {
        openWindow?(Self.mainWindow)
        self.place = place
    }

    func showHost(_ name: String) {
        chosenHost = name
        place = .host(screen)
    }

    /// The window's place and host as the window last saved them (its
    /// scene state): a place no longer known is Home, and a host no longer
    /// listed falls back as `host` does.
    func restore(place saved: String, host: String?) {
        place = Place(rawValue: saved) ?? .host(.home)
        chosenHost = host
    }

    /// What the main window shows: an account page carries no host.
    var route: Route {
        switch place {
        case let .account(page): .account(page)
        case let .host(screen): .host(screen, host)
        }
    }

    /// What a screen's reads depend on, which the window keys them by: a
    /// host's screen, its host and whether Plow counts it online; Agents,
    /// every host it can ask, and whether setup runs, as its ending changes
    /// what teams lack; Connections, no host.
    struct Entry: Hashable {
        var place: Place
        var hosts: [String] = []
        var online: Bool?
        var settingUp = false
    }

    var entry: Entry {
        switch route {
        case .account(.agents):
            Entry(place: place, hosts: reachableHosts.map(\.name), settingUp: setup != nil && setup?.error == nil)
        case .account(.activity): Entry(place: place, hosts: reachableHosts.map(\.name))
        case .account: Entry(place: place)
        case let .host(_, host): Entry(place: place, hosts: host.map { [$0.name] } ?? [], online: host?.online)
        }
    }

    /// The sidebar's hosts, this Mac first.
    var hosts: [HostEntry] { HostEntry.list(local: status, account: account) }

    /// The hosts that can be asked: this Mac, and every other one Plow
    /// doesn't count offline.
    var reachableHosts: [HostEntry] { hosts.filter { $0.isThisMac || $0.online != false } }

    /// The host the workspace shows: the one picked while it's listed,
    /// else this Mac when it hosts, else the first other host.
    var host: HostEntry? { hosts.first { $0.name == chosenHost } ?? hosts.first }

    /// Logged in, with nothing served here: this Mac only views its hosts.
    /// Known once Plow has listed them.
    var viewerOnly: Bool { status?.login != nil && account != nil && !hosts.contains(where: \.isThisMac) }

    /// What each host last said of itself, its rules and its vault, by host
    /// name; Home shows the selected host's.
    private(set) var summaries: [String: HostSummary] = [:]

    /// Reads a host's summary: this Mac's from its own state folder,
    /// another host's with `--host`. Its rules and its vault side by side
    /// (each a read over latch's connection), each shown as it answers;
    /// only what isn't held yet unless `refresh`, and the vault only when
    /// `vault`. Another host Plow counts offline isn't asked; this Mac
    /// always is.
    private func readSummary(of host: HostEntry, vault: Bool, refresh: Bool) async {
        guard host.isThisMac || host.online != false else { return }
        let readRules = refresh || !Self.held(summaries[host.name]?.rules)
        let readVault = vault && (refresh || !Self.held(summaries[host.name]?.vault))
        async let rules: Void = readRules ? refreshRules(on: host) : ()
        async let items: Void = readVault ? refreshVault(on: host) : ()
        _ = await (rules, items)
    }

    /// A host's plugins, each with whether it's on: this Mac's from its own
    /// status, another host's from its `status --host`; nil until known.
    func plugins(of host: HostEntry) -> Result<[Plugin], LatchError>? {
        if host.isThisMac { return status.map { .success($0.plugins ?? []) } }
        return summaries[host.name]?.status?.map { $0.plugins ?? [] }
    }

    /// Another host's own status (its plugins, and Host Settings' version),
    /// asked only of a host Plow doesn't count offline.
    private func readHostStatus(of host: HostEntry, refresh: Bool) async {
        guard !host.isThisMac, host.online != false, refresh || !Self.held(summaries[host.name]?.status) else { return }
        guard let status = await Self.result({ try await self.client.hostStatus(host.name) }) else { return }
        summaries[host.name, default: HostSummary()].status = status
    }

    /// What a screen reads when it shows, decided here, not by the screen:
    /// only what it uses, and only what isn't held yet, so coming back to
    /// a screen reads nothing again (`refresh` reads it all again). Run in
    /// a task that's cancelled when the route changes: a cancelled read
    /// keeps what was held, and the reads after it don't start.
    func enter(_ route: Route, refresh: Bool = false) async {
        let interval = Self.signposter.beginInterval("enter", id: Self.signposter.makeSignpostID(), "\(route.title, privacy: .public)")
        defer { Self.signposter.endInterval("enter", interval) }
        switch route {
        case let .host(.home, host):
            guard let host else { return }
            async let summary: Void = readSummary(of: host, vault: true, refresh: refresh)
            async let status: Void = readHostStatus(of: host, refresh: refresh)
            _ = await (summary, status)
        case let .host(.settings, host):
            guard let host else { return }
            async let summary: Void = readSummary(of: host, vault: false, refresh: refresh)
            async let status: Void = readHostStatus(of: host, refresh: refresh)
            _ = await (summary, status)
        case let .host(.vault, host):
            guard let host, host.isThisMac || host.online != false else { return }
            if refresh || !Self.held(summaries[host.name]?.vault) { await refreshVault(on: host) }
        case .account(.agents):
            // The catalog only names each cloud agent's kind; without it
            // the page says less, so a failed read isn't shown.
            let readKinds = refresh || agentKinds == nil
            async let kinds: Void = readKinds ? refreshAgentKinds() : ()
            // A team can stop or start outside the app, as in Terminal.
            async let teams: Void = refreshTeams()
            async let needs = teamNeeds()
            if refresh { await refreshAgents() } else {
                if agents == nil, await !refreshAgentList() { return }
                // Each host's standing it doesn't have yet, as when a visit
                // was left before reading them all.
                await readStandings(missing: true)
            }
            _ = await (kinds, teams, needs)
        case .account(.connections):
            if refresh || connections == nil { await refreshConnections() }
            if refresh || !Self.held(devices) { await refreshDevices() }
        case let .host(.rules, host):
            // Its feed is the window's (`activityFeeds`), under the device rule.
            guard let host, host.isThisMac || host.online != false else { return }
            if refresh || !Self.held(summaries[host.name]?.rules) { await refreshRules(on: host) }
        case .account(.activity):
            // Its feeds are the window's; the agents' names are Plow's.
            if refresh || agents == nil { await refreshAgentList() }
        }
    }

    /// The app came to the front: what can change while it's elsewhere
    /// (Plow's hosts, rules or a vault changed from another device, a
    /// Google account connected in the browser) is read again, once, here:
    /// Plow's hosts and the screen showing.
    func activated() async {
        await refreshAccount()
        await enter(route, refresh: true)
    }

    /// Marks screen entries (and a test build's timed hooks) for
    /// Instruments' Points of Interest.
    static let signposter = OSSignposter(subsystem: "co.plow.latch", category: .pointsOfInterest)

    /// A read's answer, or nil when the task asking was cancelled: a
    /// cancelled read is no failure, and it leaves what was held as it was.
    static func result<T>(_ read: () async throws -> T) async -> Result<T, LatchError>? {
        do {
            let answer = try await read()
            return Task.isCancelled ? nil : .success(answer)
        } catch {
            return error is CancellationError || Task.isCancelled ? nil : .failure(.from(error))
        }
    }

    /// An answer is held: read, and not a failure.
    static func held<T>(_ answer: Result<T, LatchError>?) -> Bool {
        if case .success? = answer { true } else { false }
    }

    /// For snapshots: what a host said.
    func stage(summary: HostSummary, for host: String) {
        summaries[host] = summary
    }

    /// The Vault screen's selected item, on the host it was selected on,
    /// its search, and what `vault show` said of items, by host name then
    /// item.
    var selectedVaultItem: OnHost?
    var vaultSearch = ""
    private(set) var vaultShows: [String: [String: Result<VaultShow, LatchError>]] = [:]

    /// Reads a host's vault again (the Vault screen, after a change).
    func refreshVault(on host: HostEntry) async {
        guard let vault = await Self.result({ try await self.client.vaultList(host: host.isThisMac ? nil : host.name) }) else { return }
        summaries[host.name, default: HostSummary()].vault = vault
    }

    /// Reads this Mac's vault again, once it's been read, each time latch
    /// replaces vault.json (a sync, the CLI or another Mac, while the app is
    /// in front). The file is renamed over, so its folder is watched.
    func followVault() async {
        let folder = Darwin.open(client.stateDir, O_EVTONLY)
        guard folder >= 0 else { return }
        let file = URL(filePath: client.stateDir).appending(path: "vault.json").path
        let modified = { (try? FileManager.default.attributesOfItem(atPath: file))?[.modificationDate] as? Date }
        let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: folder, eventMask: .write, queue: .main)
        let writes = AsyncStream<Void> { continuation in source.setEventHandler { continuation.yield() } }
        source.setCancelHandler { Darwin.close(folder) }
        source.resume()
        defer { source.cancel() }
        var last = modified()
        for await _ in writes where modified() != last {
            last = modified()
            guard let host = hosts.first(where: \.isThisMac), Self.held(summaries[host.name]?.vault) else { continue }
            await refreshVault(on: host)
        }
    }

    /// Reads an item's non-secret values; if it changed since the vault was
    /// listed, the vault is read again, so the item listed is the one shown.
    func showVaultItem(_ item: String, on host: HostEntry) async {
        guard let show = await Self.result({ try await self.client.vaultShow(item, host: host.isThisMac ? nil : host.name) }) else { return }
        vaultShows[host.name, default: [:]][item] = show
        guard case let .success(shown) = show, case let .success(vault)? = summaries[host.name]?.vault,
              let listed = vault.items.first(where: { $0.item == item }), listed.revision < shown.item.revision else { return }
        await refreshVault(on: host)
    }

    /// What `vault show` said of an item at the revision listed; nil while
    /// that revision is read (a show of an older one is not its values).
    func vaultShow(of item: VaultList.Item, on host: HostEntry) -> Result<VaultShow, LatchError>? {
        let show = vaultShows[host.name]?[item.item]
        if case let .success(shown)? = show, shown.item.revision != item.revision { return nil }
        return show
    }

    /// Opens an item's Edit sheet, from the item as it is now.
    func beginVaultEdit(_ item: VaultList.Item, on host: HostEntry) async {
        await showVaultItem(item.item, on: host)
        switch vaultShows[host.name]?[item.item] {
        case let .success(show)?: sheet = .vaultItem(VaultEditor(editing: show, on: host))
        case let .failure(error)?: sheet = .vaultItem(VaultEditor(failed: item, error, on: host))
        case nil: break
        }
    }

    /// Adds an item to a host's vault and selects it.
    func addVaultItem(_ draft: VaultDraft, on host: HostEntry) async throws {
        let item = try await vaultChange(on: host) { try await self.client.vaultAdd(draft, host: $0) }
        selectedVaultItem = OnHost(host: host.name, id: item.item)
    }

    /// Changes an item at the revision the person saw: an item changed
    /// elsewhere meanwhile is refused, never overwritten.
    func editVaultItem(_ item: VaultList.Item, _ draft: VaultDraft, on host: HostEntry) async throws {
        _ = try await vaultChange(on: host) { try await self.client.vaultEdit(item.item, revision: item.revision, draft, host: $0) }
        await showVaultItem(item.item, on: host)
    }

    /// The items a host's Vault lists: those its search matches.
    func vaultRows(_ vault: VaultList) -> [VaultList.Item] {
        let query = vaultSearch.trimmingCharacters(in: .whitespaces).lowercased()
        guard !query.isEmpty else { return vault.items }
        return vault.items.filter { item in
            ([item.title, item.kind, item.username ?? ""] + item.sites).contains { $0.lowercased().contains(query) }
        }
    }

    /// The item the inspector shows on a host: the one selected there,
    /// while the Vault lists it.
    func inspectedVaultItem(on host: HostEntry) -> VaultList.Item? {
        guard let selected = selectedVaultItem, selected.host == host.name,
              case let .success(vault)? = summaries[host.name]?.vault,
              let item = vault.items.first(where: { $0.item == selected.id }) else { return nil }
        return vaultRows(VaultList(items: [item])).isEmpty ? nil : item
    }

    /// Why the last removal from a vault failed, until it's dismissed.
    var vaultRemoveError: LatchError?

    /// Removes an item at the revision the person saw; a refusal is kept
    /// for the Vault screen to say.
    func removeVaultItem(_ item: VaultList.Item, on host: HostEntry) async {
        do {
            try await vaultChange(on: host) { try await self.client.vaultRemove(item.item, revision: item.revision, host: $0) }
            vaultRemoveError = nil
            if selectedVaultItem == OnHost(host: host.name, id: item.item) { selectedVaultItem = nil }
            vaultShows[host.name]?[item.item] = nil
        } catch {
            vaultRemoveError = .from(error)
        }
    }

    /// Import, into this host's vault: the guide, at the source's steps,
    /// or asking where the passwords are now when nil.
    func beginImport(on host: HostEntry, from source: ImportSource? = nil) {
        sheet = .importGuide(ImportGuide(on: host, from: source))
    }

    /// `latch vault import FILE --preview` on a host, only the 1Password
    /// `vaults` named if any.
    func previewImport(_ file: URL, vaults: [String], on host: HostEntry) async throws -> ImportPreview {
        try await client.vaultImportPreview(file, vaults: vaults, host: host.isThisMac ? nil : host.name)
    }

    /// Imports the rows picked from a preview, only if the vault and the
    /// export still mean what it showed (`stale_revision` otherwise).
    func importRows(_ picks: [Int], expect: String, from file: URL, vaults: [String], on host: HostEntry) async throws -> ImportResult {
        try await vaultChange(on: host, stale: nil) { try await self.client.vaultImport(file, picks: picks, expect: expect, vaults: vaults, host: $0) }
    }

    /// A change to a host's vault, then the vault read again, whether it
    /// worked or not. An item changed elsewhere is said in the app's words
    /// (`stale`), or left as latch's error when nil.
    private func vaultChange<T>(on host: HostEntry, stale: String? = itemChangedElsewhere,
                                _ change: (String?) async throws -> T) async throws -> T {
        do {
            let result = try await change(host.isThisMac ? nil : host.name)
            await refreshVault(on: host)
            return result
        } catch {
            await refreshVault(on: host)
            if let stale, (error as? LatchError)?.code == "stale_revision" { throw LatchError.unreachable(stale) }
            throw error
        }
    }

    static let itemChangedElsewhere = "This item changed since you opened it. Nothing was saved; look at it again, then make your change."

    /// For snapshots: what `vault show` said.
    func stage(vaultShow: VaultShow, on host: String) {
        vaultShows[host, default: [:]][vaultShow.item.item] = .success(vaultShow)
    }

    /// Connections: the account's Google accounts in Plow, as `setup
    /// --status` says; nil until it has said.
    private(set) var connections: Connections?

    func refreshConnections() async {
        connections = Connections(try? await client.setupStatus())
    }

    /// Connections' sign-in with Google while its sheet shows, and the
    /// newest link latch gave, kept only to open again.
    private(set) var googleSignIn: GoogleSignIn?
    private var googleSignInTask: Task<Void, Never>?
    private var googleSignInLink: URL?

    /// "Connect Google Account…" or "Add Another Account…" (`adding`), and
    /// the sheet's Try Again: latch gets a sign-in link from Plow and waits
    /// for the new account, then turns Google on here; the sheet shows while
    /// it waits and goes once Google is on. Only ever on a click.
    func connectGoogle(adding: Bool) {
        let sheet = GoogleSignIn(adding: adding)
        endGoogleSignIn()
        googleSignIn = sheet
        googleSignInTask = Task {
            guard let signedIn = await Self.result({
                try await self.signInWithGoogle(addAccount: sheet.adding) { self.googleSignInLink = $0 }
            }) else { return }
            // Over, with an account or not: no link to open again.
            googleSignInLink = nil
            switch signedIn {
            case .success(_?):
                googleSignInTask = nil
                googleSignIn = nil
                await refreshConnections()
                await refreshStatus()
            case .success(nil):
                googleSignIn?.failure = GoogleSignIn.stopped
            case let .failure(error):
                googleSignIn?.failure = GoogleSignIn.problem(error, adding: sheet.adding)
            }
        }
    }

    /// The sheet's "Open the Sign-In Page Again": the newest link.
    func openGoogleSignInAgain() {
        if let googleSignInLink { open(googleSignInLink) }
    }

    var canOpenGoogleSignInAgain: Bool { googleSignInLink != nil }

    /// Cancel, or the sheet going: latch stops waiting.
    func endGoogleSignIn() {
        googleSignInTask?.cancel()
        googleSignInTask = nil
        googleSignInLink = nil
        googleSignIn = nil
    }

    /// Signs in with Google through latch: the first link it gives opens in
    /// the browser, and each is handed to `newLink` for opening again.
    /// latch's enable once Google is on; nil if latch stopped before. Once
    /// the wait is stopped, a line latch printed before it ends goes nowhere.
    func signInWithGoogle(addAccount: Bool, newLink: (URL) -> Void) async throws -> GoogleEnabled? {
        var opened = false
        for try await event in client.signInGoogle(addAccount: addAccount) {
            try Task.checkCancellation()
            switch event {
            case let .link(url):
                newLink(url)
                if !opened {
                    opened = true
                    open(url)
                }
            case let .enabled(result):
                return result
            }
        }
        return nil
    }

    /// For snapshots: Connections' sign-in sheet.
    func stage(googleSignIn: GoogleSignIn?, link: URL? = nil) {
        self.googleSignIn = googleSignIn
        googleSignInLink = link
    }

    /// A plugin's "Manage accounts…": the account's connections.
    func manageAccounts() {
        place = .account(.connections)
    }

    /// For snapshots: what `setup --status` said of Google.
    func stage(connections: Connections?) {
        self.connections = connections
    }

    /// Connections: the account's logged-in machines (`latch devices`).
    /// Host Settings: a start, stop or restart of this Mac's host while it
    /// runs and how it failed.
    private(set) var devices: Result<[DeviceList.Device], LatchError>?
    private(set) var hostAction: HostAction?
    private(set) var hostActionError: LatchError?

    enum HostAction { case stopping, restarting }

    func refreshDevices() async {
        if let devices = await Self.result({ try await self.client.devices().devices }) { self.devices = devices }
    }

    /// Logged-in machines that don't host: what the account's devices list
    /// holds beyond the hosts Plow lists.
    var loggedInDevices: [DeviceList.Device]? {
        guard case let .success(devices)? = devices else { return nil }
        let hostKeys = Set(hosts.compactMap(\.key))
        return devices.filter { !hostKeys.contains($0.key) }
    }

    /// Why the last removal of a machine failed.
    private(set) var deviceRemoveError: LatchError?

    /// Removes a machine from the account; it's logged out there. A
    /// refusal is kept for Connections to say.
    func removeDevice(_ name: String) async {
        guard let removed = await Self.result({ try await self.client.removeDevice(name) }) else { return }
        await refreshDevices()
        if case let .failure(error) = removed { deviceRemoveError = error } else { deviceRemoveError = nil }
    }

    /// The last update check (`latch update --check`) and when it began;
    /// an install of the newest build while it runs, how it failed, and
    /// whether it installed one this window still runs the old version of.
    private(set) var update: Result<UpdateCheck, LatchError>?
    private(set) var checkingUpdate = false
    private(set) var updateCheckedAt: Date?
    private(set) var installingUpdate = false
    private(set) var installUpdateError: LatchError?
    private(set) var updateInstalled = false

    /// "Check for updates automatically", in the app's preferences: on
    /// unless turned off. Nothing installs without a click.
    var checksForUpdates: Bool {
        didSet { preferences?.set(checksForUpdates, forKey: Self.checksForUpdatesKey) }
    }

    private static let checksForUpdatesKey = "CheckForUpdates"
    /// How old the last check may be before an automatic one runs.
    static let updateCheckEvery: TimeInterval = 6 * 60 * 60

    /// Whether there's a newer build to install, and its number when
    /// known: the app's last check, else what this Mac's host last found.
    var updateAvailable: Bool {
        if case let .success(check)? = update { return check.available }
        return status?.update?.available == true
    }

    var availableBuild: Int? {
        if case let .success(check)? = update { return check.latest?.build }
        return status?.update?.build
    }

    func checkForUpdate() async {
        guard !checkingUpdate else { return }
        checkingUpdate = true
        updateCheckedAt = .now
        defer { checkingUpdate = false }
        if let update = await Self.result({ try await self.client.updateCheck() }) { self.update = update }
    }

    /// Checks, when automatic checks are on, if the last check is older
    /// than `updateCheckEvery` or there was none.
    func checkForUpdateIfDue(now: Date = .now) async {
        guard checksForUpdates, !installingUpdate else { return }
        if let checked = updateCheckedAt, now.timeIntervalSince(checked) < Self.updateCheckEvery { return }
        await checkForUpdate()
    }

    /// Installs the newest build with `latch update`, which checks its
    /// signatures first. The installer quits this window and opens it again
    /// on the new version; a window it didn't quit (one run from elsewhere)
    /// says the update is installed. The installer's signal to quit asks
    /// nothing, so what quitting would is asked first.
    func installUpdate() async {
        guard !installingUpdate, mayQuit() else { return }
        installingUpdate = true
        installUpdateError = nil
        defer { installingUpdate = false }
        switch await Self.result({ try await self.client.update() }) {
        case let .success(result)?: updateInstalled = result.updated
        case let .failure(error)?: installUpdateError = error
        case nil: return
        }
        await checkForUpdate()
        await refreshStatus()
    }

    /// What each launch sees to, in order: this app's own install, then what
    /// teams run on, by the names `latch clis` takes.
    enum SetupStep: String, CaseIterable {
        case app, kitchen, plow, tmux, claude
    }

    /// The step setup is on, or stopped at with `error`.
    struct Setup: Equatable {
        var step: SetupStep
        var error: LatchError?
    }

    /// nil before it starts and once every step is done.
    private(set) var setup: Setup?
    /// It has seen to everything teams run on.
    private(set) var teamsSetUp = false
    /// Continue, after a tool failed: Plow works without teams.
    private var continued = false
    /// What holds onboarding on its loading screen.
    var loading: Setup? { continued ? nil : setup }
    /// What the main window says of setup: only its own install, which an app
    /// copied over an installed one can lack something of.
    var finishing: Setup? {
        setup?.step == .app && status?.unfinishedInstall != nil ? setup : nil
    }

    /// Runs setup, or picks it up at the step that failed.
    func setUp() async {
        guard setup == nil || setup?.error != nil else { return }
        let first = setup?.step ?? .app
        for step in SetupStep.allCases.drop(while: { $0 != first }) {
            setup = Setup(step: step)
            let result = await Self.result {
                if step == .app { try await self.finishInstalling() } else { try await self.client.cli(step.rawValue) }
            }
            if case let .failure(error)? = result {
                // A latch built from a checkout installs nothing.
                setup = error.code == "local_build" ? nil : Setup(step: step, error: error)
                return
            }
        }
        setup = nil
        teamsSetUp = true
    }

    func continueWithoutTeams() { continued = true }

    /// If `status --local` says this app's install is unfinished, as one
    /// dragged from the disk image is: `latch update TAG` with its own tag,
    /// whose installer puts in what is missing and keeps this app, the same
    /// build, and its window. One update at a time, with Install Update.
    private func finishInstalling() async throws {
        // Unread, it isn't known to be finished.
        (status, statusError) = (try await client.localStatus(), nil)
        guard let tag = status?.unfinishedInstall?.tag, !installingUpdate else { return }
        installingUpdate = true
        defer { installingUpdate = false }
        let result = await Self.result { try await self.client.update(tag: tag) }
        await refreshStatus()
        _ = try result?.get()
    }

    /// How an update this app started and didn't see end failed, offered
    /// as a failed install is, so the pill and Settings say so.
    func noticeUnseenUpdate() async {
        guard !installingUpdate, let failure = await client.unseenUpdateFailure() else { return }
        installUpdateError = failure
    }

    /// The sleep controls show what latch reads back after a save.
    enum SleepSetting: String {
        case system = "--keep-awake"
        case display = "--display-awake"
    }
    private(set) var savingSleep: SleepSetting?
    private(set) var keepAwakeError: LatchError?
    /// For snapshots: a keep-awake save that failed.
    func stage(keepAwakeError: LatchError) { self.keepAwakeError = keepAwakeError }

    func setSleepSetting(_ option: SleepSetting, _ on: Bool) async {
        // One save at a time; a click meanwhile is dropped.
        guard savingSleep == nil else { return }
        savingSleep = option
        defer { savingSleep = nil }
        let value = switch option {
        case .system: on ? "on" : "off"
        case .display: on ? "always" : "safari"
        }
        do {
            try await client.perform(["settings", "set", option.rawValue, value])
            keepAwakeError = nil
        } catch {
            keepAwakeError = .from(error)
        }
        await refreshStatus()
    }

    func stopHost() async {
        await hostAction(.stopping) { try await self.client.stop() }
    }

    /// Stops this Mac's host and starts it again as it last ran.
    func restartHost() async {
        await hostAction(.restarting) {
            try await self.client.stop()
            try await self.startHost()
        }
    }

    private func hostAction(_ action: HostAction, _ run: () async throws -> Void) async {
        hostAction = action
        hostActionError = nil
        defer { hostAction = nil }
        do {
            try await run()
        } catch {
            hostActionError = .from(error)
        }
        await refreshStatus()
    }

    /// Host Settings: a plugin of this Mac's being turned on or off while
    /// latch does it, and why the last change failed, in the app's words.
    /// Only this Mac's plugins change here, whichever host shows; another
    /// host's are turned on there.
    private(set) var connectorChange: ConnectorChange?
    private(set) var connectorError: LatchError?

    struct ConnectorChange: Equatable {
        var plugin: String
        var on: Bool
    }

    /// Turns a plugin on this Mac's host on or off, one at a time, then
    /// reads this Mac's status, its plugins among it, again.
    func setConnector(_ name: String, on: Bool) async {
        guard connectorChange == nil, hosts.contains(where: \.isThisMac) else { return }
        connectorChange = ConnectorChange(plugin: name, on: on)
        connectorError = nil
        defer { connectorChange = nil }
        guard let changed = await Self.result({
            if on { _ = try await self.client.enable(name) } else { try await self.client.disable(name) }
        }) else { return }
        await refreshStatus()
        if case let .failure(error) = changed {
            connectorError = .unreachable(PluginCopy.refusal(error, plugin: name, on: on), detail: error.details)
        }
    }

    /// While `latch logout` runs, and after it if Plow couldn't take this
    /// Mac out of the account: what the person must do about it, said
    /// before onboarding takes over.
    private(set) var loggingOut = false
    private(set) var logOutWarning: String?

    /// `latch logout`: this Mac leaves the account, then onboarding takes
    /// over, once the person has read why Plow still lists it, if it does.
    func logOut() async throws {
        loggingOut = true
        // Once it's done, onboarding takes over: the status stream may have
        // said "logged out" already, while this still held it back.
        defer {
            loggingOut = false
            leaveMainIfLoggedOut()
        }
        let result = try await client.logout()
        if let device = result.device, !device.removed {
            logOutWarning = "This Mac is logged out, but Plow couldn't take \(device.name ?? "it") out of your account. "
                + "It may still be listed until Plow can be reached."
        }
        await refreshStatus()
    }

    /// The person read the warning: onboarding takes over.
    func acknowledgeLogOutWarning() {
        logOutWarning = nil
        leaveMainIfLoggedOut()
    }

    /// The row Agent Teams shows, by its id, kept for a return to it.
    var selectedRow: String? { didSet { showsTerminal = true } }
    /// Its Terminal tab is picked, not Details, until another row is.
    var showsTerminal = true

    /// The one picked, while it's listed (a team picked, in its agent's
    /// row; a setup's, in its team's); else the first.
    var shownRow: TeamRow? {
        let rows = rows
        return selectedRow.flatMap { id in
            rows.first { $0.id == id || $0.team?.id == id } ?? team(in: id).flatMap { team in rows.first { $0.team?.id == team.id } }
        } ?? rows.first
    }

    /// Agent Teams' rows, in its sections' order.
    var rows: [TeamRow] { teamSections.flatMap(\.rows) }

    /// Agent Teams' sections, a place each, none empty: the account's
    /// agents in Plow's order, each with the team on this Mac whose lead it
    /// is (of several, the lowest kitchen id), then those being set up that
    /// kitchen doesn't list yet, then the other teams, by name.
    var teamSections: [(place: TeamRow.Place, rows: [TeamRow])] {
        let teams = teams ?? []
        let agentRows = (agents ?? []).map { agent in
            TeamRow.account(agent, teams.filter { $0.agentUID == agent.uid }.min { $0.id < $1.id })
        }
        let joined = Set(agentRows.compactMap(\.team?.id))
        let alone = teams.filter { !joined.contains($0.id) }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        let byPlace = Dictionary(grouping: agentRows + setups.filter { team(in: $0.folder) == nil }.map(TeamRow.setup) + alone.map(TeamRow.local), by: \.place)
        return TeamRow.Place.allCases.compactMap { place in byPlace[place].map { (place, $0) } }
    }

    /// The teams being set up here, or started with Claude signed out, until
    /// each is live or its row is closed.
    var setups: [TeamSetup] = []
    /// The terminals setups left to their teams, by team id.
    var attached: [String: ProcessTerminal] = [:]
    /// Asks whether to quit; a test answers it.
    var askToQuit: (NSAlert) -> Bool = { $0.runModal() == .alertFirstButtonReturn }
    /// Quits, asking first if need be; a test records it.
    var quit: () -> Void = { NSApp.terminate(nil) }

    /// This Mac's teams (`kitchen ls`), and why the last read failed.
    private(set) var teams: [Team]?
    private(set) var teamsError: LatchError?
    /// Whether this Mac may have teams not listed here.
    var teamsUnknown: Bool { kitchen != nil && teams == nil }
    /// The teams a start or stop is running for, by id.
    private(set) var teamsBusy: Set<String> = []
    /// The last start, stop or Open in Terminal that failed, until it's
    /// dismissed.
    var teamFailure: TeamFailure?

    /// The teams whose lead's last read failed, by id.
    @ObservationIgnored private var leadsUnread: Set<String> = []

    /// One failed read says nothing of a lead that was live, so that's kept;
    /// so is the list with `keeping`, for a read that follows no change.
    func refreshTeams(keeping: Bool = false) async {
        guard let kitchen else { return }
        switch await Self.result({ try await kitchen.teams() }) {
        case nil: break
        case var .success(listed)?:
            let before = leadsUnread
            leadsUnread = []
            for i in listed.indices {
                guard case .unchecked = listed[i].lead, leadsUnread.insert(listed[i].id).inserted, !before.contains(listed[i].id),
                      let last = teams?.first(where: { $0.id == listed[i].id }), last.leadLive else { continue }
                listed[i].lead = last.lead
            }
            (teams, teamsError) = (listed, nil)
            handOver()
        // What kitchen said before may no longer hold, as after a stop.
        case let .failure(error)?: (teams, teamsError) = (keeping ? teams : nil, error)
        }
    }

    /// Reads the teams again and again while Agent Teams shows, as a lead can
    /// exit with its session going on, showing one of its cooks, and while
    /// any is set up, sooner, until it's live or its row is closed.
    func watchTeams(every wait: Duration? = nil) async {
        var pending = setups
        while (try? await Task.sleep(for: wait ?? .seconds(setups.isEmpty ? 5 : 2))) != nil {
            pending += setups
            if place == .account(.agents) || !setups.isEmpty { await refreshTeams(keeping: true) }
            // Its agent is setup's doing, so not listed yet, here or on a host,
            // which can be slow to say. It may have signed in to Claude.
            if !pending.allSatisfy(setups.contains) { Task { await refreshAgents(); _ = await teamNeeds() } }
            pending = setups
        }
    }

    /// Starts a stopped team, or stops a running one; then the teams are
    /// read again, whichever way it went.
    func setRunning(_ team: Team, _ running: Bool) async {
        await changeTeam(team, running ? "start" : "stop") { kitchen in
            guard running else {
                self.letGo(of: team)
                return try await kitchen.stop(team)
            }
            // What's missing shows in the page's bar instead.
            if await self.teamNeeds() == nil { try await self.start(team, with: kitchen) }
        }
    }

    /// Starts `team` in the background or, with Claude signed out, in its
    /// row's terminal, which signs in first.
    private func start(_ team: Team, with kitchen: Kitchen) async throws {
        guard lastCheck == .claudeSignIn else { return try await kitchen.start(team) }
        try setUp(team.cwd, starting: team) { try kitchen.terminalScript(team, signingIn: true) }
    }

    /// Runs a start, stop or close of `team`, one at a time, saying why it
    /// failed; then the teams are read again, whichever way it went.
    private func changeTeam(_ team: Team, _ verb: String, _ run: (Kitchen) async throws -> Void) async {
        guard let kitchen, teamsBusy.insert(team.id).inserted else { return }
        if case let .failure(error)? = await Self.result({ try await run(kitchen) }) {
            teamFailure = TeamFailure(title: "Couldn't \(verb) \(team.name)", error: error)
        }
        await refreshTeams()
        teamsBusy.remove(team.id)
    }

    /// Terminal, showing a running team's lead.
    func openInTerminal(_ team: Team) {
        guard let kitchen else { return }
        do {
            open(try kitchen.terminalScript(team))
        } catch {
            teamFailure = TeamFailure(title: "Couldn't open Terminal for \(team.name).", error: .from(error))
        }
    }

    /// For snapshots: as `kitchen ls` said.
    func stage(teams: [Team], missing: Kitchen.Missing? = nil) {
        self.teams = teams
        lastCheck = missing
    }

    /// The lines a new agent of yours can take.
    func freeLines() async throws -> [AgentLine] { try await client.agentLines().filter(\.available) }

    /// The team in `folder`, as last listed: the same folder on disk, however
    /// kitchen and the person each spell it.
    func team(in folder: String) -> Team? {
        func file(_ path: String) -> [Int64]? {
            var found = stat()
            return stat(path, &found) == 0 ? [Int64(found.st_dev), Int64(bitPattern: found.st_ino)] : nil
        }
        // Read first, so that a view asking before there's a folder asks again.
        guard let teams, let folder = file(folder) else { return nil }
        return teams.first { file($0.cwd) == folder }
    }

    /// Gives a team's lead an agent on `line`. A team kitchen lists as
    /// running now, however it was when asked, restarts to take it up, then
    /// its row shows the lead; any other takes it up when it starts. A start
    /// or stop of it already running is waited for.
    func giveLine(_ line: AgentLine, to team: Team) async throws {
        guard let kitchen else { return }
        try await giveAgent(on: line, in: team.cwd, using: kitchen)
        while !teamsBusy.insert(team.id).inserted { try await Task.sleep(for: .milliseconds(100)) }
        defer { teamsBusy.remove(team.id) }
        await refreshTeams()
        guard teams?.first(where: { $0.id == team.id })?.running == true else { return }
        letGo(of: team)
        let restarted = await Self.result({ try await kitchen.stop(team); try await self.start(team, with: kitchen) })
        await refreshTeams()
        if case let .failure(error)? = restarted {
            throw LatchError.unreachable("\(team.name) has its line, but couldn't restart to use it.", detail: error.details ?? error.message)
        }
        selectedRow = team.id
    }

    /// Where New Team and Give It a Line say what went wrong, for Console.
    static let teamsLog = Logger(subsystem: "co.plow.latch", category: "teams")

    /// What the last check found this Mac lacks for teams.
    private var lastCheck: Kitchen.Missing?
    /// What of that stops a team, as a signed-out Claude doesn't (`start`).
    var teamsMissing: Kitchen.Missing? { lastCheck == .claudeSignIn ? nil : lastCheck }

    var claudeSignedOut: Bool { lastCheck == .claudeSignIn }

    /// What this Mac lacks for a team to start, if anything, checked again. A
    /// check that fails counts as not set up; one that's cancelled changes
    /// nothing.
    func teamNeeds() async -> Kitchen.Missing? {
        guard let kitchen, let found = await Self.result({ try await kitchen.missing() }) else { return teamsMissing }
        switch found {
        case let .success(missing): lastCheck = missing
        case .failure: lastCheck = .tools
        }
        if let teamsMissing {
            Self.teamsLog.notice("A team can't start here: \(teamsMissing.rawValue, privacy: .public) is missing")
        }
        return teamsMissing
    }

    /// A new agent of yours on `line`, named after the folder, with its
    /// credential in the folder's `.plow`, and the folder made ready for the
    /// team's lead to speak as it (`Kitchen.prepare`).
    private func giveAgent(on line: AgentLine, in folder: String, using kitchen: Kitchen) async throws {
        // Checked first: kitchen missing, or plow missing or too old
        // (`Kitchen.prepare`), stops this before a line is claimed.
        let home = "\(folder)/.plow"
        _ = try kitchen.program("kitchen")
        try await kitchen.prepare(folder, check: true)
        try clearCredential(in: folder, store: kitchen.credentials)
        try FileManager.default.createDirectory(atPath: home, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // The folder may be a git checkout: nothing in `.plow` is committed,
        // unless the owner wrote ignore rules of their own there.
        do {
            try Data("*\n".utf8).write(to: URL(filePath: "\(home)/.gitignore"), options: .withoutOverwriting)
        } catch CocoaError.fileWriteFileExists {}
        let name = URL(filePath: folder).lastPathComponent
        // Kept in the app's private folder, which a release host's workers
        // can't read (a dev build's sits under the checkout's .dev); the
        // team's folder links to it, where kitchen and plow look.
        let key = UUID().uuidString
        let kept = kitchen.credentials.appending(path: "\(key)/agent.env").path
        // As plow setup's agent greets: Plow texts it to the owner from the line.
        let greeting = "Hey! I'm \(name), your new agent. You can text me here anytime."
        do {
            _ = try await client.newOwnAgent(name: name, line: line.uid, greeting: greeting, key: key, credentialFile: kept)
        } catch let error as LatchError where error.code == "no_text_handle" {
            // Nowhere to text the owner, and no agent made: made without it.
            _ = try await client.newOwnAgent(name: name, line: line.uid, greeting: nil, key: key, credentialFile: kept)
        }
        // Listed whatever follows, so it can be found and removed.
        await refreshAgents()
        do {
            try FileManager.default.createSymbolicLink(atPath: "\(home)/agent.env", withDestinationPath: kept)
            try await kitchen.prepare(folder)
        } catch {
            let cause = LatchError.from(error)
            throw LatchError.unreachable("The new agent has the line, but team setup failed.", detail: cause.details ?? cause.message)
        }
    }

    /// Refuses `folder` if its `.plow/agent.env` holds a credential, unless
    /// it's the app's own link to one deleted when its agent was removed,
    /// which goes; one that can't be removed refuses it too.
    private func clearCredential(in folder: String, store: URL) throws {
        let link = "\(folder)/.plow/agent.env"
        guard (try? FileManager.default.attributesOfItem(atPath: link)) != nil else { return }
        guard let kept = try? FileManager.default.destinationOfSymbolicLink(atPath: link),
              URL(filePath: kept).standardizedFileURL.path.hasPrefix(store.standardizedFileURL.path + "/"),
              // Gone, not just unreadable now.
              Darwin.access(kept, F_OK) == -1, errno == ENOENT,
              // unlink(2) removes only the link, never a folder.
              unlink(link) == 0 else {
            throw LatchError.unreachable("The credential path \(link) is already in use.")
        }
    }

    /// Asks to close `team`, naming the agent its row shows, to be removed
    /// with it: the account's agents are read again first if they lack the
    /// one its folder names, and Close waits on a read that fails.
    func askClose(_ team: Team) async {
        if let uid = team.agentUID, agents?.contains(where: { $0.uid == uid }) != true {
            await refreshAgentList()
            if agentsError != nil { return }
        }
        ask(.closeTeam(team, agent: rows.first { $0.team?.id == team.id }?.agent))
    }

    /// Asks to remove `agent`: with a team on this Mac, as Close asks, so
    /// the team never runs on without it.
    func askRemove(_ agent: AgentsList.Agent) async {
        guard let team = rows.first(where: { $0.agent?.uid == agent.uid })?.team else { return ask(.removeAgent(agent)) }
        await askClose(team)
    }

    /// Closes a team (`kitchen close`; its folder and wiki stay) and
    /// removes its lead's agent, if it has one, freeing its line. A start,
    /// stop or close of it already running is waited for.
    func closeTeam(_ team: Team, agent: AgentsList.Agent?) async {
        while teamsBusy.contains(team.id) { try? await Task.sleep(for: .milliseconds(100)) }
        guard teams?.contains(where: { $0.id == team.id }) != false else { return }
        await changeTeam(team, "close") { kitchen in
            self.letGo(of: team)
            try await kitchen.close(team)
            if let agent { await removeAgent(agent) }
        }
    }

    /// Each cloud agent kind's name in Plow's catalog, by its id.
    private(set) var agentKinds: [String: String]?

    func refreshAgentKinds() async {
        guard case let .success(catalog)? = await Self.result({ try await self.client.agentCatalog() }) else { return }
        agentKinds = Dictionary(catalog.kinds.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
    }

    /// Each persona's photo, by its card's URL: read once a session, when an
    /// agent with that card is first shown. One that couldn't be read isn't
    /// asked again; its agent keeps its monogram.
    private(set) var agentPhotos: [String: CGImage] = [:]
    @ObservationIgnored private var photosAsked: Set<String> = []

    func loadPhoto(of agent: AgentsList.Agent) async {
        guard let url = agent.line?.cardUrl, photosAsked.insert(url).inserted else { return }
        switch await Self.result({ try await self.client.agentCard(agent.uid) }) {
        case nil: photosAsked.remove(url)
        case let .success(card)?:
            let photo = await Task.detached { AgentPhoto.image(fromCard: card) }.value
            if let photo { agentPhotos[url] = photo }
        case .failure?: break
        }
    }

    /// For snapshots: a persona's photo, as its card gave it.
    func stage(photo: CGImage, card url: String) { agentPhotos[url] = photo }

    /// For snapshots: as latch said.
    func stage(devices: DeviceList?, update: UpdateCheck?) {
        self.devices = devices.map { .success($0.devices) }
        self.update = update.map { .success($0) }
    }

    /// For snapshots: an install of the update running, or how it ended.
    func stage(installingUpdate: Bool, error: LatchError? = nil, installed: Bool = false) {
        self.installingUpdate = installingUpdate
        installUpdateError = error
        updateInstalled = installed
    }

    /// For snapshots: setup at a step, or how that failed; nil once done.
    func stage(setup: Setup?) {
        self.setup = setup
        teamsSetUp = setup == nil
    }

    /// The account's agents (`latch agents`), and each one's standing on
    /// each host (`latch agents --host`), by host name then agent uid; a
    /// host latch couldn't ask has its error instead.
    private(set) var agents: [AgentsList.Agent]?
    private(set) var agentsError: LatchError?
    private(set) var standings: [String: Result<[String: AgentsList.Agent.Standing], LatchError>] = [:]

    /// When `latch agents` last answered.
    private var agentsReadAt: Date?

    /// This Mac's login, told apart by its key; nil logged out.
    private static func login(_ status: LocalStatus?) -> String? {
        status?.login == nil ? nil : status?.thisMachine.key ?? ""
    }

    /// Reads the account's agents, without their standing on each host;
    /// false when cancelled, or when the login changed meanwhile, so the
    /// answer was the last login's.
    @discardableResult
    func refreshAgentList() async -> Bool {
        let login = Self.login(status)
        let read = await Self.result({ try await self.client.agents(host: nil).agents })
        guard Self.login(status) == login else { return false }
        switch read {
        case nil: return false
        case let .success(listed)?:
            agents = listed
            agentsError = nil
            agentsReadAt = .now
        case let .failure(error)?:
            agentsError = error
        }
        return true
    }

    func refreshAgents() async {
        guard await refreshAgentList() else { return }
        await readStandings(missing: false)
    }

    /// Each reachable host's standing, or only those not held yet, all at
    /// once: each is a read over latch's connection to that host.
    private func readStandings(missing: Bool) async {
        await withTaskGroup { group in
            for host in hosts where host.isThisMac || host.online != false {
                if missing, Self.held(standings[host.name]) { continue }
                group.addTask { await self.refreshStanding(on: host) }
            }
        }
    }

    func refreshStanding(on host: HostEntry) async {
        guard let result = await Self.result({ try await self.client.agents(host: host.name) }) else { return }
        standings[host.name] = result.map { Dictionary($0.agents.compactMap { agent in agent.standing.map { (agent.uid, $0) } },
                                                        uniquingKeysWith: { first, _ in first }) }
    }

    /// Why the last removal of an agent failed, until it's dismissed.
    var agentRemoveError: LatchError?

    /// Removes an agent by its uid (never its name, which another agent
    /// may share), once the person has confirmed it; then the account's
    /// agents are read again, removed or not. A refusal is kept for Agents
    /// to say.
    func removeAgent(_ agent: AgentsList.Agent) async {
        guard let removed = await Self.result({ try await self.client.removeAgent(agent.uid) }) else { return }
        // Gone even if the list can't be read again just now.
        if case .success = removed {
            agents?.removeAll { $0.uid == agent.uid }
            await deleteCredential(of: agent.uid)
        }
        await refreshAgentList()
        if case let .failure(error) = removed { agentRemoveError = error } else { agentRemoveError = nil }
    }

    /// Deletes a removed agent's credential from the app's own store, so
    /// each team folder that links to it can be given a line again; a
    /// credential file elsewhere stays.
    private func deleteCredential(of uid: String) async {
        guard let store = kitchen?.credentials else { return }
        for kept in (try? FileManager.default.contentsOfDirectory(atPath: store.path)) ?? [] {
            let dir = store.appending(path: kept).path, file = "\(dir)/agent.env"
            guard await Team.agentUID(in: file) == uid else { continue }
            unlink(file)
            rmdir(dir)
        }
        await refreshTeams()
    }

    /// Reads a host's device rule again (Activity, after a save).
    func refreshRules(on host: HostEntry) async {
        guard let rules = await Self.result({ try await self.client.rulesShow(host: host.isThisMac ? nil : host.name) }) else { return }
        summaries[host.name, default: HostSummary()].rules = rules
    }

    /// A device rule being edited and not yet saved: the text, and the
    /// revision it was begun from or last saved at (nil when there was
    /// none). Each is observed on its own, so typing redraws only its editor.
    @Observable
    final class RulesDraft {
        var text: String
        var base: String?

        init(text: String, base: String?) {
            self.text = text
            self.base = base
        }
    }

    /// Unsaved device rules by host name, kept while the person goes to
    /// another screen or host and back; a save that catches up ends one.
    var rulesDrafts: [String: RulesDraft] = [:]
    /// Why a draft's last save failed.
    var rulesErrors: [String: LatchError] = [:]
    /// Hosts whose rule was just saved, for a moment.
    private(set) var rulesSaved: Set<String> = []
    private(set) var savingRules: Set<String> = []
    /// Each host's save waiting for typing to pause.
    private var ruleSaves: [String: Task<Void, Never>] = [:]
    var ruleSaveDelay: Duration = .seconds(1)

    /// The device rule on a host, as it last said.
    func savedRule(_ host: String) -> RulesShow.Rule? {
        guard case let .success(show)? = summaries[host]?.rules else { return nil }
        return show.deviceRule
    }

    /// A keystroke in a device rule's box: into its draft, begun from what's
    /// saved if there's none, and saved once typing pauses. The draft
    /// object changes, not the map of drafts, so only that box redraws.
    func typeRule(_ text: String, on host: String) {
        if let draft = rulesDrafts[host] {
            draft.text = text
        } else {
            rulesDrafts[host] = .init(text: text, base: savedRule(host)?.revision)
            rulesErrors[host] = nil
        }
        rulesSaved.remove(host)
        ruleSaves[host]?.cancel()
        ruleSaves[host] = Task {
            try? await Task.sleep(for: ruleSaveDelay)
            guard !Task.isCancelled else { return }
            // Its own task: typing on during the save doesn't stop it.
            Task { await self.saveRuleDraft(host) }
        }
    }

    /// Saves a draft over the revision it began from. A save takes the text
    /// as it was; typing meanwhile is saved after it. A rule changed
    /// elsewhere meanwhile isn't saved over: the newer one shows instead.
    func saveRuleDraft(_ host: String) async {
        ruleSaves[host]?.cancel()
        guard !savingRules.contains(host), let draft = rulesDrafts[host],
              let entry = hosts.first(where: { $0.name == host }) else { return }
        let text = draft.text
        let saved = savedRule(host)
        guard text != (saved?.text ?? "") || draft.base != saved?.revision else {
            rulesDrafts[host] = nil
            return
        }
        savingRules.insert(host)
        let result = await Self.result {
            try await self.client.rulesSet(text, host: entry.isThisMac ? nil : host, revision: draft.base)
        }
        await refreshRules(on: entry)
        savingRules.remove(host)
        switch result {
        case .success?:
            rulesErrors[host] = nil
            rulesSaved.insert(host)
            Task {
                try? await Task.sleep(for: .seconds(2))
                rulesSaved.remove(host)
            }
            // The revision this save made, read back or not: typing since
            // is saved over it alone.
            draft.base = RulesShow.Rule.revision(of: text)
            if draft.text == text { rulesDrafts[host] = nil } else { await saveRuleDraft(host) }
        case let .failure(error)? where error.code == "stale_revision":
            rulesDrafts[host] = nil
            rulesErrors[host] = nil
        case let .failure(error)?:
            rulesErrors[host] = error
        case nil:
            break
        }
    }

    /// What Rules has read of gate records: each one's kept call, by
    /// record id, and the rule edit that would rule it the other way, by
    /// record id and the rule's revision (`RulesScreen.swift`).
    var keptCalls: [String: KeptCall] = [:]
    var suggestions: [String: RuleSuggestion] = [:]
    /// The recent refusal the window opened on, until it's reviewed or
    /// dismissed.
    var denial: Denial?
    /// A request Activity opened on its host's Rules, while Rules shows.
    var rulesFocus: OnHost?

    /// For snapshots: as `latch agents` said.
    func stage(agents: AgentsList, standings: [String: Result<AgentsList, LatchError>]) {
        self.agents = agents.agents
        self.standings = standings.mapValues { result in
            result.map { Dictionary($0.agents.compactMap { agent in agent.standing.map { (agent.uid, $0) } }, uniquingKeysWith: { a, _ in a }) }
        }
    }

    /// Each host's activity, by host name, made when a screen first shows it.
    private var feeds: [String: ActivityFeed] = [:]

    /// The feeds the screen showing shows, which the window runs: the
    /// selected host's on Home and Rules, every reachable host's on Activity.
    var activityFeeds: [ActivityFeed] {
        switch route {
        case .account(.activity): reachableHosts.map(feed(for:))
        case let .host(screen, host?) where [.home, .rules].contains(screen) && (host.isThisMac || host.online != false): [feed(for: host)]
        default: []
        }
    }

    /// The window closed: every feed stops now, not after its grace.
    func endFeeds() {
        feeds.values.forEach { $0.end() }
    }

    func feed(for host: HostEntry) -> ActivityFeed {
        if let feed = feeds[host.name] { return feed }
        let feed = ActivityFeed(client: client, host: host.isThisMac ? nil : host.name)
        feeds[host.name] = feed
        return feed
    }

    /// The key on records of a host's requests of itself: this Mac's own,
    /// else Plow's for that host.
    func key(of host: HostEntry) -> String? {
        host.isThisMac ? status?.thisMachine.key ?? host.key : host.key
    }

    /// The record Activity's inspector shows, on the host it was selected
    /// on; Home's recent rows set it.
    var selectedRecord: OnHost?
    /// Activity's filters, kept as hosts change: its outcome, connections
    /// and the owner's reads shown too, text to search for, and the one
    /// agent asked for on one host.
    var activityFilter = ActivityFilter.all
    var showConnections = false
    var activitySearch = ""
    var activityAgent: AgentTarget?

    /// The account's requests, or one agent's on a host: Activity with
    /// every outcome, or the one asked for, no search, and no connections or
    /// owner's reads, which Home's counts leave out.
    func openActivity(_ host: HostEntry, agent uid: String? = nil, showing filter: ActivityFilter = .all) {
        place = .account(.activity)
        activityAgent = uid.map { AgentTarget(host: host.name, agent: $0) }
        activityFilter = filter
        activitySearch = ""
        showConnections = false
    }

    /// One request on a host: Activity, the request selected and shown in
    /// the inspector, opened if it was closed. Filters it passes are kept;
    /// if one would hide it, the outcome, search and agent filters go.
    func openRecord(_ record: AuditRecord, on host: HostEntry) {
        if activityRows([record], on: host).isEmpty {
            openActivity(host)
        } else {
            place = .account(.activity)
        }
        selectedRecord = OnHost(host: host.name, id: record.id)
        inspecting.insert(.account(.activity))
    }

    /// The record the inspector shows, with its host: the one selected,
    /// while Activity lists it.
    var inspectedRecord: ActivityRow? {
        guard let selected = selectedRecord, let host = reachableHosts.first(where: { $0.name == selected.host }),
              let record = feeds[host.name]?.records.last(where: { $0.id == selected.id }),
              !activityRows([record], on: host).isEmpty else { return nil }
        return ActivityRow(record: record, host: host)
    }

    /// Which of the places with an inspector show it; each keeps its own.
    var inspecting = Place.inspected

    /// The agent Activity narrows to on a host: only the one asked for
    /// there.
    func activityAgent(on host: HostEntry) -> String? {
        activityAgent?.host == host.name ? activityAgent?.agent : nil
    }

    /// What Activity lists: every reachable host's rows, newest first.
    var activityRows: [ActivityRow] {
        reachableHosts.flatMap { host in activityRows(feed(for: host).records, on: host).map { ActivityRow(record: $0, host: host) } }
            .sorted { $0.record.time > $1.record.time }
    }

    /// Who asked a record's request: an agent by its name, Plow's when the
    /// record has none; else the owner, from which machine.
    func caller(of record: AuditRecord, on host: HostEntry) -> (who: String, kind: String) {
        var caller = record.callerLabel(hostKey: key(of: host), hostName: host.name, isThisMac: host.isThisMac)
        if record.callerName == nil, let uid = record.agent, let name = agents?.first(where: { $0.uid == uid })?.name { caller.who = name }
        return caller
    }

    /// What Activity lists of a host's loaded records, newest first: one
    /// row per request (a judgment's own record is its request's), those
    /// its filters all match. An agent asked for is matched by uid, never
    /// by name, on its host alone.
    func activityRows(_ records: [AuditRecord], on host: HostEntry) -> [AuditRecord] {
        if let target = activityAgent, target.host != host.name { return [] }
        let agent = activityAgent(on: host)
        let query = activitySearch.trimmingCharacters(in: .whitespaces).lowercased()
        return records.reversed().filter { record in
            guard record.isRequest(showingBackground: showConnections) else { return false }
            if let agent, record.agent != agent { return false }
            switch activityFilter {
            case .all: break
            case .allowed: guard record.decision == "allow" else { return false }
            case .refused: guard record.isRefused else { return false }
            }
            guard !query.isEmpty else { return true }
            let caller = self.caller(of: record, on: host)
            return [record.command ?? "", caller.who, caller.kind, record.status.title, host.name].contains { $0.lowercased().contains(query) }
        }
    }

    /// Follows `status --local --follow` until the main window closes, so
    /// this Mac's state is always latch's latest without asking again.
    func followStatus() async {
        do {
            for try await status in client.statusFollow() {
                statusChanged(status)
            }
        } catch is CancellationError {
        } catch {
            statusError = .from(error)
        }
    }

    /// A new `status --local` from the stream.
    func statusChanged(_ status: LocalStatus) {
        self.status = status
        statusError = nil
        leaveMainIfLoggedOut()
    }

    /// A start from the main window, while it runs and how it failed.
    private(set) var startingHost = false
    private(set) var startHostError: LatchError?

    /// Starts this Mac's host from the main window, then reads back what
    /// latch and Plow say.
    func startHosting() async {
        startingHost = true
        startHostError = nil
        defer { startingHost = false }
        do {
            try await startHost()
        } catch {
            startHostError = .from(error)
        }
        await refreshStatus()
        await refreshAccount()
    }

    /// Starts this Mac's host the way `setup --status` says (with the last
    /// serve's flags when there were any).
    /// Nothing to do when it isn't needed. A host latch says can't start
    /// now throws, with latch's reason as detail.
    func startHost() async throws {
        let setup = try await client.setupStatus()
        guard let host = setup.step("host") else { return }
        switch host.state {
        case "needed": if let args = host.args { try await client.perform(args) }
        case "blocked": throw LatchError.unreachable("Plow can't start on this Mac right now.", detail: host.reason)
        default: break
        }
    }

    func refreshStatus() async {
        do {
            status = try await client.localStatus()
            statusError = nil
        } catch {
            statusError = .from(error)
        }
    }

    /// The onboarding window opened with no flow (at launch): asks latch
    /// whether this Mac is logged in and resumes where the person left off.
    func resumeOnboarding() async {
        guard onboarding == nil else { return }
        await refreshStatus()
        let progress = store.load()
        switch progress.destination(loggedIn: status?.login != nil) {
        case .main: finishOnboarding()
        case let .onboarding(step): onboarding = Onboarding(app: self, step: step, progress: progress)
        }
    }

    func beginOnboarding(at step: Step, progress: Progress) {
        onboarding = Onboarding(app: self, step: step, progress: progress)
        openWindow?(Self.onboardingWindow)
        dismissWindow?(Self.mainWindow)
    }

    /// "Set up again…" from the main window: every screen, from Welcome.
    func setUpAgain() {
        let progress = store.load().settingUpAgain()
        store.save(progress)
        guard case let .onboarding(step) = progress.destination(loggedIn: status?.login != nil) else { return }
        beginOnboarding(at: step, progress: progress)
    }

    /// The main window learned this Mac is logged out (a `latch logout`):
    /// onboarding takes over, at Log in.
    func leaveMainIfLoggedOut() {
        guard let status, status.login == nil, onboarding == nil, !loggingOut, logOutWarning == nil else { return }
        let progress = store.load()
        guard case let .onboarding(step) = progress.destination(loggedIn: false) else { return }
        beginOnboarding(at: step, progress: progress)
    }

    func finishOnboarding() {
        openWindow?(Self.mainWindow)
        dismissWindow?(Self.onboardingWindow)
        onboarding = nil
    }

    /// For snapshots: a flow staged at `step`.
    func stage(_ step: Step, progress: Progress = Progress()) -> Onboarding {
        let flow = Onboarding(app: self, step: step, progress: progress)
        onboarding = flow
        return flow
    }

    /// For snapshots: as `status --local` said.
    func stage(status: LocalStatus?, error: LatchError? = nil) {
        self.status = status
        statusError = error
    }

    /// For snapshots: as `latch status` said.
    func stage(account: AccountStatus?, error: LatchError? = nil) {
        self.account = account
        accountError = error
        accountReadAt = account.map { _ in .now }
    }
}
