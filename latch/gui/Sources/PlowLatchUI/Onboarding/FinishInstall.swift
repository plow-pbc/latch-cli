import AppKit
import SwiftUI

/// Setup's one line, or why it stopped, with Try Again: on onboarding's
/// loading screen, and over the main window (`FinishInstallSheet`).
struct SetupProgress: View {
    @Environment(AppModel.self) private var app
    var setup: AppModel.Setup

    var body: some View {
        if let error = setup.error {
            VStack(alignment: .leading, spacing: 10) {
                Text(what.map { "Plow Couldn't Install \($0)" } ?? "Plow Couldn't Finish Setup").font(.headline)
                ErrorText(error: error, titled: true)
                    .fixedSize(horizontal: false, vertical: true)
                if what != nil { Text("You can continue without it, but agent teams need it.") }
                HStack {
                    Spacer()
                    if what == nil {
                        Button("Quit Plow") { NSApp.terminate(nil) }
                    } else {
                        Button("Continue") { app.continueWithoutTeams() }
                    }
                    Button("Try Again") { Task { await app.setUp() } }
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(.vertical, 20)
        } else {
            HStack(spacing: 10) {
                ProgressView().controlSize(.small).accessibilityHidden(true)
                Text("Getting Plow ready…\(what.map { " Installing \($0)" } ?? "")")
            }
            .frame(maxWidth: .infinity)
        }
    }

    /// The tool it's on; nil for the app's own install.
    private var what: String? {
        switch setup.step {
        case .app: nil
        case .kitchen: "Kitchen"
        case .plow: "the plow command"
        case .tmux: "tmux"
        case .claude: "Claude Code"
        }
    }
}

/// Over the main window while the app finishes its own install.
struct FinishInstallSheet: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        Group {
            if let setup = app.finishing { SetupProgress(setup: setup) }
        }
        .padding(20)
        .frame(width: 420)
        .interactiveDismissDisabled()
    }
}

/// Where the app runs from. Latch can't be installed from a read-only
/// volume: the disk image, or the read-only copy macOS runs a downloaded
/// app from until it's moved (App Translocation). The `latch` command and
/// the login item would lead into a place that goes away.
enum InstallPlace {
    nonisolated static func mustMove(_ app: URL) -> Bool {
        (try? app.resourceValues(forKeys: [.volumeIsReadOnlyKey]).volumeIsReadOnly) == true
    }

    static func moveAlert() -> NSAlert {
        let alert = NSAlert()
        alert.messageText = "Move Plow to Applications"
        alert.informativeText = "Plow can't run from the disk image or from Downloads. Drag Plow to your Applications folder, then open it from there."
        alert.addButton(withTitle: "Quit")
        return alert
    }

    /// Says so, and returns once the person quits.
    static func askToMove() {
        NSApplication.shared.setActivationPolicy(.regular)
        NSApp.activate()
        moveAlert().runModal()
    }
}
