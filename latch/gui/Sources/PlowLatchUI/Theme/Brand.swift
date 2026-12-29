import AppKit
import SwiftUI

/// The onboarding window's look, in both appearances: dark (a warm
/// near-black window, off-white text, the volt accent) and light (chalk,
/// with grove). Views use these names, never literal colours.
enum Brand {
    // Dark values are the running old app's, as sampled for v9
    // (gatekeeper-faithful.md): the window's body, its footer bar, text, and
    // the text's muted (48%) and border (8%) strengths. Light is chalk.
    static let content = Color(light: 0xFAFAF8, dark: 0x0C0C0B)
    /// The footer bar.
    static let bar = Color(light: 0xFAFAF8, dark: 0x0E0E0D)
    static let text = Color(light: 0x161614, dark: 0xF0F0E8)
    static let muted = Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.56, darkOpacity: 0.48)
    static let line = Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.1, darkOpacity: 0.08)
    /// Fields and grouped rows: the old app's surface (4.5%) and the
    /// stronger border its fields have (14%).
    static let surface = Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.045)
    static let fieldBorder = Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.16, darkOpacity: 0.14)
    /// Neutral fills (status pills, the Full Disk Access bar, neutral
    /// buttons, wells): the surface in light, and in dark one subtle
    /// secondary token, which outlines neutral cards too.
    static let secondaryFill = Color(light: 0x161614, dark: 0x2A2A28, opacity: 0.045, darkOpacity: 1)
    /// A neutral card's or panel's outline: the native divider (20%) in
    /// light, the secondary token in dark.
    static let cardStroke = Color(light: 0x161614, dark: 0x2A2A28, opacity: 0.2, darkOpacity: 1)
    /// A grouped panel's fill (Keep Plow ready's switches): a faint wash of
    /// the text over the window, as the main cards.
    static let panelFill = Color(light: 0x161614, dark: 0xF0F0E8, opacity: 0.045)
    /// A grouped panel's outline: the line in light, the secondary token in
    /// dark.
    static let panelStroke = Color(light: 0x161614, dark: 0x2A2A28, opacity: 0.1, darkOpacity: 1)
    /// Small marks: future progress dots and the Privacy icon squares.
    static let accentGray = Color(light: 0x161614, dark: 0x626260, opacity: 0.045, darkOpacity: 1)
    static let futureDot = Color(light: 0x161614, dark: 0x626260, opacity: 0.1, darkOpacity: 1)
    /// The brand accent, for text, marks and fills alike: grove on light,
    /// volt on dark.
    static let volt = Color(light: 0x5E7A5E, dark: 0xD5EF8A)
    /// Text and marks on a brand fill.
    static let onPrimary = Color(light: 0xFFFFFF, dark: 0x01000A)
    static let amber = Color(light: 0x9A5B00, dark: 0xFEBC2E)
    static let clay = Color(light: 0xA14A2B, dark: 0xD89478)

    /// System type at weight 650, between semibold and bold.
    static func font(_ size: CGFloat, weight: Double = 0.35) -> Font {
        Font(NSFont.systemFont(ofSize: size, weight: NSFont.Weight(rawValue: weight)))
    }

    /// Steps 2–6: the 30-point headline and the 15-point subhead.
    static let headline = font(30)
    static let lead = Font.system(size: 15)
    static let code = Font(NSFont.monospacedSystemFont(ofSize: 16, weight: NSFont.Weight(rawValue: 0.35)))

    /// The onboarding window's size, its hidden title bar's 32 points
    /// included.
    static let windowSize = CGSize(width: 600, height: 752)
    /// Where every step's headline starts, from the window's top.
    static let headerTop: CGFloat = 84
    /// The welcome mark's height.
    static let markHeight: CGFloat = 260
    /// A screen change: fade in while rising a little.
    static let stepChange = Animation.easeOut(duration: 0.18)
}

extension Color {
    /// One colour for each appearance, from 0xRRGGBB.
    init(light: UInt32, dark: UInt32, opacity: Double = 1, darkOpacity: Double? = nil) {
        func rgb(_ hex: UInt32, _ alpha: Double) -> NSColor {
            NSColor(srgbRed: Double(hex >> 16 & 0xFF) / 255, green: Double(hex >> 8 & 0xFF) / 255,
                    blue: Double(hex & 0xFF) / 255, alpha: alpha)
        }
        self.init(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? rgb(dark, darkOpacity ?? opacity) : rgb(light, opacity)
        })
    }
}

/// The primary button: a filled capsule in the brand colour.
struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(Brand.font(13))
            .foregroundStyle(Brand.onPrimary)
            .padding(.horizontal, 18)
            .frame(minHeight: 34)
            .background(Brand.volt.mix(with: Brand.content, by: isEnabled ? 0 : 0.6), in: Capsule())
            .brightness(configuration.isPressed ? -0.06 : 0)
    }
}

/// An outlined brand button in a card: Connect Google, Add account, Open
/// System Settings; `filled` gives it the window's own fill (Grant access,
/// inside the Full Disk Access bar).
struct OutlineButtonStyle: ButtonStyle {
    var filled = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var colorScheme
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
        let fill: Color = !filled ? .clear : colorScheme == .dark ? (hovered ? Color(light: 0xFFFFFF, dark: 0x161615) : Brand.content) : .white
        return configuration.label
            .font(Brand.font(13))
            .foregroundStyle(Brand.volt)
            .padding(.vertical, 5)
            .padding(.horizontal, 14)
            .frame(minHeight: 30)
            .background(fill, in: shape)
            .overlay(shape.strokeBorder(Brand.volt))
            .contentShape(shape)
            .opacity(isEnabled ? 1 : 0.5)
            .brightness(configuration.isPressed ? -0.04 : 0)
            .onHover { hovered = $0 }
            .fixedSize()
    }
}

extension View {
    /// Animates `value`'s changes, or not at all under Reduce Motion.
    func latchAnimation<V: Equatable>(_ animation: Animation, value: V) -> some View {
        modifier(ReducibleAnimation(animation: animation, value: value))
    }
}

private struct ReducibleAnimation<V: Equatable>: ViewModifier {
    var animation: Animation
    var value: V
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content.animation(reduceMotion ? nil : animation, value: value)
    }
}
