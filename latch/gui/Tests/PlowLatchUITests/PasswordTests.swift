import AppKit
import LocalAuthentication
import Testing
@testable import PlowLatchUI

/// With a stand-in for macOS's owner check: nothing asks for Touch ID.
@MainActor
struct PasswordTests {
    private func shop() throws -> VaultList.Item { (try Fixtures.decode(Fixtures.vaultShows["v1"]!) as VaultShow).item }

    @Test func eachRevealAsksThenHidesAfterItsTimeOrOnLosingFocus() async throws {
        let gate = Gate(), time = Gate(), reveal = PasswordReveal(), item = try shop()
        var asked = 0
        let reader = PasswordReader(checkOwner: { _ in asked += 1; await gate.wait() }) { "secret of \($0)" }
        reveal.show(item, with: reader, until: { await time.wait() }, focused: { true })
        await waitUntil { asked == 1 }
        #expect(reveal.state == .asking)
        gate.open()
        await waitUntil { reveal.state == .shown("secret of v1") }
        time.open()
        await waitUntil { reveal.state == .hidden }
        reveal.show(item, with: reader, until: { try await Task.sleep(for: .seconds(600)) }, focused: { true })
        await waitUntil { reveal.state == .shown("secret of v1") }
        #expect(asked == 2)
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: nil)
        #expect(reveal.state == .hidden)
        // The focus went elsewhere before the read finished.
        var looked = false
        reveal.show(item, with: reader, focused: { looked = true; return false })
        await waitUntil { looked && reveal.state != .asking }
        #expect(reveal.state == .hidden)
    }

    // Refused, or the item left while macOS still asks.
    @Test(arguments: [LAError.userCancel, .passcodeNotSet, nil])
    func withoutTheOwnerNothingIsRead(_ code: LAError.Code?) async throws {
        let gate = Gate(), reveal = PasswordReveal()
        var answered = false
        let reader = PasswordReader(checkOwner: { _ in
            await gate.wait()
            answered = true
            if let code { throw LAError(code) }
        }) { _ in Issue.record("read"); return nil }
        reveal.show(try shop(), with: reader)
        if code == nil { reveal.hide() }
        gate.open()
        await waitUntil { answered && reveal.state != .asking }
        try await Task.sleep(for: .milliseconds(50))
        #expect(reveal.state == (code == nil ? .hidden : .failed(code == .passcodeNotSet
            ? "Set a password for this Mac to see saved passwords." : "Couldn't confirm it's you.")))
    }
}
