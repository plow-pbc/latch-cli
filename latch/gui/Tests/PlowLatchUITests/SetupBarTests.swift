import Foundation
import Testing
@testable import PlowLatchUI

/// A failed setup step says why under its failure, as `ErrorText` would:
/// the app's sentence, and Details when latch said more.
nonisolated struct SetupBarTests {
    @Test func aFailedDownloadSaysWhyWithDetails() {
        let error = LatchError.failed(LatchFailure(code: "releases_unreachable", message: "could not download it"))
        let reason = SetupBar.reason(error)
        #expect(reason.said == ErrorCopy.sentence(error))
        #expect(reason.said != nil)
        #expect(reason.details == "could not download it")
    }

    @Test func aReasonWithoutLatchsWordsHasNoDetails() {
        let reason = SetupBar.reason(.failed(LatchFailure(code: "plow_unreachable", message: "")))
        #expect(reason.said == "Plow can't be reached right now. Check your internet connection, then try again.")
        #expect(reason.details == nil)
    }

    @Test func anUnknownFailureLeavesTheFailureAlone() {
        let reason = SetupBar.reason(.failed(LatchFailure(code: "unknown_code", message: "")))
        #expect(reason.said == nil && reason.details == nil)
    }

    @Test func latchsOwnWordsAloneStillGetDetails() {
        let reason = SetupBar.reason(.failed(LatchFailure(code: "unknown_code", message: "it broke")))
        #expect(reason.said == nil && reason.details == "it broke")
    }
}
