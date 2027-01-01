import AppKit
import SwiftTerm
import SwiftUI

/// A program to show in a terminal of the app's own.
nonisolated struct TerminalCommand: Equatable, Sendable {
    var program: URL
    var arguments: [String]
    var environment: [String: String]
}

/// A terminal running one program, until the program exits or the view goes.
/// SwiftTerm's own `LocalProcessTerminalView` also hands the clipboard to any
/// program that asks for it (OSC 52), so this joins the two halves itself.
final class ProcessTerminal: TerminalView {
    private(set) var process: LocalProcess!
    var ended: () -> Void = {}
    /// Called once it has gone from its window, and not to show elsewhere.
    var left: (() -> Void)?
    /// Where text the program copies goes, while this has the keyboard.
    var pasteboard = NSPasteboard.general
    private var keys: Any?
    /// To take the keyboard once it's in a window.
    private var wantsKeys = false
    /// Drops the repeats of a key still held from before it had the keyboard.
    private var dropsRepeats = false
    private let began = Date.now
    private var lastSaid = Date.now

    init(_ command: TerminalCommand) {
        super.init(frame: CGRect(x: 0, y: 0, width: 640, height: 400), font: .monospacedSystemFont(ofSize: 12, weight: .regular))
        terminalDelegate = self
        process = LocalProcess(delegate: self, dispatchQueue: .main)
        // Option types the layout's own characters (é, @, |), as in Terminal,
        // but with Delete still takes a word.
        optionAsMetaKey = false
        optionAsMetaKeyForFunctionalKeys = true
        // A program may pick its colors for the other look, as Claude does
        // where its theme is set: text too close to its background is moved
        // until it reads.
        minimumContrastRatio = 4.5
        caretColor = .systemBlue
        selectedTextBackgroundColor = .selectedTextBackgroundColor
        selectedTextForegroundColor = .selectedTextColor
        takeLook()
        // tmux won't attach from what it takes for one of its own panes.
        var environment = command.environment.filter { $0.key != "TMUX" }
        environment.merge(["TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": environment["LANG"] ?? "en_US.UTF-8"]) { $1 }
        process.startProcess(executable: command.program.path, args: command.arguments, environment: environment.map { "\($0)=\($1)" }, currentDirectory: environment["HOME"])
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    static let background = NSColor(name: nil) { $0.isDark ? NSColor(srgbRed: 0.09, green: 0.09, blue: 0.10, alpha: 1) : .white }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        takeLook()
    }

    /// Takes the Mac's light or dark look, and tells a program that asked to
    /// hear of it, which can then ask for the new background.
    private func takeLook() {
        let dark = effectiveAppearance.isDark
        effectiveAppearance.performAsCurrentDrawingAppearance {
            nativeBackgroundColor = Self.background
            nativeForegroundColor = NSColor(white: dark ? 0.90 : 0.12, alpha: 1)
        }
        installColors(dark ? Self.darkPalette : Self.lightPalette)
        updateColorScheme(dark ? .dark : .light)
    }

    /// The 16 ANSI colors, readable on each background: SwiftTerm's blue,
    /// which links take, isn't on the dark one, nor its yellow on white.
    private static let darkPalette = colors([
        0x1D1F21, 0xE06C75, 0x8CC570, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xD0D0D0,
        0x7F848E, 0xFF7B86, 0xA5E075, 0xF0D399, 0x7CC3FF, 0xDE8CF2, 0x6AD1DE, 0xFFFFFF,
    ])
    private static let lightPalette = colors([
        0x1D1F21, 0xB3261E, 0x2B7016, 0x855900, 0x1A5FB4, 0x8E2FA8, 0x0B6E7A, 0x55595F,
        0x6B7078, 0xCC2F39, 0x357F1D, 0x946300, 0x2470CC, 0xA23CBD, 0x0F7C89, 0x3A3D42,
    ])

    private static func colors(_ palette: [UInt32]) -> [SwiftTerm.Color] {
        palette.map { rgb in
            let red = UInt16(rgb >> 16 & 0xFF), green = UInt16(rgb >> 8 & 0xFF), blue = UInt16(rgb & 0xFF)
            return SwiftTerm.Color(red: red * 257, green: green * 257, blue: blue * 257)
        }
    }

    /// Ends the program; of a team, that only detaches from its session.
    func stop() {
        ended = {}
        process.terminate()
    }

    /// Hangs up on everything it runs, as closing a Terminal window does.
    func hangUp() {
        ended = {}
        let group = process.shellPid
        // 0 would be the app's own group.
        if group > 0 { kill(-group, SIGHUP) }
    }

    /// Whether what it runs may be asking something: it's quiet, as work with
    /// a spinner never is, or has gone on too long.
    var mayAsk: Bool { lastSaid.timeIntervalSinceNow < -4 || began.timeIntervalSinceNow < -60 }

    /// Only a click or `takeKeys` gives it the keyboard: neither its window
    /// opening nor Tab may leave the next key going to a live agent.
    override var canBecomeKeyView: Bool { false }

    func takeKeys() {
        (wantsKeys, dropsRepeats) = (window == nil, true)
        window?.makeFirstResponder(self)
    }

    /// Moved from setup's view to its team's, it keeps the keyboard.
    override func viewWillMove(toWindow new: NSWindow?) {
        if new == nil, window?.firstResponder === self { wantsKeys = true }
        super.viewWillMove(toWindow: new)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        keys.map(NSEvent.removeMonitor)
        keys = nil
        NotificationCenter.default.removeObserver(self, name: NSWindow.didBecomeKeyNotification, object: nil)
        guard let window else {
            // Moved to another row, it may be a moment before it's in the window again.
            Task { try? await Task.sleep(for: .milliseconds(500)); if self.window == nil { wantsKeys = false; left?() } }
            return
        }
        NotificationCenter.default.addObserver(self, selector: #selector(takeSize), name: NSWindow.didBecomeKeyNotification, object: window)
        // SwiftTerm's `keyDown` isn't open to overriding, so keys are caught
        // on their way in.
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.window === self.window else { return event }
            return screened(event)
        }
        if wantsKeys { takeKeys() }
    }

    /// `event`, unless it's taken care of here.
    func screened(_ event: NSEvent) -> NSEvent? {
        guard window?.firstResponder === self else { return event }
        if dropsRepeats, event.isARepeat { return nil }
        dropsRepeats = false
        // Shift-Return is a new line, as Claude reads Escape then Return;
        // SwiftTerm sends a plain Return.
        guard !hasMarkedText(), event.keyCode == 36, event.modifierFlags.intersection([.shift, .control, .option, .command]) == .shift else { return event }
        process.send(data: [0x1B, 0x0D])
        return nil
    }

    /// tmux sizes a session shown in several terminals for the one last used,
    /// cutting it off in a smaller one. Being told its size changed counts as
    /// use, so coming back fits it again. tmux may be setup's child: all are told.
    @objc private func takeSize() {
        let pid = process.shellPid
        if pid > 0 { kill(-pid, SIGWINCH) }
    }
}

extension ProcessTerminal: TerminalViewDelegate {
    func send(source: TerminalView, data: ArraySlice<UInt8>) { process.send(data: data) }
    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        var size = getWindowSize()
        process?.updateWindowSize(&size)
    }
    func clipboardCopy(source: TerminalView, content: Data) {
        guard window?.isKeyWindow == true, window?.firstResponder === self, let text = String(data: content, encoding: .utf8) else { return }
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }
    func clipboardRead(source: TerminalView) -> Data? { nil }
    /// Web links only: what a session prints can't open a file or an app.
    /// SwiftTerm blocks a misleading one, and says so.
    func requestOpenLink(source: TerminalView, request: TerminalLinkRequest) {
        guard ["https", "http"].contains(URL(string: request.link)?.scheme?.lowercased()) else { return }
        request.openDefault()
    }
    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func scrolled(source: TerminalView, position: Double) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
}

/// Called on the main queue, which its `process` is given.
extension ProcessTerminal: @preconcurrency LocalProcessDelegate {
    func processTerminated(_ source: LocalProcess, exitCode: Int32?) {
        // Return then goes to Reconnect.
        if window?.firstResponder === self { window?.makeFirstResponder(nil) }
        ended()
    }
    func processFailedToStart(_ source: LocalProcess, error: LocalProcessError) { ended() }
    func dataReceived(slice: ArraySlice<UInt8>) {
        lastSaid = .now
        feed(byteArray: slice)
    }
    func getWindowSize() -> winsize {
        winsize(ws_row: UInt16(terminalDimensions.rows), ws_col: UInt16(terminalDimensions.cols), ws_xpixel: 0, ws_ypixel: 0)
    }
}

private extension NSAppearance {
    var isDark: Bool { bestMatch(from: [.aqua, .darkAqua]) == .darkAqua }
}

private struct TerminalScreen: NSViewRepresentable {
    let command: TerminalCommand
    var ended: () -> Void

    func makeNSView(context: Context) -> ProcessTerminal { ProcessTerminal(command) }
    func updateNSView(_ view: ProcessTerminal, context: Context) { view.ended = ended }
    static func dismantleNSView(_ view: ProcessTerminal, coordinator: ()) { view.stop() }
}

/// A team's live session, as `kitchen attach` shows it in Terminal. When it
/// ends (the team stopped, its lead exited, or Ctrl-b d), it says so, and
/// Reconnect attaches again while there's a session to show.
struct TeamTerminal: View {
    let team: Team
    let kitchen: Kitchen
    @Environment(AppModel.self) private var app
    @State private var attempt = 0
    @State private var ended = false

    var body: some View {
        switch Result(catching: { try kitchen.attach(team) }) {
        case let .success(command):
            Group {
                if let held = app.attached[team.id] {
                    HeldTerminal(terminal: held).onAppear {
                        held.ended = over
                        if !held.process.running { over() }
                    }
                } else {
                    TerminalScreen(command: command, ended: over).id(attempt)
                }
            }
            .padding(6)
            .background(Color(nsColor: ProcessTerminal.background))
            .accessibilityLabel("\(team.name)'s terminal")
            .overlay {
                if ended {
                    VStack(spacing: 10) {
                        Text("Disconnected from \(team.name)").font(.headline)
                        Button("Reconnect") {
                            app.attached[team.id] = nil
                            (ended, attempt) = (false, attempt + 1)
                        }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                    }
                    .padding(24)
                    .background(.regularMaterial, in: .rect(cornerRadius: 12))
                }
            }
        case let .failure(error): ErrorText(error: .from(error)).padding().frame(maxHeight: .infinity)
        }
    }

    private func over() {
        ended = true
        Task { await app.refreshTeams(keeping: true) }
    }
}
