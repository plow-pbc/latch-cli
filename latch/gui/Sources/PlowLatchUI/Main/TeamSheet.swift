import os
import SwiftUI

/// New Team, or a line for a team: a new team's name, and the free line its
/// lead takes, if any. A new team's sheet signs in to Claude first if need be
/// and, once it's being set up, says what to expect.
@Observable
final class TeamSheet {
    /// The team given a line; nil for a new team.
    let team: Team?
    /// The folder a new team's folder is made in.
    let parent: String
    var name = ""
    /// The free lines, once read.
    var lines: [AgentLine]?
    /// Whether they've been read, so that `line` is the person's own choice.
    private var read = false
    /// The one picked, which may no longer be free; nil for none.
    var line: AgentLine.ID?
    var error: LatchError?
    var working = false
    /// Claude's own sign-in, from Sign in until it's cancelled.
    private(set) var signIn: ProcessTerminal?
    /// Its program is over: still signed out, it failed.
    var signInEnded = false
    /// Its terminal shows, for a code to paste or what it said as it failed.
    var showsSignIn = false
    /// The new team's, once Create started it.
    var setup: TeamSetup?

    init(team: Team? = nil, home: String = NSHomeDirectory()) {
        self.team = team
        parent = "\(home)/Plow/agents"
    }

    var folder: String { "\(parent)/\(name.trimmingCharacters(in: .whitespaces))" }

    var picked: AgentLine? { lines?.first { $0.uid == line } }

    /// A new team's name is one folder in `parent`, never a path out of it;
    /// it waits for the lines, and never goes without the one picked.
    var ready: Bool {
        let name = name.trimmingCharacters(in: .whitespaces)
        return team != nil ? picked != nil : !(name.isEmpty || name.contains("/") || name == "." || name == "..") && lines != nil && (line == nil || picked != nil)
    }

    func signInToClaude(app: AppModel) {
        guard let kitchen = app.kitchen else { return }
        do {
            let terminal = ProcessTerminal(try kitchen.claudeSignIn())
            terminal.ended = { [weak self, weak terminal] in
                Task {
                    _ = await app.teamNeeds()
                    if let self, self.signIn === terminal { self.signInEnded = true }
                }
            }
            (signIn, signInEnded, showsSignIn) = (terminal, false, false)
        } catch { self.error = .from(error) }
    }

    func cancelSignIn() {
        signIn?.hangUp()
        signIn = nil
    }

    /// The free lines, the first picked the first time; none when they can't
    /// be read.
    func load(app: AppModel) async {
        // Nothing to pick or give while they're read again.
        (lines, error) = (nil, nil)
        do {
            let free = try await app.freeLines()
            if !read { line = free.first?.uid }
            (lines, read) = (free, true)
        } catch { (lines, self.error) = (nil, .from(error)) }
    }

    /// The new team's setup, in a row of its own behind what to expect, or the
    /// line for the team, which closes the sheet, once this Mac has what the
    /// team needs to start. It says why if it couldn't.
    func submit(app: AppModel) async {
        guard ready else { return }
        working = true
        defer { working = false }
        // Only the line picked as it was asked for, which may have gone
        // while the check ran.
        let asked = picked
        guard await app.teamNeeds() == nil, picked?.uid == asked?.uid, team != nil || !app.claudeSignedOut else { return }
        do {
            if let team, let picked {
                try await app.giveLine(picked, to: team)
                app.close(.team(self))
            } else if let kitchen = app.kitchen {
                let folder = folder
                if app.team(in: folder) != nil {
                    throw LatchError.unreachable("\(folder) already has a team. Choose a different name.")
                }
                setup = try app.setUp(folder, line: asked) { try kitchen.setupScript(folder: folder, line: asked?.uid) }
            }
        } catch {
            let error = LatchError.from(error)
            AppModel.teamsLog.error("\(self.team == nil ? "New Team" : "Give It a Line", privacy: .public) failed: \(error.message, privacy: .private) \(error.details ?? "", privacy: .private)")
            self.error = error
        }
    }
}

/// That teams lack something here, and the button that sets it up.
struct MissingNotice: View {
    /// In New Team, worded as the first-run screens are.
    var newTeam = false
    @Environment(AppModel.self) private var app

    var body: some View {
        if let setup = app.setup, setup.error == nil {
            Text(setup.step.line)
        } else {
            Text(newTeam ? "Teams aren’t set up on this Mac." : "Teams aren't set up on this Mac.")
            Button(newTeam ? "Set up" : "Set Up") { Task { await app.setUp() } }
        }
    }
}

/// Claude's sign-in, in New Team while it's signed out: its program's terminal
/// is a click away, for a code to paste or what it said as it failed.
private struct ClaudeSignIn: View {
    let flow: TeamSheet
    @Environment(AppModel.self) private var app

    var body: some View {
        @Bindable var flow = flow
        HStack {
            if flow.signIn == nil {
                PhosphorIcon(.lock, size: 16).foregroundStyle(Brand.volt)
                Text("Sign in to Claude so this team can start.")
            } else if flow.signInEnded {
                PhosphorIcon(.warningCircle, size: 16).foregroundStyle(Brand.clay)
                Text("Couldn’t sign in to Claude.").foregroundStyle(Brand.clay)
            } else {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Finish signing in to Claude in your browser.")
            }
            Spacer()
            if flow.signIn == nil || flow.signInEnded {
                Button(flow.signIn == nil ? "Sign in" : "Try Again") { flow.signInToClaude(app: app) }
            } else {
                Button("Cancel sign-in") { flow.cancelSignIn() }
            }
        }
        .buttonStyle(OutlineButtonStyle())
        if let terminal = flow.signIn {
            DisclosureGroup(flow.signInEnded ? "Details" : "Paste a sign-in code", isExpanded: $flow.showsSignIn) {
                HeldTerminal(terminal: terminal).frame(height: 150).padding(6)
                    .background(Color(nsColor: ProcessTerminal.background), in: .rect(cornerRadius: 8))
                    .accessibilityLabel("Claude's sign-in")
            }
            .font(.callout)
            .onChange(of: flow.showsSignIn) { if flow.showsSignIn { terminal.takeKeys() } }
        }
    }
}

/// What to expect of a new team, while it's set up behind; it stays until
/// Continue, which goes to the team's terminal.
private struct AlmostSet: View {
    let flow: TeamSheet
    let setup: TeamSetup
    @Environment(AppModel.self) private var app

    var body: some View {
        let name = setup.name, folder = (setup.folder as NSString).abbreviatingWithTildeInPath
        VStack(spacing: 0) {
            Text("You’re almost set").font(Brand.headline).tracking(-0.3).accessibilityAddTraits(.isHeader)
                .padding(.top, 20).padding(.bottom, 28)
            if let line = setup.line {
                item(.chatCircle, "Expect a hello in Messages", "\(name) will text you from its iMessage line, \(Confirmation.unbroken(line.phone)).")
                Rectangle().fill(Brand.line).frame(height: 1).padding(.leading, 44)
                item(.code, "Opens in a terminal here", "\(name) runs in a terminal inside Plow and, once it’s ready, keeps going even if you close the app.")
            } else {
                item(.code, "Opens in a terminal here", "\(name) opens in a live terminal inside Plow.")
                Rectangle().fill(Brand.line).frame(height: 1).padding(.leading, 44)
                item(.monitor, "Keeps running in the background", "Once it’s ready, \(name) keeps running if you close Plow. Its files live in \(folder).")
            }
            Rectangle().fill(Brand.line).frame(height: 1).padding(.top, 20).padding(.bottom, 19)
            HStack {
                if let team = app.team(in: setup.folder), team.leadLive, team.lead == .ready {
                    Circle().fill(Brand.volt).frame(width: 7, height: 7)
                    Text("\(name) is ready")
                } else if setup.ended {
                    PhosphorIcon(.warningCircle, size: 16).foregroundStyle(Brand.clay)
                    Text("Couldn’t start \(name).").foregroundStyle(Brand.clay)
                } else if setup.revealed {
                    PhosphorIcon(.warningCircle, size: 16).foregroundStyle(Brand.amber)
                    Text("\(name) may need you. Press Continue.")
                } else {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                    Text("Setting up \(name)…")
                }
                Spacer()
                Button {
                    guard !NSApp.keyRepeats else { return }
                    app.close(.team(flow))
                    app.proceed(to: setup)
                } label: {
                    HStack(spacing: 8) {
                        Text("Continue")
                        PhosphorIcon(.arrowRight, size: 14)
                    }
                }
                .buttonStyle(PrimaryButtonStyle())
                .keyboardShortcut(.defaultAction)
            }
            .foregroundStyle(Brand.muted)
        }
    }

    /// Laid out as a promise on the first-run Privacy screen is.
    private func item(_ icon: Phosphor, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 16) {
            PhosphorIcon(icon, size: 16).frame(width: 28, height: 28)
                .background(Brand.accentGray, in: .rect(cornerRadius: 7, style: .continuous))
            VStack(alignment: .leading, spacing: 4) {
                Text(title).fontWeight(.semibold)
                Text(detail).foregroundStyle(Brand.muted).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
    }
}

extension NSApplication {
    /// A key is still held from an earlier press, which may have been meant
    /// for the screen before this one.
    var keyRepeats: Bool { currentEvent.map { $0.type == .keyDown && $0.isARepeat } ?? false }
}

struct TeamSheetView: View {
    let flow: TeamSheet
    @Environment(AppModel.self) private var app
    @FocusState private var naming: Bool

    var body: some View {
        Group {
            if let setup = flow.setup { AlmostSet(flow: flow, setup: setup) } else { form }
        }
        // Nothing, Cancel and Escape included, while a line or team is made.
        .disabled(flow.working)
        .padding(20)
        .frame(width: 480)
        .task { if flow.lines == nil, !app.still { await flow.load(app: app) } }
        // Back in Plow, where the line picked may have been taken meanwhile.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if app.teamsMissing != nil, !flow.working { Task { await flow.load(app: app) } }
        }
        // Signed in, as Plow finds when it's back from the browser, with the
        // program perhaps still waiting for a key.
        .onChange(of: app.claudeSignedOut) { if !app.claudeSignedOut, app.teamsMissing == nil { flow.signIn?.hangUp(); flow.signInEnded = true } }
    }

    private var form: some View {
        @Bindable var flow = flow
        return VStack(alignment: .leading, spacing: 16) {
            Text(flow.team.map { "Give \($0.name) an iMessage Line" } ?? "New Team").font(.title2.weight(.semibold))
            Form {
                if flow.team == nil {
                    if app.claudeSignedOut {
                        Section { ClaudeSignIn(flow: flow) }
                    } else if flow.signIn != nil, app.teamsMissing == nil {
                        Label { Text("Signed in to Claude.") } icon: { PhosphorIcon(.check, size: 13) }.foregroundStyle(Brand.volt)
                    }
                    TextField("Name", text: $flow.name, prompt: Text("e.g. samson"))
                        .focused($naming)
                        .onAppear { naming = true }
                        .onChange(of: app.claudeSignedOut) { naming = true }
                }
                if let lines = flow.lines {
                    if !lines.isEmpty || flow.line != nil {
                        Picker("iMessage line", selection: $flow.line) {
                            Text(flow.team == nil ? "No line" : "Choose a line…").tag(nil as AgentLine.ID?)
                            if flow.picked == nil, let line = flow.line { Text("Already taken. Choose another.").tag(Optional(line)) }
                            ForEach(lines) { line in
                                Text([line.name, line.phone].compactMap { $0 }.joined(separator: " · ")).tag(Optional(line.uid))
                            }
                        }
                        if let team = flow.team {
                            Text("Unless it shows Stopped, \(team.name) restarts to take up its line, even if it shows Not running. That interrupts any work in progress. Plow then shows the team's terminal so you can answer anything it asks.")
                                .foregroundStyle(.secondary)
                        }
                    } else {
                        LabeledContent {
                            Text("No free line")
                        } label: {
                            Text("iMessage line")
                            if flow.team == nil { Text("You can add one later.") }
                        }
                    }
                } else if flow.error == nil {
                    ProgressView().controlSize(.small)
                }
                if app.teamsMissing != nil {
                    VStack(alignment: .leading, spacing: 6) { MissingNotice(newTeam: flow.team == nil) }
                }
                if let error = flow.error {
                    ErrorText(error: error, said: flow.team == nil ? ErrorCopy.said(error).replacing("'", with: "’") : nil)
                    if flow.lines == nil { Button("Try Again") { Task { await flow.load(app: app) } } }
                }
            }
            .formStyle(.grouped)
            // A grouped form scrolls, so the sheet, opened at its least
            // height, would show none of it.
            .fixedSize(horizontal: false, vertical: true)
            // In line with the title: the form insets its rows by as much.
            .padding(.horizontal, -20).padding(.vertical, -16)
            if flow.team == nil {
                Text("Saved in \((flow.folder as NSString).abbreviatingWithTildeInPath)").font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            HStack {
                Spacer()
                Button("Cancel") {
                    flow.cancelSignIn()
                    app.close(.team(flow))
                }
                .keyboardShortcut(.cancelAction)
                let submit = Button(flow.team == nil ? "Create" : "Give Line") {
                    if !NSApp.keyRepeats { Task { await flow.submit(app: app) } }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!flow.ready || app.teamsMissing != nil || flow.team == nil && app.claudeSignedOut)
                if flow.team == nil { submit.buttonStyle(PrimaryButtonStyle()) } else { submit }
            }
        }
    }
}
