import SwiftUI

/// A host's vault: its items, without their secrets; an item opens in the
/// window's inspector, and items are added, changed, removed and imported
/// in the window's sheets, each on the host it was opened for.
struct VaultView: View {
    @Environment(AppModel.self) private var app
    @Environment(ScreenActions.self) private var actions: ScreenActions?

    var body: some View {
        Group {
            if let host = app.host {
                if !host.isThisMac, host.online == false {
                    ContentUnavailableView {
                        Label("\(host.name) is offline", systemImage: "wifi.slash")
                    } description: {
                        Text("Its vault is kept on \(host.name). Start Plow there to see and change it.")
                    }
                } else {
                    HostVault(host: host).id(host.id)
                }
            } else {
                ContentUnavailableView("No host", systemImage: "lock.rectangle.stack",
                                       description: Text("A vault is kept on each host. Pick one in the sidebar."))
            }
        }
        // New Item and Import…, in the bar and the File menu, while this
        // host's vault can change.
        .onChange(of: canChange, initial: true) { _, canChange in publish(canChange) }
    }

    /// Items can be added only once the host's vault has been read.
    private var canChange: Bool {
        guard let host = app.host, case .success? = app.summaries[host.name]?.vault else { return false }
        return true
    }

    private func publish(_ canChange: Bool) {
        guard let actions else { return }
        actions.newItem = canChange ? { newItem() } : nil
        actions.importItems = canChange ? { source in if let host = app.host { app.beginImport(on: host, from: source) } } : nil
    }

    private func newItem() {
        if let host = app.host { app.sheet = .vaultItem(VaultEditor(on: host)) }
    }
}

/// One host's items, and their states while there are none.
private struct HostVault: View {
    var host: HostEntry
    @Environment(AppModel.self) private var app
    /// Set by an item picked in the list: SwiftUI leaves the keyboard
    /// focus where it was (the sidebar), so the arrow keys moved that.
    @FocusState private var listFocused: Bool

    var body: some View {
        Group {
            switch app.summaries[host.name]?.vault {
            case nil:
                ProgressView("Reading the vault on \(host.name)…").frame(maxWidth: .infinity, maxHeight: .infinity)
            case let .failure(error)?:
                ContentUnavailableView {
                    Label("Couldn't read the vault on \(host.name)", systemImage: "exclamationmark.triangle")
                } description: {
                    ErrorText(error: error, host: host.spoken, titled: true)
                } actions: {
                    Button("Try Again") { Task { await app.refreshVault(on: host) } }
                }
            case let .success(vault)? where vault.items.isEmpty:
                ContentUnavailableView {
                    Label("No items on \(host.name)", systemImage: "lock.rectangle.stack")
                } description: {
                    Text("Agents fill logins and cards from here without ever seeing them. Bring your passwords over from another password manager to get started.")
                } actions: {
                    VStack(spacing: 14) {
                        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                            ForEach(ImportSource.allCases) { source in
                                Button { app.beginImport(on: host, from: source) } label: {
                                    Label(source.guide.name, systemImage: source.guide.symbol).frame(maxWidth: .infinity)
                                }
                            }
                        }
                        .controlSize(.large)
                        .frame(width: 340)
                        Button("Or add an item by hand…") { app.sheet = .vaultItem(VaultEditor(on: host)) }
                            .buttonStyle(.link)
                    }
                }
            case let .success(vault)? where app.vaultRows(vault).isEmpty:
                ContentUnavailableView.search(text: app.vaultSearch)
            case let .success(vault)?:
                List(app.vaultRows(vault), selection: selection) { item in
                    VaultRow(item: item)
                }
                // Delete, and Edit › Delete: the selected item, confirmed.
                .onDeleteCommand {
                    if let item = app.inspectedVaultItem(on: host) { app.ask(.removeVaultItem(item, on: host)) }
                }
                .contextMenu(forSelectionType: VaultList.Item.ID.self) { ids in
                    if let item = item(ids, in: vault) {
                        Button("Edit…", systemImage: "pencil") { edit(item) }
                        Button("Remove…", systemImage: "trash", role: .destructive) { app.ask(.removeVaultItem(item, on: host)) }
                    }
                } primaryAction: { ids in
                    if let item = item(ids, in: vault) { edit(item) }
                }
                .focused($listFocused)
            }
        }
        // Said above the list, where latch's reason can sit under Details
        // (an alert has no room for it).
        .safeAreaInset(edge: .top) {
            if let error = app.vaultRemoveError {
                HStack(alignment: .top) {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Couldn't remove the item")
                            ErrorText(error: error, host: host.spoken, titled: true).foregroundStyle(.secondary)
                        }
                    } icon: {
                        Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
                    }
                    Spacer()
                    Button("OK") { app.vaultRemoveError = nil }
                }
                .padding(10)
                .background(.bar)
            }
        }
    }

    /// The list's selection: an item on this host. Picked in the list, the
    /// list takes the keyboard focus.
    private var selection: Binding<VaultList.Item.ID?> {
        Binding { app.selectedVaultItem?.host == host.name ? app.selectedVaultItem?.id : nil }
            set: { id in
                app.selectedVaultItem = id.map { OnHost(host: host.name, id: $0) }
                // A pick, not SwiftUI clearing a row a search or new data hid.
                if id != nil { listFocused = true }
            }
    }

    private func item(_ ids: Set<VaultList.Item.ID>, in vault: VaultList) -> VaultList.Item? {
        guard ids.count == 1 else { return nil }
        return vault.items.first { ids.contains($0.item) }
    }

    private func edit(_ item: VaultList.Item) {
        Task { await app.beginVaultEdit(item, on: host) }
    }
}

private struct VaultRow: View {
    var item: VaultList.Item

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: VaultKind(rawValue: item.kind)?.symbol ?? "questionmark.square.dashed")
                .font(.title3)
                .foregroundStyle(.secondary)
                .frame(width: 24)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                Text(item.context).font(.callout).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 8)
            if item.totp {
                Label("2FA", systemImage: "lock.shield")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .help("Its authenticator code is filled at sign-in")
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .combine)
    }
}

extension VaultList.Item {
    /// "ada · shop.example", "Fills on shop.example" or "Fills on any site".
    var context: String {
        let kindTitle = VaultKind(rawValue: kind)?.title ?? kind
        switch kind {
        case "login": return ([username].compactMap { $0 } + [sites.joined(separator: ", ")]).filter { !$0.isEmpty }.joined(separator: " · ")
        case "note": return kindTitle
        default: return "\(kindTitle) · " + (sites.isEmpty ? "Fills on any site" : "Fills on \(sites.joined(separator: ", "))")
        }
    }
}

/// One item: its fields (secret ones only as saved, but for a password its
/// owner asks to see), where it fills, and Edit and Remove.
struct VaultItemInspector: View {
    var item: VaultList.Item
    /// What `vault show` said; nil while it's read.
    var show: Result<VaultShow, LatchError>?
    var hostName: String
    /// Reads a login's password; nil where none can be shown.
    var passwords: PasswordReader?
    var edit: () -> Void
    var remove: () -> Void

    var body: some View {
        Form {
            Section {
                Label {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.title).font(.headline)
                        Text(VaultKind(rawValue: item.kind)?.title ?? item.kind).foregroundStyle(.secondary)
                    }
                } icon: {
                    Image(systemName: VaultKind(rawValue: item.kind)?.symbol ?? "questionmark.square.dashed")
                }
            }
            Section("Fields") {
                if shownFields.isEmpty {
                    Text("No fields").foregroundStyle(.secondary)
                }
                if case let .failure(error)? = show {
                    Label { ErrorText(error: error) } icon: { Image(systemName: "exclamationmark.triangle") }
                        .foregroundStyle(.secondary)
                }
                ForEach(shownFields, id: \.label) { field in
                    LabeledContent(VaultKind.title(of: field.label)) {
                        if let passwords, item.kind == "login", field.label == "password", field.custom != true {
                            // Another item, or a change to this one, starts hidden.
                            PasswordValue(item: item, reader: passwords).id("\(item.item)@\(item.revision)")
                        } else if field.hidden {
                            Text("Hidden").foregroundStyle(.secondary)
                        } else {
                            Text(value(field.label))
                                .multilineTextAlignment(.trailing)
                                .textSelection(.enabled)
                        }
                    }
                }
            }
            if item.kind != "note" {
                Section(item.kind == "login" ? "Fills on" : "Fills only on") {
                    if item.sites.isEmpty {
                        Text("Any site").foregroundStyle(.secondary)
                    }
                    ForEach(item.sites, id: \.self) { Text($0).font(.body.monospaced()) }
                    ForEach(item.otherTopSites ?? [], id: \.self) { site in
                        LabeledContent { Text("also inside").foregroundStyle(.secondary) } label: {
                            Text(site).font(.body.monospaced())
                        }
                    }
                }
            }
            if item.kind == "login" {
                Section {
                    LabeledContent("Two-factor", value: item.totp ? "Code filled at sign-in" : "None")
                }
            }
            Section {
                HStack {
                    Button("Remove…", role: .destructive, action: remove)
                        .accessibilityLabel("Remove \(item.title)…")
                    Spacer()
                    Button("Edit…", action: edit)
                }
            } footer: {
                Text("Kept on \(hostName).")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }

    /// The fields a person fills in, and any of the item's own: not those
    /// latch derives from them (a card's `expiry`).
    private var shownFields: [VaultList.Field] {
        guard let kind = VaultKind(rawValue: item.kind) else { return item.fields }
        let labels = Set(kind.entries.map(\.label) + ["notes"])
        return item.fields.filter { labels.contains($0.label) || $0.custom == true }
    }

    private func value(_ label: String) -> String {
        switch show {
        case let .success(show)?: show.values[label] ?? "—"
        case .failure?: "—"
        case nil: "…"
        }
    }
}

/// latch's item kinds and the fields a person fills in for each, by
/// latch's labels, with those latch holds secret.
enum VaultKind: String, CaseIterable, Identifiable {
    case login, card, identity, note

    struct Entry: Identifiable {
        var label: String
        var secret = false
        var id: String { label }
    }

    var id: String { rawValue }

    var title: String {
        switch self {
        case .login: "Login"
        case .card: "Card"
        case .identity: "Identity"
        case .note: "Note"
        }
    }

    var symbol: String {
        switch self {
        case .login: "key"
        case .card: "creditcard"
        case .identity: "person.text.rectangle"
        case .note: "note.text"
        }
    }

    /// Every kind's fields; `notes` comes last, on its own.
    var entries: [Entry] {
        switch self {
        case .login:
            [Entry(label: "username"), Entry(label: "password", secret: true), Entry(label: "totp", secret: true)]
        case .card:
            [Entry(label: "cardholder name"), Entry(label: "brand"), Entry(label: "number", secret: true),
             Entry(label: "expiry month"), Entry(label: "expiry year"), Entry(label: "code", secret: true)]
        case .identity:
            ["title", "first name", "middle name", "last name", "email", "phone", "company", "username",
             "address1", "address2", "address3", "city", "state", "postal code", "country", "date of birth"].map { Entry(label: $0) }
                + [Entry(label: "ssn", secret: true), Entry(label: "passport number", secret: true), Entry(label: "license number")]
        case .note:
            []
        }
    }

    /// A field's label in words.
    static func title(of label: String) -> String {
        switch label {
        case "totp": "Authenticator key"
        case "number": "Card number"
        case "code": "Security code"
        case "address1": "Address"
        case "address2": "Address line 2"
        case "address3": "Address line 3"
        case "ssn": "Social Security number"
        default: label.prefix(1).uppercased() + label.dropFirst()
        }
    }
}

/// The New Item and Edit sheet's state: what's typed, and saving it. A
/// secret is typed fresh, never read back: left empty, the saved one stays.
@Observable
final class VaultEditor {
    /// The host whose vault this changes: the one it was opened on.
    let host: HostEntry
    /// The item being changed, as `vault show` said; nil for a new one.
    let original: VaultShow?
    /// An item whose values couldn't be read: the sheet says so, nothing more.
    let unreadable: (item: VaultList.Item, error: LatchError)?
    var kind: VaultKind
    var title: String
    /// Sites as typed: separated by commas or spaces.
    var sites: String
    var otherTopSites: String
    var values: [String: String]
    struct Secret: Identifiable {
        let id = UUID()
        var name = ""
        var value = ""
        var saved = false
    }
    var secrets: [Secret] = []
    private(set) var saving = false
    var error: LatchError?

    init(kind: VaultKind = .login, on host: HostEntry) {
        self.host = host
        original = nil
        unreadable = nil
        self.kind = kind
        title = ""
        sites = ""
        otherTopSites = ""
        values = [:]
    }

    init(editing show: VaultShow, on host: HostEntry) {
        self.host = host
        original = show
        unreadable = nil
        kind = VaultKind(rawValue: show.item.kind) ?? .note
        title = show.item.title
        sites = show.item.sites.joined(separator: ", ")
        otherTopSites = (show.item.otherTopSites ?? []).joined(separator: ", ")
        values = show.values
        secrets = (show.editableSecrets ?? []).map { Secret(name: $0, saved: true) }
    }

    init(failed item: VaultList.Item, _ error: LatchError, on host: HostEntry) {
        self.host = host
        original = nil
        unreadable = (item, error)
        kind = VaultKind(rawValue: item.kind) ?? .note
        title = item.title
        sites = ""
        otherTopSites = ""
        values = [:]
    }

    var isNew: Bool { original == nil }
    var canEditSecrets: Bool { kind == .login && (isNew ? host.isThisMac : original?.editableSecrets != nil) }

    /// Whether a secret field holds a saved value the sheet won't show.
    func saved(_ label: String) -> Bool {
        original?.item.fields.contains { $0.label == label && $0.hidden } == true
    }

    func secret(_ entry: VaultKind.Entry) -> Bool {
        original?.item.fields.first { $0.label == entry.label }?.hidden ?? entry.secret
    }

    /// What stops a save, in words; nil when it can be saved.
    var problem: String? {
        if title.trimmingCharacters(in: .whitespaces).isEmpty { return "Give it a title." }
        if kind == .login, Self.split(sites).isEmpty { return "A login needs its website, or it can never be filled." }
        if canEditSecrets {
            var names = Set<String>()
            for field in secrets where !field.saved || !field.value.isEmpty {
                if field.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || field.value.isEmpty {
                    return "Give each custom field a name and a secret value."
                }
                let exists = original?.item.fields.contains { $0.label == field.name } == true
                if !field.saved && exists { return "That field already exists." }
                if !names.insert(field.name).inserted { return "Use distinct names for new fields. Update matching saved fields separately." }
            }
        }
        return nil
    }

    /// What `vault add` or `vault edit` is given: for an edit, only the
    /// values that changed, and a secret only when one was typed.
    var draft: VaultDraft {
        var changed: [String: String] = [:]
        for label in kind.entries.map(\.label) + ["notes"] {
            let typed = values[label] ?? ""
            if isNew || secret(.init(label: label)) {
                if !typed.isEmpty { changed[label] = typed }
            } else if typed != original?.values[label] ?? "" {
                changed[label] = typed
            }
        }
        for field in secrets where canEditSecrets && !field.value.isEmpty {
            changed["custom:" + field.name] = field.value
        }
        return VaultDraft(kind: kind.rawValue, title: title.trimmingCharacters(in: .whitespaces), sites: kind == .note ? [] : Self.split(sites),
                          otherTopSites: kind == .login ? Self.split(otherTopSites) : [], values: changed)
    }

    /// Saves on its host; true once saved, and its sheet closes, unless
    /// it was closed meanwhile (another may show by now).
    @discardableResult
    func save(app: AppModel) async -> Bool {
        guard problem == nil, !saving else { return false }
        saving = true
        defer { saving = false }
        do {
            if let original {
                try await app.editVaultItem(original.item, draft, on: host)
            } else {
                try await app.addVaultItem(draft, on: host)
            }
            error = nil
            app.close(.vaultItem(self))
            return true
        } catch {
            self.error = .from(error)
            return false
        }
    }

    static func split(_ text: String) -> [String] {
        text.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init)
    }
}

/// New Item, or an item's Edit: a grouped form of its kind's fields.
struct VaultItemSheet: View {
    var editor: VaultEditor
    @FocusState private var focusedName: UUID?
    private var host: HostEntry { editor.host }
    @Environment(AppModel.self) private var app

    var body: some View {
        @Bindable var editor = editor
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                Text(editor.isNew ? "New Item" : "Edit “\(editor.original?.item.title ?? editor.title)”").font(.headline)
                Text("In \(host.name)'s vault").font(.callout).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
            Divider()
            Form {
                if let unreadable = editor.unreadable {
                    Section {
                        Label("Couldn't read “\(unreadable.item.title)”", systemImage: "exclamationmark.triangle")
                        ErrorText(error: unreadable.error, host: host.spoken, titled: true).foregroundStyle(.secondary)
                    }
                } else {
                    Section {
                        if editor.isNew {
                            Picker("Kind", selection: $editor.kind) {
                                ForEach(VaultKind.allCases) { Label($0.title, systemImage: $0.symbol).tag($0) }
                            }
                            .help("What you're saving: a sign-in, a card, an identity or a note")
                        }
                        TextField("Title", text: $editor.title, prompt: Text(editor.kind == .login ? "e.g. GitHub" : "Required"))
                            .help("A name you and your agents use to find it")
                        if editor.kind == .login {
                            TextField("Website", text: $editor.sites, prompt: Text("github.com"))
                            TextField("Sites embedding this login", text: $editor.otherTopSites, prompt: Text("Optional"))
                                .help("These sites can embed the sign-in page. Add other sign-in sites under Website.")
                        } else if editor.kind != .note {
                            TextField("Fills only on", text: $editor.sites, prompt: Text("Any site"))
                        }
                    } footer: {
                        Text(siteNote).foregroundStyle(.secondary)
                    }
                    if !editor.kind.entries.isEmpty {
                        Section("Fields") {
                            ForEach(editor.kind.entries) { entry in
                                field(entry)
                            }
                        }
                    }
                    if editor.canEditSecrets {
                        Section {
                            ForEach($editor.secrets) { $field in
                                if field.saved {
                                    SecureField(field.name, text: $field.value, prompt: Text("Saved · type to replace"))
                                } else {
                                    HStack {
                                        TextField("Name", text: $field.name, prompt: Text("Name"))
                                            .focused($focusedName, equals: field.id)
                                        SecureField("Value", text: $field.value, prompt: Text("Value"))
                                        Button("Remove", systemImage: "minus.circle") {
                                            editor.secrets.removeAll { $0.id == field.id }
                                        }.labelStyle(.iconOnly)
                                    }
                                    .labelsHidden()
                                    .textFieldStyle(.roundedBorder)
                                }
                            }
                            Button("Add custom field", systemImage: "plus") {
                                let field = VaultEditor.Secret()
                                editor.secrets.append(field)
                                focusedName = field.id
                            }
                        } header: {
                            Text("Custom secrets")
                        } footer: {
                            Text("Names are visible to agents. Values are hidden.")
                        }
                    }
                    Section(editor.kind == .note ? "Note" : "Notes") {
                        TextEditor(text: value("notes"))
                            .font(.body)
                            .frame(minHeight: editor.kind == .note ? 120 : 50)
                            .accessibilityLabel("Notes")
                    }
                }
            }
            .formStyle(.grouped)
            // What's typed during a save couldn't be saved by it.
            .disabled(editor.saving)
            Divider()
            HStack {
                // A refused save is said here, beside Save, never below the fold.
                if let error = editor.error {
                    Label { ErrorText(error: error, host: host.spoken) } icon: { Image(systemName: "exclamationmark.triangle") }
                        .font(.callout).foregroundStyle(.red)
                } else {
                    Text("Saves to \(host.name)'s vault.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Cancel") { app.sheet = nil }
                    .keyboardShortcut(.cancelAction)
                if editor.unreadable == nil {
                    Button(editor.saving ? "Saving…" : editor.isNew ? "Add" : "Save") {
                        Task { await editor.save(app: app) }
                    }
                    .keyboardShortcut(.defaultAction)
                    .disabled(editor.saving || editor.problem != nil)
                    .help(editor.problem ?? "")
                }
            }
            .padding()
        }
        .frame(width: 480, height: editor.kind == .identity ? 640 : 520)
    }

    private var siteNote: String {
        switch editor.kind {
        case .login: "Plow fills on sites listed under Website and known sites that share their login. Separate sites with commas."
        case .card, .identity: "Leave empty to let it fill on any site you send an agent to."
        case .note: "A note isn't tied to a site."
        }
    }

    @ViewBuilder
    private func field(_ entry: VaultKind.Entry) -> some View {
        let title = VaultKind.title(of: entry.label)
        if editor.secret(entry) {
            SecureField(title, text: value(entry.label),
                        prompt: Text(editor.saved(entry.label) ? "Saved · type to replace"
                                     : entry.label == "totp" ? "Optional · setup key, not a 6-digit code" : ""))
                .help(entry.label == "totp" ? "The setup key or QR link from the site's two-factor settings. Plow makes the codes at sign-in." : "")
        } else {
            TextField(title, text: value(entry.label))
        }
    }

    private func value(_ label: String) -> Binding<String> {
        Binding { editor.values[label] ?? "" } set: { editor.values[label] = $0 }
    }
}

/// Importing an export: what it holds (`vault import --preview`, no secret
/// shown), the rows picked, and what the import saved.
@Observable
final class VaultImport {
    let file: URL
    /// The host it imports into: the one it was opened on.
    let host: HostEntry
    /// The 1Password vaults whose rows it previews and imports; all if none.
    let vaults: [String]
    private(set) var preview: Result<ImportPreview, LatchError>?
    /// Rows to import, by preview number; duplicates start unpicked.
    var picked: Set<Int> = []
    private(set) var importing = false
    private(set) var result: Result<ImportResult, LatchError>?
    /// Said over a preview read again because the last one went stale.
    private(set) var notice: String?

    init(file: URL, vaults: [String] = [], on host: HostEntry) {
        self.file = file
        self.vaults = vaults
        self.host = host
    }

    func load(app: AppModel) async {
        guard let read = await AppModel.result({ try await app.previewImport(self.file, vaults: vaults, on: host) }) else { return }
        preview = read
        if case let .success(shown) = read { picked = Set(shown.items.filter { !$0.duplicate }.map(\.pick)) }
    }

    /// Imports the picked rows. If the vault or the export changed since the
    /// preview, nothing is saved: the preview is read again with nothing
    /// picked, since a row's number may now mean another row, for the person
    /// to pick again.
    func run(app: AppModel) async {
        guard case let .success(shown)? = preview, let expect = shown.expect, !picked.isEmpty, !importing else { return }
        importing = true
        defer { importing = false }
        do {
            result = .success(try await app.importRows(picked.sorted(), expect: expect, from: file, vaults: vaults, on: host))
        } catch let error as LatchError where error.code == "stale_revision" {
            await load(app: app)
            picked = []
            notice = Self.changedSincePreview
        } catch {
            result = .failure(.from(error))
        }
    }

    /// The preview carries what an import is checked against.
    var checkable: Bool {
        if case let .success(preview)? = preview { return preview.expect != nil }
        return false
    }

    static let changedSincePreview = "The vault or the export changed since this preview, so nothing was imported. Here it is again: pick the rows, then import."

    /// For snapshots: as latch said.
    func stage(preview: ImportPreview, result: ImportResult? = nil, notice: String? = nil) {
        self.preview = .success(preview)
        // Read again after a stale import, nothing is picked.
        picked = notice == nil ? Set(preview.items.filter { !$0.duplicate }.map(\.pick)) : []
        self.result = result.map { .success($0) }
        self.notice = notice
    }
}
