import AppKit
import SwiftUI

/// Where an import's export comes from, and how to get that export out of
/// the app it was made in.
enum ImportSource: String, CaseIterable, Identifiable {
    case onePassword, apple, chrome, other

    var id: Self { self }

    struct Guide {
        var name: String
        /// The app, for its icon where it's installed.
        var bundleID: String?
        /// Its icon where the app isn't installed.
        var symbol: String
        /// What the drop zone and the open panel ask for.
        var export: String
        var steps: [String]
    }

    var guide: Guide {
        switch self {
        case .onePassword: Guide(name: "1Password", bundleID: "com.1password.1password", symbol: "key", export: "1PUX export", steps: [
            "In 1Password, choose File › Export, pick your account, and enter your account password.",
            "Choose 1PUX as the file format, then click Export Data.",
            "When it says Export Finished, click Show File. Then drop that file below, or choose it.",
        ])
        case .apple: Guide(name: "Apple Passwords", bundleID: "com.apple.Passwords", symbol: "key.icloud", export: "Passwords CSV", steps: [
            "In Passwords, choose File › Export All Passwords to File…",
            "Click Export Passwords…, save Passwords.csv, and approve with Touch ID. Then drop it below, or choose it.",
        ])
        case .chrome: Guide(name: "Chrome", bundleID: "com.google.Chrome", symbol: "globe", export: "Passwords CSV", steps: [
            "In Chrome, open Google Password Manager (Settings › Autofill and passwords), then its Settings.",
            "Under Export passwords, click Download File and enter your Mac's password. Then drop Chrome Passwords.csv below, or choose it.",
        ])
        case .other: Guide(name: "Bitwarden or CSV", bundleID: nil, symbol: "doc.text", export: "export", steps: [
            "From Bitwarden, choose Tools › Export vault, format .json (not encrypted) or .csv.",
            "Or any CSV with Title, URL, Username and Password columns. Then drop the file below, or choose it.",
        ])
        }
    }

    /// The app's own icon where it's installed, else the source's symbol.
    var icon: Image {
        if let id = guide.bundleID, let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) {
            return Image(nsImage: NSWorkspace.shared.icon(forFile: url.path))
        }
        return Image(systemName: guide.symbol)
    }
}

/// Import, walked through: where the passwords are, how to export them
/// there, the export (dropped or chosen), which 1Password vaults, the rows
/// to import, and what the import saved and what it didn't, and why.
@Observable
final class ImportGuide {
    let host: HostEntry
    var source: ImportSource?
    private(set) var importer: VaultImport?
    var dropTargeted = false
    /// The whole export's preview, for an export of several vaults: the
    /// vaults to choose from, and the rows of those left out.
    private(set) var whole: ImportPreview?
    /// The vaults to import, by id: all of them to start.
    var keep: Set<String> = []
    /// Which vaults is being asked.
    private(set) var asking = false

    init(on host: HostEntry, from source: ImportSource? = nil) {
        self.host = host
        self.source = source
    }

    /// The export, dropped or chosen: read, then which vaults asked if it
    /// holds several, else on to the review.
    func chose(_ file: URL, app: AppModel) {
        let importer = VaultImport(file: file, on: host)
        self.importer = importer
        Task {
            await importer.load(app: app)
            if case let .success(preview)? = importer.preview { ask(preview) }
        }
    }

    private func ask(_ preview: ImportPreview) {
        guard let vaults = preview.vaults, vaults.count > 1 else { return }
        whole = preview
        keep = Set(vaults.map(\.id))
        asking = true
    }

    /// The vaults chosen: previewed again with only those, so a vault left
    /// out neither shows nor changes what the rest do.
    func keepVaults(app: AppModel) {
        guard let importer, let vaults = whole?.vaults, !keep.isEmpty else { return }
        asking = false
        guard keep.count < vaults.count else { return }
        let narrowed = VaultImport(file: importer.file, vaults: vaults.map(\.id).filter(keep.contains), on: host)
        self.importer = narrowed
        Task { await narrowed.load(app: app) }
    }

    /// What stays behind, and why, most first: the rows of vaults left out,
    /// those latch sets aside, and those it leaves unchanged, picked or not;
    /// once imported (`result`), also those not picked or that failed.
    func leftBehind(_ result: ImportResult? = nil) -> [(reason: String, titles: [String])] {
        guard let importer, case let .success(preview)? = importer.preview else { return [] }
        let leftOut = { (vault: ImportPreview.Source?) in
            vault.flatMap { importer.vaults.isEmpty || importer.vaults.contains($0.id) ? nil : "in \($0.name), a vault you left out" }
        }
        var rows = (whole?.items ?? []).compactMap { row in leftOut(row.vault).map { (row.title, $0) } }
        rows += (whole?.skipped ?? []).compactMap { row in leftOut(row.vault).map { (row.title, $0) } }
        rows += (preview.skipped ?? []).map { ($0.title, $0.reason) }
        rows += preview.items.filter(\.duplicate).map { ($0.title, $0.unchanged.map { "left unchanged: \($0)" } ?? "left unchanged") }
        if let result {
            rows += preview.items.filter { !$0.duplicate && !importer.picked.contains($0.pick) }.map { ($0.title, "not picked") }
            rows += result.failed.map { ($0.title, $0.reason) }
        }
        return Dictionary(grouping: rows, by: \.1)
            .map { (reason: $0.key, titles: $0.value.map(\.0)) }
            .sorted { (-$0.titles.count, $0.reason) < (-$1.titles.count, $1.reason) }
    }

    /// Dropped onto the export's steps: one file, the export.
    func dropped(_ files: [URL], app: AppModel) -> Bool {
        guard importer == nil, files.count == 1, let file = files.first, file.isFileURL else { return false }
        chose(file, app: app)
        return true
    }

    /// For snapshots: a preview read, or imported; with `whole`, an export
    /// of several vaults, asked about, or narrowed to `preview`'s.
    func stage(file: URL, preview: ImportPreview, result: ImportResult? = nil, notice: String? = nil,
               whole: ImportPreview? = nil, trash: VaultImport.Trash? = nil) {
        let importer = VaultImport(file: file, vaults: (preview.vaults ?? []).map(\.id), on: host)
        importer.stage(preview: preview, result: result, notice: notice, trash: trash)
        self.importer = importer
        if let whole {
            ask(whole)
            if whole != preview { asking = false }
        }
    }
}

/// The guide's pages, each with its own buttons: where the passwords are,
/// the export's steps, the review, and what was saved.
struct ImportGuideSheet: View {
    var guide: ImportGuide
    /// Choose File…: the open panel over this sheet.
    let chooseFile: () -> Void
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header.padding()
            Divider()
            if let importer = guide.importer {
                if importer.importing || importer.result != nil {
                    page(done(importer)) {
                        Spacer()
                        Button("Done") { app.sheet = nil }.keyboardShortcut(.defaultAction).disabled(importer.importing)
                    }
                } else if guide.asking, let vaults = guide.whole?.vaults {
                    page(vaultsQuestion(vaults).padding(20)) {
                        Spacer()
                        cancel
                        Button("Continue") { guide.keepVaults(app: app) }
                            .keyboardShortcut(.defaultAction).disabled(guide.keep.isEmpty)
                    }
                } else {
                    page(review(importer)) {
                        Text("\(importer.picked.count) picked").font(.callout).foregroundStyle(.secondary)
                        Spacer()
                        cancel
                        Button("Import \(importer.picked.count) Items") { Task { await importer.run(app: app) } }
                            .keyboardShortcut(.defaultAction)
                            .disabled(importer.picked.isEmpty || !importer.checkable)
                    }
                }
            } else if let source = guide.source {
                page(ScrollView { export(source).padding(20) }
                    // The whole page takes the export, not only its box.
                    .dropDestination(for: URL.self) { files, _ in guide.dropped(files, app: app) }
                    isTargeted: { guide.dropTargeted = $0 }) {
                    Button("Back") { guide.source = nil }
                    Spacer()
                    cancel
                    Button("Choose File…", action: chooseFile).keyboardShortcut(.defaultAction)
                }
            } else {
                page(sources.padding(20)) {
                    Spacer()
                    cancel
                }
            }
        }
        .frame(width: 620, height: 640)
    }

    private func page(_ content: some View, @ViewBuilder buttons: () -> some View) -> some View {
        VStack(spacing: 0) {
            content.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Divider()
            HStack { buttons() }.padding()
        }
    }

    private var cancel: some View { Button("Cancel") { app.sheet = nil }.keyboardShortcut(.cancelAction) }

    private var header: some View {
        HStack(spacing: 12) {
            // The source's until a file is chosen, which may be another
            // app's export: latch reads what it is.
            let source = guide.importer == nil ? guide.source : nil
            if let source {
                source.icon.resizable().scaledToFit().frame(width: 36, height: 36)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(source.map { "Import from \($0.guide.name)" } ?? "Import passwords").font(.headline)
                Text(guide.importer.map { "\($0.file.lastPathComponent) into \(guide.host.name)'s vault" } ?? notice)
                    .font(.callout).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
            }
        }
    }

    /// Before a file is chosen: what choosing it does. Another host reads
    /// the whole export to show its rows.
    private var notice: String {
        guide.host.isThisMac ? "Into \(guide.host.name)'s vault. Nothing is saved until you click Import."
            : "Choosing or dropping the file sends all its credentials to \(guide.host.name) for review. Only the rows you pick are saved."
    }

    private var sources: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Where are your passwords now?").font(.title3.weight(.semibold))
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible())], spacing: 12) {
                ForEach(ImportSource.allCases) { source in
                    Button { guide.source = source } label: {
                        HStack(spacing: 12) {
                            source.icon.resizable().scaledToFit().frame(width: 32, height: 32)
                            Text(source.guide.name).font(.body.weight(.medium))
                            Spacer()
                        }
                        .padding(12)
                        .background(.quaternary.opacity(0.6), in: .rect(cornerRadius: 10))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func export(_ source: ImportSource) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("The export holds your passwords unencrypted, and stays where it's saved after the import. Delete it once you no longer need it.")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            ForEach(Array(source.guide.steps.enumerated()), id: \.0) { index, step in
                HStack(alignment: .top, spacing: 14) {
                    Text("\(index + 1)")
                        .font(.callout.weight(.semibold)).foregroundStyle(.white)
                        .frame(width: 22, height: 22).background(Color.accentColor, in: .circle)
                    Text(step).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            VStack(spacing: 6) {
                Image(systemName: "arrow.down.doc").font(.title2)
                Text("Drop the \(source.guide.export) here (one file), or click Choose File…")
            }
            .frame(maxWidth: .infinity).padding(16)
            .background(guide.dropTargeted ? AnyShapeStyle(Color.accentColor.opacity(0.12)) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(guide.dropTargeted ? Color.accentColor : Color.secondary.opacity(0.5),
                                                                     style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])))
            .padding(.top, 6)
        }
    }

    private func vaultsQuestion(_ vaults: [ImportPreview.Vault]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("This export has \(vaults.count) vaults. Which should come into \(guide.host.name)?")
                .font(.title3.weight(.semibold))
            ForEach(vaults, id: \.id) { vault in
                Toggle(isOn: Binding { guide.keep.contains(vault.id) } set: { on in
                    if on { guide.keep.insert(vault.id) } else { guide.keep.remove(vault.id) }
                }) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(vault.name)
                        Text(vault.items == 1 ? "1 item" : "\(vault.items) items").font(.callout).foregroundStyle(.secondary)
                    }
                }
                .toggleStyle(.checkbox)
            }
            Text("Review the selected vaults before importing. Afterward, see what was left out and why.")
                .font(.callout).foregroundStyle(.secondary).padding(.top, 4)
        }
    }

    @ViewBuilder private func review(_ importer: VaultImport) -> some View {
        switch importer.preview {
        case nil:
            ProgressView("Reading the export…").frame(maxWidth: .infinity, maxHeight: .infinity)
        case let .failure(error)?:
            ContentUnavailableView {
                Label("Couldn't read this export", systemImage: "exclamationmark.triangle")
            } description: {
                ErrorText(error: error, host: guide.host.spoken, titled: true)
            }
        case let .success(preview)?:
            List {
                if let notice = importer.notice {
                    Label(notice, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
                if !importer.checkable {
                    Label("\(guide.host.name)'s Latch can't check an import against its preview. Update Latch there, then import.",
                          systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
                // One section per 1Password vault, in the export's order.
                let vaults = (preview.vaults ?? []).map { vault in
                    (id: Optional(vault.id), name: "\(vault.name) vault", rows: preview.items.filter { $0.vault?.id == vault.id })
                }
                let groups = vaults.isEmpty ? [(id: String?.none, name: "", rows: preview.items)] : vaults
                ForEach(groups, id: \.id) { group in
                    Section {
                        ForEach(group.rows) { row in
                            Toggle(isOn: Binding { importer.picked.contains(row.pick) } set: { on in
                                if on { importer.picked.insert(row.pick) } else { importer.picked.remove(row.pick) }
                            }) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(row.title)
                                    Text(Self.detail(row)).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                                }
                            }
                        }
                    } header: {
                        if !group.name.isEmpty { Text(group.name) }
                    } footer: {
                        if group.id == groups.last?.id {
                            Text("Only the rows you pick are imported.").foregroundStyle(.secondary)
                        }
                    }
                }
                Section { leftBehind(guide.leftBehind(), title: "What stays behind, and why") }
            }
            // The rows sent are the ones picked when Import was pressed.
            .disabled(importer.importing)
        }
    }

    /// "Login · ada · shop.example/login · already in the vault".
    static func detail(_ row: ImportPreview.Row) -> String {
        var words = [VaultKind(rawValue: row.kind)?.title ?? row.kind]
        if let username = row.username, !username.isEmpty { words.append(username) }
        if let url = row.url, !url.isEmpty { words.append(url) }
        if row.duplicate { words.append(row.unchanged ?? "left unchanged") }
        if let changed = row.changed, !changed.isEmpty { words.append("updates \(changed.joined(separator: ", "))") }
        words += row.warnings ?? []
        return words.joined(separator: " · ")
    }

    @ViewBuilder private func done(_ importer: VaultImport) -> some View {
        switch importer.result {
        case nil:
            ProgressView("Importing \(importer.picked.count) items into \(guide.host.name)'s vault…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case let .failure(error)?:
            ContentUnavailableView {
                Label("Couldn't confirm the import", systemImage: "exclamationmark.triangle")
            } description: {
                ErrorText(error: error, host: guide.host.spoken, titled: true)
            }
        case let .success(result)?:
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Label {
                        Text("\(result.saved + result.updated) items imported into \(guide.host.name)").font(.title3.weight(.semibold))
                        Text(Self.saved(result)).foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: result.failed.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .foregroundStyle(result.failed.isEmpty ? .green : .orange)
                    }
                    leftBehind(guide.leftBehind(result), title: "What didn't come over, and why")
                    if importer.trashable { deleteExport(importer) }
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Missing a login?").font(.headline)
                        Text("Latch can't import passkeys or sign-ins with Google or Apple. Add missing passwords with New Item.")
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(20)
            }
        }
    }

    /// What stays behind, and why: on Review, before importing, and on Done.
    @ViewBuilder private func leftBehind(_ behind: [(reason: String, titles: [String])], title: String) -> some View {
        if !behind.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("\(title) (\(behind.map(\.titles.count).reduce(0, +)))").font(.headline)
                ForEach(behind, id: \.reason) { reason, titles in
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text("\(titles.count)").font(.callout.monospacedDigit().weight(.semibold)).frame(width: 28, alignment: .trailing)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(reason.prefix(1).uppercased() + reason.dropFirst()).fixedSize(horizontal: false, vertical: true)
                            Text(titles.joined(separator: ", ")).font(.callout).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            }
        }
    }

    private func deleteExport(_ importer: VaultImport) -> some View {
        GroupBox {
            VStack(alignment: .leading, spacing: 8) {
                Label("Delete the export", systemImage: "exclamationmark.shield.fill").font(.headline)
                switch importer.trash {
                case .moved?:
                    Label("Moved to the Trash. To delete only this export, select it in the Trash and choose File › Delete Immediately.",
                          systemImage: "trash").foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                case .changed?:
                    Text("\(importer.file.lastPathComponent) changed since the import, so it was left where it is. Delete it yourself once you've checked it.")
                        .fixedSize(horizontal: false, vertical: true)
                case .failed?, nil:
                    Text("\(importer.file.lastPathComponent) contains unencrypted passwords.")
                        .fixedSize(horizontal: false, vertical: true)
                    // Latch reads only a 1PUX's items, never its attached files.
                    if case let .success(preview)? = importer.preview, !(preview.vaults ?? []).isEmpty {
                        Text("It also holds any files attached in 1Password, which Latch doesn't import. Save those from 1Password first.")
                            .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    if importer.trash == .failed {
                        Text("It couldn't be moved to the Trash.").foregroundStyle(.orange)
                    }
                    Button("Move Export to Trash", systemImage: "trash") { importer.trashExport(app: app) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(6)
        }
    }

    /// "8 new · 2 updated · 1 left unchanged · 1 failed".
    static func saved(_ result: ImportResult) -> String {
        var parts = ["\(result.saved) new"]
        if result.updated > 0 { parts.append("\(result.updated) updated") }
        if result.duplicates > 0 { parts.append("\(result.duplicates) left unchanged") }
        if !result.failed.isEmpty { parts.append("\(result.failed.count) failed") }
        return parts.joined(separator: " · ")
    }
}
