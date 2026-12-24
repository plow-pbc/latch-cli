import AppKit
import SwiftUI

/// New Team's `plow setup`, or a signed-out team's sign-in and start, in a
/// terminal of the app's own, which is the team's once it's live. The app
/// holds it, not a view, so it goes on while another row or page shows.
@Observable
final class TeamSetup: Identifiable {
    enum State {
        /// Running, in the app's terminal.
        case here
        /// Stopped here, and Terminal opened on it instead.
        case inTerminal
        /// Over, its last words still in the terminal.
        case ended
    }

    /// The team's folder, which it's known by: kitchen may not list it yet.
    let folder: String
    /// The team it starts; nil sets a new one up.
    let team: Team?
    /// Writes the script to run, afresh each time: it removes itself.
    let script: () throws -> URL
    fileprivate(set) var terminal: ProcessTerminal?
    fileprivate(set) var state = State.here
    var id: String { folder }
    var name: String { team?.name ?? (folder as NSString).lastPathComponent }

    init(folder: String, team: Team?, script: @escaping () throws -> URL) {
        (self.folder, self.team, self.script) = (folder, team, script)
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
    func setUp(_ folder: String, starting team: Team? = nil, script: @escaping () throws -> URL) throws {
        if !setups.contains(where: { $0.folder == folder && $0.state == .here }) {
            let setup = TeamSetup(folder: folder, team: team, script: script)
            try run(setup)
            setups.removeAll { $0.folder == folder }
            setups.append(setup)
            if !still { Task { await watch(setup) } }
        }
        selectedRow = folder
    }

    private func run(_ setup: TeamSetup) throws {
        guard let kitchen else { return }
        // Its installer quits Plow, asking nothing.
        guard !installingUpdate else { throw LatchError.unreachable("Plow is updating. Try again when it's done.") }
        let terminal = ProcessTerminal(TerminalCommand(program: try setup.script(), arguments: [], environment: kitchen.environment))
        terminal.ended = { [weak self, weak setup] in
            // Its team may be live by now: only the session was left.
            Task { await self?.refreshTeams(); setup?.state = .ended }
        }
        (setup.terminal, setup.state) = (terminal, .here)
    }

    func runAgain(_ setup: TeamSetup) {
        do { try run(setup) } catch { teamFailure = TeamFailure(title: "Couldn't start \(setup.name)", error: .from(error)) }
    }

    /// Terminal, on the same from the top, once all that runs here has gone,
    /// unless its row was closed or it was run again meanwhile.
    func openInTerminal(_ setup: TeamSetup) async {
        do {
            let script = try setup.script()
            setup.state = .inTerminal
            await setup.terminal?.hungUp()
            guard setups.contains(setup), setup.state == .inTerminal else { return try FileManager.default.removeItem(at: script) }
            open(script)
        } catch {
            teamFailure = TeamFailure(title: "Couldn't open Terminal for \(setup.name).", error: .from(error))
        }
    }

    /// Takes the setup's row away, and whatever still runs in it.
    func close(_ setup: TeamSetup) {
        setup.terminal?.hangUp()
        setups.removeAll { $0 == setup }
    }

    /// Reads the teams again until the setup's is live or its row is closed.
    func watch(_ setup: TeamSetup, every wait: Duration = .seconds(5)) async {
        while setups.contains(setup) {
            guard (try? await Task.sleep(for: wait)) != nil else { return }
            await refreshTeams(keeping: true)
        }
        // Its agent is setup's doing, so not listed yet, here or on a host.
        await refreshAgents()
    }

    func setup(for team: Team) -> TeamSetup? { setups.first { self.team(in: $0.folder)?.id == team.id } }

    /// Each setup whose team is live gives the team its terminal, for as
    /// long as that shows: `plow setup` and Start end by attaching in it.
    func handOver() {
        // One that ended out of sight never `left`: the row attaches afresh.
        for (id, held) in attached where !held.process.running && held.window == nil { attached[id] = nil }
        for setup in setups {
            guard let team = team(in: setup.folder), team.leadLive, team.attachCommand != nil else { continue }
            setups.removeAll { $0 == setup }
            guard setup.state != .inTerminal, let terminal = setup.terminal else { continue }
            attached[team.id] = terminal
            terminal.left = { [weak self, weak terminal] in
                terminal?.hangUp()
                self?.attached[team.id] = nil
            }
        }
    }

    /// What to ask before quitting, which would stop a setup whose team isn't live.
    func quitQuestion() -> NSAlert? {
        let running = setups.filter { $0.state == .here && team(in: $0.folder)?.leadLive != true }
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

/// A team being set up or started: how that's going, and its terminal.
struct TeamSetupView: View {
    let setup: TeamSetup
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                if setup.state != .ended { ProgressView().controlSize(.small).accessibilityHidden(true) }
                Text(status).foregroundStyle(.secondary)
                Spacer()
                if setup.state != .here {
                    Button("Close") { app.close(setup) }
                    Button(setup.team == nil ? "Run Setup Again" : "Start") { app.runAgain(setup) }
                }
                if setup.state != .inTerminal { Button("Open in Terminal") { Task { await app.openInTerminal(setup) } } }
            }
            .frame(minHeight: 24).padding(.horizontal, 12).padding(.vertical, 8)
            if setup.state == .inTerminal {
                Text("Finish setup in Terminal. If Claude asks a question, check what's selected before pressing Return.")
                    .foregroundStyle(.secondary).multilineTextAlignment(.center).padding(40).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let terminal = setup.terminal {
                HeldTerminal(terminal: terminal)
                    .padding(6)
                    .background(Color(nsColor: ProcessTerminal.background))
                    .accessibilityLabel("\(setup.name)'s terminal")
            }
        }
    }

    private var status: String {
        switch setup.state {
        case .here: setup.team == nil ? "Setting up \(setup.name)…" : "Starting \(setup.name)… Sign in to Claude below if asked."
        case .inTerminal: "Waiting for \(setup.name) to start…"
        case .ended: "\(setup.name) isn't running."
        }
    }
}
