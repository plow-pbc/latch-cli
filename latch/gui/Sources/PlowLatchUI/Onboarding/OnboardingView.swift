import SwiftUI

/// The onboarding window: one fixed shell, a screen per step, and a footer
/// with Back, progress dots and the step's primary action.
struct OnboardingView: View {
    @Environment(AppModel.self) private var app
    /// A still of the flow, for snapshots: its Welcome at a fixed moment.
    var entranceTime: Double?
    /// The hidden title bar's height, which the window's content runs under.
    /// Read from AppKit at once, so the window's first frame is its size;
    /// the view's own inset, once laid out, keeps it right.
    @State private var titleBar = NSWindow.frameRect(forContentRect: .zero, styleMask: .titled).height

    var body: some View {
        ZStack {
            Brand.content.ignoresSafeArea()
            if let flow = app.onboarding {
                // While setup runs, every step waits behind Welcome.
                let step = app.loading == nil ? flow.step : .welcome
                VStack(spacing: 0) {
                    screen(flow, step)
                        .id(step)
                        .transition(.opacity.combined(with: .offset(y: 6)))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .latchAnimation(Brand.stepChange, value: step)
                    if step != .welcome {
                        OnboardingFooter(flow: flow)
                    }
                }
                // Laid out from the window's top: the title bar is hidden.
                .ignoresSafeArea()
            }
        }
        .overlay { Grain().ignoresSafeArea() }
        // The window is this size in all, its hidden title bar included:
        // the title bar's inset sits inside it, not on top of it, so the
        // footer ends at the window's bottom edge.
        .frame(width: Brand.windowSize.width, height: Brand.windowSize.height - titleBar)
        .onGeometryChange(for: CGFloat.self) { $0.safeAreaInsets.top } action: { titleBar = $0 }
        .foregroundStyle(Brand.text)
        .tint(Brand.volt)
        .task { await app.resumeOnboarding() }
        .onDisappear { app.onboarding?.stopWork() }
    }

    @ViewBuilder private func screen(_ flow: Onboarding, _ step: Step) -> some View {
        switch step {
        case .welcome: WelcomeView(flow: flow, time: entranceTime)
        case .login: LoginView(flow: flow)
        case .privacy: PrivacyView(flow: flow)
        case .gatekeeper: GatekeeperView(flow: flow)
        case .access: GrantAccessView(flow: flow)
        case .start: StartView(flow: flow)
        }
    }
}

/// Steps 2–6: the headline at a fixed height, the subhead under it, then
/// the body, top-aligned at least 40 points lower, scrolling within its
/// region when tall; the header and the footer stay put.
struct StepPage<Content: View, Bottom: View>: View {
    var title: String
    var lead: String
    /// False hides the subhead but keeps its room.
    var leadShown = true
    /// The subhead wraps at the headline's width, not the page's.
    var leadFitsHeadline = false
    /// The body's side insets.
    var inset: CGFloat
    /// Room under the body, above `bottom` or the footer.
    var bottomGap: CGFloat = 40
    @ViewBuilder var content: Content
    /// Pinned under the body, above the footer: Privacy's banner.
    @ViewBuilder var bottom: Bottom

    var body: some View {
        VStack(spacing: 0) {
            StepHeader(fitsHeadline: leadFitsHeadline) {
                Text(title)
                    .font(Brand.headline)
                    .tracking(-0.3)
                    .lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                Text(lead)
                    .font(Brand.lead)
                    .lineSpacing(2)
                    .foregroundStyle(Brand.muted)
                    .multilineTextAlignment(.center)
                    .opacity(leadShown ? 1 : 0)
                    .accessibilityHidden(!leadShown)
            }
            .frame(width: Brand.windowSize.width - 56)
            .padding(.top, Brand.headerTop)
            ScrollView(.vertical) {
                content
                    .frame(maxWidth: .infinity, alignment: .top)
                    .padding(.horizontal, inset)
            }
            .scrollIndicators(.never)
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: .infinity)
            .padding(.top, 40)
            .padding(.bottom, bottomGap)
            bottom
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }
}

extension StepPage where Bottom == EmptyView {
    init(title: String, lead: String, leadShown: Bool = true, leadFitsHeadline: Bool = false, inset: CGFloat,
         @ViewBuilder content: () -> Content) {
        self.init(title: title, lead: lead, leadShown: leadShown, leadFitsHeadline: leadFitsHeadline, inset: inset,
                  content: content, bottom: { EmptyView() })
    }
}

/// The headline, and 12 points under it the subhead: as wide as the page,
/// or, with `fitsHeadline`, wrapped at the headline's own width.
private struct StepHeader: Layout {
    var fitsHeadline: Bool
    private let gap: CGFloat = 12

    private func width(_ proposal: ProposedViewSize, _ subviews: Subviews) -> CGFloat {
        let page = proposal.width ?? subviews[0].sizeThatFits(.unspecified).width
        return fitsHeadline ? min(page, subviews[0].sizeThatFits(.unspecified).width) : page
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = width(proposal, subviews)
        let heights = subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)).height }
        return CGSize(width: proposal.width ?? width, height: heights.reduce(gap, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let width = width(ProposedViewSize(width: bounds.width, height: nil), subviews)
        var y = bounds.minY
        for subview in subviews {
            let size = ProposedViewSize(width: width, height: nil)
            subview.place(at: CGPoint(x: bounds.midX, y: y), anchor: .top, proposal: size)
            y += subview.sizeThatFits(size).height + gap
        }
    }
}

/// A grouped block of rows on a screen.
struct Panel<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(spacing: 0) { content }
            .background(Brand.panelFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Brand.panelStroke))
    }
}

/// Back, the progress dots, centered on their own, and the step's primary
/// action.
struct OnboardingFooter: View {
    static let height: CGFloat = 72
    var flow: Onboarding

    var body: some View {
        ZStack {
            dots
            HStack {
                Button("Back") { flow.back() }
                    .buttonStyle(.plain)
                    .foregroundStyle(Brand.muted)
                    .disabled(flow.busy)
                Spacer()
                // While sign-in moves on by itself, nothing to press.
                if !flow.advancing {
                    OnboardingPrimaryButton(flow: flow).disabled(!flow.primaryEnabled)
                }
            }
        }
        .padding(.horizontal, 28)
        .frame(height: Self.height)
        .background(Brand.bar)
        .overlay(alignment: .top) { Rectangle().fill(Brand.line).frame(height: 1) }
    }

    /// One dot for each screen from Sign in to Keep Plow ready.
    private var dots: some View {
        let steps = Array(Step.allCases.dropFirst())
        let current = steps.firstIndex(of: flow.step) ?? steps.count
        return HStack(spacing: 8) {
            ForEach(steps.indices, id: \.self) { index in
                Circle()
                    .fill(index == current ? Brand.volt : index < current ? Brand.volt.mix(with: Brand.bar, by: 0.3) : Brand.futureDot)
                    .frame(width: 6, height: 6)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Step \(min(current + 1, steps.count)) of \(steps.count)")
    }
}

/// The step's primary action, on Welcome and in the footer.
struct OnboardingPrimaryButton: View {
    var flow: Onboarding

    var body: some View {
        Button { flow.primary() } label: {
            HStack(spacing: 8) {
                Text(flow.primaryTitle)
                if flow.starting {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                } else if flow.step != .start {
                    PhosphorIcon(.arrowRight, size: 14)
                }
            }
        }
        .buttonStyle(PrimaryButtonStyle())
        .keyboardShortcut(.defaultAction)
    }
}

/// The old app's film grain over the whole dark window: fine noise, screened
/// on at 5%.
private struct Grain: View {
    @Environment(\.colorScheme) private var colorScheme

    /// 180 × 180 pixels of grey noise, made once.
    private static let tile: CGImage? = {
        let side = 180
        var generator = SystemRandomNumberGenerator()
        let pixels = (0..<side * side).map { _ in UInt8.random(in: 0...255, using: &generator) }
        guard let provider = CGDataProvider(data: Data(pixels) as CFData) else { return nil }
        return CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: side,
                       space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGBitmapInfo(rawValue: 0),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }()

    var body: some View {
        if colorScheme == .dark, let tile = Self.tile {
            Image(decorative: tile, scale: 2)
                .resizable(resizingMode: .tile)
                .blendMode(.screen)
                .opacity(0.05)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
    }
}
