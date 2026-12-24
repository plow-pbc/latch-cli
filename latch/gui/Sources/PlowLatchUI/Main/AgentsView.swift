import SwiftUI

/// One row of Agent Teams: an account's agent, with the team on this Mac
/// whose lead speaks as it, a team with no agent, or one being set up.
enum TeamRow: Identifiable, Equatable {
    case account(AgentsList.Agent, Team?)
    case local(Team)
    case setup(TeamSetup)

    var agent: AgentsList.Agent? { if case let .account(agent, _) = self { agent } else { nil } }
    var team: Team? { switch self { case let .account(_, team): team; case let .local(team): team; case .setup: nil } }
    var id: String { switch self { case let .account(agent, _): agent.uid; case let .local(team): team.id; case let .setup(setup): setup.id } }
    var name: String { switch self { case let .account(agent, _): agent.name; case let .local(team): team.name; case let .setup(setup): setup.name } }

    /// Where it runs, titled as its section of the list, in their order.
    enum Place: String, CaseIterable {
        case thisMac = "This Mac", cloud = "Cloud", other = "Other"
    }

    /// Other is an agent you run that leads no team here: Plow doesn't say
    /// where it runs.
    var place: Place { agent == nil || team != nil ? .thisMac : agent?.kind == "cloud" ? .cloud : .other }
}

/// What Agent Teams shows under its notices.
enum AgentsPage: Equatable {
    case listing, failed, empty
    case rows(TeamRow)

    init(_ app: AppModel) {
        if let row = app.shownRow { self = .rows(row) }
        // Its notices say what failed, each with Try Again.
        else if app.agentsError != nil || app.teamsError != nil { self = .failed }
        else if app.agents == nil || app.teamsUnknown { self = .listing }
        else { self = .empty }
    }
}

/// A team action that failed, as Agent Teams says it.
struct TeamFailure: Equatable {
    var title: String
    var error: LatchError
}

/// Agent Teams: the account's agents and this Mac's teams in one list, a
/// team whose lead is an agent as one row, and the one picked in full:
/// an agent with Message, a row for each host that opens its requests
/// there, and Copy and Remove… in its ⋯ menu; a team with Start, Stop, Open
/// in Terminal and, while its lead is live, its session. New Team is here too.
struct AgentsView: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            // The page's own buttons, above it: the window's toolbar is the
            // same on every page.
            HStack {
                if app.teamsMissing != nil {
                    if app.setup != nil, app.setup?.error == nil {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                    } else {
                        Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange).accessibilityHidden(true)
                    }
                    MissingNotice()
                }
                Spacer()
                Button("New Team", systemImage: "plus") { app.sheet = .team(TeamSheet()) }
                    .help("Start a team on this Mac")
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 10)
            Divider()
            Group {
                switch AgentsPage(app) {
                case let .rows(row):
                    HStack(spacing: 0) {
                        RowList()
                            .frame(width: 240)
                        Divider()
                        switch row {
                        case let .account(agent, team): AgentDetail(agent: agent, team: team).id(row.id)
                        case let .local(team): Form { TeamSection(team: team) }.formStyle(.grouped).modifier(WithTerminal(team: team)).id(row.id)
                        case let .setup(setup):
                            Form {
                                Section("Team on this Mac") {
                                    LabeledContent("Name", value: setup.name)
                                    LabeledContent("Folder", value: (setup.folder as NSString).abbreviatingWithTildeInPath)
                                }
                            }
                            .formStyle(.grouped).modifier(WithTerminal(setup: setup)).id(row.id)
                        }
                    }
                case .listing:
                    ProgressView("Listing your agents and teams…")
                case .failed:
                    Color.clear
                case .empty:
                    ContentUnavailableView("No agents or teams yet", systemImage: "person.2",
                                           description: Text("This Mac's teams, and agents you create, run by Plow or by you, show up here."))
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) { Notices() }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .task { if !app.still { await app.watchTeams() } }
    }
}

/// What failed, above the list and the row picked, where the reason can
/// sit under Details (an alert has no room for it).
private struct Notices: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            if let error = app.agentsError {
                Notice(title: "Couldn't list your agents", error: error, button: "Try Again") { Task { await app.refreshAgents() } }
            }
            if let error = app.teamsError {
                Notice(title: "Couldn't list this Mac's teams", error: error, button: "Try Again") { Task { await app.refreshTeams() } }
            }
            if let error = app.agentRemoveError {
                Notice(title: "Couldn't remove the agent", error: error, button: "OK") { app.agentRemoveError = nil }
            }
            if app.teamsMissing != nil, let setup = app.setup, let error = setup.error {
                Notice(title: setup.step.failure, error: error, button: "Try Again") { Task { await app.setUp() } }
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

/// Every row, in a section for where it runs, with an agent's number and
/// the state of a team on this Mac; one picked shows beside it.
private struct RowList: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        List(selection: selection) {
            ForEach(app.teamSections, id: \.place) { place, rows in
                Section(place.rawValue) {
                    ForEach(rows) { Row(row: $0) }
                }
            }
        }
        .contextMenu(forSelectionType: TeamRow.ID.self) { ids in
            if ids.count == 1, let agent = app.rows.first(where: { ids.contains($0.id) })?.agent {
                AgentMenuItems(agent: agent)
            }
        }
    }

    private var selection: Binding<TeamRow.ID?> {
        Binding { app.shownRow?.id }
            set: { id in if let id { app.selectedRow = id } }
    }
}

struct Row: View {
    var row: TeamRow

    var body: some View {
        let name = row.name
        let setup = if case let .setup(setup) = row { setup.ended ? "Not running" : "Setting up…" } else { nil as String? }
        let under = row.agent.map { $0.phone } ?? row.team.map { Self.folder($0) }
        HStack(spacing: 10) {
            if let agent = row.agent { Monogram(agent: agent, size: 30) } else { TeamMark(size: 30) }
            VStack(alignment: .leading, spacing: 1) {
                // On the name's line, so the number has the row's full width.
                HStack(spacing: 10) {
                    Text(name).lineLimit(1)
                    Spacer(minLength: 0)
                    if let team = row.team { TeamState(team: team).font(.caption).fixedSize() }
                    if let setup { Text(setup).font(.caption).foregroundStyle(.secondary).fixedSize() }
                }
                if let under {
                    Text(under).font(.callout).monospacedDigit().foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
                }
            }
        }
        .padding(.vertical, 3)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([name, under, row.team?.state ?? setup].compactMap { $0 }.joined(separator: ", "))
    }

    static func folder(_ team: Team) -> String { (team.cwd as NSString).abbreviatingWithTildeInPath }
}

/// A row's details and, for a team on this Mac with a session to show, its
/// terminal, a tab away; or its setup or start in the app, while that runs.
private struct WithTerminal: ViewModifier {
    var team: Team?
    var setup: TeamSetup?
    @State private var showsTerminal = true
    @Environment(AppModel.self) private var app

    func body(content: Content) -> some View {
        let setup = setup ?? team.flatMap(app.setup(for:))
        // A restart ends its session: the new one is attached once it's over.
        let live = team.flatMap { $0.leadLive && $0.attachCommand != nil && !app.teamsBusy.contains($0.id) ? $0 : nil }
        // One that signs in first shows whichever tab was picked.
        if let setup, setup.team != nil {
            TeamSetupView(setup: setup)
        } else if setup != nil || live != nil {
            VStack(spacing: 0) {
                Picker("Show", selection: $showsTerminal) {
                    Text("Details").tag(false)
                    Text("Terminal").tag(true)
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize().padding(8)
                if !showsTerminal {
                    content
                } else if let setup {
                    TeamSetupView(setup: setup)
                } else if let live, let kitchen = app.kitchen {
                    TeamTerminal(team: live, kitchen: kitchen).id(live.id)
                }
            }
        } else {
            content
        }
    }
}

/// A team's folder and state, with what can be done to it now.
private struct TeamSection: View {
    var team: Team
    @Environment(AppModel.self) private var app

    var body: some View {
        Section("Team on this Mac") {
            LabeledContent("Name") { Text(team.name).textSelection(.enabled) }
            LabeledContent("Folder") { Text(Row.folder(team)).textSelection(.enabled).truncationMode(.head) }
            LabeledContent {
                TeamActions(team: team)
            } label: {
                TeamState(team: team)
                switch team.lead {
                case .ready, .starting: EmptyView()
                case .waiting: Text("It may have a question in its Terminal tab, or in the Terminal app if you opened it there.")
                case .neverStarted: Text("Its lead never started.")
                case .exited: Text("Its lead exited.")
                case let .unchecked(error): ErrorText(error: error, said: "Plow couldn't confirm the lead is running.")
                }
            }
            HStack {
                Spacer()
                if team.agentUID == nil {
                    Button("Give It a Line…") { app.sheet = .team(TeamSheet(team: team)) }
                        .help("Give \(team.name)'s lead an iMessage line, so you can text it")
                }
                Button("Close…", role: .destructive) { Task { await app.askClose(team) } }
                    .help("Close \(team.name), keeping its folder and wiki")
            }
        }
    }
}

/// Open in Terminal (when it has a session to show) and Stop for a team
/// whose lead is live, else Start; a spinner while one runs.
private struct TeamActions: View {
    var team: Team
    @Environment(AppModel.self) private var app

    var body: some View {
        HStack {
            if app.teamsBusy.contains(team.id) {
                ProgressView().controlSize(.small)
            } else if team.leadLive {
                if team.attachCommand != nil {
                    Button("Open in Terminal") { app.openInTerminal(team) }
                        .help("Show \(team.name)'s lead in Terminal")
                }
                Button("Stop") { Task { await app.setRunning(team, false) } }
                    .help("Stop \(team.name), keeping its conversations and queued work")
            } else {
                Button("Start") { Task { await app.setRunning(team, true) } }
                    .disabled(app.teamsMissing != nil)
                    .help("Start \(team.name) in the background, with its conversations and queued work")
            }
        }
    }
}

private struct TeamState: View {
    var team: Team

    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(team.state).foregroundStyle(.secondary)
        }
    }

    private var color: Color {
        guard team.running, team.lead != .starting else { return .secondary }
        return team.lead == .ready ? .green : .orange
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
                    Text(agent.name).font(.title2.weight(.semibold)).lineLimit(1).textSelection(.enabled)
                    Text(agent.kindName(team: team, kinds: app.agentKinds)).font(.callout).foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                if let sms = agent.number?.sms {
                    Button("Message") { app.open(sms) }
                        .buttonStyle(.borderedProminent)
                        .help("Message \(agent.name) in Messages")
                }
                Menu {
                    AgentMenuItems(agent: agent)
                } label: {
                    Image(systemName: "ellipsis")
                }
                .menuIndicator(.hidden)
                .fixedSize()
                .help("More")
                .accessibilityLabel("More for \(agent.name)")
            }
            .padding(.horizontal, 24)
            .padding(.top, 20)
            .padding(.bottom, 4)
            Form {
                Section {
                    if let phone = agent.phone {
                        LabeledContent("Phone") { Text(phone).monospacedDigit().textSelection(.enabled) }
                    }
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
            .modifier(WithTerminal(team: team))
        }
    }
}

/// The ⋯ menu's items, which a row's context menu shares.
struct AgentMenuItems: View {
    var agent: AgentsList.Agent
    @Environment(AppModel.self) private var app

    var body: some View {
        if let number = agent.line?.number, agent.number != nil {
            Button("Copy Phone Number") { app.copy(number) }
        }
        Divider()
        Button("Remove \(agent.name)…", role: .destructive) { Task { await app.askRemove(agent) } }
            // Its team, if it leads one here, is to be closed with it.
            .disabled(app.teamsUnknown)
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
                .help(offline ? "\(agent.name)'s requests to \(host.name) that were read before it went offline"
                    : "\(agent.name)'s requests on \(host.name)")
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
            } else if let initial = agent.name.first(where: \.isLetter) {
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
    /// Its line's number, when it's a phone number.
    var number: PhoneNumber? { line?.number.flatMap(PhoneNumber.init) }

    /// Its line, as people write it.
    var phone: String? { number?.formatted() ?? line?.number }

    /// When Plow made it (Plow writes it in UTC, with no zone).
    var created: Date? { createdAt.flatMap(Self.plowDate) }

    private static func plowDate(_ text: String) -> Date? {
        LatchJSON.parseTimestamp(text.hasSuffix("Z") || text.contains("+") ? text : text + "Z")
    }

    /// What it is: the lead of a team here, or who runs it, with a cloud
    /// agent's kind as Plow's catalog names it.
    func kindName(team: Team?, kinds: [String: String]?) -> String {
        switch TeamRow.account(self, team).place {
        case .thisMac: "Your team"
        case .cloud: ["Cloud agent", cloudKind.flatMap { kinds?[$0] }].compactMap { $0 }.joined(separator: " · ")
        case .other: "Your own agent"
        }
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
