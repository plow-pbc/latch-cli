import SwiftUI

/// latch's way in (src/gui.rs): called on the main thread with the path of
/// the bundle's own latch, the state folder, which folder the launch named
/// (`LaunchedOn`), and what reads a login's password (none if this latch
/// isn't signed to keep its key in the Keychain); returns when the app quits.
@_cdecl("latch_gui_main")
nonisolated public func latchGUIMain(_ executable: UnsafePointer<CChar>, _ stateDir: UnsafePointer<CChar>, _ launched: Int32,
                                     _ password: (@convention(c) (UnsafePointer<CChar>, UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?)?) -> Int32 {
    let latch = URL(filePath: String(cString: executable)), given = String(cString: stateDir)
    MainActor.assumeIsolated {
        guard !InstallPlace.mustMove(Bundle.main.bundleURL) else { return InstallPlace.askToMove() }
        let (state, isDefault) = LaunchedOn(rawValue: launched).map {
            StateFolder.choose(given: given, launched: $0, defaults: .standard)
        } ?? (given, false)
        let client = LiveLatchClient(executable: latch, stateDir: state)
        var kitchen = Kitchen.live(latch: (latch, URL(filePath: state)))
        kitchen.missing = { try await client.teamsMissing() }
        // A dev build (`just app`) keeps its teams' credentials in its state
        // folder, under the checkout's .dev, never in the installed app's.
        if Bundle.main.bundleIdentifier == "co.plow.latch.dev" { kitchen.credentials = URL(filePath: state).appending(path: "team-credentials") }
        PlowLatchApp.model = AppModel(client: client, kitchen: kitchen, loginItemOffered: isDefault)
        if let password {
            PlowLatchApp.model.passwords = PasswordReader { item in
                guard let value = password(state, item) else { return nil }
                defer { free(value) }
                return String(cString: value)
            }
        }
        #if LATCH_TEST_HOOKS
        if let fixture = TestHooks.fixture(stateDir: state) { PlowLatchApp.model = fixture }
        TestHooks.install(PlowLatchApp.model)
        #endif
        PlowLatchApp.main()
    }
    return 0
}

/// Which state folder a launch named, as latch says (src/gui.rs `Launched`).
enum LaunchedOn: Int32 {
    /// A `--state-dir` other than latch's default.
    case other = 0
    /// No `--state-dir`.
    case unnamed = 1
    /// A `--state-dir` naming latch's default.
    case defaultFolder = 2
}

/// The state folder the app runs on. A launch with no arguments goes back
/// to the last `--state-dir` the app was opened with: macOS's Quit &
/// Reopen (after Full Disk Access is granted) relaunches with none. Naming
/// latch's default folder forgets it.
enum StateFolder {
    static let key = "StateDir"

    /// The folder, and whether it is latch's default.
    static func choose(given: String, launched: LaunchedOn, defaults: UserDefaults) -> (String, Bool) {
        switch launched {
        case .other:
            defaults.set(given, forKey: key)
            return (given, false)
        case .defaultFolder:
            defaults.removeObject(forKey: key)
            return (given, true)
        case .unnamed:
            if let remembered = defaults.string(forKey: key) { return (remembered, false) }
            return (given, true)
        }
    }
}

struct PlowLatchApp: App {
    /// Set by `latchGUIMain` before the app starts.
    static var model: AppModel!
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        let model = Self.model!
        // Which window opens follows what the app remembers, so neither
        // waits for latch; onboarding then asks latch where to resume.
        let finished = model.store.load().finished
        #if LATCH_TEST_HOOKS
        let windowed = !TestHooks.headless
        #else
        let windowed = true
        #endif
        Window("Welcome to Plow", id: AppModel.onboardingWindow) {
            OnboardingView()
                .environment(model)
                .installWindowActions(model)
        }
        .windowStyle(.hiddenTitleBar)
        .windowResizability(.contentSize)
        .restorationBehavior(.disabled)
        .defaultLaunchBehavior(windowed && !finished ? .presented : .suppressed)

        // The main window is AppKit's (`MainWindowController`), opened by
        // the app delegate at launch once set up. Its commands go along its
        // responder chain: New Item and Import on the Vault; Find, the sidebar and
        // the inspector. And a shortcut for each host screen.
        .commands {
            WindowCommands(menu: .shared)
            ScreenCommands(app: model)
        }

        Settings {
            AppSettingsView()
                .environment(model)
        }
    }
}

/// View › a host screen, ⌘1 to ⌘5: the selected host's workspace on it.
private struct ScreenCommands: Commands {
    var app: AppModel

    var body: some Commands {
        CommandGroup(after: .sidebar) {
            ForEach(Array(HostScreen.allCases.enumerated()), id: \.element) { index, screen in
                Button(screen.title) { app.place = .host(screen) }
                    .keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: .command)
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Set up: the main window, where the app left it.
    func applicationDidFinishLaunching(_ notification: Notification) {
        #if LATCH_TEST_HOOKS
        guard !TestHooks.headless else { return }
        #endif
        MenuBridge.shared.start()
        // Quick Look's files a crash left.
        QuickLookFiles.shared.removeAll()
        guard let model = PlowLatchApp.model else { return }
        Task { await model.setUp() }
        guard model.store.load().finished else { return }
        MainWindowController.open(model)
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        PlowLatchApp.model?.mayQuit() == false ? .terminateCancel : .terminateNow
    }

    func applicationWillTerminate(_ notification: Notification) {
        PlowLatchApp.model?.endSetups()
        LatchProcess.terminateAll()
        QuickLookFiles.shared.removeAll()
        ShotFolder.removeAll()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}

extension View {
    /// Hands the model SwiftUI's window actions, which only views get.
    func installWindowActions(_ model: AppModel) -> some View {
        modifier(WindowActions(model: model))
    }
}

private struct WindowActions: ViewModifier {
    var model: AppModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow

    func body(content: Content) -> some View {
        content
            .onAppear {
                model.openWindow = { id in
                    if id == AppModel.mainWindow { MainWindowController.open(model) } else { openWindow(id: id) }
                }
                model.dismissWindow = { id in
                    if id == AppModel.mainWindow { MainWindowController.dismiss() } else { dismissWindow(id: id) }
                }
            }
            .background(WindowReader { FirstWindow.bringForward($0) })
    }
}

/// Opened by the installer from a terminal, the app's first window can
/// open behind it: once that window is on screen, it is brought forward.
private enum FirstWindow {
    static var done = false

    static func bringForward(_ window: NSWindow) {
        guard !done else { return }
        done = true
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        window.orderFrontRegardless()
    }
}

/// Hands over the window a view is in, once it is in one.
private struct WindowReader: NSViewRepresentable {
    var found: (NSWindow) -> Void

    func makeNSView(context: Context) -> NSView { Probe(found: found) }
    func updateNSView(_ nsView: NSView, context: Context) {}

    private final class Probe: NSView {
        let found: (NSWindow) -> Void
        init(found: @escaping (NSWindow) -> Void) {
            self.found = found
            super.init(frame: .zero)
        }
        required init?(coder: NSCoder) { nil }
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            DispatchQueue.main.async { [found] in found(window) }
        }
    }
}
