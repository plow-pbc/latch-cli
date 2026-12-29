import SwiftUI

/// Setup on Welcome, presentation only: the step footer's bar (72 points,
/// its divider and padding) showing what `AppModel.setUp` is doing, or what
/// it couldn't do and the way on. It reads only the state it's given and
/// calls back for its buttons, so it can be restyled without touching setup.
///
/// - Running: `SetupFooterText`; the footer's divider, the window's
///   full width, is the progress line, filled as far as a download of known
///   size has got.
/// - Failed: the step's failure in the middle, over its reason as
///   `ErrorText` says it (one line, with Details for latch's own words);
///   Quit (the app's own install) or Continue (teams) in Back's place, and
///   Try Again in the primary's.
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
                let reason = Self.reason(error)
                ZStack {
                    VStack(spacing: 3) {
                        Text(setup.step.failure)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(Brand.clay)
                        if let line = reason.line {
                            SetupReasonLine(reason: reason, line: line)
                                .font(.system(size: 12))
                                .foregroundStyle(Brand.muted)
                        } else if let more = reason.more {
                            SetupDetails(details: more)
                                .font(.system(size: 12))
                                .foregroundStyle(Brand.muted)
                        }
                    }
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 312)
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
                SetupFooterText(line: setup.step.detail, amount: setup.download?.amount)
            }
        }
        .padding(.horizontal, 28)
        .frame(maxWidth: .infinity)
        .frame(height: OnboardingFooter.height)
        .background(Brand.bar)
        .onChange(of: setup.error != nil) { _, failed in
            if failed { AccessibilityNotification.Announcement(setup.step.failure).post() }
        }
        .overlay(alignment: .top) {
            // The divider; while setup runs, its progress line.
            if setup.error == nil {
                ProgressLine(track: Brand.line, height: 1, download: setup.download, still: still)
            } else {
                Rectangle().fill(Brand.line).frame(height: 1)
            }
        }
    }
}

/// A failed step's reason, for the bar: a short line that leads with what
/// to do, and the rest (the app's full sentence, latch's own words) for
/// Details.
nonisolated struct SetupReason: Equatable {
    /// The bar's one line; nil when the app has nothing to say.
    var line: String?
    /// What Details opens; nil when the line already says it all.
    var more: String?
}

extension SetupBar {
    /// The bar's short lines, by latch's error code. Others show the app's
    /// sentence, cut to one line.
    nonisolated static let shortLines = [
        "releases_unreachable": "Check your internet connection and try again.",
        "plow_unreachable": "Plow can’t be reached. Check your connection.",
    ]

    /// A failure's reason as `ErrorText` says it under a title that
    /// already says what failed, with curly apostrophes: the short line,
    /// and Details whenever the line isn't the whole of it.
    nonisolated static func reason(_ error: LatchError) -> SetupReason {
        let sentence = ErrorCopy.sentence(error)?.replacingOccurrences(of: "'", with: "’")
        let words = error.details.flatMap { $0.isEmpty ? nil : $0 }
        let line = error.code.flatMap { shortLines[$0] } ?? sentence
        let rest = [line == sentence ? nil : sentence, words].compactMap { $0 }
        return SetupReason(line: line, more: rest.isEmpty ? nil : rest.joined(separator: "\n\n"))
    }
}

/// The reason's line, then Details when there is more, or when the line
/// is cut to fit, so the rest is never out of reach.
struct SetupReasonLine: View {
    var reason: SetupReason
    var line: String

    var body: some View {
        if let more = reason.more {
            cut(more)
        } else {
            ViewThatFits(in: .horizontal) {
                Text(line).fixedSize()
                cut(line)
            }
        }
    }

    private func cut(_ more: String) -> some View {
        HStack(spacing: 6) {
            Text(line).lineLimit(1).truncationMode(.tail)
            SetupDetails(details: more)
        }
    }
}

/// "Details" as a text button, opening latch's own words as `ErrorDetails`
/// shows them; the 72-point bar has no room to expand in place.
struct SetupDetails: View {
    var details: String
    @State private var open = false
    @State private var hovering = false

    var body: some View {
        Button("Details") { open.toggle() }
            .buttonStyle(.plain)
            .underline(hovering)
            .onHover { hovering = $0 }
            .popover(isPresented: $open, arrowEdge: .top) {
                Text(details)
                    .font(.caption)
                    .textSelection(.enabled)
                    .frame(width: 360, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(12)
            }
    }
}

/// Setup's running text: "Getting Plow ready…" where Back would be, and
/// the step's detail (`SetupStep.detail`) where Get started will be, or how
/// much has downloaded when that's known. VoiceOver reads the amount on the
/// progress line only, so it isn't read out at every change.
struct SetupFooterText: View {
    var line: String
    var amount: String?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text("Getting Plow ready…").fontWeight(.semibold)
            Spacer(minLength: 0)
            Text(amount.map { "Downloading · \($0)" } ?? line).monospacedDigit()
        }
        .font(.system(size: 13))
        .foregroundStyle(Brand.muted)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Getting Plow ready…, \(line)")
    }
}

/// The footer's divider as a progress line, in the brand accent. With a
/// download of known size it fills from the left as far as that has got.
/// Otherwise setup reports only its step, and a third of the window's width
/// sweeps in from the left edge and out at the right, again and again; still,
/// at the left, under Reduce Motion.
struct ProgressLine: View {
    var track: Color
    var height: CGFloat
    var download: Download?
    var still = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        TimelineView(.animation(paused: reduceMotion || still || download != nil)) { context in
            GeometryReader { proxy in
                let width = proxy.size.width * (download?.fraction ?? 1 / 3)
                // 1.6 seconds a sweep, eased in and out.
                let t = context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.6) / 1.6
                let eased = still ? 0.4 : 0.5 - cos(t * .pi) / 2
                Rectangle().fill(track)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(Brand.volt)
                            .frame(width: width)
                            .offset(x: reduceMotion || download != nil ? 0 : -width + (proxy.size.width + width) * eased)
                    }
                    .clipped()
            }
        }
        .frame(height: height)
        .accessibilityElement()
        .accessibilityLabel("Setup progress")
        .accessibilityValue(download.map { "Downloading, \($0.amount)" } ?? "In progress")
        .accessibilityAddTraits(.updatesFrequently)
    }
}
