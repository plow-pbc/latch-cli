import SwiftUI

/// Setup on Welcome, presentation only: the step footer's bar (72 points,
/// its divider and padding) showing what `AppModel.setUp` is doing, or what
/// it couldn't do and the way on. It reads only the state it's given and
/// calls back for its buttons, so it can be restyled without touching setup.
///
/// - Running: `SetupFooterText`; the footer's divider, the window's
///   full width, is the progress line.
/// - Failed: the step's failure in the middle, Quit (the app's own install)
///   or Continue (teams) in Back's place, and Try Again in the primary's.
///   latch's reason is the message's help.
struct SetupBar: View {
    var setup: AppModel.Setup
    var quit: () -> Void
    var continueWithoutTeams: () -> Void
    var tryAgain: () -> Void
    /// A snapshot's still: the progress line stopped partway across.
    var still = false

    var body: some View {
        Group {
            if let error = setup.error {
                ZStack {
                    Text(setup.step.failure)
                        .font(Brand.font(13))
                        .foregroundStyle(Brand.clay)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 272)
                        .help(ErrorCopy.sentence(error, host: nil, place: .anywhere) ?? error.details ?? "")
                    HStack {
                        Group {
                            if setup.step == .app {
                                Button("Quit", action: quit)
                            } else {
                                Button("Continue", action: continueWithoutTeams)
                            }
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(Brand.muted)
                        Spacer()
                        Button("Try Again", action: tryAgain)
                            .buttonStyle(PrimaryButtonStyle())
                            .keyboardShortcut(.defaultAction)
                    }
                }
            } else {
                SetupFooterText(line: setup.step.detail)
            }
        }
        .padding(.horizontal, 28)
        .frame(maxWidth: .infinity)
        .frame(height: OnboardingFooter.height)
        .background(Brand.bar)
        .overlay(alignment: .top) {
            // The divider; while setup runs, its progress line.
            if setup.error == nil {
                IndeterminateLine(track: Brand.line, height: 1, still: still)
            } else {
                Rectangle().fill(Brand.line).frame(height: 1)
            }
        }
    }
}

extension AppModel.SetupStep {
    /// The footer's detail for the step: `line`'s words, without its
    /// ellipsis, as the footer's design has them.
    var detail: String {
        switch self {
        case .app: "Installing the agent browser"
        case .kitchen, .plow, .tmux, .claude: "Setting up teams"
        }
    }
}

/// Setup's running text: "Getting Plow ready…" and the step's detail
/// (`SetupStep.detail`), laid out by `layout` alone.
struct SetupFooterText: View {
    enum Layout { case split, leading, center, trailing }

    var line: String
    /// Split: the label where Back would be, the line where Get started
    /// will be. The others keep both together on one side, or centred.
    var layout = Layout.split

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            if layout == .trailing || layout == .center { Spacer(minLength: 0) }
            Text("Getting Plow ready…").fontWeight(.semibold)
            if layout == .split { Spacer(minLength: 0) }
            Text(line)
            if layout == .leading || layout == .center { Spacer(minLength: 0) }
        }
        .font(.system(size: 13))
        .foregroundStyle(Brand.muted)
        .accessibilityElement(children: .combine)
    }
}

/// The footer's divider as an indeterminate progress line: a third of the
/// window's width, in the brand accent, sweeps in from the left edge and out
/// at the right, again and again. Setup reports its step, not how far
/// along it is, so the line has no value to fill to. Still, at the left,
/// under Reduce Motion.
struct IndeterminateLine: View {
    var track: Color
    var height: CGFloat
    var still = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion || still)) { context in
            GeometryReader { proxy in
                let width = proxy.size.width / 3
                // 1.6 seconds a sweep, eased in and out.
                let t = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
                let eased = still ? 0.4 : 0.5 - cos(t * .pi) / 2
                Rectangle().fill(track)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(Brand.volt)
                            .frame(width: width)
                            .offset(x: reduceMotion ? 0 : -width + (proxy.size.width + width) * eased)
                    }
                    .clipped()
            }
        }
        .frame(height: height)
        .accessibilityLabel("Setup progress")
    }
}
