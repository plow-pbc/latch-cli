import Foundation
import Testing
@testable import PlowLatchUI

/// A failed setup step says why under its failure: a short line that
/// leads with what to do, and Details whenever that line isn't all of it.
nonisolated struct SetupBarTests {
    @Test func aFailedDownloadLeadsWithWhatToDo() throws {
        let error = LatchError.failed(LatchFailure(code: "releases_unreachable", message: "could not download it"))
        let reason = SetupBar.reason(error)
        #expect(reason.line == "Check your internet connection and try again.")
        let more = try #require(reason.more)
        #expect(more.contains("Plow couldn’t download the files it needs."))
        #expect(more.contains("could not download it"))
    }

    @Test func plowUnreachableIsShortenedAndKeepsTheSentenceInDetails() throws {
        let reason = SetupBar.reason(.failed(LatchFailure(code: "plow_unreachable", message: "")))
        #expect(reason.line == "Plow can’t be reached. Check your connection.")
        #expect(reason.more == "Plow can’t be reached right now. Check your internet connection, then try again.")
    }

    @Test func aSentenceShownWholeHasNoDetailsOfItsOwn() {
        // The bar still adds Details if this line is cut to fit.
        let reason = SetupBar.reason(.failed(LatchFailure(code: "plow_error", message: "")))
        #expect(reason.line == "Plow couldn’t answer just now. Try again in a moment.")
        #expect(reason.more == nil)
    }

    @Test func anUnknownFailureLeavesTheFailureAlone() {
        #expect(SetupBar.reason(.failed(LatchFailure(code: "unknown_code", message: ""))) == SetupReason(line: nil, more: nil))
    }

    @Test func latchsOwnWordsAloneStillGetDetails() {
        #expect(SetupBar.reason(.failed(LatchFailure(code: "unknown_code", message: "it broke"))) == SetupReason(line: nil, more: "it broke"))
    }

    @MainActor @Test func theBarsWordsUseCurlyApostrophes() {
        let steps: [AppModel.SetupStep] = [.app, .kitchen, .plow, .tmux, .claude]
        for step in steps {
            #expect(!step.failure.contains("'"))
        }
        for line in SetupBar.shortLines.values { #expect(!line.contains("'")) }
    }
}
