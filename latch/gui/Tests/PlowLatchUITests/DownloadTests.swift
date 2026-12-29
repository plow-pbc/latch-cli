import Foundation
import Testing
@testable import PlowLatchUI

nonisolated struct DownloadTests {
    /// A state folder with these response headers and, unless nil, this many
    /// bytes arrived, linked as the installer's `download` links them.
    private func read(_ headers: String, arrived: Int?) throws -> Download? {
        let state = ContractTests.latchDir.appending(path: "../.dev/tests/download-\(UUID().uuidString.prefix(8))").standardized
        let folder = state.appending(path: "app-update")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: state) }
        try headers.write(to: folder.appending(path: "download.headers"), atomically: true, encoding: .utf8)
        if let arrived {
            let file = folder.appending(path: "archive")
            try Data(count: arrived).write(to: file)
            try FileManager.default.createSymbolicLink(at: folder.appending(path: "download.part"), withDestinationURL: file)
        }
        return Download.current(in: state.path)
    }

    @Test func aFileSaysHowMuchOfItHasArrived() throws {
        let redirected = "HTTP/2 302 \r\ncontent-length: 0\r\n\r\nHTTP/2 200 \r\nContent-Length: 3500000\r\n\r\n"
        let download = try #require(try read(redirected, arrived: 1_400_000))
        #expect(download.amount == "1 of 3 MB")
        #expect(download.fraction == 0.4)
    }

    @Test(arguments: [
        // Still on the redirect; no size; more than the size; too small to
        // show in megabytes; nothing arriving yet.
        ("HTTP/2 302\r\ncontent-length: 5000000\r\n", 10),
        ("HTTP/2 200\r\ntransfer-encoding: chunked\r\n", 10),
        ("content-length: 2000000\n", 2_000_001),
        ("content-length: 700000\n", 10),
        ("content-length: 2000000\n", nil),
    ] as [(String, Int?)])
    func nothingIsShownWithoutARealSize(headers: String, arrived: Int?) throws {
        #expect(try read(headers, arrived: arrived) == nil)
    }
}
