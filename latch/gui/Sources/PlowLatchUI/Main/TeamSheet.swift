import os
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
    /// What this Mac lacks for the team to start, as last checked.
    var missing: Kitchen.Missing?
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
            && missing == nil
    }

    /// The free lines, the first picked; read again, the one picked before
    /// while it's still free, else none. None when they can't be read.
    func load(app: AppModel, again: Bool = false) async {
        do {
            let free = try await app.freeLines()
            line = again ? free.first { $0.uid == line }?.uid : free.first?.uid
            lines = free
        } catch {
            (lines, line) = (nil, nil)
            self.error = .from(error)
        }
    }

    /// Back in Plow: the free lines read again, as what ran elsewhere may
    /// have taken the one picked, then the team's needs checked again.
    func recheck(app: AppModel) async {
        await load(app: app, again: true)
        await check(app: app)
    }

    /// Whether the team could start here, checked again.
    func check(app: AppModel) async {
        missing = await app.teamNeeds()
    }

    /// The new team, or the line for the team, once this Mac has what the
    /// team needs to start; the sheet closes once it's done, and says why
    /// if it couldn't.
    func submit(app: AppModel) async {
        guard ready else { return }
        working = true
        defer { working = false }
        await check(app: app)
        // The line picked may have gone while the check ran.
        guard ready else { return }
        do {
            if let team, let picked {
                try await app.giveLine(picked, to: team)
            } else {
                try await app.newTeam(in: folder, line: picked)
            }
            app.close(.team(self))
        } catch {
            let error = LatchError.from(error)
            AppModel.teamsLog.error("\(self.team == nil ? "New Team" : "Give It a Line", privacy: .public) failed: \(error.message, privacy: .private) \(error.details ?? "", privacy: .private)")
            self.error = error
        }
    }
}

/// What teams lack here, and the button that fixes it: setup, as at launch,
/// or Claude's own sign-in in the browser.
struct MissingNotice: View {
    let missing: Kitchen.Missing
    /// Who can start once signed in.
    var teams = "your teams"
    @Environment(AppModel.self) private var app

    var body: some View {
        if missing == .claudeSignIn, let signIn = app.claudeSignIn {
            Text("Finish signing in to Claude in your browser.")
            Button("Cancel") { signIn.cancel() }
        } else if missing == .claudeSignIn, app.claudeSignInFailed {
            Text("Couldn't sign in to Claude.")
            Button("Try Again") { app.signInToClaude() }
        } else if missing == .claudeSignIn {
            Text("Sign in to Claude so \(teams) can start.")
            Button("Sign In") { app.signInToClaude() }
        } else if let setup = app.setup, setup.error == nil {
            Text(setup.step.line)
        } else {
            Text("Teams aren't set up on this Mac.")
            Button("Set Up") { Task { await app.setUp() } }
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
                                Text("Choose a line…").tag(nil as AgentLine.ID?)
                                ForEach(lines) { line in
                                    Text([line.name, PhoneNumber(line.number)?.formatted() ?? line.number].compactMap { $0 }.joined(separator: " · "))
                                        .tag(Optional(line.uid))
                                }
                            }
                            if let team = flow.team {
                                Text("If it's running, \(team.name) restarts to take up its line, interrupting work in progress. Terminal then opens so you can answer anything Claude asks.")
                                    .foregroundStyle(.secondary)
                            }
                        }
                    } else if flow.error == nil {
                        ProgressView().controlSize(.small)
                    }
                }
                if let missing = flow.missing {
                    VStack(alignment: .leading, spacing: 6) { MissingNotice(missing: missing, teams: "this team") }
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
        // And once setup or Claude's sign-in is over.
        .task(id: app.teamsSettling) { if !app.still { await flow.check(app: app) } }
        // Back in Plow, from wherever it may have been fixed: check again.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if flow.missing != nil, !flow.working { Task { await flow.recheck(app: app) } }
        }
    }
}
