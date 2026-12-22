#if DEBUG
import AppKit
import SwiftTerm
import SwiftUI

/// Drives Agent Teams' terminal on a real kitchen, off every display, and
/// prints what each check found: `Snapshots terminal OUTPUT_DIR`, or
/// `Snapshots sign-in OUTPUT_DIR` for Claude's sign-in. Run it with HOME and
/// KITCHEN_HOME naming a throwaway home. It never touches the clipboard:
/// the general pasteboard is one of its own while it runs.
package enum TerminalProbe {
    private static var output = URL(filePath: "."), window: NSWindow!
    private static let board = NSPasteboard(name: .init("co.plow.latch.terminal-probe"))

    package static func run(_ mode: String, into folder: URL) async throws {
        output = folder
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        guard ProcessInfo.processInfo.environment["KITCHEN_HOME"] != nil else { fatalError("set KITCHEN_HOME to a throwaway folder") }
        let real = class_getClassMethod(NSPasteboard.self, #selector(getter: NSPasteboard.general))!
        method_setImplementation(real, imp_implementationWithBlock({ _ in board } as @convention(block) (AnyObject) -> NSPasteboard))
        precondition(NSPasteboard.general.name == board.name)
        defer { board.releaseGlobally() }
        if mode == "sign-in" { try await signIn() } else { try await teams() }
    }

    private static func teams() async throws {
        let app = AppModel(client: FakeLatchClient(), kitchen: .live, still: true)
        app.stage(status: try Fixtures.decode(Fixtures.serving))
        app.stage(account: try Fixtures.decode(Fixtures.studioHosts))
        app.stage(agents: try Fixtures.decode(Fixtures.trio), standings: [:])
        app.place = .account(.agents)
        await app.refreshTeams()
        guard let team = app.teams?.first else { return say("no team", false) }
        app.selectedRow = team.id
        let controller = open(CGSize(width: 1240, height: 780)) { MainWindowController(app: app, window: $0, defaults: nil) }
        try await pause(3)
        try shot("01-first-run-question")
        say("the terminal has the keyboard", window.firstResponder is ProcessTerminal)

        // The API key question: Up, Return.
        if screen().contains("Do you want to use this API key") {
            key("\u{F700}", 126, [.function, .numericPad]); try await pause(0.4); key("\r", 36); try await pause(6)
        }
        try shot("02-claude")
        note(screen())

        // Typing, an input method's composition, then its result.
        type("Say hi: "); try await pause(0.5)
        terminal?.setMarkedText("にほんご", selectedRange: NSRange(location: 4, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        try await pause(0.5)
        try shot("03-ime-composing")
        say("composition isn't sent", !screen().contains("にほんご"))
        let caret = terminal?.firstRect(forCharacterRange: NSRange(location: 0, length: 0), actualRange: nil) ?? .zero
        say("candidate window goes to \(caret), window \(window.frame)", window.frame.intersects(caret))
        terminal?.insertText("日本語 é 👩‍💻", replacementRange: NSRange(location: NSNotFound, length: 0))
        try await pause(0.8)
        // A wide character's second cell isn't text.
        say("composed text arrives", String(screen().filter { !" \0".contains($0) }).contains("日本語"))
        key("\r", 36, [.shift]); try await pause(0.5)
        type("second line"); try await pause(0.5)
        say("shift-return makes a new line, unsent", screen().contains("second line") && !screen().contains("Embedded terminal check"))
        key("\u{F702}", 123, [.option, .function, .numericPad]); try await pause(0.3)
        type("X"); try await pause(0.4)
        say("option-left goes back a word", screen().contains("second Xline"))
        try shot("04-ime-done")

        // ⌘V's action: several lines arrive as one paste, unsent.
        board.clearContents(); board.setString("\npasted one\npasted two", forType: .string)
        NSApp.sendAction(#selector(NSText.paste(_:)), to: window.firstResponder, from: nil); try await pause(1)
        say("a paste of lines waits unsent", screen().contains("pasted two") || screen().contains("Pasted text"))
        try shot("05-pasted")
        key("\r", 36); try await pause(6)
        try shot("06-reply")
        note(screen())

        // Dragging over the reply, then shift-dragging and ⌘C.
        for (name, flags) in [("drag", NSEvent.ModifierFlags()), ("shift-drag", .shift)] {
            board.clearContents()
            drag(from: CGPoint(x: 0.03, y: 0.5), to: CGPoint(x: 0.5, y: 0.62), flags); try await pause(0.8)
            try shot("07-\(name)")
            if flags.contains(.shift) { NSApp.sendAction(#selector(NSText.copy(_:)), to: window.firstResponder, from: nil) }
            // A plain drag is Claude's own selection, which it copies itself, not through the terminal.
            if flags.isEmpty { say("Claude copies a drag", screen().contains("to clipboard")) }
            else { say("\(name) copies: \(String(reflecting: board.string(forType: .string)))", board.string(forType: .string)?.isEmpty == false) }
        }
        key("\u{1B}", 53); try await pause(0.5)
        for up in [true, false] {
            wheel(up ? 8 : -8); try await pause(0.8)
            try shot(up ? "08-scrolled-up" : "08-scrolled-back")
        }

        for (name, size) in [("wide", CGSize(width: 1700, height: 1000)), ("narrow", CGSize(width: 860, height: 560)), ("back", CGSize(width: 1240, height: 780))] {
            window.setFrame(CGRect(origin: window.frame.origin, size: size), display: true); try await pause(1.5)
            let grid = terminal.map { "\($0.getTerminal().cols)x\($0.getTerminal().rows)" } ?? "none"
            say("\(name): the terminal is \(grid), tmux \(tmux("display-message", "-p", "#{client_width}x#{client_height}"))",
                tmux("display-message", "-p", "#{client_width}x#{client_height}") == grid)
            try shot("09-size-\(name)")
        }
        // A second, larger viewer, as Terminal would be, may take the size
        // over until the person types here again.
        let other = ProcessTerminal(try Kitchen.live.attach(team))
        other.setFrameSize(CGSize(width: 1500, height: 900)); try await pause(1.5)
        note("with a larger viewer: \(tmux("display-message", "-p", "#{window_width}x#{window_height}"))")
        try shot("09-size-second-viewer")
        type("z"); try await pause(1)
        note("typed here again: \(tmux("display-message", "-p", "#{window_width}x#{window_height}"))")
        key("\u{7F}", 51)
        other.stop(); try await pause(0.5)

        window.appearance = NSAppearance(named: .darkAqua); try await pause(1); try shot("10-dark")
        window.appearance = NSAppearance(named: .aqua)

        // Another place's rows get none.
        for section in app.teamSections where section.place != .thisMac {
            app.selectedRow = section.rows[0].id; try await pause(1)
            say("\(section.place.rawValue): no terminal", terminal == nil)
            try shot("11-\(section.place.rawValue.lowercased())")
        }
        say("leaving the row detaches", tmux("list-clients") == "")
        app.selectedRow = team.id; try await pause(2)
        say("coming back attaches again", terminal != nil && tmux("list-clients") != "")

        key("\u{02}", 11, .control, plain: "b"); key("d", 2); try await pause(2)
        try shot("12-detached")
        say("the team runs on after a detach", app.teams?.first?.leadLive == true)
        app.selectedRow = app.teamSections.last?.rows.last?.id; try await pause(0.5)
        app.selectedRow = team.id; try await pause(2)
        type("/exit"); try await pause(1); key("\r", 36); try await pause(4)
        note("after /exit, the team is \(app.teams?.first?.state ?? "gone")")
        try shot("13-lead-exited")
        await app.setRunning(team, false); try await pause(2)
        try shot("13-stopped")
        say("a stopped team shows its details, no terminal", terminal == nil && app.teams?.first?.running == false)
        note("programs ended but not reaped: \(zombies())")
        withExtendedLifetime(controller) {}
    }

    private static func signIn() async throws {
        let app = AppModel(client: FakeLatchClient(), kitchen: .live, still: true)
        _ = open(CGSize(width: 720, height: 440)) { window -> NSObject? in
            window.contentViewController = NSHostingController(rootView: ClaudeSignInTerminal().environment(app))
            return nil
        }
        for second in [2, 6] { try await pause(Double(second)); try shot("20-sign-in-\(second)s") }
        note(screen())
        type("not-a-real-code"); try await pause(0.7); try shot("21-sign-in-code-typed")
        key("\r", 36); try await pause(4); try shot("22-sign-in-code-refused")
        note(screen())
        window.orderOut(nil); window.contentViewController = nil
    }

    // MARK: What the checks use

    private static func open<Owner>(_ size: CGSize, _ build: (NSWindow) -> Owner) -> Owner {
        let frame = CGRect(origin: CGPoint(x: -6000, y: -6000), size: size)
        window = StillWindow(contentRect: frame, styleMask: [.titled, .closable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.appearance = NSAppearance(named: .aqua)
        let owner = build(window)
        window.setFrame(frame, display: true)
        precondition(!NSScreen.screens.contains { $0.frame.intersects(window.frame) }, "the window would show")
        window.makeKeyAndOrderFront(nil)
        return owner
    }

    private static var terminal: ProcessTerminal? {
        func find(_ view: NSView?) -> ProcessTerminal? { view as? ProcessTerminal ?? view?.subviews.lazy.compactMap(find).first }
        return find(window.contentView)
    }

    private static func screen() -> String {
        guard let screen = terminal?.getTerminal() else { return "" }
        return (0..<screen.rows).compactMap { screen.getLine(row: $0)?.translateToString(trimRight: true) }.joined(separator: "\n")
    }

    private static func key(_ characters: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = [], plain: String? = nil) {
        for kind in [NSEvent.EventType.keyDown, .keyUp] {
            NSApp.sendEvent(NSEvent.keyEvent(with: kind, location: .zero, modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: window.windowNumber, context: nil, characters: characters,
                                              charactersIgnoringModifiers: plain ?? characters, isARepeat: false, keyCode: code)!)
        }
    }

    private static func type(_ text: String) { for character in text { key(String(character), 0) } }

    private static func point(_ unit: CGPoint) -> NSPoint {
        guard let terminal else { return .zero }
        return terminal.convert(NSPoint(x: terminal.bounds.width * unit.x, y: terminal.bounds.height * unit.y), to: nil)
    }

    private static func drag(from: CGPoint, to: CGPoint, _ flags: NSEvent.ModifierFlags) {
        for (kind, at) in [(NSEvent.EventType.leftMouseDown, from), (.leftMouseDragged, CGPoint(x: 0.2, y: 0.55)), (.leftMouseDragged, to), (.leftMouseUp, to)] {
            window.sendEvent(NSEvent.mouseEvent(with: kind, location: point(at), modifierFlags: flags, timestamp: ProcessInfo.processInfo.systemUptime,
                                                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!)
        }
    }

    private static func wheel(_ lines: Int32) {
        guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: lines, wheel2: 0, wheel3: 0) else { return }
        // Handed to the view, never posted: the pointer and other apps don't see it.
        NSEvent(cgEvent: event).map { terminal?.scrollWheel(with: $0) }
    }

    /// The throwaway kitchen's own tmux, asked directly.
    private static func tmux(_ arguments: String...) -> String {
        let folder = ProcessInfo.processInfo.environment["KITCHEN_RUNTIME_DIR"] ?? ""
        guard let socket = try? FileManager.default.contentsOfDirectory(atPath: folder).first(where: { $0.hasSuffix("-host.sock") }) else { return "" }
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(filePath: "/opt/homebrew/bin/tmux")
        process.arguments = ["-S", "\(folder)/\(socket)"] + arguments
        (process.standardOutput, process.standardError) = (pipe, FileHandle.nullDevice)
        try? process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func zombies() -> Int {
        let process = Process(), pipe = Pipe()
        process.executableURL = URL(filePath: "/bin/ps")
        process.arguments = ["-axo", "ppid=,stat="]
        process.standardOutput = pipe
        try? process.run()
        return String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self).split(separator: "\n")
            .filter { $0.split(separator: " ").first == "\(getpid())" && $0.contains("Z") }.count
    }

    private static func pause(_ seconds: Double) async throws { try await Task.sleep(for: .seconds(seconds)) }
    private static func shot(_ name: String) throws { try Render.window(window, to: output.appending(path: "\(name).png")) }
    private static func say(_ what: String, _ held: Bool) { print(held ? "ok   " : "FAIL ", what) }
    private static func note(_ text: String) { print(text.split(separator: "\n").map { "     | \($0)" }.joined(separator: "\n")) }
}
#endif
