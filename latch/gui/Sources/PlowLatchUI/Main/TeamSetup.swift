import AppKit
import SwiftUI

/// New Team's `plow setup`, or a signed-out team's sign-in and start, in a
/// terminal of the app's own, which is the team's once it's live. The app
/// holds it, not a view, so it goes on while another row or page shows.
@Observable
final class TeamSetup: Identifiable {
    /// The team's folder, which it's known by: kitchen may not list it yet.
    let folder: String
    /// The team it starts; nil sets a new one up.
    let team: Team?
    /// The line a new one takes, if any.
    let line: AgentLine?
    /// Writes the script to run, afresh each time: it removes itself.
    let script: () throws -> URL
    fileprivate(set) var terminal: ProcessTerminal?
    /// Over, its last words still in the terminal.
    fileprivate(set) var ended = false
    /// Its terminal shows: it stopped, or may be asking something.
    var revealed = false
    /// Continue was pressed, so its terminal gets the keyboard once live.
    fileprivate var continued = false
    /// New Team's terminal is kept back while nothing in it needs the person.
    var covered: Bool { team == nil && !ended && !revealed }
    var id: String { folder }
    var name: String { team?.name ?? (folder as NSString).lastPathComponent }

    init(folder: String, team: Team?, line: AgentLine? = nil, script: @escaping () throws -> URL) {
        (self.folder, self.team, self.line, self.script) = (folder, team, line, script)
    }

    /// What quitting asks while `setups` run.
    fileprivate static func question(_ setups: [TeamSetup]) -> (title: String, detail: String) {
        if setups.count > 1 {
            return ("Quit Plow while teams are being set up or starting?", "Quitting stops any setup or start in progress.")
        }
        let name = setups[0].name
        return setups[0].team == nil
            ? ("Quit Plow while \(name) is being set up?", "Quitting stops the setup.")
            : ("Quit Plow while \(name) is starting?", "Quitting stops \(name) from starting. You can press Start on the team later.")
    }
}

extension TeamSetup: Equatable {
    nonisolated static func == (a: TeamSetup, b: TeamSetup) -> Bool { a === b }
}

extension AppModel {
    /// Runs `script` for the team in `folder`, whose row shows it. One
    /// already running there is only shown: two can't use one folder.
    @discardableResult
    func setUp(_ folder: String, starting team: Team? = nil, line: AgentLine? = nil, script: @escaping () throws -> URL) throws -> TeamSetup {
        if let running = setups.first(where: { $0.folder == folder && !$0.ended }) {
            selectedRow = folder
            return running
        }
        let setup = TeamSetup(folder: folder, team: team, line: line, script: script)
        try run(setup)
        setups.removeAll { $0.folder == folder }
        setups.append(setup)
        selectedRow = folder
        if !still { Task { await watch(setup) } }
        return setup
    }

    private func run(_ setup: TeamSetup) throws {
        guard let kitchen else { return }
        // Its installer quits Plow, asking nothing.
        guard !installingUpdate else { throw LatchError.unreachable("Plow is updating. Try again when it's done.") }
        let terminal = ProcessTerminal(TerminalCommand(program: try setup.script(), arguments: [], environment: kitchen.environment))
        terminal.ended = { [weak self, weak setup] in
            setup?.revealed = true
            // Its team may be live by now: only the session was left.
            Task { await self?.refreshTeams(); setup?.ended = true; _ = await self?.teamNeeds() }
        }
        (setup.terminal, setup.ended, setup.revealed) = (terminal, false, false)
    }

    func runAgain(_ setup: TeamSetup) {
        // It may have signed in before it failed.
        if let team = setup.team { close(setup); Task { await setRunning(team, true) }; return }
        do { try run(setup) } catch { teamFailure = TeamFailure(title: "Couldn't start \(setup.name)", error: .from(error)) }
    }

    /// Takes the setup's row away, and whatever still runs in it.
    func close(_ setup: TeamSetup) {
        setup.terminal?.hangUp()
        setups.removeAll { $0 == setup }
    }

    /// Drops the terminal a team's setup made, before its session is ended.
    func letGo(of team: Team) {
        if let setup = setup(for: team) { close(setup) }
        attached.removeValue(forKey: team.id)?.hangUp()
    }

    /// Reads the teams again until the setup's is live or its row is closed.
    func watch(_ setup: TeamSetup, every wait: Duration = .seconds(2)) async {
        while setups.contains(setup) {
            guard (try? await Task.sleep(for: wait)) != nil else { return }
            await refreshTeams(keeping: true)
        }
        // Its agent is setup's doing, so not listed yet, here or on a host.
        await refreshAgents()
        // It may have signed in to Claude.
        _ = await teamNeeds()
    }

    func setup(for team: Team) -> TeamSetup? { setups.first { self.team(in: $0.folder)?.id == team.id } }

    /// Each setup whose team is live gives the team its terminal, for as
    /// long as that shows: `plow setup` and Start end by attaching in it. A
    /// new team's waits for its lead to be ready, showing if it needs the person.
    func handOver() {
        // One that ended out of sight never `left`: the row attaches afresh.
        for (id, held) in attached where !held.process.running && held.window == nil { attached[id] = nil }
        for setup in setups {
            guard let team = team(in: setup.folder), team.leadLive, team.attachCommand != nil else { continue }
            if setup.team == nil, team.lead != .ready, setup.terminal?.process.running == true {
                if team.lead == .waiting { setup.revealed = true }
                continue
            }
            setups.removeAll { $0 == setup }
            guard let terminal = setup.terminal else { continue }
            attached[team.id] = terminal
            terminal.left = { [weak self, weak terminal] in
                terminal?.hangUp()
                self?.attached[team.id] = nil
            }
            if setup.continued { giveKeys(team) }
        }
    }

    /// Continue, from what to expect: the team's terminal gets the keyboard,
    /// now or once its lead is ready, if it's on screen then.
    func proceed(to setup: TeamSetup) {
        setup.continued = true
        selectedRow = setup.folder
        if let team = team(in: setup.folder) { giveKeys(team) }
    }

    private func giveKeys(_ team: Team) {
        if team.leadLive, team.lead == .ready, let terminal = attached[team.id], terminal.window != nil { terminal.takeKeys() }
    }

    /// What to ask before quitting, which would stop a setup whose team isn't live.
    func quitQuestion() -> NSAlert? {
        let running = setups.filter { !$0.ended && team(in: $0.folder)?.leadLive != true }
        guard !running.isEmpty else { return nil }
        let question = TeamSetup.question(running), alert = NSAlert()
        (alert.messageText, alert.informativeText) = question
        alert.addButton(withTitle: "Quit").hasDestructiveAction = true
        alert.addButton(withTitle: "Cancel")
        return alert
    }

    func mayQuit() -> Bool { quitQuestion().map(askToQuit) ?? true }

    func endSetups() { setups.forEach { $0.terminal?.hangUp() } }
}

/// Shows a terminal the app holds, moving it from wherever it showed last.
struct HeldTerminal: NSViewRepresentable {
    let terminal: ProcessTerminal

    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ view: NSView, context: Context) {
        guard terminal.superview !== view else { return }
        view.subviews.forEach { $0.removeFromSuperview() }
        terminal.frame = view.bounds
        terminal.autoresizingMask = [.width, .height]
        view.addSubview(terminal)
    }
}

/// A team being set up or started: Starting, until its terminal has something
/// to answer or is over.
struct TeamSetupView: View {
    let setup: TeamSetup
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            if setup.ended || setup.team != nil {
                HStack {
                    if setup.ended {
                        Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange).accessibilityHidden(true)
                    } else {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                    }
                    Text(setup.ended ? "Couldn't start \(setup.name)." : "Starting \(setup.name)… Sign in to Claude below if asked.")
                    Spacer()
                    if setup.ended {
                        Button("Close") { app.close(setup) }
                        Button("Try Again") { app.runAgain(setup) }.buttonStyle(.borderedProminent)
                    }
                }
                .frame(minHeight: 24).padding(.horizontal, 12).padding(.vertical, 8)
            }
            if let terminal = setup.terminal {
                HeldTerminal(terminal: terminal)
                    .padding(6)
                    .background(Color(nsColor: ProcessTerminal.background))
                    .accessibilityLabel("\(setup.name)'s terminal")
                    // Still in the window, which tells that its row shows.
                    .opacity(setup.covered ? 0 : 1).accessibilityHidden(setup.covered)
            }
        }
        .overlay {
            if setup.covered {
                VStack(spacing: 10) {
                    ProgressView().accessibilityHidden(true)
                    Text("Starting \(setup.name)…").fontWeight(.medium)
                    Text("The terminal will open as soon as Claude is ready or needs you.").font(.callout).foregroundStyle(.secondary)
                }
                .task {
                    while setup.terminal?.mayAsk == false { guard (try? await Task.sleep(for: .milliseconds(500))) != nil else { return } }
                    setup.revealed = true
                }
            }
        }
    }
}
