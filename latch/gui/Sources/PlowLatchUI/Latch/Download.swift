import Foundation

/// How far the download setup is waiting on has got, as latch and its
/// installer say it in the state folder's `app-update`: `download.part`, the
/// file arriving, and `download.headers`, the response's headers with its size.
nonisolated struct Download: Equatable {
    var received: Int
    var total: Int

    var fraction: Double { Double(received) / Double(total) }
    var amount: String { "\(received / 1_000_000) of \(total / 1_000_000) MB" }

    /// nil with nothing arriving, or nothing to say its size: a response
    /// that isn't the file (a redirect), or a size under a megabyte.
    static func current(in stateDir: String) -> Download? {
        let folder = URL(filePath: stateDir).appending(path: "app-update")
        guard let headers = try? String(contentsOf: folder.appending(path: "download.headers"), encoding: .utf8) else { return nil }
        var total: Int?
        var ok = true
        // curl keeps each response's headers: the last one's are the file's.
        for line in headers.lowercased().split(whereSeparator: \.isNewline) {
            if line.hasPrefix("http/") {
                (total, ok) = (nil, line.split(separator: " ").dropFirst().first == "200")
            } else if line.hasPrefix("content-length:") {
                total = Int(line.dropFirst("content-length:".count).trimmingCharacters(in: .whitespaces))
            }
        }
        let part = folder.appending(path: "download.part").resolvingSymlinksInPath()
        guard ok, let total, total >= 1_000_000,
              let received = (try? FileManager.default.attributesOfItem(atPath: part.path))?[.size] as? Int,
              received <= total else { return nil }
        return Download(received: received, total: total)
    }
}
