import AppKit
import SwiftUI

extension AppModel.SetupStep {
    /// What setup says it's doing: a line a phase, naming no internal tool.
    var line: String {
        switch self {
        // Mostly the browser engine's download.
        case .app: "Installing the agent browser…"
        case .kitchen, .plow, .tmux, .claude: "Setting up teams…"
        }
    }

    var failure: String {
        switch self {
        case .app: "Couldn't finish installing Plow."
        case .kitchen, .plow, .tmux, .claude: "Couldn't set up teams."
        }
    }
}

/// Setup's phase, or what it couldn't do and why under Details: in the
/// tagline's place on Welcome, and over the main window (`FinishInstallSheet`).
struct SetupProgress: View {
    var setup: AppModel.Setup
    var font: Font

    var body: some View {
        VStack(spacing: 12) {
            Text(setup.error == nil ? "Getting Plow ready…" : setup.step.failure)
                .font(font)
                .multilineTextAlignment(.center)
                .accessibilityAddTraits(.isHeader)
            if let error = setup.error {
                // One with nothing to put under Details says its sentence.
                if error.details == nil { ErrorText(error: error) } else { ErrorDetails(error: error).disclosureGroupStyle(CenteredDisclosure()) }
            } else {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).accessibilityHidden(true)
                    Text(setup.step.line)
                }
            }
        }
    }
}

/// A disclosure centered under a centered heading; the system's own starts
/// at the leading edge.
private struct CenteredDisclosure: DisclosureGroupStyle {
    func makeBody(configuration: Configuration) -> some View {
        VStack(spacing: 4) {
            Button { configuration.isExpanded.toggle() } label: {
                HStack(spacing: 4) {
                    Image(systemName: configuration.isExpanded ? "chevron.down" : "chevron.right").accessibilityHidden(true)
                    configuration.label
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityValue(configuration.isExpanded ? "Expanded" : "Collapsed")
            if configuration.isExpanded { configuration.content }
        }
    }
}

/// Over the main window while the app finishes its own install.
struct FinishInstallSheet: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 16) {
            if let setup = app.finishing {
                SetupProgress(setup: setup, font: .headline)
                if setup.error != nil {
                    HStack {
                        Spacer()
                        Button("Quit") { NSApp.terminate(nil) }
                        Button("Try Again") { Task { await app.setUp() } }
                            .keyboardShortcut(.defaultAction)
                    }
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
