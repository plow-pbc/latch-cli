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
/// there, the export (dropped or chosen), the rows to import, and what the
/// import saved.
@Observable
final class ImportGuide {
    let host: HostEntry
    var source: ImportSource?
    private(set) var importer: VaultImport?
    var dropTargeted = false

    init(on host: HostEntry, from source: ImportSource? = nil) {
        self.host = host
        self.source = source
    }

    /// The export, dropped or chosen: read, for the review.
    func chose(_ file: URL, app: AppModel) {
        let importer = VaultImport(file: file, on: host)
        self.importer = importer
        Task { await importer.load(app: app) }
    }

    /// Dropped onto the export's steps: one file, the export.
    func dropped(_ files: [URL], app: AppModel) -> Bool {
        guard importer == nil, files.count == 1, let file = files.first, file.isFileURL else { return false }
        chose(file, app: app)
        return true
    }

    /// For snapshots: a preview read, or imported.
    func stage(file: URL, preview: ImportPreview, result: ImportResult? = nil, notice: String? = nil) {
        let importer = VaultImport(file: file, on: host)
        importer.stage(preview: preview, result: result, notice: notice)
        self.importer = importer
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
                if preview.expect == nil {
                    Label("\(guide.host.name)'s Latch can't check an import against its preview. Update Latch there, then import.",
                          systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
                Section {
                    ForEach(preview.items) { row in
                        Toggle(isOn: Binding { importer.picked.contains(row.pick) } set: { on in
                            if on { importer.picked.insert(row.pick) } else { importer.picked.remove(row.pick) }
                        }) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(row.title)
                                Text(Self.detail(row)).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                            }
                        }
                    }
                } footer: {
                    Text("Only the rows you pick are imported.").foregroundStyle(.secondary)
                }
                if let skipped = preview.skipped, !skipped.isEmpty {
                    Section("Can't come over") {
                        ForEach(Array(skipped.enumerated()), id: \.0) { _, row in
                            LabeledContent(row.title) { Text(row.reason).foregroundStyle(.secondary).multilineTextAlignment(.trailing) }
                        }
                    }
                }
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
        if row.duplicate { words.append("already in the vault") }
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
                    if !result.failed.isEmpty {
                        Text("Couldn't be saved").font(.headline)
                        ForEach(Array(result.failed.enumerated()), id: \.0) { _, row in
                            LabeledContent(row.title) { Text(row.reason).foregroundStyle(.secondary) }
                        }
                    }
                }
                .padding(20)
            }
        }
    }

    /// "8 new · 2 updated · 1 already there · 1 failed".
    static func saved(_ result: ImportResult) -> String {
        var parts = ["\(result.saved) new"]
        if result.updated > 0 { parts.append("\(result.updated) updated") }
        if result.duplicates > 0 { parts.append("\(result.duplicates) already there") }
        if !result.failed.isEmpty { parts.append("\(result.failed.count) failed") }
        return parts.joined(separator: " · ")
    }
}
