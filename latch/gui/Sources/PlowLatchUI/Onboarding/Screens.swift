import SwiftUI

/// Welcome: the Plow mark's entrance, the tagline and Get started, which
/// takes the place of setup's progress once that is done.
struct WelcomeView: View {
    var flow: Onboarding
    /// A fixed moment of the entrance, for snapshots; nil plays it.
    var time: Double?
    @Environment(AppModel.self) private var app
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var start = Date.now
    @State private var settled = false
    private static let title = Font.system(.largeTitle, weight: .semibold)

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
        VStack(spacing: 0) {
            EntranceMark(frame: frame, breathing: breathing)
                .padding(.top, 70)
            Spacer(minLength: 0)
            Group {
                if let setup = app.loading {
                    SetupProgress(setup: setup, font: Self.title).padding(.horizontal, 56)
                } else {
                    VStack(spacing: 2) {
                        Text("Keep your passwords.")
                        Text("Lose the busywork.").foregroundStyle(Brand.volt)
                    }
                    .font(Self.title)
                    .multilineTextAlignment(.center)
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                }
            }
            .opacity(frame.tagline)
            .offset(y: frame.taglineOffset)
            Spacer(minLength: 0)
            HStack {
                if let setup = app.loading, setup.error != nil {
                    Button(setup.step == .app ? "Quit" : "Continue") {
                        if setup.step == .app { NSApp.terminate(nil) } else { app.continueWithoutTeams() }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Brand.muted)
                }
                Spacer()
                if app.loading == nil {
                    OnboardingPrimaryButton(flow: flow)
                } else if app.loading?.error != nil {
                    Button("Try Again") { Task { await app.setUp() } }
                        .buttonStyle(PrimaryButtonStyle())
                        .keyboardShortcut(.defaultAction)
                }
            }
            .opacity(frame.button)
            .offset(y: frame.buttonOffset)
            .padding(.horizontal, 28)
            .frame(height: OnboardingFooter.height)
        }
    }
}

/// Log in to Plow: the QR code is the hero; once logged in it becomes a check.
/// Plow has another machine by this Mac's name: pick another one.
private struct NameTaken: View {
    @Bindable var flow: Onboarding
    var existing: String?
    var lastSeen: Date?

    var body: some View {
        VStack(spacing: 12) {
            Text("Another machine in your Plow account already has this Mac's name\(existing.map { ", “\($0)”" } ?? ""). Choose a new name for this Mac, or replace that machine.")
                .multilineTextAlignment(.center)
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

struct LoginView: View {
    var flow: Onboarding
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 20) {
            Text("Log in to Plow")
                .font(Brand.headline)
                .accessibilityAddTraits(.isHeader)
                .padding(.top, 48)
            Text(subhead)
                .font(Brand.lead)
                .foregroundStyle(Brand.muted)
            hero
            caption
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 56)
        .task { if !flow.app.still { flow.startLogin() } }
    }

    private var verified: Bool {
        if case .verified = flow.login { true } else { false }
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

    private var subhead: String {
        if case let .verified(name) = flow.login { return "This Mac is named \(name) in Plow." }
        return "Scan with your phone. Messages opens ready to send."
    }

    private var qrLabel: String {
        switch flow.login {
        case .starting: "Getting a code"
        case .waiting: "Scan this code to prepare a login text."
        case .expired: "Expired login code"
        case .failed: "Couldn't get a login code"
        case .nameTaken: "This Mac's name is taken"
        case .verified: "Logged in"
        }
    }

    /// The login stopped short: a taken name or a failure.
    private var stopped: Bool {
        switch flow.login {
        case .nameTaken, .failed: true
        default: false
        }
    }

    /// The white QR card, which shrinks and rounds into the check.
    private var hero: some View {
        let side: CGFloat = verified ? 120 : 220
        return ZStack {
            RoundedRectangle(cornerRadius: verified ? side / 2 : 20, style: .continuous)
                .fill(verified ? Brand.voltFill : .white)
            if let code, !verified {
                QRCodeView(payload: code.smsto)
                    .padding(16)
                    .opacity(expired ? 0.2 : 1)
                    .transition(.opacity.combined(with: .scale(scale: 0.7)))
            } else if verified {
                Image(systemName: "checkmark")
                    .font(.system(size: 50, weight: .bold))
                    .foregroundStyle(Brand.onVolt)
                    .transition(.symbolEffect(.drawOn))
            } else if stopped {
                Image(systemName: "exclamationmark")
                    .font(.system(size: 44, weight: .bold))
                    .foregroundStyle(Brand.clay)
            } else {
                // Still being made: a code out of focus, behind the spinner.
                if let placeholder = QRCode.placeholder {
                    Image(decorative: placeholder, scale: 1)
                        .resizable()
                        .aspectRatio(1, contentMode: .fit)
                        .padding(16)
                        .opacity(0.45)
                }
                ProgressView().controlSize(.large).tint(.black)
            }
        }
        .frame(width: side, height: side)
        .shadow(color: Brand.voltFill.opacity(verified ? 0.35 : 0.1), radius: 24)
        .animation(reduceMotion ? nil : .spring(duration: 0.55, bounce: 0.25), value: verified)
        .accessibilityElement()
        .accessibilityLabel(qrLabel)
    }

    @ViewBuilder private var caption: some View {
        switch flow.login {
        case .starting:
            EmptyView()
        case let .waiting(code), let .expired(code):
            VStack(spacing: 12) {
                if expired {
                    HStack(spacing: 10) {
                        Text("This code expired.").foregroundStyle(Brand.muted)
                        Button("Get a new code.") { flow.startLogin() }.buttonStyle(.link).foregroundStyle(Brand.volt)
                    }
                } else {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.mini)
                        if let expires = code.expiresAt {
                            Text("Waiting for your text. Code expires in \(Text(timerInterval: Date.now...max(expires, .now), countsDown: true).monospacedDigit()).")
                                .foregroundStyle(Brand.muted)
                        } else {
                            Text("Waiting for your text.").foregroundStyle(Brand.muted)
                        }
                    }
                }
                VStack(spacing: 8) {
                    noCamera(code)
                        .opacity(expired ? 0.4 : 1)
                    if !expired {
                        HStack(spacing: 4) {
                            Text("Or").foregroundStyle(Brand.muted)
                            Button("Open in Messages") { flow.openMessages() }.buttonStyle(.link).foregroundStyle(Brand.volt)
                        }
                    }
                }
                .padding(.top, 12)
            }
            .frame(maxWidth: 460)
        case let .failed(error):
            VStack(spacing: 8) {
                ErrorText(error: error, titled: true).foregroundStyle(Brand.clay).multilineTextAlignment(.center)
                Button("Try again") { flow.startLogin() }.buttonStyle(.link).foregroundStyle(Brand.volt)
            }
        case let .nameTaken(existing, lastSeen):
            NameTaken(flow: flow, existing: existing, lastSeen: lastSeen)
        case .verified:
            EmptyView()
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
            Image(systemName: "doc.on.doc")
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

/// How Latch works: what stays the person's, as the legacy app said it.
struct PrivacyView: View {
    var flow: Onboarding
    private static let rows = [
        ("desktopcomputer", "Data stays on your Mac",
         "Your messages, calendar, and logins live on your Mac. Agents reach them only through Plow, and every request is on the record."),
        ("slider.horizontal.3", "You stay in control", "Choose what your agents may never do on this Mac."),
        ("checkmark.shield", "The Plow gatekeeper checks every action",
         "Reads run freely. Anything else an agent does must follow a message of yours and respect what you've ruled out."),
        ("lock", "Never sold. Never trained on.", "Your data isn't sold or used to train AI models."),
    ]

    var body: some View {
        VStack(spacing: 18) {
            Label("Signed in to Plow. This Mac is linked.", systemImage: "checkmark")
                .font(.callout)
                .foregroundStyle(Brand.volt)
                .opacity(flow.signedIn == true ? 1 : 0)
            Text("Stay in control of how your AI agents use your data")
                .font(.system(size: 30, weight: .semibold))
                .frame(maxWidth: 520)
            Text("Your agents can get things done without giving up control of your data.")
                .foregroundStyle(Brand.muted)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(Self.rows.enumerated()), id: \.offset) { index, row in
                    if index > 0 { Rectangle().fill(Brand.line).frame(height: 1).padding(.leading, 44) }
                    statement(row.0, row.1, row.2)
                }
            }
            .frame(maxWidth: 460)
            .multilineTextAlignment(.leading)
            .padding(.top, 6)
            Spacer(minLength: 0)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 48)
        .padding(.top, 40)
        .task { if !flow.app.still { await flow.checkSignedIn() } }
    }

    private func statement(_ symbol: String, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Image(systemName: symbol)
                .frame(width: 28, height: 28)
                .background(Brand.surface, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.headline)
                Text(detail).foregroundStyle(Brand.muted).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
    }
}

/// Grant access: Full Disk Access for Contacts & Messages, and Google, in
/// one list as the old app had it.
struct GrantAccessView: View {
    var flow: Onboarding

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            ScreenHeader(title: "Grant access", lead: "The Plow Gatekeeper will monitor how your agents use these permissions.")
            Form {
                accessSection
                GoogleAccountsSection(state: googleState, stateColor: googleColor, accounts: flow.googleAccounts, canSignIn: canSignIn,
                                      signIn: flow.connectGoogle) { googleDetail }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .padding(.horizontal, -20)
            if !flow.stepDone {
                Text("You can finish this later in Settings.").foregroundStyle(Brand.muted).font(.callout)
            }
        }
        .padding(.horizontal, 56)
        .padding(.top, 52)
        .padding(.bottom, 24)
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

    // MARK: Contacts & Messages

    private var accessSection: some View {
        Section {
            LabeledContent {
                Text(fullDiskAccess).foregroundStyle(flow.accessGranted ? Brand.volt : Brand.muted)
            } label: {
                Label {
                    Text("Full Disk Access")
                    Text("For Messages · Contacts").foregroundStyle(.secondary)
                } icon: {
                    Image(systemName: flow.accessGranted ? "checkmark.shield" : "lock.shield")
                }
            }
            row("Messages", symbol: "message", flow.messages)
            row("Contacts", symbol: "person.crop.circle", flow.contacts)
            ForEach([flow.messages, flow.contacts].compactMap { if case let .failed(error) = $0 { error } else { nil } }, id: \.self) {
                ErrorText(error: $0).foregroundStyle(Brand.clay)
            }
            if flow.accessFailed {
                HStack {
                    Spacer()
                    Button("Check Again") { flow.requestAccess() }.disabled(flow.waitingForAccess)
                }
            }
            if let error = flow.restartError {
                VStack(alignment: .leading, spacing: 8) {
                    Text(flow.app.status?.thisMachine.hosting.running == true ? "Plow couldn't restart." : "Plow is stopped. It couldn't start again.")
                    ErrorText(error: error, titled: true).foregroundStyle(Brand.clay)
                }
                HStack {
                    Spacer()
                    Button(flow.restarting ? "Restarting…" : "Try Again") { Task { await flow.restartLatch() } }
                        .disabled(flow.restarting)
                }
            } else if flow.backgroundHostNeedsRestart {
                HStack(spacing: 12) {
                    Text("Turn on access, then restart Plow to apply it.").foregroundStyle(.secondary)
                    Spacer()
                    Button(flow.restarting ? "Restarting…" : "Restart Plow") { Task { await flow.restartLatch() } }
                        .disabled(flow.restarting)
                }
            } else if flow.terminalHostNeedsRestart {
                HStack(spacing: 12) {
                    Text("Plow is running in a terminal. Turn on access, then restart it there.").foregroundStyle(.secondary)
                    Spacer()
                    Button("Check Again") { flow.checkAccess() }
                }
            } else if flow.waitingForAccess {
                Text("This screen updates when access is granted.").foregroundStyle(.secondary)
            } else if flow.messages.isNeeded || flow.contacts.isNeeded {
                Text("Drag \(AppName.shown) into the Full Disk Access list, then switch it on.").foregroundStyle(.secondary)
            }
        } footer: {
            Text("Let your agents search your messages and contacts on this Mac. macOS requires Full Disk Access for this: System Settings ▸ Privacy & Security ▸ Full Disk Access.")
                .foregroundStyle(.secondary)
        }
    }

    private var fullDiskAccess: String {
        switch flow.fullDiskAccess {
        case "granted": "Granted"
        case "not_granted": "Not granted"
        default: "Not checked"
        }
    }

    private func row(_ title: String, symbol: String, _ check: Onboarding.Check) -> some View {
        LabeledContent {
            Text(state(check)).foregroundStyle(color(check))
        } label: {
            Label(title, systemImage: symbol)
        }
    }

    private func state(_ check: Onboarding.Check) -> String {
        switch check {
        case .unknown: flow.accessGranted ? "Off" : "Not checked"
        case .checking: "Checking…"
        case .done: "On"
        case .needed: "Access needed"
        case .failed: "Couldn't turn on"
        }
    }

    private func color(_ check: Onboarding.Check) -> Color {
        switch check {
        case .done: Brand.volt
        case .needed: Brand.amber
        case .failed: Brand.clay
        default: Brand.muted
        }
    }

    // MARK: Google

    private var canSignIn: Bool { flow.google == .notConnected || flow.google == .connected }

    /// Each state's words, and its action beyond signing in.
    @ViewBuilder private var googleDetail: some View {
        if let ended = flow.googleWaitEnded {
            Text(ended).foregroundStyle(Brand.muted)
        }
        switch flow.google {
        case .checking, .notConnected, .connected:
            EmptyView()
        case .waiting:
            HStack(spacing: 10) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Finish signing in with Google in your browser. This screen updates when you're done.")
            }
            HStack {
                Spacer()
                Button("Open the Sign-In Page Again") { flow.openGoogleSignInAgain() }
                    .disabled(!flow.canOpenGoogleSignInAgain)
            }
        case .unreachable:
            googleProblem("This Mac couldn't get an answer from Plow, so it can't tell whether Google is connected. Check your internet connection, then try again.")
        case let .failed(why):
            googleProblem(why)
        }
    }

    @ViewBuilder private func googleProblem(_ why: String) -> some View {
        Text(why).foregroundStyle(Brand.clay)
        HStack {
            Spacer()
            Button("Try Again") { flow.recheckGoogle() }
        }
    }

    private var googleState: String {
        switch flow.google {
        case .checking: "Checking…"
        case .notConnected, .connected: flow.googleAccounts.state
        case .waiting: "Waiting for sign-in"
        case .unreachable: "Couldn't reach Plow"
        case .failed: "Couldn't check"
        }
    }

    private var googleColor: Color {
        switch flow.google {
        case .connected: Brand.volt
        case .notConnected, .waiting, .unreachable: Brand.amber
        case .failed: Brand.clay
        case .checking: Brand.muted
        }
    }
}

/// Start Latch: run the host in the background, and at login.
struct StartView: View {
    @Bindable var flow: Onboarding
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            PlowMark().fill(Brand.volt, style: FillStyle(eoFill: true)).frame(width: 56, height: 56).accessibilityHidden(true)
            ScreenHeader(title: "Start Plow", lead: "Choose when Plow runs on this Mac.")
            Panel {
                toggle("Run Plow now", "arrow.clockwise", $flow.runInBackground)
                if app.loginItemOffered {
                    Rectangle().fill(Brand.line).frame(height: 1)
                    toggle("Start when you log in", "clock", $flow.startAtLogin)
                        .disabled(!flow.runInBackground)
                        .opacity(flow.runInBackground ? 1 : 0.5)
                }
                Rectangle().fill(Brand.line).frame(height: 1)
                toggle(KeepAwakeSwitch.title, "cup.and.saucer", app.keepAwakeBinding)
                    .disabled(!app.canSetKeepAwake)
            }
            KeepAwakeSwitch.Said(willRun: flow.runInBackground).foregroundStyle(Brand.muted)
            if app.loginItemOffered, !flow.runInBackground {
                Text("Plow can start when you log in only if it runs now.").foregroundStyle(Brand.muted)
            }
            if let blocked = app.status?.thisMachine.hosting.blocked {
                ErrorText(error: .failed(blocked)).foregroundStyle(Brand.clay).font(.callout)
            } else if app.status?.thisMachine.hosting.ready == true {
                Text("Plow is already running on this Mac.").foregroundStyle(Brand.muted)
            }
            if flow.loginItemNeedsApproval {
                // macOS waiting for the person, not a failure.
                VStack(alignment: .leading, spacing: 10) {
                    Text(LoginItem.needsApproval.message)
                    Button("Open Login Items Settings…") { flow.openLoginItemsSettings() }
                }
            } else if let error = flow.startError {
                ErrorText(error: error).foregroundStyle(Brand.clay).font(.callout)
            }
            Text("Your Mac stays reachable while it's awake and Plow is running.").foregroundStyle(Brand.muted)
            // Starting the host can raise macOS's Local Network prompt: say so
            // before it appears, and what each answer means. It never gates.
            if flow.runInBackground, app.status?.thisMachine.hosting.ready != true {
                Text("macOS may ask to let \(Text(AppName.shown).bold()) find devices on local networks. Allow it so your agents can connect directly and, when you ask them to, reach those devices. Without it, Plow still runs, but connections may be slower and tasks that need local devices may fail.")
                    .foregroundStyle(Brand.muted)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 56)
        .padding(.top, 52)
        .task { if !app.still { await flow.startAppeared() } }
    }

    private func toggle(_ title: String, _ symbol: String, _ on: Binding<Bool>) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).frame(width: 20).foregroundStyle(Brand.muted).accessibilityHidden(true)
            Text(title)
            Spacer()
            Toggle(title, isOn: on).toggleStyle(.switch).labelsHidden()
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 44)
    }
}

/// Done: what's set up, and what was skipped.
struct DoneView: View {
    var flow: Onboarding
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 28) {
            Text("You're all set").font(Brand.headline).accessibilityAddTraits(.isHeader)
            VStack(spacing: 12) {
                if let agent = flow.textAgent {
                    Button("Text \(agent.name)") { flow.primary() }
                        .buttonStyle(DoneButtonStyle(primary: true))
                        .keyboardShortcut(.defaultAction)
                }
                Button("Explore the app") { flow.finish() }
                    .buttonStyle(DoneButtonStyle(primary: flow.textAgent == nil))
            }
            .frame(width: 340)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task { if !app.still { await app.refreshAgentList() } }
    }
}

/// Done's two buttons, as the old app's: full width, the first filled, the
/// other outlined.
private struct DoneButtonStyle: ButtonStyle {
    var primary: Bool

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        configuration.label
            .font(.body.weight(.semibold))
            .foregroundStyle(primary ? Brand.onPrimary : Brand.text)
            .frame(maxWidth: .infinity, minHeight: 44)
            .background(primary ? Brand.primaryFill : .clear, in: shape)
            .overlay(shape.strokeBorder(primary ? .clear : Brand.fieldBorder))
            .contentShape(shape)
            .brightness(configuration.isPressed ? -0.06 : 0)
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
