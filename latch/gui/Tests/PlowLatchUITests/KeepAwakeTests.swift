import Testing
@testable import PlowLatchUI

/// "Keep this Mac awake while plugged in", on Start and in Host Settings.
@MainActor
struct KeepAwakeTests {
    let off = Fixtures.keepAwake(#"{"display_awake":"safari","enabled":false,"held":false,"reason":"disabled"}"#)
    let held = Fixtures.keepAwake(#"{"enabled":true,"held":true,"reason":null}"#)

    /// The switch runs `settings set --keep-awake`, then shows what latch
    /// reads back, not what was clicked.
    @Test func theSwitchShowsWhatLatchReadsBack() async throws {
        let client = ScriptedClient { _ in nil }
        client.status = off
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        await app.refreshStatus()
        #expect(!app.keepAwakeBinding.wrappedValue && app.canSetKeepAwake)
        // Saved, but latch still reads it off: the switch stays off.
        app.keepAwakeBinding.wrappedValue = true
        await waitUntil { client.performed.count == 1 && app.savingSleep == nil }
        #expect(client.performed == [["settings", "set", "--keep-awake", "on"]])
        #expect(!app.keepAwakeBinding.wrappedValue)
        // Latch reads it on and held: on, and said.
        client.status = held
        app.keepAwakeBinding.wrappedValue = true
        await waitUntil { client.performed.count == 2 && app.savingSleep == nil }
        #expect(app.keepAwakeBinding.wrappedValue)
        #expect(app.status?.thisMachine.hosting.keepAwake?.said() == "Plow is keeping this Mac awake while it's plugged in.")
        client.status = off
        app.keepAwakeBinding.wrappedValue = false
        await waitUntil { client.performed.count == 3 && app.savingSleep == nil }
        #expect(client.performed.last == ["settings", "set", "--keep-awake", "off"])
        #expect(!app.keepAwakeBinding.wrappedValue)
    }

    /// A refused save is said; the switch keeps latch's word.
    @Test func aFailedSaveIsSaid() async {
        let client = ScriptedClient { _ in nil }
        client.status = off
        client.serveFailure = LatchFailure(code: "state_unwritable", message: "settings.json could not be written")
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        await app.refreshStatus()
        app.keepAwakeBinding.wrappedValue = true
        await waitUntil { app.keepAwakeError != nil }
        #expect(!app.keepAwakeBinding.wrappedValue)
    }

    /// Start follows this Mac's status: unplugged after showing "keeping
    /// awake", its line says the Mac sleeps on battery.
    @Test func startFollowsThePowerSource() async {
        let client = ScriptedClient { _ in nil }
        client.followed = [held, Fixtures.keepAwake(#"{"enabled":true,"held":false,"reason":"on_battery"}"#)]
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        let flow = app.stage(.start)
        let showing = Task { await flow.startAppeared() }
        await waitUntil { app.status?.thisMachine.hosting.keepAwake?.reason == "on_battery" }
        #expect(app.status?.thisMachine.hosting.keepAwake?.said() == "This setting is inactive on battery.")
        showing.cancel()
    }

    /// While a save runs the switch stays settable, so it's never disabled
    /// in the middle of its own click (which left it drawn with no knob); a
    /// second click meanwhile is dropped.
    @Test func theSwitchStaysSettableWhileItSaves() async {
        let client = ScriptedClient { _ in nil }
        client.status = off
        let saving = Gate()
        client.holds["settings set --keep-awake on"] = saving
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        await app.refreshStatus()
        #expect(app.canSetDisplayAwake)
        app.keepAwakeBinding.wrappedValue = true
        await waitUntil { app.savingSleep == .system }
        #expect(!app.canSetDisplayAwake)
        #expect(app.canSetKeepAwake)
        app.keepAwakeBinding.wrappedValue = false
        await Task.yield()
        client.status = held
        saving.open()
        await waitUntil { app.savingSleep == nil }
        #expect(client.performed == [["settings", "set", "--keep-awake", "on"]])
        #expect(app.keepAwakeBinding.wrappedValue)
    }

    /// Unreadable settings: no switch to set.
    @Test func unreadableSettingsCantBeSet() async {
        let client = ScriptedClient { _ in nil }
        client.status = Fixtures.keepAwake("null")
        let app = AppModel(client: client, store: ProgressStore(memory: .init(), stateDir: "/Users/me/.latch"), still: true)
        await app.refreshStatus()
        #expect(app.status?.thisMachine.hosting.keepAwake == nil)
        #expect(!app.canSetKeepAwake)
    }

    /// What the host makes of an on switch, in words; off says nothing.
    @Test func eachReasonIsSaid() {
        func said(_ held: Bool?, _ reason: String?, enabled: Bool = true, willRun: Bool = false) -> String? {
            LocalStatus.KeepAwake(enabled: enabled, held: held, reason: reason).said(willRun: willRun)
        }
        #expect(said(false, "disabled", enabled: false) == nil)
        #expect(said(nil, nil) == nil)
        #expect(said(false, "not_serving") == "Plow isn't running, so this Mac sleeps as usual.")
        // Start, with Run Latch now on: it's about to run.
        #expect(said(false, "not_serving", willRun: true) == "Once Plow is running, it keeps this Mac awake while it's plugged in.")
        #expect(said(false, "on_battery", willRun: true) == "This setting is inactive on battery.")
        #expect(said(false, "on_battery") == "This setting is inactive on battery.")
        #expect(said(false, "refused") == "macOS didn't let Plow keep this Mac awake.")
        #expect(said(false, "unknown") == "This setting is inactive because Plow can't tell whether this Mac is plugged in.")
    }
}
