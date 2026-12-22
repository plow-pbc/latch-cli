import AppKit
@preconcurrency import SwiftTerm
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
    private var process: LocalProcess!
    var ended: (Int32?) -> Void = { _ in }

    init(_ command: TerminalCommand) {
        super.init(frame: CGRect(x: 0, y: 0, width: 640, height: 400), font: .monospacedSystemFont(ofSize: 12, weight: .regular))
        terminalDelegate = self
        process = LocalProcess(delegate: self)
        // Option types the layout's own characters (é, @, |), as Terminal does.
        optionAsMetaKey = false
        // Dark in either appearance: programs' colors assume it.
        nativeBackgroundColor = NSColor(srgbRed: 0.09, green: 0.09, blue: 0.10, alpha: 1)
        nativeForegroundColor = NSColor(srgbRed: 0.90, green: 0.90, blue: 0.90, alpha: 1)
        caretColor = .systemBlue
        installColors(Self.palette)
        var environment = command.environment
        environment["TERM"] = "xterm-256color"
        environment["COLORTERM"] = "truecolor"
        environment["LANG"] = environment["LANG"] ?? "en_US.UTF-8"
        process.startProcess(executable: command.program.path, args: command.arguments, environment: environment.map { "\($0)=\($1)" })
    }

    /// The 16 ANSI colors, readable on the dark background: SwiftTerm's blue,
    /// which links take, isn't.
    private static let palette = [
        0x1D1F21, 0xE06C75, 0x8CC570, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xD0D0D0,
        0x7F848E, 0xFF7B86, 0xA5E075, 0xF0D399, 0x7CC3FF, 0xDE8CF2, 0x6AD1DE, 0xFFFFFF,
    ].map { rgb in
        SwiftTerm.Color(red: UInt16(rgb >> 16 & 0xFF) * 257, green: UInt16(rgb >> 8 & 0xFF) * 257, blue: UInt16(rgb & 0xFF) * 257)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    /// Ends the program; of a team, that only detaches from its session.
    func stop() {
        ended = { _ in }
        process.terminate()
    }

    /// Keys SwiftTerm sends plain or drops, which its `keyDown` (not open to
    /// overriding) never offers: caught on their way in.
    private var keys: Any?

    /// Shift-Return is a new line, as Claude reads Escape then Return (tmux
    /// passes a plain Return for both); Option with an arrow or Delete goes
    /// by words.
    private static func bytes(for event: NSEvent) -> [UInt8]? {
        switch (event.keyCode, event.modifierFlags.intersection([.shift, .control, .option, .command])) {
        case (36, .shift): [0x1B, 0x0D]
        case (123, .option): [0x1B, UInt8(ascii: "b")]
        case (124, .option): [0x1B, UInt8(ascii: "f")]
        case (51, .option): [0x1B, 0x7F]
        default: nil
        }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        keys.map(NSEvent.removeMonitor)
        keys = nil
        guard let window else { return }
        window.makeFirstResponder(self)
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.window === self.window, self.window?.firstResponder === self, !hasMarkedText(),
                  let bytes = Self.bytes(for: event) else { return event }
            process.send(data: bytes[...])
            return nil
        }
    }
}

extension ProcessTerminal: @preconcurrency TerminalViewDelegate {
    func send(source: TerminalView, data: ArraySlice<UInt8>) { process.send(data: data) }
    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        guard process?.running == true else { return }
        var size = getWindowSize()
        _ = PseudoTerminalHelpers.setWinSize(masterPtyDescriptor: process.childfd, windowSize: &size)
    }
    func clipboardCopy(source: TerminalView, content: Data) {
        guard let text = String(data: content, encoding: .utf8) else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
    func clipboardRead(source: TerminalView) -> Data? { nil }
    /// Web links only: what a session prints can't open a file or an app.
    func requestOpenLink(source: TerminalView, link: String, params: [String: String]) {
        guard let url = URL(string: link), ["https", "http"].contains(url.scheme?.lowercased()) else { return }
        NSWorkspace.shared.open(url)
    }
    func setTerminalTitle(source: TerminalView, title: String) {}
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}
    func scrolled(source: TerminalView, position: Double) {}
    func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
}

extension ProcessTerminal: @preconcurrency LocalProcessDelegate {
    func processTerminated(_ source: LocalProcess, exitCode: Int32?) { ended(exitCode) }
    func dataReceived(slice: ArraySlice<UInt8>) { feed(byteArray: slice) }
    func getWindowSize() -> winsize {
        let terminal = getTerminal()
        return winsize(ws_row: UInt16(terminal.rows), ws_col: UInt16(terminal.cols), ws_xpixel: 0, ws_ypixel: 0)
    }
}

/// `ProcessTerminal` in SwiftUI.
struct TerminalScreen: NSViewRepresentable {
    let command: TerminalCommand
    var ended: (Int32?) -> Void

    func makeNSView(context: Context) -> ProcessTerminal {
        let view = ProcessTerminal(command)
        view.ended = ended
        return view
    }
    func updateNSView(_ view: ProcessTerminal, context: Context) { view.ended = ended }
    static func dismantleNSView(_ view: ProcessTerminal, coordinator: ()) { view.stop() }
}

/// A team's live session, as `kitchen attach` shows it in Terminal. When it
/// ends (the team stopped, its lead exited, or Ctrl-b d), it says so, and
/// Reconnect attaches again while there's a session to show.
struct TeamTerminal: View {
    let team: Team
    @Environment(AppModel.self) private var app
    @State private var attempt = 0
    @State private var ended = false

    var body: some View {
        Group {
            switch Result(catching: { try app.kitchen?.attach(team) }) {
            case let .success(command?):
                TerminalScreen(command: command) { _ in
                    ended = true
                    Task { await app.refreshTeams() }
                }
                .id(attempt)
                .padding(6)
                .background(Color(red: 0.09, green: 0.09, blue: 0.10))
                .overlay {
                    if ended {
                        VStack(spacing: 10) {
                            Text("\(team.name)'s session closed here").font(.headline)
                            Text("If the team is still running, it keeps working.").foregroundStyle(.secondary)
                            Button("Reconnect") { (ended, attempt) = (false, attempt + 1) }.buttonStyle(.borderedProminent)
                        }
                        .padding(24)
                        .background(.regularMaterial, in: .rect(cornerRadius: 12))
                    }
                }
            case .success(nil): Color.clear
            case let .failure(error): ErrorText(error: .from(error)).padding()
            }
        }
        .accessibilityLabel("\(team.name)'s terminal")
    }
}

/// Claude's sign-in in the app: its browser opens as in Terminal, and a code
/// the browser shows can be pasted here.
struct ClaudeSignInTerminal: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Sign in to Claude").font(.headline)
            if let command = try? app.kitchen?.signInCommand() {
                TerminalScreen(command: command) { _ in
                    Task { _ = await app.teamNeeds(); dismiss() }
                }
                .padding(6)
                .background(Color(red: 0.09, green: 0.09, blue: 0.10))
            }
            HStack { Spacer(); Button("Cancel", role: .cancel) { dismiss() } }
        }
        .padding(20)
        .frame(width: 720, height: 420)
    }
}
