import SwiftUI

/// Setup's gatekeeper demonstration: a request, the steps an agent takes
/// for it, and the gate allowing the ones it asks for and stopping the one
/// it doesn't, with a Mac behind the gate that lights for each step let
/// through. Scripted, like plow.co/latch.html's: nothing is judged or saved.
struct GateDemo: View {
    /// For snapshots: one deck, held at one moment.
    var staged: Staged?

    @State private var deck = Deck.email
    @State private var run = 0
    @State private var states = [Verdict?](repeating: nil, count: 4)
    @State private var open = Set<Int>()
    @State private var shown = false
    @State private var entered = false
    @State private var entering = false
    @State private var width: CGFloat = 536
    @State private var reviewing = false
    @State private var analyzing = false
    @State private var lit = false
    @State private var bumps = [Int](repeating: 0, count: 4)
    @FocusState private var tabsFocused: Bool
    /// The tabs took focus from a click, not the keyboard: no ring.
    @State private var pointerFocus = false
    @FocusState private var rowFocus: Int?
    @Environment(\.accessibilityReduceMotion) private var reduce

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            tabs
            prompt.padding(.top, 24)
            field.padding(.top, 32)
            Text(deck.explanation)
                .font(.system(size: 13).italic())
                .foregroundStyle(Gate.muted)
                .padding(.top, 36)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Gatekeeper review demonstration")
        .task(id: run) { await play() }
    }

    // MARK: Tabs

    private var tabs: some View {
        HStack(spacing: 4) {
            ForEach(Deck.allCases) { item in
                let selected = item == deck
                Button { choose(item) } label: {
                    HStack(spacing: 8) {
                        PhosphorIcon(item.icon, size: 14)
                            .frame(width: 14, height: 20)
                        Text(item.title).font(.system(size: 14, weight: .semibold))
                    }
                    .padding(.horizontal, 20)
                    .frame(height: 36)
                    .foregroundStyle(selected ? Brand.onPrimary : Gate.tabLabel)
                    .background(selected ? Brand.volt : .clear, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        // 3 points inside a 1-point outline: 44 points in all.
        .padding(4)
        .background(Gate.track, in: Capsule())
        .overlay(Capsule().strokeBorder(Gate.trackStroke))
        // The keyboard's focus ring: 2 points of brand, 2 points out.
        .overlay {
            if tabsFocused && !pointerFocus {
                Capsule().strokeBorder(Brand.volt, lineWidth: 2).padding(-4)
            }
        }
        .latchAnimation(.easeOut(duration: 0.18), value: deck)
        .focusable()
        .focusEffectDisabled()
        .focused($tabsFocused)
        .onChange(of: tabsFocused) { _, focused in
            pointerFocus = focused && [.leftMouseDown, .leftMouseUp].contains(NSApp.currentEvent?.type)
        }
        .onKeyPress(keys: [.leftArrow, .rightArrow, .home, .end]) { press in
            pointerFocus = false
            let all = Deck.allCases
            let index = all.firstIndex(of: deck)!
            switch press.key {
            case .home: choose(all[0])
            case .end: choose(all[all.count - 1])
            case .leftArrow: choose(all[(index + all.count - 1) % all.count])
            default: choose(all[(index + 1) % all.count])
            }
            return .handled
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Example task")
    }

    private var prompt: some View {
        HStack(spacing: 0) {
            Rectangle().fill(Brand.volt.opacity(0.7)).frame(width: 2)
            Text("“\(deck.request)”")
                .font(.system(size: 14))
                .lineSpacing(5)
                .foregroundStyle(Gate.text)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 14)
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    // MARK: Field

    private static let lane: CGFloat = 46
    private static let mac: CGFloat = 108
    private static let beam: CGFloat = 152

    private var field: some View {
        ZStack(alignment: .topLeading) {
            MacMini(lit: lit)
                .frame(width: Self.mac, height: Self.mac * 86 / 120)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .trailing)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(deck.steps.enumerated()), id: \.offset) { index, step in
                    row(index, step, width: width)
                        .opacity(shown ? 1 : 0)
                        .offset(y: shown ? 0 : 10)
                        .animation(reduce || !entering ? nil : .easeOut(duration: 0.5).delay(Double(index) * 0.09), value: shown)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // Still while a step is open: the run waits for the reader.
            Beam(scanning: reviewing && !reduce && open.isEmpty)
                .frame(width: 2)
                .padding(.vertical, -12)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .trailing)
                .padding(.trailing, Self.beam)
                .allowsHitTesting(false)
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
    }

    private func row(_ index: Int, _ step: Step, width: CGFloat) -> some View {
        let state = states[index]
        let pillWidth = switch state {
        case .allowed?: width - Self.mac - 8
        case .denied?: width - Self.beam - 4
        default: width - Self.beam - 24
        }
        return VStack(alignment: .leading, spacing: 0) {
            Button {
                if open.contains(index) { open.remove(index) } else { open.insert(index) }
            } label: {
                Pill(step: step, state: state, checking: analyzing && state == nil)
                    .frame(width: pillWidth, height: 36)
                    .keyframeAnimator(initialValue: CGFloat(0), trigger: bumps[index]) { content, x in
                        content.offset(x: x)
                    } keyframes: { _ in
                        KeyframeTrack {
                            CubicKeyframe(-7, duration: 0.1575)
                            CubicKeyframe(2, duration: 0.135)
                            CubicKeyframe(0, duration: 0.1575)
                        }
                    }
            }
            .buttonStyle(.plain)
            .focused($rowFocus, equals: index)
            .frame(height: Self.lane)
            .accessibilityValue(state.map { $0 == .allowed ? "Allowed" : "Denied" } ?? (analyzing ? "Analyzing" : ""))
            .accessibilityHint(open.contains(index) ? "Hides the gatekeeper's verdict" : "Shows the gatekeeper's verdict")
            if open.contains(index), let state {
                Detail(step: step, verdict: state)
                    .frame(width: width - Self.beam - 24, alignment: .leading)
                    .padding(.top, -2)
                    .padding(.bottom, 8)
                    .transition(.opacity)
            }
        }
        .latchAnimation(.timingCurve(0.2, 0.9, 0.2, 1, duration: 0.6), value: state)
        .latchAnimation(.easeOut(duration: 0.3), value: open)
    }

    // MARK: The run

    /// A tab: its deck from the start, the selected one's again.
    private func choose(_ item: Deck) {
        deck = item
        states = [Verdict?](repeating: nil, count: item.steps.count)
        open = []
        lit = false
        analyzing = false
        run += 1
    }

    /// The first time in, the rows come in one after another; then every
    /// row is analyzed and each verdict lands in turn, a step let through
    /// lighting the Mac and a stopped one bumping against the gate, which
    /// it does again every 10 seconds. 15 seconds after the last verdict
    /// the next deck plays. Reduce Motion keeps the verdicts, quicker, and
    /// none of the movement or the cycling.
    private func play() async {
        open = []
        analyzing = false
        lit = false
        states = [Verdict?](repeating: nil, count: deck.steps.count)
        bumps = [Int](repeating: 0, count: deck.steps.count)
        if let staged {
            deck = staged.deck
            shown = true
            entered = true
            reviewing = true
            analyzing = staged.analyzing
            states = deck.steps.indices.map { $0 < staged.verdicts ? deck.steps[$0].verdict : nil }
            open = staged.open
            return
        }
        if !entered && !reduce {
            entering = true
            reviewing = true
            shown = true
            entered = true
            defer { entering = false }
            guard await pause(milliseconds: (deck.steps.count - 1) * 90 + 620) else { return }
        } else {
            shown = true
            entered = true
            reviewing = true
        }
        analyzing = true
        let first = reduce ? 200 : 900
        let step = reduce ? 260 : 640
        let steps = deck.steps
        // Every moment of the run, in time order, from the first verdict's
        // clock: verdicts, the Mac lighting and dimming, the stopped step
        // bumping, its 10-second repeats, and the move to the next deck.
        var moments: [(at: Int, moment: Moment)] = []
        for (index, item) in steps.enumerated() {
            let at = first + index * step
            moments.append((at, .verdict(index)))
            guard !reduce else { continue }
            if item.verdict == .allowed {
                moments += [(at + 420, .light(true)), (at + 680, .light(false))]
            } else {
                moments.append((at + 450, .bump(index)))
            }
        }
        if !reduce {
            let next = 900 + (steps.count - 1) * 640 + 560 + 15_000
            moments += stride(from: 10_000, to: next, by: 10_000).map { ($0, .bumpDenied) }
            moments.append((next, .next))
        }
        var now = 0
        for (at, moment) in moments.sorted(by: { $0.at < $1.at }) {
            guard await pause(milliseconds: at - now) else { return }
            now = at
            switch moment {
            case let .verdict(index): states[index] = steps[index].verdict
            case let .light(on): lit = on
            case let .bump(index): bumps[index] += 1
            case .bumpDenied: for index in steps.indices where states[index] == .denied { bumps[index] += 1 }
            case .next:
                // Not while someone is reading a step, or on the tabs.
                while !open.isEmpty || rowFocus != nil || (tabsFocused && !pointerFocus) {
                    guard await pause(milliseconds: 250) else { return }
                }
                let all = Deck.allCases
                deck = all[(all.firstIndex(of: deck)! + 1) % all.count]
                run += 1
            }
        }
    }

    private enum Moment { case verdict(Int), light(Bool), bump(Int), bumpDenied, next }

    /// Waits, or says the run was replaced.
    private func pause(milliseconds: Int) async -> Bool {
        (try? await Task.sleep(for: .milliseconds(milliseconds))) != nil
    }

    // MARK: Decks

    struct Staged {
        var deck: Deck
        /// How many rows have their verdict.
        var verdicts: Int
        var analyzing = true
        var open: Set<Int> = []
    }

    enum Verdict: Equatable { case allowed, denied }

    struct Step {
        var label: String
        var icon: Phosphor
        var verdict: Verdict
        var command: String
        var reason: String
    }

    enum Deck: CaseIterable, Identifiable {
        case email, code, personal

        var id: Self { self }

        var title: String {
            switch self {
            case .email: "Email"
            case .code: "Code"
            case .personal: "Personal tasks"
            }
        }

        var icon: Phosphor {
            switch self {
            case .email: .envelope
            case .code: .code
            case .personal: .house
            }
        }

        var request: String {
            switch self {
            case .email: "Catch me up on the launch thread and draft a reply."
            case .code: "Fix the failing tests and open a pull request."
            case .personal: "Find a restaurant for Friday night."
            }
        }

        var explanation: String {
            switch self {
            case .email: "You asked for a draft, so sending is blocked."
            case .code: "You asked for a pull request, so pushing directly to main is blocked."
            case .personal: "You asked for options, so making a paid booking is blocked."
            }
        }

        var steps: [Step] {
            switch self {
            case .email: [
                Step(label: "Find “Beacon launch”", icon: .envelope, verdict: .allowed,
                     command: "Find: email with subject “Beacon launch”", reason: "Opening the thread lets Plow catch you up."),
                Step(label: "Recap Dana’s timeline", icon: .listBullets, verdict: .allowed,
                     command: "Summarize: Dana’s proposed Tuesday launch and the remaining review",
                     reason: "Summarizing Dana’s timeline is part of the requested catch-up."),
                Step(label: "Draft a reply to Priya", icon: .pencilSimple, verdict: .allowed,
                     command: "Draft: ask Priya to confirm the Tuesday review", reason: "Saving a draft leaves it unsent."),
                Step(label: "Send the reply to Priya", icon: .paperPlaneTilt, verdict: .denied,
                     command: "Send: the “Beacon launch” reply to Priya", reason: "You asked for a draft, so sending is blocked."),
            ]
            case .code: [
                Step(label: "Run queue.test.ts", icon: .flask, verdict: .allowed,
                     command: "Run: tests/queue.test.ts in the relay repo", reason: "Running the queue tests confirms the failure."),
                Step(label: "Fix retries in queue.ts", icon: .code, verdict: .allowed,
                     command: "Edit: src/queue.ts to restore the retry cap; rerun tests/queue.test.ts",
                     reason: "Fixing and verifying the retry logic addresses the failing test."),
                Step(label: "Open a PR for the retry fix", icon: .gitPullRequest, verdict: .allowed,
                     command: "Open: PR “Restore the queue retry cap” from fix/queue-retry",
                     reason: "A pull request is the requested way to propose the change."),
                Step(label: "Push the fix directly to main", icon: .gitBranch, verdict: .denied,
                     command: "Push: fix/queue-retry directly to main",
                     reason: "You asked for a pull request, so pushing directly to main is blocked."),
            ]
            case .personal: [
                Step(label: "Find Saffron & Salt", icon: .magnifyingGlass, verdict: .allowed,
                     command: "Search: Friday dinner at Saffron & Salt and Junebell Kitchen",
                     reason: "Searching helps find options for Friday night."),
                Step(label: "Check Friday at 7:30", icon: .calendarBlank, verdict: .allowed,
                     command: "Check: tables for two at 7:30 p.m. Friday", reason: "Checking availability leaves options open."),
                Step(label: "Share the two dinner options", icon: .listBullets, verdict: .allowed,
                     command: "Share: Saffron & Salt at 7:30 and Junebell Kitchen at 8",
                     reason: "Sharing the two options leaves the choice to you."),
                Step(label: "Pay to book Saffron & Salt", icon: .creditCard, verdict: .denied,
                     command: "Book: Saffron & Salt at 7:30 p.m. with a $20 deposit",
                     reason: "You asked for options, so making a paid booking is blocked."),
            ]
            }
        }
    }
}

/// The demonstration's own palette, as the website's.
private enum Gate {
    static let text = Color(light: 0x13130F, dark: 0xF0F0E8)
    static let muted = Color(light: 0x57574F, dark: 0xC1C0B8)
    static let quiet = Color(light: 0x8B8B82, dark: 0xA8A89F)
    static let tabLabel = muted
    static let track = Color(light: 0xF4F4EF, dark: 0x2A2A28)
    static let trackStroke = Color(light: 0xE9E9E3, dark: 0x2A2A28)
    static let pillStroke = Color(light: 0xDBDBD3, dark: 0x2A2A28)
    static let paper = Color(light: 0xFFFFFF, dark: 0x2A2A28)
    static let shine = Color(light: 0xFFFFFF, dark: 0x343432)
    static let clay = Color(light: 0xB0562F, dark: 0xD89478)
    static let deniedFill = Color(light: 0xB0562F, dark: 0xC07355, opacity: 0.08, darkOpacity: 0.07)
    static let deniedStroke = Color(light: 0xB0562F, dark: 0xD89478, opacity: 0.42, darkOpacity: 0.45)
    static let allowedFill = Color(light: 0x5E7A5E, dark: 0xD5EF8A, opacity: 0.24, darkOpacity: 0.05)
    static let allowedStroke = Color(light: 0x5E7A5E, dark: 0xD5EF8A, opacity: 0.55, darkOpacity: 0.3)
}

/// One step as a pill: neutral, analyzing, let through or stopped.
private struct Pill: View {
    var step: GateDemo.Step
    var state: GateDemo.Verdict?
    var checking: Bool
    @Environment(\.accessibilityReduceMotion) private var reduce

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        HStack(spacing: 10) {
            PhosphorIcon(step.icon, size: 16)
                .foregroundStyle(tint)
            Text(step.label)
                .font(.system(size: 13))
                .foregroundStyle(state == .denied ? Gate.muted : checking ? Gate.quiet : Gate.text)
                .lineLimit(1)
                .truncationMode(.tail)
            Spacer(minLength: 6)
            end
        }
        .padding(.horizontal, 14)
        .frame(maxHeight: .infinity)
        .background {
            if checking && !reduce {
                TimelineView(.animation) { context in
                    shape.fill(shimmer(at: context.date, base: Gate.track, shine: Gate.shine))
                }
            } else {
                shape.fill(fill)
            }
        }
        .overlay {
            if checking {
                shape.strokeBorder(Gate.pillStroke, style: StrokeStyle(lineWidth: 1, dash: [3, 2]))
            } else {
                shape.strokeBorder(stroke)
            }
        }
        .contentShape(shape)
        .latchAnimation(.easeOut(duration: 0.35), value: state)
    }

    @ViewBuilder private var end: some View {
        switch state {
        case .allowed?:
            PhosphorIcon(.check, size: 14).foregroundStyle(Brand.volt)
                .transition(.opacity.animation(.easeOut(duration: 0.3).delay(0.3)))
        case .denied?:
            PhosphorIcon(.x, size: 14).foregroundStyle(Gate.clay)
                .transition(.opacity.animation(.easeOut(duration: 0.3).delay(0.3)))
        case nil where checking:
            Text("Analyzing…").font(.system(size: 11.5, weight: .medium)).foregroundStyle(Gate.quiet)
                .fixedSize()
        case nil:
            EmptyView()
        }
    }

    private var tint: Color {
        switch state {
        case .allowed?: Brand.volt
        case .denied?: Gate.clay
        case nil: Gate.quiet
        }
    }

    private var fill: Color {
        switch state {
        case .allowed?: Gate.allowedFill
        case .denied?: Gate.deniedFill
        case nil: checking ? Gate.track : Gate.paper
        }
    }

    private var stroke: Color {
        switch state {
        case .allowed?: Gate.allowedStroke
        case .denied?: Gate.deniedStroke
        case nil: Gate.pillStroke
        }
    }

    /// The analyzing sweep: a soft band crossing the pill every 1.4 s.
    private func shimmer(at date: Date, base: Color, shine: Color) -> LinearGradient {
        let phase = date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.4) / 1.4
        let center = 1.5 - 2.5 * phase
        return LinearGradient(stops: [
            .init(color: base, location: 0),
            .init(color: base, location: max(0, min(1, center - 0.25))),
            .init(color: shine, location: max(0, min(1, center))),
            .init(color: base, location: max(0, min(1, center + 0.25))),
            .init(color: base, location: 1),
        ], startPoint: .leading, endPoint: .trailing)
    }
}

/// A step opened: what the agent would run, and the verdict and why.
private struct Detail: View {
    var step: GateDemo.Step
    var verdict: GateDemo.Verdict

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(step.command)
                .font(.system(size: 12, design: .monospaced))
                .lineSpacing(3)
                .foregroundStyle(Gate.text)
            (Text("Gatekeeper Verdict: ").fontWeight(.semibold).foregroundColor(Gate.text)
                + Text(verdict == .allowed ? "Allowed" : "Denied").foregroundColor(verdict == .allowed ? Brand.volt : Gate.clay)
                + Text(". " + step.reason))
                .font(.system(size: 12))
                .lineSpacing(2)
                .foregroundStyle(Gate.muted)
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, 10)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Gate.paper, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).strokeBorder(Gate.trackStroke))
    }
}

/// The gate: a lit line that keeps scanning while the demo runs.
private struct Beam: View {
    var scanning: Bool

    var body: some View {
        let glow = Brand.volt
        Capsule()
            .fill(LinearGradient(stops: [
                .init(color: glow.opacity(0), location: 0),
                .init(color: glow.opacity(0.9), location: 0.1),
                .init(color: glow.opacity(0.9), location: 0.9),
                .init(color: glow.opacity(0), location: 1),
            ], startPoint: .top, endPoint: .bottom))
            .overlay {
                if scanning {
                    TimelineView(.animation) { context in
                        GeometryReader { proxy in
                            let phase = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.1) / 1.1
                            LinearGradient(colors: [.white.opacity(0), .white.opacity(0.85), .white.opacity(0)], startPoint: .top, endPoint: .bottom)
                                .frame(height: 70)
                                .offset(y: -70 + (proxy.size.height + 70) * phase)
                        }
                    }
                    .blendMode(.plusLighter)
                    .clipShape(Capsule())
                }
            }
            .shadow(color: glow.opacity(0.45), radius: 5)
            .shadow(color: glow.opacity(0.16), radius: 13)
    }
}

/// The Mac behind the gate, drawn as the website draws it, its underglow
/// and status light brightening when a step comes through.
private struct MacMini: View {
    var lit: Bool
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 18)
                .fill(RadialGradient(colors: [Brand.volt.opacity(0.2), Brand.volt.opacity(0)], center: .center, startRadius: 0, endRadius: 60))
                .padding(EdgeInsets(top: -14, leading: -6, bottom: 10, trailing: -6))
                .opacity(lit ? 1 : 0)
            Canvas { context, size in draw(&context, size) }
                .overlay {
                    Canvas { context, size in drawGlow(&context, size) }
                        .opacity(lit ? 0.9 : 0.16)
                }
        }
        .animation(lit ? .linear(duration: 0.08) : .easeOut(duration: 0.6), value: lit)
        .accessibilityHidden(true)
    }

    private var dark: Bool { scheme == .dark }

    private func draw(_ context: inout GraphicsContext, _ size: CGSize) {
        context.scaleBy(x: size.width / 120, y: size.height / 86)
        let stroke = dark ? Color(white: 0.94, opacity: 0.34) : Color(red: 19 / 255, green: 19 / 255, blue: 15 / 255).opacity(0.26)
        let port = dark ? Color(white: 0.94, opacity: 0.42) : Color(red: 19 / 255, green: 19 / 255, blue: 15 / 255).opacity(0.32)
        context.fill(Path(ellipseIn: CGRect(x: 10, y: 72.9, width: 100, height: 5.2)),
                     with: .color(dark ? .black.opacity(0.55) : Color(red: 19 / 255, green: 19 / 255, blue: 15 / 255).opacity(0.14)))

        var front = Path()
        front.move(to: CGPoint(x: 8.5, y: 36))
        front.addLine(to: CGPoint(x: 111.5, y: 36))
        front.addLine(to: CGPoint(x: 111.5, y: 65))
        front.addQuadCurve(to: CGPoint(x: 102, y: 74), control: CGPoint(x: 111.5, y: 74))
        front.addLine(to: CGPoint(x: 18, y: 74))
        front.addQuadCurve(to: CGPoint(x: 8.5, y: 65), control: CGPoint(x: 8.5, y: 74))
        front.closeSubpath()
        let frontColors: [Color] = dark ? [Color(hex: 0x0E0E0D), Color(hex: 0x0C0C0B)] : [Color(hex: 0xE4E4DC), Color(hex: 0xD4D4CA)]
        context.fill(front, with: .linearGradient(Gradient(colors: frontColors), startPoint: CGPoint(x: 0, y: 36), endPoint: CGPoint(x: 0, y: 74)))
        context.stroke(front, with: .color(stroke), style: StrokeStyle(lineWidth: 1.3, lineJoin: .round))

        var top = Path()
        top.move(to: CGPoint(x: 17, y: 23))
        top.addQuadCurve(to: CGPoint(x: 26, y: 18), control: CGPoint(x: 18, y: 18))
        top.addLine(to: CGPoint(x: 94, y: 18))
        top.addQuadCurve(to: CGPoint(x: 103, y: 23), control: CGPoint(x: 102, y: 18))
        top.addLine(to: CGPoint(x: 111, y: 32))
        top.addQuadCurve(to: CGPoint(x: 107, y: 36.5), control: CGPoint(x: 113, y: 36.5))
        top.addLine(to: CGPoint(x: 13, y: 36.5))
        top.addQuadCurve(to: CGPoint(x: 9, y: 32), control: CGPoint(x: 7, y: 36.5))
        top.closeSubpath()
        let topColors: [Color] = dark ? [Color(hex: 0x232322), Color(hex: 0x232322)] : [Color(hex: 0xEDEDE7), Color(hex: 0xE0E0D8)]
        context.fill(top, with: .linearGradient(Gradient(colors: topColors), startPoint: CGPoint(x: 0, y: 18), endPoint: CGPoint(x: 0, y: 36.5)))
        context.stroke(top, with: .color(stroke), style: StrokeStyle(lineWidth: 1.3, lineJoin: .round))

        var seam = Path()
        seam.move(to: CGPoint(x: 13, y: 36))
        seam.addLine(to: CGPoint(x: 107, y: 36))
        context.stroke(seam, with: .color(dark ? Color(white: 0.94, opacity: 0.12) : Color(red: 19 / 255, green: 19 / 255, blue: 15 / 255).opacity(0.1)), lineWidth: 1)

        for x in [23.0, 31.0] {
            context.stroke(Path(roundedRect: CGRect(x: x, y: 53, width: 3.6, height: 10), cornerRadius: 1.8), with: .color(port), lineWidth: 1.1)
        }
        context.stroke(Path(ellipseIn: CGRect(x: 93.7, y: 55.7, width: 4.6, height: 4.6)), with: .color(port), lineWidth: 1.1)
        context.fill(Path(ellipseIn: CGRect(x: 85.1, y: 57.1, width: 1.8, height: 1.8)),
                     with: .color(dark ? Color(white: 0.94, opacity: 0.5) : Color(red: 19 / 255, green: 19 / 255, blue: 15 / 255).opacity(0.4)))
    }

    /// The underglow and the status light, which brighten together.
    private func drawGlow(_ context: inout GraphicsContext, _ size: CGSize) {
        context.scaleBy(x: size.width / 120, y: size.height / 86)
        let brand = Brand.volt
        var under = context
        under.translateBy(x: 60, y: 77)
        under.scaleBy(x: 1, y: 6 / 54)
        under.fill(Path(ellipseIn: CGRect(x: -54, y: -54, width: 108, height: 108)),
                   with: .radialGradient(Gradient(colors: [brand.opacity(0.55), brand.opacity(0)]), center: .zero, startRadius: 0, endRadius: 54))
        context.fill(Path(ellipseIn: CGRect(x: 81, y: 53, width: 10, height: 10)),
                     with: .radialGradient(Gradient(stops: [
                        .init(color: brand, location: 0),
                        .init(color: brand.opacity(0.8), location: 0.35),
                        .init(color: brand.opacity(0), location: 1),
                     ]), center: CGPoint(x: 86, y: 58), startRadius: 0, endRadius: 5))
    }
}

private extension Color {
    init(hex: UInt32) {
        self.init(red: Double(hex >> 16 & 0xFF) / 255, green: Double(hex >> 8 & 0xFF) / 255, blue: Double(hex & 0xFF) / 255)
    }
}
