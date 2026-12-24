import Combine
import LocalAuthentication
import SwiftUI

/// Reads a login's saved password, once macOS has checked the owner.
struct PasswordReader {
    /// Touch ID, Apple Watch or the Mac password, asked afresh every time;
    /// throws unless the owner is there. Given what the prompt says.
    var checkOwner: (String) async throws -> Void = { reason in
        nonisolated(unsafe) let context = LAContext()
        guard try await withTaskCancellationHandler(operation: {
            try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
        }, onCancel: { context.invalidate() }) else { throw LAError(.authenticationFailed) }
    }
    /// latch's own `password` (src/gui.rs), by item.
    var read: @Sendable (String) -> String?
}

/// Whether one login's password shows: the only place its value is kept.
@Observable
final class PasswordReveal {
    enum State: Equatable { case hidden, asking, shown(String), failed(String) }

    private(set) var state: State
    @ObservationIgnored private(set) var task: Task<Void, Never>?
    @ObservationIgnored private var focus: AnyCancellable?

    init(_ state: State = .hidden) {
        self.state = state
        focus = NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification).sink { [weak self] _ in
            if case .shown = self?.state { self?.hide() }
        }
    }

    /// `focused`: whether the window it was asked in still has the focus.
    func show(_ item: VaultList.Item, with reader: PasswordReader, until timeUp: @escaping () async throws -> Void = { try await Task.sleep(for: .seconds(10)) },
              focused: @escaping () -> Bool = { [window = NSApplication.shared.keyWindow] in window?.isKeyWindow == true }) {
        state = .asking
        task = Task {
            do {
                try await reader.checkOwner("show the password for “\(item.title)”")
                try Task.checkCancellation()
                let password = await Task.detached { [read = reader.read] in read(item.item) }.value
                try Task.checkCancellation()
                guard let password else { return state = .failed("Couldn't show this password.") }
                // macOS may give the focus back a moment after its prompt closes.
                for _ in 0..<20 where !focused() { try await Task.sleep(for: .milliseconds(50)) }
                guard focused() else { return state = .hidden }
                state = .shown(password)
                try await timeUp()
                state = .hidden
            } catch {
                guard !Task.isCancelled else { return }
                state = .failed((error as? LAError)?.code == .passcodeNotSet
                    ? "Set a password for this Mac to see saved passwords." : "Couldn't confirm it's you.")
            }
        }
    }

    func hide() {
        task?.cancel()
        state = .hidden
    }
}

/// A login's password in the inspector: hidden until its owner asks.
struct PasswordValue: View {
    var item: VaultList.Item
    var reader: PasswordReader
    @State var reveal = PasswordReveal()

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            HStack {
                if case let .shown(password) = reveal.state {
                    // What Accessibility gives other programs instead.
                    Text(password).monospaced().accessibilityRepresentation { Text("Shown on screen") }
                    Button("Hide") { reveal.hide() }
                } else {
                    Text("Hidden")
                    Button("Show") { reveal.show(item, with: reader) }.disabled(reveal.state == .asking)
                }
            }
            if case let .failed(why) = reveal.state { Text(why).font(.callout) }
        }
        .onDisappear { reveal.hide() }
    }
}
