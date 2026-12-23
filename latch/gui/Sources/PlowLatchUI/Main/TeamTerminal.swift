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
    /// Where text the program copies goes.
    var pasteboard = NSPasteboard.general
    private var events: Any?
    private var command: TerminalCommand
    /// Whether the session is fitted to this terminal as to any other's.
    private var takesSize = false

    /// The `tmux` that kitchen finds first on its PATH here. It attaches as a
    /// client whose size tmux ignores while another is attached, or, given
    /// that client's terminal in `PLOW_TAKES_SIZE`, has its size count.
    private static let tmux = #"""
        #!/bin/sh
        PATH=${PATH#*:}
        case " $* " in *" attach-session "*)
          [ "$PLOW_TAKES_SIZE" ] && exec tmux "$1" "$2" refresh-client -t "$PLOW_TAKES_SIZE" -f '!ignore-size'
          set -- "$@" -f ignore-size
        esac
        exec tmux "$@"
        """#

    init(_ command: TerminalCommand) {
        self.command = command
        super.init(frame: CGRect(x: 0, y: 0, width: 640, height: 400), font: .monospacedSystemFont(ofSize: 12, weight: .regular))
        terminalDelegate = self
        process = LocalProcess(delegate: self, dispatchQueue: .main)
        // Option types the layout's own characters (é, @, |), as in Terminal,
        // but with Delete still takes a word.
        optionAsMetaKey = false
        optionAsMetaKeyForFunctionalKeys = true
        // Dark in either appearance: programs' colors assume it.
        nativeBackgroundColor = Self.background
        nativeForegroundColor = NSColor(srgbRed: 0.90, green: 0.90, blue: 0.90, alpha: 1)
        caretColor = .systemBlue
        installColors(Self.palette)
        // tmux won't attach from what it takes for one of its own panes.
        var environment = command.environment.filter { $0.key != "TMUX" }
        environment.merge(["TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": environment["LANG"] ?? "en_US.UTF-8",
                           "PATH": "\(Self.tools.path):\(environment["PATH"] ?? "")"]) { $1 }
        self.command.environment = environment
        Self.writeTmux()
        process.startProcess(executable: command.program.path, args: command.arguments, environment: environment.map { "\($0)=\($1)" })
    }

    private static let tools = FileManager.default.temporaryDirectory.appending(path: "plow-terminal")

    /// Written for each use, as macOS clears old temporary files. Without it
    /// kitchen finds the real tmux, and the terminal still works.
    private static func writeTmux() {
        let file = tools.appending(path: "tmux")
        try? FileManager.default.createDirectory(at: tools, withIntermediateDirectories: true)
        try? Data(tmux.utf8).write(to: file, options: .atomic)
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: file.path)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    static let background = NSColor(srgbRed: 0.09, green: 0.09, blue: 0.10, alpha: 1)

    /// The 16 ANSI colors, readable on the dark background: SwiftTerm's blue,
    /// which links take, isn't.
    private static let palette: [SwiftTerm.Color] = [
        0x1D1F21, 0xE06C75, 0x8CC570, 0xE5C07B, 0x61AFEF, 0xC678DD, 0x56B6C2, 0xD0D0D0,
        0x7F848E, 0xFF7B86, 0xA5E075, 0xF0D399, 0x7CC3FF, 0xDE8CF2, 0x6AD1DE, 0xFFFFFF,
    ].map { (rgb: UInt32) in
        let red = UInt16(rgb >> 16 & 0xFF), green = UInt16(rgb >> 8 & 0xFF), blue = UInt16(rgb & 0xFF)
        return SwiftTerm.Color(red: red * 257, green: green * 257, blue: blue * 257)
    }

    /// Ends the program; of a team, that only detaches from its session.
    func stop() {
        ended = {}
        process.terminate()
    }

    /// Only a click gives it the keyboard: neither its window opening nor
    /// Tab may leave the next key going to a live agent.
    override var canBecomeKeyView: Bool { false }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        events.map(NSEvent.removeMonitor)
        events = nil
        guard window != nil else { return }
        // Caught on their way in: a click that brings the window to the front
        // never reaches the view, and SwiftTerm's `keyDown` isn't open to overriding.
        events = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .leftMouseDown]) { [weak self] event in
            guard let self, event.window === window else { return event }
            if event.type == .leftMouseDown {
                if visibleRect.contains(convert(event.locationInWindow, from: nil)) { takeSize() }
                return event
            }
            guard window?.firstResponder === self else { return event }
            // From then on typing alone has tmux fit the session to it.
            if !takesSize, !event.modifierFlags.contains(.command) { takeSize() }
            // Shift-Return is a new line, as Claude reads Escape then Return;
            // SwiftTerm sends a plain Return.
            guard !hasMarkedText(), event.keyCode == 36,
                  event.modifierFlags.intersection([.shift, .control, .option, .command]) == .shift else { return event }
            process.send(data: [0x1B, 0x0D])
            return nil
        }
    }

    /// Fits the session to this terminal, though another is attached to it.
    /// tmux does that for the client last used, and being told its size
    /// changed counts as use.
    private func takeSize() {
        guard process.running else { return }
        if takesSize {
            kill(process.shellPid, SIGWINCH)
            return
        }
        guard let terminal = ptsname(process.childfd) else { return }
        takesSize = true
        let environment = command.environment.merging(["PLOW_TAKES_SIZE": String(cString: terminal)]) { $1 }
        Self.writeTmux()
        Task {
            // Not attached yet, say: the next click or key asks again.
            do {
                _ = try await LatchProcess(executable: command.program, arguments: command.arguments, environment: environment).output()
                if process.running { kill(process.shellPid, SIGWINCH) }
            } catch {
                takesSize = false
            }
        }
    }
}

extension ProcessTerminal: TerminalViewDelegate {
    func send(source: TerminalView, data: ArraySlice<UInt8>) { process.send(data: data) }
    func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
        var size = getWindowSize()
        process?.updateWindowSize(&size)
    }
    func clipboardCopy(source: TerminalView, content: Data) {
        guard let text = String(data: content, encoding: .utf8) else { return }
        pasteboard.clearContents()
        pasteboard.setString(text, forType: .string)
    }
    func clipboardRead(source: TerminalView) -> Data? { nil }
    /// Web links only: what a session prints can't open a file or an app.
    func requestOpenLink(source: TerminalView, request: TerminalLinkRequest) {
        guard let url = URL(string: request.link), ["https", "http"].contains(url.scheme?.lowercased()) else { return }
        NSWorkspace.shared.open(url)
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
    func dataReceived(slice: ArraySlice<UInt8>) { feed(byteArray: slice) }
    func getWindowSize() -> winsize {
        winsize(ws_row: UInt16(terminalDimensions.rows), ws_col: UInt16(terminalDimensions.cols), ws_xpixel: 0, ws_ypixel: 0)
    }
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
            TerminalScreen(command: command) {
                ended = true
                Task { await app.sessionEnded(team) }
            }
            .id(attempt)
            .padding(6)
            .background(Color(nsColor: ProcessTerminal.background))
            .accessibilityLabel("\(team.name)'s terminal")
            .overlay {
                if ended {
                    VStack(spacing: 10) {
                        Text("Disconnected from \(team.name)").font(.headline)
                        Button("Reconnect") { (ended, attempt) = (false, attempt + 1) }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                    }
                    .padding(24)
                    .background(.regularMaterial, in: .rect(cornerRadius: 12))
                    .environment(\.colorScheme, .dark)
                }
            }
        case let .failure(error): ErrorText(error: .from(error)).padding().frame(maxHeight: .infinity)
        }
    }
}
