import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// A latch whose `update --check` says a newer build is published, and
/// whose `update` answers as scripted; it counts both.
final class UpdatingClient: LatchClient, @unchecked Sendable {
    private let counted = Mutex<[String]>([])
    var calls: [String] { counted.withLock { $0 } }
    var check = Fixtures.updateAvailable
    var installs: Result<UpdateResult, LatchError> = .success(UpdateResult(updated: true))

    func updateCheck() async throws -> UpdateCheck {
        counted.withLock { $0.append("update --check") }
        return try Fixtures.decode(check)
    }
    func update(tag: String?) async throws -> UpdateResult {
        counted.withLock { $0.append((["update"] + (tag.map { [$0] } ?? [])).joined(separator: " ")) }
        return try installs.get()
    }
}

/// A latch whose install is unfinished until an `update` works.
final class FinishingClient: LatchClient, @unchecked Sendable {
    private let counted = Mutex<[String]>([])
    var calls: [String] { counted.withLock { $0 } }
    private let finished = Mutex(false)
    var installs: Result<UpdateResult, LatchError> = .success(UpdateResult(updated: true))

    func localStatus() async throws -> LocalStatus {
        try Fixtures.decode(finished.withLock { $0 } ? Fixtures.loggedOut : Fixtures.unfinished)
    }
    func update(tag: String?) async throws -> UpdateResult {
        counted.withLock { $0.append("update \(tag ?? "")") }
        let result = try installs.get()
        finished.withLock { $0 = true }
        return result
    }
}

/// A latch whose `clis` answers as scripted; it counts them.
final class ClisClient: LatchClient, @unchecked Sendable {
    private let counted = Mutex(0)
    var calls: Int { counted.withLock { $0 } }
    var answer: Result<Clis, LatchError> = .success(Clis(clis: []))

    func clis() async throws -> Clis {
        counted.withLock { $0 += 1 }
        return try answer.get()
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
        client.check = Fixtures.updateCheck
        await app.installUpdate()
        #expect(app.installUpdateError == nil)
        // Installed, with this window not quit for it: no longer offered,
        // and it says to open Latch again.
        #expect(app.updateInstalled && !app.updateAvailable)
        #expect(client.calls == ["update --check", "update", "update --check", "update", "update --check"])
    }

    /// kitchen and plow that couldn't be installed say why, and Retry asks
    /// latch again; a still never asks.
    @Test func aFailedCliInstallSaysWhyAndCanBeTriedAgain() async throws {
        let client = ClisClient()
        let offline = LatchFailure(code: "releases_unreachable", message: "plow: could not download https://releases.plow.co/latch-cli/plow/latest.json")
        client.answer = .failure(.failed(offline))
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: nil)
        await app.ensureClis()
        #expect(app.clis == .failed(.failed(offline)))

        let installed: Clis = try Fixtures.decode(Fixtures.clis)
        client.answer = .success(installed)
        await app.ensureClis()
        #expect(app.clis == .done(installed) && client.calls == 2)

        let still = AppModel(client: client, still: true)
        await still.ensureClis()
        #expect(still.clis == nil && client.calls == 2)
    }

    /// The first status that says the install is unfinished has the app
    /// install its own build again, once; a failure says why and stays
    /// until Try Again works.
    @Test func anUnfinishedInstallIsFinishedWithTheAppsOwnBuild() async throws {
        let client = FinishingClient()
        let refused = LatchFailure(code: "releases_unreachable", message: "could not download https://releases.plow.co/latch-cli/latest.json")
        client.installs = .failure(.failed(refused))
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: nil)
        await app.refreshStatus()
        await app.refreshStatus()
        await waitUntil { app.finishInstall == .failed(.failed(refused)) }
        #expect(client.calls == ["update v0.1.0-1342"])

        client.installs = .success(UpdateResult(updated: true))
        await app.finishInstallingAgain()
        #expect(app.finishInstall == nil && app.status?.unfinishedInstall == nil)
        #expect(client.calls == ["update v0.1.0-1342", "update v0.1.0-1342"])
    }
}

/// Off the main actor: mounting a disk image takes seconds.
nonisolated struct InstallPlaceTests {
    /// An app on a disk image, mounted read-only as Finder mounts one, is
    /// asked to move; the same app in a writable folder isn't.
    @Test func onlyAnAppOnAReadOnlyVolumeIsAskedToMove() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "move-\(UUID().uuidString)")
        let app = folder.appending(path: "image/Plow Latch.app/Contents")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let image = folder.appending(path: "image.dmg").path, mounted = folder.appending(path: "mounted")
        try hdiutil(["create", "-quiet", "-fs", "HFS+", "-srcfolder", folder.appending(path: "image").path, "-format", "UDZO", image])
        try hdiutil(["attach", "-quiet", "-readonly", "-nobrowse", "-mountpoint", mounted.path, image])
        defer { try? hdiutil(["detach", "-quiet", mounted.path]) }
        #expect(InstallPlace.mustMove(mounted.appending(path: "Plow Latch.app")))
        #expect(!InstallPlace.mustMove(folder.appending(path: "image/Plow Latch.app")))
    }

    private func hdiutil(_ arguments: [String]) throws {
        let process = try Process.run(URL(filePath: "/usr/bin/hdiutil"), arguments: arguments)
        process.waitUntilExit()
        #expect(process.terminationStatus == 0, "hdiutil \(arguments.joined(separator: " "))")
    }
}
