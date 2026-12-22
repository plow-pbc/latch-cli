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
    var working = false
    /// The new team, once made, until it's opened in Terminal.
    var made: Team?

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

    /// The free lines, the first picked; read again, the one already picked
    /// while it's still free, else none. None when they can't be read.
    func load(app: AppModel, again: Bool = false) async {
        // Nothing to pick or give while they're read again.
        lines = nil
        do {
            let free = try await app.freeLines()
            // As picked now: another read may have shown the picker meanwhile.
            line = again || line != nil || lines != nil ? free.first { $0.uid == line }?.uid : free.first?.uid
            lines = free
        } catch {
            (lines, line) = (nil, nil)
            self.error = .from(error)
        }
    }

    /// The new team, or the line for the team, once this Mac has what the
    /// team needs to start; once it's done, the sheet says what's next for
    /// a new team, else closes. It says why if it couldn't.
    func submit(app: AppModel) async {
        guard ready else { return }
        working = true
        defer { working = false }
        // Only the line picked as it was asked for, which may have gone
        // while the check ran.
        let asked = picked?.uid
        guard await app.teamNeeds() == nil, picked?.uid == asked else { return }
        do {
            if let team, let picked {
                try await app.giveLine(picked, to: team)
                app.close(.team(self))
            } else {
                made = try await app.newTeam(in: folder, line: picked)
            }
        } catch {
            let error = LatchError.from(error)
            AppModel.teamsLog.error("\(self.team == nil ? "New Team" : "Give It a Line", privacy: .public) failed: \(error.message, privacy: .private) \(error.details ?? "", privacy: .private)")
            self.error = error
        }
    }

    /// The new team, as last listed, has no live lead to open.
    func madeStopped(_ app: AppModel) -> Bool {
        guard let made, let teams = app.teams else { return false }
        return teams.first { $0.id == made.id }?.leadLive != true
    }

    /// Open Terminal: the new team there, where Claude may ask something. One
    /// that has stopped is left to its Start in Agent Teams.
    func openMade(app: AppModel) async {
        guard let made else { return }
        working = true
        defer { working = false }
        await app.refreshTeams()
        app.close(.team(self))
        if !madeStopped(app) { app.openInTerminal(made) }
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
            Button("Cancel Sign-In") { signIn.cancel() }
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
        Group {
            if flow.made != nil {
                almostSet
            } else if flow.working, flow.team == nil {
                settingUp
            } else {
                form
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
        .onChange(of: flow.madeStopped(app), initial: true) { if $1 { app.close(.team(flow)) } }
        // Back in Plow, where the line picked may have been taken meanwhile.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if app.teamsMissing != nil, !flow.working { Task { await flow.load(app: app, again: true) } }
        }
    }

    /// The new team's name, as its folder has it.
    private var name: String { (flow.folder as NSString).lastPathComponent }

    private var settingUp: some View {
        VStack(alignment: .leading) {
            Text("New Team").font(.title2.weight(.semibold))
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Setting up \(name)…").foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(height: 200)
    }

    private var almostSet: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("You're almost set").font(.title2.weight(.semibold))
            ForEach(["\(name) lives in \((flow.folder as NSString).abbreviatingWithTildeInPath).",
                     "Next, we'll open \(name) in Terminal. If Claude asks a question, check the selected answer before pressing Return.",
                     "Close the window when you're done. \(name) stays running."], id: \.self) { line in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text("•").foregroundStyle(.secondary).accessibilityHidden(true)
                    Text(line)
                }
            }
            Button("Open Terminal") { Task { await flow.openMade(app: app) } }
                .keyboardShortcut(.defaultAction)
                .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private var form: some View {
        @Bindable var flow = flow
        return VStack(alignment: .leading, spacing: 16) {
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
                                Text("Unless it shows Stopped, \(team.name) restarts to take up its line, even if it shows Not running. That interrupts any work in progress. Terminal then opens so you can answer anything it asks.")
                                    .foregroundStyle(.secondary)
                            }
                        }
                    } else if flow.error == nil {
                        ProgressView().controlSize(.small)
                    }
                }
                if let missing = app.teamsMissing {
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
                .disabled(!flow.ready || app.teamsMissing != nil)
            }
        }
    }
}
