import SwiftUI

/// One row of Agent Teams: an account's agent, a team on this Mac, or a
/// team and the agent its lead speaks as, as one.
struct TeamRow: Identifiable, Equatable {
    var agent: AgentsList.Agent? = nil
    var team: Team? = nil

    var id: String { agent?.uid ?? team?.id ?? "" }
}

/// What can be done to a row: its agent's account actions, and its
/// team's.
enum RowAction: Hashable {
    case message, copyPhone, copyHandle, removeAgent
    case start, stop, openInTerminal
}

extension TeamRow {
    /// Its team's actions, then its agent's.
    var actions: [RowAction] { (team?.actions ?? []) + (agent?.actions ?? []) }
}

extension Team {
    /// Start when stopped; when running, Stop, after Open in Terminal if
    /// kitchen gave a command that shows its lead.
    var actions: [RowAction] { running ? (attachCommand == nil ? [] : [.openInTerminal]) + [.stop] : [.start] }
}

/// A team action that failed, as Agent Teams says it.
struct TeamFailure: Equatable {
    var title: String
    var error: LatchError
}

/// Agent Teams: the account's agents and this Mac's teams in one list, a
/// team whose lead is an agent as one row, and the one picked in full:
/// an agent with Message, a row for each host that opens its requests
/// there, and Copy and Remove… in its ⋯ menu; a team with Start, Stop and
/// Open in Terminal. New Agent is here too.
struct AgentsView: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            // The page's own buttons, above it: the window's toolbar is the
            // same on every page.
            HStack {
                Spacer()
                Button("New Agent", systemImage: "plus") { app.sheet = .newAgent(NewAgent()) }
                    .help("Start a cloud agent by text")
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
            Divider()
            Group {
                let rows = app.rows
                if app.agents == nil, app.agentsError == nil {
                    ProgressView("Listing your agents and teams…")
                } else if app.agents == nil, rows.isEmpty, let error = app.agentsError {
                    ContentUnavailableView {
                        Label("Couldn't list your agents", systemImage: "exclamationmark.triangle")
                    } description: {
                        ErrorText(error: error, titled: true)
                    } actions: {
                        Button("Try Again") { Task { await app.refreshAgents() } }
                    }
                } else {
                    Group {
                        if rows.isEmpty {
                            ContentUnavailableView("No agents or teams yet", systemImage: "person.2",
                                                   description: Text("This Mac's teams, and agents you create, run by Plow or by you, show up here."))
                        } else {
                            HStack(spacing: 0) {
                                RowList(rows: rows)
                                    .frame(width: 240)
                                Divider()
                                if let row = app.shownRow {
                                    RowDetail(row: row).id(row.id)
                                }
                            }
                        }
                    }
                    .safeAreaInset(edge: .top, spacing: 0) { Notices() }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// What failed, above the list and the row picked, where the reason can
/// sit under Details (an alert has no room for it).
private struct Notices: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            if app.agents == nil, let error = app.agentsError {
                Notice(title: "Couldn't list your agents", error: error, button: "Try Again") { Task { await app.refreshAgents() } }
            }
            if let error = app.teamsError {
                Notice(title: "Couldn't list this Mac's teams", error: error, button: "Try Again") { Task { await app.refreshTeams() } }
            }
            if let error = app.agentRemoveError {
                Notice(title: "Couldn't remove the agent", error: error, button: "OK") { app.agentRemoveError = nil }
            }
            if let failure = app.teamFailure {
                Notice(title: failure.title, error: failure.error, button: "OK") { app.teamFailure = nil }
            }
        }
    }
}

private struct Notice: View {
    var title: String
    var error: LatchError
    var button: String
    var action: () -> Void

    var body: some View {
        HStack(alignment: .top) {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                    ErrorText(error: error, titled: true).foregroundStyle(.secondary)
                }
            } icon: {
                Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange)
            }
            Spacer()
            Button(button, action: action)
        }
        .padding(10)
        .background(.bar)
    }
}

/// Every row, by name, with an agent's number and a team's state; one
/// picked shows beside it.
private struct RowList: View {
    var rows: [TeamRow]
    @Environment(AppModel.self) private var app

    var body: some View {
        List(rows, selection: selection) { row in
            Row(row: row)
        }
        .contextMenu(forSelectionType: TeamRow.ID.self) { ids in
            if ids.count == 1, let row = rows.first(where: { ids.contains($0.id) }) {
                ActionItems(row: row, actions: row.actions.filter { $0 != .message })
            }
        }
    }

    private var selection: Binding<TeamRow.ID?> {
        Binding { app.shownRow?.id }
            set: { id in if let id { app.selectedRow = id } }
    }
}

private struct Row: View {
    var row: TeamRow

    var body: some View {
        let name = row.agent?.displayName ?? row.team?.name ?? ""
        let under = row.agent.map { $0.phone } ?? row.team.map { Self.folder($0) }
        HStack(spacing: 10) {
            if let agent = row.agent { Monogram(agent: agent, size: 30) } else { TeamMark(size: 30) }
            VStack(alignment: .leading, spacing: 1) {
                Text(name).lineLimit(1)
                if let under {
                    Text(under).font(.callout).monospacedDigit().foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
                }
            }
            Spacer(minLength: 0)
            if let team = row.team { TeamState(running: team.running).font(.caption) }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([name, under, row.team.map { $0.running ? "Running" : "Stopped" }].compactMap { $0 }.joined(separator: ", "))
    }

    static func folder(_ team: Team) -> String { (team.cwd as NSString).abbreviatingWithTildeInPath }
}

/// The row picked, in full: its agent, with its team if it has one, or
/// its team.
private struct RowDetail: View {
    var row: TeamRow

    var body: some View {
        if let agent = row.agent {
            AgentDetail(agent: agent, team: row.team)
        } else if let team = row.team {
            TeamDetail(team: team)
        }
    }
}

/// A team with no agent: where it is, and whether it's running.
private struct TeamDetail: View {
    var team: Team

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 14) {
                TeamMark(size: 56)
                VStack(alignment: .leading, spacing: 4) {
                    Text(team.name).font(.title2.weight(.semibold)).lineLimit(1).textSelection(.enabled)
                    Text("Team on this Mac").font(.callout).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
            }
            .padding(.horizontal, 24)
            .padding(.top, 20)
            .padding(.bottom, 4)
            Form { TeamSection(team: team) }
                .formStyle(.grouped)
        }
    }
}

/// A team's folder and state, with what can be done to it now.
private struct TeamSection: View {
    var team: Team

    var body: some View {
        Section("Team on this Mac") {
            LabeledContent("Name") { Text(team.name).textSelection(.enabled) }
            LabeledContent("Folder") { Text(Row.folder(team)).textSelection(.enabled).truncationMode(.head) }
            LabeledContent {
                TeamActions(team: team)
            } label: {
                TeamState(running: team.running)
            }
        }
    }
}

/// Start for a stopped team; Open in Terminal (when it has a session to
/// show) and Stop for a running one; a spinner while one runs.
private struct TeamActions: View {
    var team: Team
    @Environment(AppModel.self) private var app

    var body: some View {
        HStack {
            if app.teamsBusy.contains(team.id) {
                ProgressView().controlSize(.small)
            } else {
                ActionItems(row: TeamRow(team: team), actions: team.actions)
            }
        }
    }
}

/// Buttons, or menu items, for a row's actions.
struct ActionItems: View {
    var row: TeamRow
    var actions: [RowAction]
    @Environment(AppModel.self) private var app

    var body: some View {
        ForEach(actions, id: \.self) { action in
            if action == .removeAgent { Divider() }
            Button(title(action), role: action == .removeAgent ? .destructive : nil) { app.perform(action, on: row) }
        }
    }

    private func title(_ action: RowAction) -> String {
        switch action {
        case .message: "Message"
        case .copyPhone: "Copy Phone Number"
        case .copyHandle: "Copy Handle"
        case .removeAgent: "Remove \(row.agent?.displayName ?? "")…"
        case .start: "Start"
        case .stop: "Stop"
        case .openInTerminal: "Open in Terminal"
        }
    }
}

private struct TeamState: View {
    var running: Bool

    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(running ? Color.green : Color.secondary).frame(width: 7, height: 7)
            Text(running ? "Running" : "Stopped").foregroundStyle(.secondary)
        }
    }
}

/// A team with no agent: no persona, so a mark of its own.
private struct TeamMark: View {
    var size: CGFloat

    var body: some View {
        ZStack {
            Circle().fill(Color.gray.gradient)
            Image(systemName: "person.3.fill").font(.system(size: size * 0.32)).foregroundStyle(.white)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// One agent in full: who it is, how to reach it, and where it stands on
/// each host.
struct AgentDetail: View {
    var agent: AgentsList.Agent
    /// The team on this Mac whose lead it is.
    var team: Team? = nil
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 14) {
                Monogram(agent: agent, size: 56)
                VStack(alignment: .leading, spacing: 4) {
                    Text(agent.displayName).font(.title2.weight(.semibold)).lineLimit(1).textSelection(.enabled)
                    Text(agent.kindName(kinds: app.agentKinds)).font(.callout).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                if agent.actions.contains(.message) {
                    Button("Message") { app.perform(.message, on: TeamRow(agent: agent)) }
                        .buttonStyle(.borderedProminent)
                        .help("Message \(agent.displayName) in Messages")
                }
                Menu {
                    AgentMenuItems(agent: agent)
                } label: {
                    Image(systemName: "ellipsis")
                }
                .menuIndicator(.hidden)
                .fixedSize()
                .help("More")
                .accessibilityLabel("More for \(agent.displayName)")
            }
            .padding(.horizontal, 24)
            .padding(.top, 20)
            .padding(.bottom, 4)
            Form {
                Section {
                    if let phone = agent.phone {
                        LabeledContent("Phone") { Text(phone).monospacedDigit().textSelection(.enabled) }
                    }
                    LabeledContent("Handle") { Text(agent.name).textSelection(.enabled) }
                    if let created = agent.created {
                        LabeledContent("Created", value: created.formatted(date: .abbreviated, time: .omitted))
                    }
                }
                if let team { TeamSection(team: team) }
                Section("On your hosts") {
                    ForEach(app.hosts) { host in
                        AgentHostRow(agent: agent, host: host)
                    }
                }
            }
            .formStyle(.grouped)
        }
    }
}

/// The ⋯ menu's items.
struct AgentMenuItems: View {
    var agent: AgentsList.Agent

    var body: some View {
        ActionItems(row: TeamRow(agent: agent), actions: agent.actions.filter { $0 != .message })
    }
}

/// An agent on one host: whether the host is up, the agent's standing
/// there, and its requests there.
private struct AgentHostRow: View {
    var agent: AgentsList.Agent
    var host: HostEntry
    @Environment(AppModel.self) private var app

    var body: some View {
        let offline = agent.isOffline(host)
        let state = HostState(host, local: app.status)
        LabeledContent {
            Button("Activity") { app.openActivity(host, agent: agent.uid) }
                .buttonStyle(.borderless)
                .help(offline ? "\(agent.displayName)'s requests to \(host.name) that were read before it went offline"
                    : "\(agent.displayName)'s requests on \(host.name)")
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                StateDot(state: state).accessibilityLabel(state.title)
                VStack(alignment: .leading, spacing: 2) {
                    Text(host.isThisMac ? "\(host.name) (this Mac)" : host.name)
                    if !offline, case let .failure(error)? = app.standings[host.name] {
                        ErrorText(error: error, host: host.spoken).font(.callout).foregroundStyle(.secondary)
                    } else {
                        Text(agent.standing(on: host, app.standings[host.name])).font(.callout).foregroundStyle(.secondary)
                    }
                }
            }
            .opacity(offline ? 0.6 : 1)
        }
    }
}

/// An agent's persona photo, from its line's contact card, or its initial
/// on a tint of its own; with a badge for who runs it.
struct Monogram: View {
    var agent: AgentsList.Agent
    var size: CGFloat
    @Environment(AppModel.self) private var app

    var body: some View {
        ZStack {
            Circle().fill(agent.tint.gradient)
            if let photo = agent.line?.cardUrl.flatMap({ app.agentPhotos[$0] }) {
                Image(decorative: photo, scale: 1).resizable().scaledToFill().clipShape(Circle())
            } else if let initial = agent.displayName.first(where: \.isLetter) {
                Text(String(initial).uppercased())
                    .font(.system(size: size * 0.44, weight: .semibold, design: .rounded))
                    .foregroundStyle(.white)
            } else {
                Image(systemName: "person.fill").font(.system(size: size * 0.44)).foregroundStyle(.white)
            }
        }
        .frame(width: size, height: size)
        .overlay(alignment: .bottomTrailing) {
            Image(systemName: agent.kind == "cloud" ? "cloud.fill" : "house.fill")
                .font(.system(size: size * 0.22, weight: .semibold))
                .foregroundStyle(.secondary)
                .padding(size * 0.07)
                .background(Circle().fill(.background))
                .offset(x: size * 0.08, y: size * 0.08)
        }
        .accessibilityHidden(true)
        .task(id: agent.line?.cardUrl) {
            guard !app.still else { return }
            await app.loadPhoto(of: agent)
        }
    }
}

extension AgentsList.Agent {
    /// Message when its line is a phone number, Copy Phone Number, Copy
    /// Handle and Remove.
    var actions: [RowAction] { (number == nil ? [] : [.message, .copyPhone]) + [.copyHandle, .removeAgent] }

    /// The folder `plow setup` keeps its own agent's team in, named after
    /// the agent; nil for a cloud agent.
    func setupFolder(home: String) -> String? {
        guard kind != "cloud" else { return nil }
        let slug = name.lowercased().split { !$0.isLetter && !$0.isNumber }.joined(separator: "-")
        return slug.isEmpty ? nil : "\(home)/Plow/agents/\(slug)"
    }

    /// The name people know it by: its line's name in Plow, else its
    /// handle, else its number.
    var displayName: String {
        if let name = line?.name?.trimmingCharacters(in: .whitespaces), !name.isEmpty { return name }
        if !name.isEmpty { return name }
        return phone ?? line?.number ?? ""
    }

    /// Its line's number, when it's a phone number.
    var number: PhoneNumber? { line?.number.flatMap(PhoneNumber.init) }

    /// Its line, as people write it.
    var phone: String? { number?.formatted() ?? line?.number }

    /// When Plow made it (Plow writes it in UTC, with no zone).
    var created: Date? { createdAt.flatMap(Self.plowDate) }

    private static func plowDate(_ text: String) -> Date? {
        LatchJSON.parseTimestamp(text.hasSuffix("Z") || text.contains("+") ? text : text + "Z")
    }

    /// Who runs it: for a cloud agent, its kind as Plow's catalog names it.
    func kindName(kinds: [String: String]?) -> String {
        guard kind == "cloud" else { return "Your own agent" }
        return ["Cloud agent", cloudKind.flatMap { kinds?[$0] }].compactMap { $0 }.joined(separator: " · ")
    }

    /// The host is known to be offline, so its standing there can't be read.
    func isOffline(_ host: HostEntry) -> Bool { !host.isThisMac && host.online == false }

    /// Its standing on a host, in words: offline, not read yet, or whether
    /// its Swarm account is mapped there (so it may cite your Swarm messages
    /// as well as Plow ones) and
    /// whether it may run programs.
    func standing(on host: HostEntry, _ read: Result<[String: Standing], LatchError>?) -> String {
        if isOffline(host) { return "Offline, so its standing there can't be checked" }
        switch read {
        case nil: return "Checking…"
        case let .failure(error)?: return ErrorCopy.said(error, host: host.spoken)
        case let .success(byAgent)?:
            let standing = byAgent[uid]
            let blocked = standing?.execBlocked == true
            let cites = standing?.swarmId == nil ? "No Swarm account mapped, so it can cite only your Plow messages" : "Acts on your messages it cites"
            return blocked ? "\(cites) · can't run programs" : cites
        }
    }

    /// Its monogram's tint, the same each time.
    var tint: Color {
        let tints: [Color] = [.blue, .green, .orange, .pink, .purple, .teal, .indigo, .brown]
        return tints[uid.unicodeScalars.reduce(0) { $0 &+ Int($1.value) } % tints.count]
    }
}
