import SwiftUI

/// Welcome: the Plow mark's entrance, the headline and its lead, and the
/// bottom bar: setup's progress while it runs, then Get started.
struct WelcomeView: View {
    var flow: Onboarding
    /// A fixed moment of the entrance, for snapshots; nil plays it.
    var time: Double?
    @Environment(AppModel.self) private var app
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var start = Date.now
    @State private var settled = false
    var body: some View {
        Group {
            if let time {
                content(EntranceFrame.at(time), breathing: false)
            } else if reduceMotion {
                content(.rest, breathing: false)
            } else if settled {
                content(.rest, breathing: true)
            } else {
                TimelineView(.animation) { context in
                    content(.at(context.date.timeIntervalSince(start)), breathing: false)
                }
                .task {
                    start = .now
                    try? await Task.sleep(for: .seconds(EntranceFrame.settlesAt))
                    settled = true
                }
            }
        }
    }

    private func content(_ frame: EntranceFrame, breathing: Bool) -> some View {
        ZStack(alignment: .top) {
            EntranceMark(frame: frame, breathing: breathing)
                .frame(width: Brand.markHeight, height: Brand.markHeight)
                .padding(.top, 159)
            VStack(spacing: 12) {
                Text("Put your agents to work")
                    .font(Brand.font(26))
                    .foregroundStyle(Color(light: 0x161614, dark: 0xFAFAF8))
                    .accessibilityAddTraits(.isHeader)
                Text("Let them use your Mac’s apps and accounts, with access you control.")
                    .font(.system(size: 18))
                    .lineSpacing(3)
                    .foregroundStyle(Brand.muted)
                    .frame(maxWidth: 440)
            }
            .multilineTextAlignment(.center)
            .accessibilityElement(children: .combine)
            .opacity(frame.tagline)
            .offset(y: frame.taglineOffset)
            .padding(.top, 546)
            VStack {
                Spacer()
                bar
                    .opacity(frame.button)
                    .offset(y: frame.buttonOffset)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    }

    /// While setup runs, the step footer's bar with its progress or its
    /// failure; then Get started, 19 points above the bottom edge.
    @ViewBuilder private var bar: some View {
        if let setup = app.loading {
            SetupBar(setup: setup,
                     quit: { NSApp.terminate(nil) },
                     continueWithoutTeams: { app.continueWithoutTeams() },
                     tryAgain: { Task { await app.setUp() } },
                     still: time != nil)
        } else {
            OnboardingPrimaryButton(flow: flow).padding(.bottom, 19)
        }
    }
}

/// Plow has another machine by this Mac's name: pick another one.
private struct NameTaken: View {
    @Bindable var flow: Onboarding
    var existing: String?
    var lastSeen: Date?

    var body: some View {
        VStack(spacing: 12) {
            Text("Another machine in your Plow account already has this Mac’s name\(existing.map { ", “\($0)”" } ?? ""). Choose a new name for this Mac, or replace that machine.")
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField("New name", text: $flow.loginName)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { flow.useAnotherName() }
                Button("Use this name") { flow.useAnotherName() }
                    .disabled(flow.loginName.trimmingCharacters(in: .whitespaces).isEmpty)
            }
            if let existing {
                VStack(spacing: 4) {
                    Button("Replace \(existing)") { flow.replaceMachine() }
                    Text("\(existing) is signed out of Plow and leaves your account, and this Mac takes its name.\(seen)")
                        .font(.callout)
                        .foregroundStyle(Brand.muted)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .frame(maxWidth: 380)
    }

    private var seen: String {
        guard let lastSeen else { return "" }
        return " It was last seen \(lastSeen.formatted(date: .abbreviated, time: .shortened))."
    }
}

/// Sign in to Plow: the QR code is the hero; once signed in it becomes a
/// check, and a fresh sign-in moves on to Privacy by itself.
struct LoginView: View {
    var flow: Onboarding
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private static let waitingLead = "Scan with your phone, then send the message to link this Mac to your account."

    var body: some View {
        StepPage(title: "Sign in to Plow", lead: lead ?? Self.waitingLead, leadShown: lead != nil, inset: 56) {
            VStack(spacing: 20) {
                hero
                caption
            }
        }
        // Back from Privacy finds it signed in, and stays; signed out since
        // (the status says no login), it signs in again.
        .task { if !flow.app.still, !flow.verified || flow.app.status.map({ $0.login == nil }) == true { flow.startLogin() } }
    }

    private var code: LoginCode? {
        switch flow.login {
        case let .waiting(code), let .expired(code): code
        default: nil
        }
    }

    private var expired: Bool {
        if case .expired = flow.login { true } else { false }
    }

    /// The subhead; nil keeps its room empty: a stop, or a sign-in moving
    /// on by itself.
    private var lead: String? {
        switch flow.login {
        // Verified says so with its check; the name is on Privacy.
        case .verified: nil
        case .failed, .nameTaken: nil
        default: Self.waitingLead
        }
    }

    private var qrLabel: String {
        switch flow.login {
        case .starting: "Getting a code"
        case .waiting: "Scan this code to prepare a sign-in text."
        case .expired: "Expired sign-in code"
        case .failed: "Couldn’t get a sign-in code"
        case .nameTaken: "This Mac’s name is taken"
        case .verified: "Signed in"
        }
    }

    /// The sign-in stopped short: a taken name or a failure.
    private var stopped: Bool {
        switch flow.login {
        case .nameTaken, .failed: true
        default: false
        }
    }

    /// The white QR well, which shrinks and rounds into the check.
    private var hero: some View {
        let verified = flow.verified
        let side: CGFloat = verified ? 120 : 220
        return ZStack {
            RoundedRectangle(cornerRadius: verified ? side / 2 : 20, style: .continuous)
                .fill(verified ? Brand.volt : .white)
            if stopped {
                PhosphorIcon(.warningCircle, size: 60).foregroundStyle(Brand.clay)
            }
            if let code, !verified {
                QRCodeView(payload: code.smsto)
                    .frame(width: 174, height: 174)
                    .opacity(expired ? 0.2 : 1)
                    .transition(.opacity.combined(with: .scale(scale: 0.7)))
            } else if verified {
                PhosphorIcon(.check, size: 56)
                    .foregroundStyle(Brand.onPrimary)
                    .transition(.opacity.combined(with: .scale(scale: 0.6)))
            } else if !stopped {
                // Still being made: a code out of focus, behind the spinner.
                if let placeholder = QRCode.placeholder {
                    Image(decorative: placeholder, scale: 1)
                        .resizable()
                        .aspectRatio(1, contentMode: .fit)
                        .frame(width: 174, height: 174)
                        .blur(radius: 7)
                        .opacity(0.34)
                }
                ProgressView().controlSize(.large).tint(.black)
            }
        }
        .frame(width: side, height: side)
        .animation(reduceMotion ? nil : .spring(duration: 0.55, bounce: 0.25), value: verified)
        .accessibilityElement()
        .accessibilityLabel(qrLabel)
    }

    @ViewBuilder private var caption: some View {
        switch flow.login {
        case .starting, .verified:
            EmptyView()
        case let .waiting(code), let .expired(code):
            VStack(spacing: 9) {
                if expired {
                    HStack(spacing: 10) {
                        Text("This code expired.").foregroundStyle(Brand.muted)
                        Button("Get a new code.") { flow.startLogin() }.buttonStyle(.link).foregroundStyle(Brand.volt)
                    }
                } else {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.mini)
                        if let expires = code.expiresAt {
                            Text("Waiting for your sign-in text… Code expires in \(Text(timerInterval: Date.now...max(expires, .now), countsDown: true).monospacedDigit()).")
                        } else {
                            Text("Waiting for your sign-in text…")
                        }
                    }
                    .foregroundStyle(Brand.muted)
                }
                noCamera(code)
                    .opacity(expired ? 0.4 : 1)
                    .padding(.top, 14)
                if !expired {
                    Button("Open Messages") { flow.openMessages() }
                        .buttonStyle(CompactButtonStyle())
                }
            }
            .font(.system(size: 13))
            .frame(maxWidth: 460)
        case let .failed(error):
            VStack(spacing: 9) {
                ErrorText(error: error, titled: true).foregroundStyle(Brand.clay)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button("Try again") { flow.startLogin() }.buttonStyle(.link).foregroundStyle(Brand.volt)
            }
            .frame(maxWidth: 460)
        case let .nameTaken(existing, lastSeen):
            NameTaken(flow: flow, existing: existing, lastSeen: lastSeen)
        }
    }

    /// The way in without a camera: the code to text, with a copy button,
    /// and the number to text it to. On one line when it fits, else the
    /// number goes on a second, so it is never cut off.
    private func noCamera(_ code: LoginCode) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                textCode(code)
                sendTo(code)
            }
            VStack(spacing: 4) {
                HStack(spacing: 6) { textCode(code) }
                HStack(spacing: 6) { sendTo(code) }
            }
        }
    }

    @ViewBuilder private func textCode(_ code: LoginCode) -> some View {
        Text("No camera? Text").foregroundStyle(Brand.muted)
        Text(code.code)
            .font(Brand.code)
            .foregroundStyle(Brand.text)
            .textSelection(.enabled)
        Button { flow.app.copy(code.code) } label: {
            PhosphorIcon(.copy, size: 15)
        }
        .buttonStyle(.borderless)
        .foregroundStyle(Brand.muted)
        .help("Copy the code")
        .accessibilityLabel("Copy the code")
        .disabled(expired)
    }

    @ViewBuilder private func sendTo(_ code: LoginCode) -> some View {
        Text("to").foregroundStyle(Brand.muted)
        Text(code.sendToDisplay)
            .font(Brand.code)
            .foregroundStyle(Brand.text)
            .textSelection(.enabled)
    }
}

/// A compact secondary button: Open Messages.
private struct CompactButtonStyle: ButtonStyle {
    @Environment(\.colorScheme) private var colorScheme
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        let dark = colorScheme == .dark
        let ink = configuration.isPressed ? (dark ? 0.16 : 0.12) : hovered ? 0.08 : 0
        return configuration.label
            .font(.system(size: 13))
            .foregroundStyle(Brand.volt)
            .padding(.vertical, 4)
            .padding(.horizontal, 12)
            .background(dark ? Brand.secondaryFill.mix(with: Brand.text, by: ink) : ink == 0 ? Brand.surface : Brand.text.opacity(ink),
                        in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .contentShape(Rectangle())
            .onHover { hovered = $0 }
            .animation(.easeInOut(duration: 0.12), value: ink)
    }
}

/// Privacy: what stays the person's, and that this Mac is signed in.
struct PrivacyView: View {
    var flow: Onboarding
    private static let rows: [(Phosphor, String, String?)] = [
        (Phosphor.monitor, "Runs on your Mac",
         "Plow runs locally and manages access to your messages, calendar, and accounts, keeping a record of agent requests."),
        (.slidersHorizontal, "You set the boundaries", "Set what agents must never do on this Mac."),
        (.shieldCheck, "Actions follow your intent",
         "Plow checks agent actions against your intent and blocks steps that go beyond it."),
        (.lock, "Plow doesn’t sell or train on your data", nil),
    ]

    var body: some View {
        StepPage(title: "Stay in control of your Mac", lead: "Plow manages agent access to your Mac and enforces the boundaries you set.",
                 inset: 48, bottomGap: 12) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(Self.rows.enumerated()), id: \.offset) { index, row in
                    if index > 0 { Rectangle().fill(Brand.line).frame(height: 1).padding(.leading, 44) }
                    statement(row.0, row.1, row.2)
                }
            }
            .frame(maxWidth: 460)
        } bottom: {
            banner.padding(.bottom, 20)
        }
        .task { if !flow.app.still { await flow.checkSignedIn() } }
    }

    /// Hidden, keeping its room, until this Mac is read as signed in.
    private var banner: some View {
        Label {
            Text(flow.app.status?.loggedInAs.map { "Signed in to Plow. This Mac is linked as \($0)." } ?? "Signed in to Plow. This Mac is linked.")
        } icon: {
            PhosphorIcon(.check, size: 13)
        }
        .font(.system(size: 12))
        .foregroundStyle(Brand.volt)
        .opacity(flow.signedIn == true ? 1 : 0)
        .accessibilityHidden(flow.signedIn != true)
    }

    private func statement(_ icon: Phosphor, _ title: String, _ detail: String?) -> some View {
        HStack(alignment: .top, spacing: 16) {
            PhosphorIcon(icon, size: 16)
                .frame(width: 28, height: 28)
                .background(Brand.accentGray, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).fontWeight(.semibold)
                if let detail {
                    Text(detail).foregroundStyle(Brand.muted).fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 0)
        }
        .font(.system(size: 13))
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
    }
}

/// Connect your apps and accounts: Google, and Messages & contacts (Full
/// Disk Access), each a card; both optional.
struct GrantAccessView: View {
    var flow: Onboarding

    var body: some View {
        StepPage(title: "Connect your apps and accounts", lead: "Choose the accounts and Mac data you want your agents to use.", inset: 28) {
            VStack(alignment: .leading, spacing: 16) {
                googleCard
                messagesCard
                Text("Connections are optional. You can add them later in Settings.")
                    .font(.system(size: 12))
                    .foregroundStyle(Brand.muted)
                    .padding(.top, 6)
            }
        }
        .overlay { if flow.google == .waiting { googleWaiting } }
        .task {
            guard !flow.app.still else { return }
            await flow.app.refreshStatus()
            await flow.accessAppeared()
            await flow.checkGoogle()
        }
        // Back from the browser, or from anywhere: check Google again.
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            flow.recheckGoogle()
        }
        .onDisappear { flow.stopWork() }
    }

    // MARK: Google

    private var googleCard: some View {
        ConnectCard(title: "Gmail & Google Calendar", detail: "Help with email, scheduling, and follow-ups.",
                    // Adding an account keeps the ones connected looking so.
                    status: googleStatus,
                    ready: flow.google == .connected || (flow.google == .waiting && !flow.googleAccounts.working.isEmpty)) {
            GoogleMark().frame(width: 24, height: 24)
        } content: {
            if !flow.googleAccounts.accounts.isEmpty {
                VStack(spacing: 0) {
                    ForEach(flow.googleAccounts.accounts, id: \.self) { account in
                        HStack(spacing: 12) {
                            // Off on this Mac: no check, the address muted, in the same place.
                            let off = flow.google == .off && !flow.googleAccounts.needsSignIn(account)
                            PhosphorIcon(flow.googleAccounts.needsSignIn(account) ? .warningCircle : .check, size: 16)
                                .foregroundStyle(flow.googleAccounts.needsSignIn(account) ? Brand.amber : Brand.volt)
                                .opacity(off ? 0 : 1)
                                .accessibilityHidden(off)
                            Text(account).foregroundStyle(off ? AnyShapeStyle(Brand.muted) : AnyShapeStyle(.primary))
                            Spacer(minLength: 0)
                            if flow.googleAccounts.needsSignIn(account) {
                                // Some work: latch turns Google on without it, so it's reconnected in Plow.
                                Text(flow.googleAccounts.reconnectsInPlow(account) ? GoogleAccounts.reconnect : "Needs sign-in")
                                    .foregroundStyle(Brand.muted)
                            }
                        }
                        .font(.system(size: 13))
                        .padding(.vertical, 6)
                        Rectangle().fill(Brand.line).frame(height: 1)
                    }
                }
            }
            if let ended = flow.googleWaitEnded {
                Text(ended).font(.system(size: 12)).foregroundStyle(Brand.muted)
            }
            switch flow.google {
            case .unreachable:
                problem("This Mac couldn’t get an answer from Plow, so it can’t tell whether Google is connected. Check your internet connection, then try again.")
            case let .failed(why):
                problem(why)
            default:
                EmptyView()
            }
            HStack {
                Spacer()
                Button(googleAction) { flow.google == .off ? flow.turnOnGoogle() : flow.connectGoogle() }
                    .buttonStyle(OutlineButtonStyle())
                    .accessibilityLabel(flow.google == .off ? "Turn on Google" : googleAction)
                    .disabled(!canSignIn)
            }
        }
    }

    private var canSignIn: Bool {
        [.notConnected, .connected, .off].contains(flow.google)
    }

    /// Turn on for accounts already in Plow; else Connect Google, Add
    /// account, or, when no connected account works, Sign in again, each
    /// running the same sign-in.
    private var googleAction: String {
        flow.google == .off ? "Turn on" : flow.googleAccounts.addsAccount ? "Add account" : flow.googleAccounts.noneWorks ? "Sign in again" : "Connect Google"
    }

    /// The accounts' own status: a sign-in under way says so on the card,
    /// not here.
    private var googleStatus: String {
        let working = flow.googleAccounts.working.count
        let accounts = working == 1 ? "1 account connected" : "\(working) accounts connected"
        return switch flow.google {
        case .checking: "Checking…"
        case .connected: accounts
        case .notConnected: flow.googleAccounts.noneWorks ? "Needs sign-in" : "Not connected"
        case .off: "Off on this Mac"
        case .waiting: working > 0 ? accounts : flow.googleAccounts.noneWorks ? "Needs sign-in" : "Not connected"
        case .unreachable: "Couldn’t reach Plow"
        case .failed: "Couldn’t check"
        }
    }

    private func problem(_ why: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(why).foregroundStyle(Brand.clay).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button("Try again") { flow.recheckGoogle() }.buttonStyle(.link).foregroundStyle(Brand.volt)
        }
        .font(.system(size: 12))
    }

    /// Over the screen while the browser has the sign-in.
    private var googleWaiting: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Waiting for sign-in").fontWeight(.semibold)
            }
            Text("Finish signing in with Google in your browser. This screen updates when you’re done.")
                .foregroundStyle(Brand.muted)
                .fixedSize(horizontal: false, vertical: true)
            // latch's newest link, once it has given one: the first may have expired unopened.
            Button("Open sign-in again") { flow.openGoogleSignInAgain() }
                .buttonStyle(.plain)
                .foregroundStyle(Brand.muted)
                .underline()
                .disabled(!flow.canOpenGoogleSignInAgain)
        }
        .font(.system(size: 13))
        .padding(16)
        .frame(width: 340, alignment: .leading)
        .background(Color(light: 0xFFFFFF, dark: 0x232322), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(Brand.cardStroke))
        .shadow(color: .black.opacity(0.12), radius: 14, y: 6)
    }

    // MARK: Messages & contacts

    private var messagesCard: some View {
        ConnectCard(title: "Messages & contacts", detail: "Search conversations and find people on this Mac.",
                    status: messagesStatus, ready: flow.accessDone) {
            PhosphorIcon(.chatCircle, size: 24).foregroundStyle(Brand.volt)
        } content: {
            if !flow.accessDone {
                HStack(spacing: 12) {
                    PhosphorIcon(flow.accessGranted ? .checkCircle : .lock, size: 18).foregroundStyle(Brand.volt).frame(width: 19)
                    Text(flow.accessGranted ? "Full Disk Access granted" : "Full Disk Access required").font(Brand.font(13))
                    Spacer(minLength: 0)
                    if !asked {
                        // Granted already: turning the connectors on needs no trip to System Settings.
                        Button(flow.accessGranted ? "Turn on" : "Grant access") { flow.requestAccess() }
                            .buttonStyle(OutlineButtonStyle(filled: true))
                            .accessibilityLabel(flow.accessGranted ? "Turn on Messages and Contacts" : "Grant access")
                    }
                }
                .padding(.vertical, 10)
                .padding(.horizontal, 14)
                .background(Brand.secondaryFill, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                accessFollowUp
            }
        }
    }

    /// Grant access was pressed: macOS is asked, or was and said no.
    private var asked: Bool {
        flow.waitingForAccess || flow.messages.isNeeded || flow.contacts.isNeeded || flow.accessFailed
    }

    /// Each connector by itself: agents read Messages with Contacts off.
    private var messagesStatus: String {
        if flow.accessDone { return "Enabled" }
        if flow.waitingForAccess { return "Waiting for access" }
        if flow.messages == .done { return "Messages only" }
        if flow.contacts == .done { return "Contacts only" }
        return "Not enabled"
    }

    /// Under the bar: what came of asking, and the way on from there.
    @ViewBuilder private var accessFollowUp: some View {
        let errors = [flow.messages, flow.contacts].compactMap { if case let .failed(error) = $0 { error } else { nil } }
        if !errors.isEmpty {
            ForEach(errors, id: \.self) { ErrorText(error: $0).foregroundStyle(Brand.clay) }
            // Nothing is retried here: it looks again.
            followUp(nil, "Check Again") { flow.requestAccess() }
        } else if let error = flow.restartError {
            VStack(alignment: .leading, spacing: 8) {
                Text(flow.app.status?.thisMachine.hosting.running == true ? "Plow couldn’t restart." : "Plow is stopped. It couldn’t start again.")
                ErrorText(error: error, titled: true).foregroundStyle(Brand.clay)
            }
            followUp(nil, flow.restarting ? "Restarting…" : "Try again") { Task { await flow.restartLatch() } }
                .disabled(flow.restarting)
        } else if flow.backgroundHostNeedsRestart {
            followUp("Turn on access, then restart Plow to apply it.", flow.restarting ? "Restarting…" : "Restart Plow") {
                Task { await flow.restartLatch() }
            }
            .disabled(flow.restarting)
        } else if flow.terminalHostNeedsRestart {
            followUp("Plow is running in a terminal. Turn on access, then restart it there.", "Check Again") { flow.checkAccess() }
        } else if flow.waitingForAccess {
            followUp(nil, "Open System Settings") { flow.requestAccess() }
        } else if asked {
            followUp("Plow didn’t get access yet.", "Open System Settings") { flow.requestAccess() }
        }
    }

    /// What came of it on its own line, then the way on at the right.
    private func followUp(_ said: String?, _ action: String, _ run: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            if let said { Text(said).foregroundStyle(Brand.muted).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Spacer(minLength: 0)
                Button(action, action: run).buttonStyle(OutlineButtonStyle())
            }
        }
        .font(.system(size: 12))
        .padding(.top, 9)
    }
}

/// One connection: its mark, title and line, its status pill, then what it
/// shows below.
private struct ConnectCard<Mark: View, Content: View>: View {
    var title: String
    var detail: String
    var status: String
    var ready: Bool
    @ViewBuilder var mark: Mark
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 13) {
            HStack(alignment: .top, spacing: 10) {
                mark.frame(width: 24, height: 24)
                VStack(alignment: .leading, spacing: 5) {
                    Text(title).font(Brand.font(17))
                    Text(detail).font(.system(size: 13)).foregroundStyle(Brand.muted)
                }
                Spacer(minLength: 0)
                StatusPill(text: status, ready: ready)
            }
            content
        }
        .padding(.vertical, 14)
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(RoundedRectangle(cornerRadius: 13, style: .continuous).strokeBorder(Brand.cardStroke))
    }
}

private struct StatusPill: View {
    var text: String
    var ready: Bool

    var body: some View {
        HStack(spacing: 5) {
            if ready { PhosphorIcon(.check, size: 11) }
            Text(text)
        }
        .font(.system(size: 12))
        .foregroundStyle(ready ? Brand.volt : Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.56, darkOpacity: 1))
        .padding(.vertical, 5)
        .padding(.horizontal, 9)
        .background(ready ? Color(light: 0x5E7A5E, dark: 0x2A2A28, opacity: 0.14, darkOpacity: 1) : Brand.secondaryFill,
                    in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .fixedSize()
    }
}

/// Google's "G", in its own colours.
struct GoogleMark: View {
    var body: some View {
        Canvas { context, size in
            let scale = min(size.width, size.height) / 120
            context.scaleBy(x: scale, y: scale)
            for (path, color) in Self.parts { context.fill(path, with: .color(color)) }
        }
        .accessibilityHidden(true)
    }

    private static func path(_ build: (inout Path) -> Void) -> Path {
        var path = Path()
        build(&path)
        return path
    }

    private static let parts: [(Path, Color)] = [
        (path {
            $0.move(to: CGPoint(x: 117.6, y: 61.36))
            $0.addCurve(to: CGPoint(x: 116.51, y: 49.09), control1: CGPoint(x: 117.6, y: 57.11), control2: CGPoint(x: 117.22, y: 53.02))
            $0.addLine(to: CGPoint(x: 60, y: 49.09))
            $0.addLine(to: CGPoint(x: 60, y: 72.3))
            $0.addLine(to: CGPoint(x: 92.29, y: 72.3))
            $0.addCurve(to: CGPoint(x: 80.32, y: 90.41), control1: CGPoint(x: 90.9, y: 79.8), control2: CGPoint(x: 86.67, y: 86.15))
            $0.addLine(to: CGPoint(x: 80.32, y: 105.46))
            $0.addLine(to: CGPoint(x: 99.71, y: 105.46))
            $0.addCurve(to: CGPoint(x: 117.6, y: 61.36), control1: CGPoint(x: 111.05, y: 95.02), control2: CGPoint(x: 117.6, y: 79.64))
            $0.closeSubpath()
        }, Color(red: 0x42 / 255, green: 0x85 / 255, blue: 0xF4 / 255)),
        (path {
            $0.move(to: CGPoint(x: 60, y: 120))
            $0.addCurve(to: CGPoint(x: 99.71, y: 105.46), control1: CGPoint(x: 76.2, y: 120), control2: CGPoint(x: 89.78, y: 114.63))
            $0.addLine(to: CGPoint(x: 80.32, y: 90.41))
            $0.addCurve(to: CGPoint(x: 60, y: 96.14), control1: CGPoint(x: 74.95, y: 94.01), control2: CGPoint(x: 68.07, y: 96.14))
            $0.addCurve(to: CGPoint(x: 26.43, y: 71.4), control1: CGPoint(x: 44.37, y: 96.14), control2: CGPoint(x: 31.15, y: 85.58))
            $0.addLine(to: CGPoint(x: 6.38, y: 71.4))
            $0.addLine(to: CGPoint(x: 6.38, y: 86.95))
            $0.addCurve(to: CGPoint(x: 60, y: 120), control1: CGPoint(x: 16.25, y: 106.55), control2: CGPoint(x: 36.55, y: 120))
            $0.closeSubpath()
        }, Color(red: 0x34 / 255, green: 0xA8 / 255, blue: 0x53 / 255)),
        (path {
            $0.move(to: CGPoint(x: 26.43, y: 71.4))
            $0.addCurve(to: CGPoint(x: 24.55, y: 60), control1: CGPoint(x: 25.23, y: 67.8), control2: CGPoint(x: 24.55, y: 63.95))
            $0.addCurve(to: CGPoint(x: 26.43, y: 48.6), control1: CGPoint(x: 24.55, y: 56.05), control2: CGPoint(x: 25.23, y: 52.2))
            $0.addLine(to: CGPoint(x: 26.43, y: 33.05))
            $0.addLine(to: CGPoint(x: 6.38, y: 33.05))
            $0.addCurve(to: CGPoint(x: 0, y: 60), control1: CGPoint(x: 2.32, y: 41.15), control2: CGPoint(x: 0, y: 50.32))
            $0.addCurve(to: CGPoint(x: 6.38, y: 86.95), control1: CGPoint(x: 0, y: 69.68), control2: CGPoint(x: 2.32, y: 78.85))
            $0.closeSubpath()
        }, Color(red: 0xFB / 255, green: 0xBC / 255, blue: 0x05 / 255)),
        (path {
            $0.move(to: CGPoint(x: 60, y: 23.86))
            $0.addCurve(to: CGPoint(x: 82.94, y: 32.84), control1: CGPoint(x: 68.81, y: 23.86), control2: CGPoint(x: 76.72, y: 26.89))
            $0.addLine(to: CGPoint(x: 100.15, y: 15.63))
            $0.addCurve(to: CGPoint(x: 60, y: 0), control1: CGPoint(x: 89.75, y: 5.95), control2: CGPoint(x: 76.17, y: 0))
            $0.addCurve(to: CGPoint(x: 6.38, y: 33.05), control1: CGPoint(x: 36.55, y: 0), control2: CGPoint(x: 16.25, y: 13.45))
            $0.addLine(to: CGPoint(x: 26.43, y: 48.6))
            $0.addCurve(to: CGPoint(x: 60, y: 23.86), control1: CGPoint(x: 31.15, y: 34.42), control2: CGPoint(x: 44.37, y: 23.86))
            $0.closeSubpath()
        }, Color(red: 0xEA / 255, green: 0x43 / 255, blue: 0x35 / 255)),
    ]
}

/// Keep Plow ready: start at login, keep awake, then start Plow, and text
/// the agent when there is one.
struct StartView: View {
    @Bindable var flow: Onboarding
    @Environment(AppModel.self) private var app
    @State private var networkOpen = false

    var body: some View {
        StepPage(title: "Keep Plow ready", lead: "Your Mac is available to agents while it’s awake and Plow is running.", inset: 56) {
            VStack(alignment: .leading, spacing: 22) {
                Panel {
                    if app.loginItemOffered {
                        toggle("Start Plow when you log in", "Make Plow available automatically after you sign in.", .clock, $flow.startAtLogin)
                        Rectangle().fill(Brand.line).frame(height: 1)
                    }
                    toggle("Keep this Mac awake when plugged in", "Prevent idle sleep while Plow is running on power.", .moon, app.keepAwakeBinding)
                        .disabled(!app.canSetKeepAwake)
                }
                Text("You can change these later in Settings.").font(.system(size: 12)).foregroundStyle(Brand.muted)
                problems
                network
            }
        }
        .task { if !app.still { await flow.startAppeared() } }
    }

    /// The start's own failures, and macOS waiting on Login Items.
    @ViewBuilder private var problems: some View {
        if let blocked = app.status?.thisMachine.hosting.blocked {
            ErrorText(error: .failed(blocked)).foregroundStyle(Brand.clay).font(.callout)
        }
        // What the host makes of keep-awake: a failed save, settings it
        // couldn't read, or macOS refusing, as Host Settings says it.
        KeepAwakeSwitch.Said(willRun: true, onboarding: true).foregroundStyle(Brand.muted).font(.callout)
        if flow.loginItemNeedsApproval {
            // macOS waiting for the person, not a failure.
            VStack(alignment: .leading, spacing: 10) {
                Text(LoginItem.needsApproval(button: flow.readyTitle)).fixedSize(horizontal: false, vertical: true)
                Button("Open Login Items Settings…") { flow.openLoginItemsSettings() }
            }
            .font(.callout)
        } else if let error = flow.startError {
            ErrorText(error: error).foregroundStyle(Brand.clay).font(.callout)
        }
    }

    /// Starting the host can raise macOS's Local Network prompt: say so
    /// before it appears, and, opened, what each answer means.
    private var network: some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { networkOpen.toggle() } label: {
                HStack(spacing: 12) {
                    PhosphorIcon(.treeStructure, size: 17).frame(width: 20)
                    Text("macOS may ask to let Plow find devices on your network.")
                    Spacer(minLength: 0)
                    PhosphorIcon(.caretRight, size: 12)
                        .rotationEffect(.degrees(networkOpen ? 90 : 0))
                        .latchAnimation(.easeOut(duration: 0.12), value: networkOpen)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(networkOpen ? "Expanded" : "Collapsed")
            if networkOpen {
                Text("Allow local network access for direct connections and tasks involving devices on your network. Plow still works without it, but some tasks may be slower or unavailable.")
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 32)
            }
        }
        .font(.system(size: 12))
        .foregroundStyle(Brand.muted)
    }

    private func toggle(_ title: String, _ detail: String, _ icon: Phosphor, _ on: Binding<Bool>) -> some View {
        HStack(spacing: 12) {
            PhosphorIcon(icon, size: 17).frame(width: 20).foregroundStyle(Brand.muted)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 13))
                Text(detail).font(.system(size: 11)).foregroundStyle(Brand.muted)
            }
            Spacer()
            Toggle(title, isOn: on).toggleStyle(PlowSwitch()).labelsHidden()
        }
        .padding(.vertical, 9)
        .padding(.horizontal, 14)
        .frame(minHeight: 44)
    }
}

/// The 54 × 24 switch: brand on, the neutral track off.
private struct PlowSwitch: ToggleStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            Capsule()
                .fill(configuration.isOn ? Brand.volt : Brand.fieldBorder)
                .frame(width: 54, height: 24)
                .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                    Capsule().fill(.white).frame(width: 32, height: 20).padding(2)
                        .shadow(color: .black.opacity(0.13), radius: 2, y: 1)
                }
                .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: configuration.isOn)
        }
        .buttonStyle(.plain)
        .opacity(isEnabled ? 1 : 0.5)
        .accessibilityRepresentation { Toggle(isOn: configuration.$isOn) { configuration.label } }
    }
}

/// The app's name as macOS shows it (the Full Disk Access list, the
/// Finder): the bundle's display name.
enum AppName {
    nonisolated static var shown: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
            ?? Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as? String
            ?? "Plow"
    }
}
