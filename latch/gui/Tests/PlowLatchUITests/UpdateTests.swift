import Foundation
import Synchronization
import Testing
@testable import PlowLatchUI

/// A latch whose `update --check` says a newer build is published, and
/// whose `update` answers as scripted; it counts them.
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

/// A latch whose install is unfinished until an `update` works, and whose
/// `clis` works but for the tool `failing` names.
final class FinishingClient: LatchClient, @unchecked Sendable {
    private let counted = Mutex<[String]>([])
    var calls: [String] { counted.withLock { $0 } }
    private let finished = Mutex(false)
    var installs: Result<UpdateResult, LatchError> = .success(UpdateResult(updated: true))
    var stateDir = "/s"
    /// What there was to show as `update` began, before it downloads.
    private(set) var shownAtUpdate: Download?

    var statusError: LatchError?
    func localStatus() async throws -> LocalStatus {
        if let statusError { throw statusError }
        return try Fixtures.decode(finished.withLock { $0 } ? Fixtures.loggedOut : Fixtures.unfinished)
    }
    func update(tag: String?) async throws -> UpdateResult {
        counted.withLock { $0.append("update \(tag ?? "")") }
        shownAtUpdate = Download.current(in: updateFolder)
        let result = try installs.get()
        finished.withLock { $0 = true }
        return result
    }
    var failing: (tool: String, error: LatchError)?
    func cli(_ name: String) async throws {
        counted.withLock { $0.append(name) }
        if let failing, failing.tool == name { throw failing.error }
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
        // and it says to open Plow again.
        #expect(app.updateInstalled && !app.updateAvailable)
        #expect(client.calls == ["update --check", "update", "update --check", "update", "update --check"])
    }

    /// Setup finishes the app's own install with its own build, then sees to
    /// each tool. A failure stops it, says why, and Try Again picks it up
    /// there; only a tool's lets onboarding go on without it.
    @Test func setupStopsAtAFailureAndTryAgainPicksItUpThere() async {
        let client = FinishingClient()
        let refused = LatchError.failed(LatchFailure(code: "releases_unreachable", message: "could not download it"))
        client.installs = .failure(refused)
        client.failing = ("claude", refused)
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: nil)
        await app.setUp()
        #expect(app.loading == .init(step: .app, error: refused) && app.finishing == app.loading)
        #expect(client.calls == ["update v0.1.0-1342"])

        client.installs = .success(UpdateResult(updated: true))
        await app.setUp()
        #expect(app.status?.unfinishedInstall == nil)
        #expect(app.loading == .init(step: .claude, error: refused) && app.finishing == nil)
        #expect(client.calls == ["update v0.1.0-1342", "update v0.1.0-1342", "kitchen", "plow", "tmux", "claude"])

        // Settings still says so, and its Retry doesn't bring the screen back.
        app.continueWithoutTeams()
        #expect(app.loading == nil && app.setup?.error == refused)
        client.failing = nil
        await app.setUp()
        #expect(app.setup == nil && app.teamsSetUp)
        #expect(client.calls.suffix(2) == ["claude", "claude"])
    }

    /// Whether the install is finished can't be read: setup stops there,
    /// not taking it as done, and Try Again asks again. The main window,
    /// which knows of nothing unfinished, stays usable.
    @Test func setupWaitsForAStatusItCantRead() async {
        let client = FinishingClient(), failed = LatchError.unreachable("No status.")
        client.statusError = failed
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: nil)
        await app.setUp()
        #expect(app.loading == .init(step: .app, error: failed) && app.finishing == nil && client.calls.isEmpty)
        client.statusError = nil
        await app.setUp()
        #expect(app.setup == nil && client.calls == ["update v0.1.0-1342", "kitchen", "plow", "tmux", "claude"])
    }

    /// A run killed mid-download leaves its files behind; they aren't shown
    /// as the next one's. A folder in the way is left alone.
    @Test func aDownloadLeftBehindIsNotShown() async throws {
        let state = ContractTests.latchDir.appending(path: "../.dev/tests/left-\(UUID().uuidString.prefix(8))").standardized
        let folder = state.appending(path: "app-update")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: state) }
        try "content-length: 2000000\n".write(to: folder.appending(path: "download.headers"), atomically: true, encoding: .utf8)
        let kept = folder.appending(path: "download.part/kept")
        try FileManager.default.createDirectory(at: kept, withIntermediateDirectories: true)
        #expect(Download.current(in: folder) != nil)
        let client = FinishingClient()
        client.stateDir = state.path
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: state.path), preferences: nil)
        await app.setUp()
        #expect(client.calls.first == "update v0.1.0-1342" && client.shownAtUpdate == nil)
        #expect(FileManager.default.fileExists(atPath: kept.path))
    }

    /// The line changes with each phase and names no internal tool.
    @Test func setupSaysOneLineForEachPhase() {
        let teams = "Setting up teams…"
        #expect(AppModel.SetupStep.allCases.map(\.line) == ["Installing the agent browser…", teams, teams, teams, teams])
    }

    /// A latch built from a checkout installs no tools: setup is over, with
    /// nothing to say.
    @Test func aDevBuildIsNotHeldOnTheLoadingScreen() async {
        let client = FinishingClient()
        client.failing = ("kitchen", .failed(LatchFailure(code: "local_build", message: "built from a checkout")))
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/s"), preferences: nil)
        await app.setUp()
        #expect(app.setup == nil && !app.teamsSetUp && client.calls.last == "kitchen")
    }
}

/// Off the main actor: mounting a disk image takes seconds.
nonisolated struct InstallPlaceTests {
    /// An app on a disk image, mounted read-only as Finder mounts one, is
    /// asked to move; the same app in a writable folder isn't.
    @Test func onlyAnAppOnAReadOnlyVolumeIsAskedToMove() throws {
        let folder = ContractTests.latchDir.appending(path: "../.dev/tests/move-\(UUID().uuidString.prefix(8))").standardized
        let app = folder.appending(path: "image/Plow.app/Contents")
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let image = folder.appending(path: "image.dmg").path, mounted = folder.appending(path: "mounted")
        try hdiutil(["create", "-quiet", "-fs", "HFS+", "-srcfolder", folder.appending(path: "image").path, "-format", "UDZO", image])
        try hdiutil(["attach", "-quiet", "-readonly", "-nobrowse", "-mountpoint", mounted.path, image])
        defer { try? hdiutil(["detach", "-quiet", mounted.path]) }
        #expect(InstallPlace.mustMove(mounted.appending(path: "Plow.app")))
        #expect(!InstallPlace.mustMove(folder.appending(path: "image/Plow.app")))
    }

    private func hdiutil(_ arguments: [String]) throws {
        let process = try Process.run(URL(filePath: "/usr/bin/hdiutil"), arguments: arguments)
        process.waitUntilExit()
        #expect(process.terminationStatus == 0, "hdiutil \(arguments.joined(separator: " "))")
    }
}
