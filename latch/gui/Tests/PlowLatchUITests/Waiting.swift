import AppKit
import Synchronization
import Testing
@testable import PlowLatchUI

/// Waits for `done`, looking again after a brief yield, and records an
/// issue if it still doesn't hold by `deadline`: a stuck operation fails,
/// and a quick one costs only its own time.
@discardableResult
func waitUntil(within deadline: Duration = .seconds(60), sourceLocation: SourceLocation = #_sourceLocation,
               _ done: () -> Bool) async -> Bool {
    let end = ContinuousClock.now + deadline
    while !done() {
        guard ContinuousClock.now < end else {
            Issue.record("still waiting after \(deadline)", sourceLocation: sourceLocation)
            return false
        }
        try? await Task.sleep(for: .milliseconds(2))
    }
    return true
}

/// A fake's reply held until the test lets it go, so the test, not a
/// clock, decides what answers when.
final class Gate: Sendable {
    private struct State {
        var open = false
        var waiting: [CheckedContinuation<Void, Never>] = []
    }
    private let state = Mutex(State())

    func wait() async {
        await withCheckedContinuation { continuation in
            let go = state.withLock { state in
                if !state.open { state.waiting.append(continuation) }
                return state.open
            }
            if go { continuation.resume() }
        }
    }

    func open() {
        let waiting = state.withLock { state in
            state.open = true
            defer { state.waiting = [] }
            return state.waiting
        }
        for waiter in waiting { waiter.resume() }
    }
}

/// A window that's the key one only when told, as the app never comes forward.
final class TestWindow: Offscreen {
    var key = false
    override var isKeyWindow: Bool { key }
}

/// Shows `view` in a window off every display, for the test to close.
@MainActor
func showOffscreen(_ view: NSView, size: CGSize) -> TestWindow {
    let frame = CGRect(origin: CGPoint(x: -4000, y: -4000), size: size)
    let window = TestWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.contentView = view
    // Its content put in, off every display again.
    window.setFrameOrigin(frame.origin)
    window.orderFrontRegardless()
    return window
}

/// The text views in a window's views, in view order: a SwiftUI
/// `TextEditor` is one.
@MainActor
func textViews(in view: NSView) -> [NSTextView] {
    (view as? NSTextView).map { [$0] } ?? view.subviews.flatMap(textViews)
}
