import SwiftUI

/// New Team, or a line for a team: where a new team goes and its name, and
/// the free line its lead takes, if any.
@Observable
final class TeamSheet {
    /// The team given a line; nil for a new team.
    let team: Team?
    /// The folder a new team's folder is made in.
    var parent: String
    var name = ""
    var wantsLine: Bool
    /// The free lines, once read.
    var lines: [AgentLine]?
    var line: AgentLine.ID?
    var error: LatchError?
    var working = false

    init(team: Team? = nil, home: String = NSHomeDirectory()) {
        self.team = team
        parent = "\(home)/Plow/agents"
        wantsLine = team != nil
    }

    var folder: String { "\(parent)/\(name.trimmingCharacters(in: .whitespaces))" }

    var picked: AgentLine? { wantsLine ? lines?.first { $0.uid == line } : nil }

    /// A new team's name is one folder in `parent`, never a path out of it.
    var ready: Bool {
        let name = name.trimmingCharacters(in: .whitespaces)
        return (team != nil || !(name.isEmpty || name.contains("/") || name == "." || name == "..")) && (!wantsLine || picked != nil)
    }

    /// The free lines, the first picked.
    func load(app: AppModel) async {
        do {
            lines = try await app.freeLines()
            line = lines?.first?.uid
        } catch {
            self.error = .from(error)
        }
    }

    /// The new team, or the line for the team; the sheet closes once it's
    /// done, and says why if it couldn't.
    func submit(app: AppModel) async {
        guard ready else { return }
        working = true
        defer { working = false }
        do {
            if let team, let picked {
                try await app.giveLine(picked, to: team)
            } else {
                try await app.newTeam(in: folder, line: picked)
            }
            app.close(.team(self))
        } catch {
            self.error = .from(error)
        }
    }
}

struct TeamSheetView: View {
    let flow: TeamSheet
    @Environment(AppModel.self) private var app
    @State private var choosing = false

    var body: some View {
        @Bindable var flow = flow
        VStack(alignment: .leading, spacing: 16) {
            Text(flow.team.map { "Give \($0.name) an iMessage Line" } ?? "New Team").font(.title2.weight(.semibold))
            Form {
                if flow.team == nil {
                    LabeledContent("In") {
                        HStack {
                            Text((flow.parent as NSString).abbreviatingWithTildeInPath).truncationMode(.head).lineLimit(1)
                            Button("Choose…") { choosing = true }
                        }
                    }
                    TextField("Name", text: $flow.name)
                    Toggle("Give it an iMessage line", isOn: $flow.wantsLine)
                }
                if flow.wantsLine {
                    if let lines = flow.lines {
                        if lines.isEmpty {
                            Text("No line is free right now. A team without a line works, but its lead can't text.")
                                .foregroundStyle(.secondary)
                        } else {
                            Picker("Line", selection: $flow.line) {
                                ForEach(lines) { line in
                                    Text([line.name, PhoneNumber(line.number)?.formatted() ?? line.number].compactMap { $0 }.joined(separator: " · "))
                                        .tag(Optional(line.uid))
                                }
                            }
                            if let team = flow.team {
                                Text("Unless it shows Stopped, \(team.name) restarts to take up its line, even if it shows Not running. That interrupts any work in progress. Terminal then opens so you can answer anything Claude asks.")
                                    .foregroundStyle(.secondary)
                            }
                        }
                    } else if flow.error == nil {
                        ProgressView().controlSize(.small)
                    }
                }
                if let error = flow.error {
                    ErrorText(error: error)
                }
            }
            .formStyle(.grouped)
            // A grouped form scrolls, so the sheet, opened at its least
            // height, would show none of it.
            .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button("Cancel") { app.close(.team(flow)) }
                    .keyboardShortcut(.cancelAction)
                Button(flow.team == nil ? "Create" : "Give Line") {
                    Task { await flow.submit(app: app) }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!flow.ready)
            }
        }
        // Nothing, Cancel and Escape included, while a line or team is made.
        .disabled(flow.working)
        .padding(20)
        .frame(width: 480)
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.folder]) { chosen in
            if case let .success(folder) = chosen { flow.parent = folder.path }
        }
        .task { if flow.lines == nil, !app.still { await flow.load(app: app) } }
    }
}
