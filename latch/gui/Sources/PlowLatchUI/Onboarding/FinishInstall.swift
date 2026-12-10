import AppKit
import SwiftUI

/// Over either window while the app finishes its own install: what it's
/// doing, or why it couldn't and Try Again.
struct FinishInstallSheet: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if case let .failed(error)? = app.finishInstall {
                Text("Latch Couldn't Finish Installing").font(.headline)
                ErrorText(error: error, said: "Latch needs its command, Google's tools and the Messages reader on this Mac. Check your internet connection, then try again.")
                    .fixedSize(horizontal: false, vertical: true)
                HStack {
                    Spacer()
                    Button("Quit Latch") { NSApp.terminate(nil) }
                    Button("Try Again") {
                        if let tag = app.status?.unfinishedInstall?.tag { Task { await app.finishInstalling(tag) } }
                    }
                    .keyboardShortcut(.defaultAction)
                }
            } else {
                Text("Finishing Latch's Install").font(.headline)
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                    Text("Latch is adding its command, Google's tools and the Messages reader to this Mac. This takes a minute.")
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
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
        alert.messageText = "Move Plow Latch to Applications"
        alert.informativeText = "Latch can't run from the disk image or from Downloads. Drag Plow Latch to your Applications folder, then open it from there."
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
