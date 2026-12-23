import Foundation

// Folder paths in the folder picker (PROTOCOL.md `listDir`): shown with `~` for the home folder, split into
// breadcrumbs. A port of remote/lib/dirpath.ts.

func trimTrailingSlashes(_ s: String) -> String {
    var s = s
    while s.hasSuffix("/") { s.removeLast() }
    return s
}

/// `/Users/me/src` → `~/src` when it is under the home folder.
public func tildePath(_ path: String, home: String?) -> String {
    guard let home, home != "/" else { return path }
    let h = trimTrailingSlashes(home)
    if path == h { return "~" }
    if path.hasPrefix(h + "/") { return "~" + path.dropFirst(h.count) }
    return path
}

public func joinPath(_ dir: String, _ name: String) -> String { dir.hasSuffix("/") ? dir + name : "\(dir)/\(name)" }

public struct Crumb: Sendable, Equatable, Hashable {
    public var label: String
    public var path: String
    public init(label: String, path: String) {
        self.label = label
        self.path = path
    }
}

/// The crumbs of a listed folder: `~` and what follows when under home, else `/` and the segments.
public func crumbs(_ path: String, home: String) -> [Crumb] {
    let h = trimTrailingSlashes(home)
    let underHome = !h.isEmpty && h != "/" && (path == h || path.hasPrefix(h + "/"))
    var out: [Crumb] = []
    var base: String
    let rest: Substring
    if underHome {
        out.append(Crumb(label: "~", path: h))
        base = h
        rest = path.dropFirst(h.count)
    } else {
        out.append(Crumb(label: "/", path: "/"))
        base = ""
        rest = Substring(path)
    }
    for seg in rest.split(separator: "/") where !seg.isEmpty {
        base += "/\(seg)"
        out.append(Crumb(label: String(seg), path: base))
    }
    return out
}
