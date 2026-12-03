import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// A latch whose `update --check` says a newer build is published, and
/// whose `update` answers as scripted; it counts both. A build that
/// installs is no longer offered.
final class UpdatingClient: LatchClient, @unchecked Sendable {
    private let counted = Mutex<[String]>([])
    var calls: [String] { counted.withLock { $0 } }
    var check = Fixtures.updateAvailable
    var installs: Result<UpdateResult, LatchError> = .success(UpdateResult(updated: true))

    /// Holds each check's answer until opened.
    var checkGate: Gate?

    func updateCheck() async throws -> UpdateCheck {
        counted.withLock { $0.append("update --check") }
        let answer = check
        await checkGate?.wait()
        return try Fixtures.decode(answer)
    }
    func update(tag: String) async throws -> UpdateResult {
        counted.withLock { $0.append("update \(tag) --yes") }
        let result = try installs.get()
        if result.updated { check = Fixtures.updateCheck }
        return result
    }
}

@MainActor
struct UpdateTests {
    private func app(_ client: UpdatingClient, preferences: UserDefaults? = nil) -> AppModel {
        AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: preferences)
    }

    /// The automatic check runs at once, then not again until the last one
    /// is `updateCheckEvery` old; never while it's turned off.
    @Test func anAutomaticCheckRunsOnlyWhenDue() async {
        let client = UpdatingClient()
        let app = app(client)
        await app.checkForUpdateIfDue()
        #expect(client.calls == ["update --check"])
        #expect(app.updateAvailable && app.availableBuild == 155)
        await app.checkForUpdateIfDue(now: .now.addingTimeInterval(AppModel.updateCheckEvery - 60))
        #expect(client.calls.count == 1)
        await app.checkForUpdateIfDue(now: .now.addingTimeInterval(AppModel.updateCheckEvery + 60))
        #expect(client.calls.count == 2)
        app.checksForUpdates = false
        await app.checkForUpdateIfDue(now: .now.addingTimeInterval(2 * AppModel.updateCheckEvery))
        #expect(client.calls.count == 2)
    }

    /// The choice is kept in the app's preferences, on until turned off.
    @Test func checkingAutomaticallyIsOnUntilTurnedOff() throws {
        try withScratchDefaults { defaults in
            #expect(app(UpdatingClient(), preferences: defaults).checksForUpdates)
            app(UpdatingClient(), preferences: defaults).checksForUpdates = false
            #expect(!app(UpdatingClient(), preferences: defaults).checksForUpdates)
        }
    }

    /// A failed install keeps latch's error for the person and the update
    /// on offer, so a click tries again; the next one that works clears it.
    @Test func aFailedInstallSaysWhyAndCanBeTriedAgain() async {
        let client = UpdatingClient()
        let refused = LatchFailure(code: "bad_signature", message: "SHA256SUMS is not signed with latch's release key; nothing was installed")
        client.installs = .failure(.failed(refused))
        let app = app(client)
        await app.checkForUpdate()
        await app.installUpdate()
        #expect(app.installUpdateError == .failed(refused))
        #expect(app.updateAvailable && !app.installingUpdate && !app.updateInstalled)

        client.installs = .success(UpdateResult(updated: true))
        await app.installUpdate()
        #expect(app.installUpdateError == nil)
        // Installed, with this window not quit for it: no longer offered,
        // and it says to open Latch again.
        #expect(app.updateInstalled && !app.updateAvailable)
        let install = ["update --check", "update v0.1.0-155 --yes", "update --check"]
        #expect(client.calls == ["update --check"] + install + install)
    }

    /// An Update click while a check runs waits for that check's answer,
    /// rather than installing on the answer before it.
    @Test func anUpdateClickWaitsForTheCheckRunning() async throws {
        let client = UpdatingClient()
        let app = app(client)
        await app.checkForUpdate()
        client.check = Fixtures.updateChangingRules
        let gate = Gate()
        client.checkGate = gate
        let checking = Task { await app.checkForUpdate() }
        await waitUntil { client.calls.count == 2 }
        let click = Task { await app.installUpdate() }
        try await Task.sleep(for: .milliseconds(100))
        #expect(client.calls == ["update --check", "update --check"])
        gate.open()
        await checking.value
        await click.value
        #expect(app.sheet == .confirm(.installUpdate(try Fixtures.decode(Fixtures.updateChangingRules))))
        #expect(client.calls == ["update --check", "update --check"])
    }

    /// A click waiting on a check that's cancelled (its window closed)
    /// checks again itself, rather than installing on the answer before it.
    @Test func anUpdateClickChecksAgainWhenTheCheckItWaitedOnIsCancelled() async throws {
        let client = UpdatingClient()
        let app = app(client)
        await app.checkForUpdate()
        client.check = Fixtures.updateChangingRules
        let gate = Gate()
        client.checkGate = gate
        let checking = Task { await app.checkForUpdate() }
        await waitUntil { client.calls.count == 2 }
        let click = Task { await app.installUpdate() }
        try await Task.sleep(for: .milliseconds(100))
        checking.cancel()
        gate.open()
        #expect(await checking.value == false)
        await click.value
        #expect(app.sheet == .confirm(.installUpdate(try Fixtures.decode(Fixtures.updateChangingRules))))
        #expect(client.calls == ["update --check", "update --check", "update --check"])
    }

    /// A build that changes how rules are read is asked about, naming the
    /// changes, and installs only on a yes: the build the check offered,
    /// even if a newer one is out by then.
    @Test func aBuildThatChangesRulesIsAskedAboutFirst() async throws {
        let client = UpdatingClient()
        client.check = Fixtures.updateChangingRules
        let app = app(client)
        await app.installUpdate()
        let offered: UpdateCheck = try Fixtures.decode(Fixtures.updateChangingRules)
        #expect(app.sheet == .confirm(.installUpdate(offered)))
        #expect(Confirmation.installUpdate(offered).detail.contains(try #require(offered.rules.first)))
        #expect(client.calls == ["update --check"])
        #expect(!app.installingUpdate && !app.updateInstalled)

        client.check = Fixtures.updateChangingRules.replacingOccurrences(of: "155", with: "156")
        await app.confirmed(.installUpdate(offered))
        #expect(client.calls == ["update --check", "update v0.1.0-155 --yes", "update --check"])
        #expect(app.updateInstalled)
    }
}
