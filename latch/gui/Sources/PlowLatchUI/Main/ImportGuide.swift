import AppKit
import SwiftUI

/// Where an import's export comes from: what its button says, and how to
/// get that export out of the app it was made in.
enum ImportSource: String, CaseIterable, Identifiable {
    case onePassword, apple, chrome, other

    var id: Self { self }

    /// The Import menu's item.
    var title: String {
        switch self {
        case .onePassword: "From 1Password…"
        case .apple: "From Apple Passwords…"
        case .chrome: "From Chrome…"
        case .other: "From Bitwarden or a CSV File…"
        }
    }

    /// The empty vault's button.
    var button: String {
        switch self {
        case .onePassword: "1Password"
        case .apple: "Apple Passwords"
        case .chrome: "Chrome"
        case .other: "Other…"
        }
    }

    var symbol: String {
        switch self {
        case .onePassword: "key"
        case .apple: "key.icloud"
        case .chrome: "globe"
        case .other: "doc.text"
        }
    }

    var name: String {
        switch self {
        case .onePassword: "1Password"
        case .apple: "Apple Passwords"
        case .chrome: "Chrome"
        case .other: "another password manager"
        }
    }

    private var bundleID: String? {
        switch self {
        case .onePassword: "com.1password.1password"
        case .apple: "com.apple.Passwords"
        case .chrome: "com.google.Chrome"
        case .other: nil
        }
    }

    /// The app's own icon where it's installed, else the source's symbol.
    var icon: Image {
        if let id = bundleID, let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: id) {
            return Image(nsImage: NSWorkspace.shared.icon(forFile: url.path))
        }
        return Image(systemName: symbol)
    }

    /// What the drop zone and the open panel ask for.
    var exportKind: String {
        switch self {
        case .onePassword: "1PUX export"
        case .apple, .chrome: "Passwords CSV"
        case .other: "export"
        }
    }

    /// How to get the export out of the app, a step at a time.
    var steps: [String] {
        switch self {
        case .onePassword: [
            "In 1Password, choose File › Export, pick your account, and enter your account password.",
            "Choose 1PUX as the file format, then click Export Data.",
            "When it says Export Finished, click Show File. Then drop that file below, or choose it.",
        ]
        case .apple: [
            "In Passwords, choose File › Export All Passwords to File…",
            "Click Export Passwords…, save Passwords.csv, and approve with Touch ID. Then drop it below, or choose it.",
        ]
        case .chrome: [
            "In Chrome, open Google Password Manager (Settings › Autofill and passwords), then its Settings.",
            "Under Export passwords, click Download File and enter your Mac's password. Then drop Chrome Passwords.csv below, or choose it.",
        ]
        case .other: [
            "From Bitwarden, choose Tools › Export vault, format .json (not encrypted) or .csv.",
            "Or any CSV with Title, URL, Username and Password columns. Then drop the file below, or choose it.",
        ]
        }
    }
}

/// Import, walked through: where the passwords are, how to export them
/// there, the export (dropped or chosen), the rows to import, and what the
/// import saved.
@Observable
final class ImportGuide {
    enum Stage: Int, CaseIterable {
        case export, review, done
        var title: String {
            switch self {
            case .export: "Export"
            case .review: "Review"
            case .done: "Done"
            }
        }
    }

    let host: HostEntry
    var source: ImportSource?
    private(set) var importer: VaultImport?
    /// Choose File…'s open panel is wanted, over the sheet.
    var choosing = false
    var dropTargeted = false

    init(on host: HostEntry, from source: ImportSource? = nil) {
        self.host = host
        self.source = source
    }

    var stage: Stage {
        guard let importer else { return .export }
        return importer.result != nil || importer.importing ? .done : .review
    }

    /// The export, dropped or chosen: read, for the review.
    func chose(_ file: URL, app: AppModel) {
        let importer = VaultImport(file: file, on: host)
        self.importer = importer
        Task { await importer.load(app: app) }
    }

    /// Dropped onto the export's steps: the first file.
    func dropped(_ files: [URL], app: AppModel) -> Bool {
        guard stage == .export, let file = files.first(where: \.isFileURL) else { return false }
        chose(file, app: app)
        return true
    }

    /// For snapshots: a preview read, or imported.
    func stage(file: URL, preview: ImportPreview, result: ImportResult? = nil, importing: Bool = false) {
        let importer = VaultImport(file: file, on: host)
        importer.stage(preview: preview, result: result, importing: importing)
        self.importer = importer
    }
}

struct ImportGuideSheet: View {
    var guide: ImportGuide
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header.padding()
            if guide.source != nil { stepper.padding(.horizontal).padding(.bottom, 12) }
            Divider()
            content.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Divider()
            footer.padding()
        }
        .frame(width: 620, height: 640)
    }

    private var header: some View {
        HStack(spacing: 12) {
            if let source = guide.source {
                source.icon.resizable().scaledToFit().frame(width: 36, height: 36)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(guide.source.map { "Import from \($0.name)" } ?? "Import passwords").font(.headline)
                Text(guide.importer.map { "\($0.file.lastPathComponent) into \(guide.host.name)'s vault" }
                     ?? "Into \(guide.host.name)'s vault. Nothing is saved until you click Import.")
                    .font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
        }
    }

    private var stepper: some View {
        HStack(spacing: 6) {
            ForEach(Array(ImportGuide.Stage.allCases.enumerated()), id: \.1) { index, stage in
                let now = guide.stage.rawValue
                if index > 0 { Rectangle().fill(.separator).frame(height: 1).frame(maxWidth: 28) }
                HStack(spacing: 5) {
                    Image(systemName: stage.rawValue < now ? "checkmark.circle.fill" : "\(index + 1).circle\(stage.rawValue == now ? ".fill" : "")")
                        .foregroundStyle(stage.rawValue <= now ? Color.accentColor : .secondary)
                    Text(stage.title).font(.callout.weight(stage.rawValue == now ? .semibold : .regular))
                        .foregroundStyle(stage.rawValue == now ? .primary : .secondary)
                }
            }
            Spacer()
        }
    }

    @ViewBuilder private var content: some View {
        if let source = guide.source {
            switch guide.stage {
            case .export:
                ScrollView { exportSteps(source).padding(20) }
                    // The whole step takes the export, not only its box.
                    .dropDestination(for: URL.self) { files, _ in guide.dropped(files, app: app) }
                    isTargeted: { guide.dropTargeted = $0 }
            case .review: review
            case .done: done
            }
        } else {
            sources.padding(20)
        }
    }

    // MARK: Source

    private var sources: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Where are your passwords now?").font(.title3.weight(.semibold))
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible())], spacing: 12) {
                ForEach(ImportSource.allCases) { source in
                    Button { guide.source = source } label: {
                        HStack(spacing: 12) {
                            source.icon.resizable().scaledToFit().frame(width: 32, height: 32)
                            Text(source == .other ? "Bitwarden or CSV" : source.name).font(.body.weight(.medium))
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

    // MARK: Export

    private func exportSteps(_ source: ImportSource) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(Array(source.steps.enumerated()), id: \.0) { index, step in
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
                Text("Drop the \(source.exportKind) here, or click Choose File…")
            }
            .frame(maxWidth: .infinity).padding(16)
            .background(guide.dropTargeted ? AnyShapeStyle(Color.accentColor.opacity(0.12)) : AnyShapeStyle(.clear), in: .rect(cornerRadius: 10))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(guide.dropTargeted ? Color.accentColor : Color.secondary.opacity(0.5),
                                                                     style: StrokeStyle(lineWidth: 1.5, dash: [6, 4])))
            .padding(.top, 6)
        }
    }

    // MARK: Review

    @ViewBuilder private var review: some View {
        if let importer = guide.importer {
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
                reviewList(preview, importer)
            }
        }
    }

    private func reviewList(_ preview: ImportPreview, _ importer: VaultImport) -> some View {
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

    // MARK: Done

    @ViewBuilder private var done: some View {
        if let importer = guide.importer {
            if importer.importing {
                ProgressView("Importing \(importer.picked.count) items into \(guide.host.name)'s vault…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if case let .success(result)? = importer.result {
                ScrollView { doneSummary(result).padding(20) }
            } else if case let .failure(error)? = importer.result {
                ContentUnavailableView {
                    Label("Couldn't confirm the import", systemImage: "exclamationmark.triangle")
                } description: {
                    ErrorText(error: error, host: guide.host.spoken, titled: true)
                }
            }
        }
    }

    private func doneSummary(_ result: ImportResult) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: result.failed.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .font(.largeTitle).foregroundStyle(result.failed.isEmpty ? .green : .orange)
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(result.saved + result.updated) items imported into \(guide.host.name)").font(.title3.weight(.semibold))
                    Text(Self.saved(result)).foregroundStyle(.secondary)
                }
            }
            if !result.failed.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Couldn't be saved").font(.headline)
                    ForEach(Array(result.failed.enumerated()), id: \.0) { _, row in
                        LabeledContent(row.title) { Text(row.reason).foregroundStyle(.secondary) }
                    }
                }
            }
        }
    }

    /// "8 new · 2 passwords updated · 1 already there · 1 failed".
    static func saved(_ result: ImportResult) -> String {
        var parts = ["\(result.saved) new"]
        if result.updated > 0 { parts.append("\(result.updated) passwords updated") }
        if result.duplicates > 0 { parts.append("\(result.duplicates) already there") }
        if !result.failed.isEmpty { parts.append("\(result.failed.count) failed") }
        return parts.joined(separator: " · ")
    }

    // MARK: Footer

    private var footer: some View {
        HStack {
            switch guide.stage {
            case .export:
                if guide.source != nil { Button("Back") { guide.source = nil } }
                Spacer()
                Button("Cancel") { app.sheet = nil }.keyboardShortcut(.cancelAction)
                if guide.source != nil {
                    Button("Choose File…") { guide.choosing = true }.keyboardShortcut(.defaultAction)
                }
            case .review:
                if let importer = guide.importer {
                    Text("\(importer.picked.count) picked").font(.callout).foregroundStyle(.secondary)
                    Spacer()
                    Button("Cancel") { app.sheet = nil }.keyboardShortcut(.cancelAction)
                    Button("Import \(importer.picked.count) Items") { Task { await importer.run(app: app) } }
                        .keyboardShortcut(.defaultAction)
                        .disabled(importer.picked.isEmpty || !importer.checkable)
                }
            case .done:
                Spacer()
                Button("Done") { app.sheet = nil }.keyboardShortcut(.defaultAction)
                    .disabled(guide.importer?.importing ?? true)
            }
        }
    }
}
