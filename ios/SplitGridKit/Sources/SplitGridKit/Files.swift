import Foundation

// Media files the agents name (PROTOCOL.md, "Files"): the relay's `/api/file` pulls one from the Mac, and the app
// keeps it in a temporary folder while Quick Look shows it.

extension RelayTarget {
    /// `GET /api/file` on the relay: the socket's host over https (http for the dev relay), with the file's address.
    public func fileURL(producerId: String, sessionId: String, path: String) -> URL? {
        guard var c = URLComponents(url: socketURL, resolvingAgainstBaseURL: false) else { return nil }
        c.scheme = c.scheme == "wss" ? "https" : "http"
        c.path = "/api/file"
        c.queryItems = [URLQueryItem(name: "producer", value: producerId), URLQueryItem(name: "session", value: sessionId), URLQueryItem(name: "path", value: path)]
        // `+` in a path must not read as a space.
        c.percentEncodedQuery = c.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        return c.url
    }
}

/// The largest file the relay sends (and Lite reads).
public let maxFileBytes: Double = 100 * 1024 * 1024

/// What went wrong opening a file, in words for the chip.
public func fileFailure(status: Int, error: String?) -> String {
    switch (status, error) {
    case (403, "files_disabled"), (403, "opening files is off in this window"):
        "Opening files is off on the Mac: Lite → Settings → Remote."
    case (413, _): "Too large: files up to 100 MB open on the phone."
    case (404, "unknown session"), (404, "unknown_session"): "The session is gone."
    case (404, _): "The file is gone, or the Mac no longer offers it."
    case (429, _): "Too many files at once; try again shortly."
    case (401, _): "Sign in again to open files."
    case (503, _): "The window is offline."
    case (504, _): "The Mac didn't answer."
    default: "Couldn't get the file" + (error.map { " (\($0))" } ?? " (HTTP \(status))") + "."
    }
}

/// A file size the way the chip shows it: "820 KB", "12.4 MB".
public func fileSizeText(_ bytes: Double) -> String {
    ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
}

/// A name that is safe as the last part of a local path, keeping the extension Quick Look goes by.
public func localFileName(_ name: String) -> String {
    let cleaned = name.replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: ":", with: "_")
    let trimmed = cleaned.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.isEmpty || trimmed.hasPrefix(".") ? "file" + trimmed : trimmed
}
