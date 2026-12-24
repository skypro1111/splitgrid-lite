import Foundation
import SplitGridKit

/// The phone's cache file (SplitGridKit `ViewCache`; ios/README.md, "Cache"): Application Support/ViewCache,
/// readable once the phone was unlocked after a restart (the app may run in the background), and not backed up.
/// An actor, so encoding and writing stay off the main thread and happen one at a time.
actor ViewCacheStore {
    private let dir: URL
    private var file: URL { dir.appendingPathComponent("view-cache.json") }
    /// Saves made before the last `clear` (by the epoch the app passed) are dropped, so a late write can't bring a
    /// signed-out account's cache back.
    private var minEpoch = 0

    init() {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        dir = base.appendingPathComponent("ViewCache", isDirectory: true)
    }

    /// The cache of `origin`, if there is one that is not too old.
    func load(origin: String, now: Double) -> ViewCache? {
        guard let data = try? Data(contentsOf: file) else { return nil }
        // Another relay or account's, too old, or unreadable: nothing to keep it for.
        guard let cache = ViewCache.decode(data, origin: origin, now: now) else {
            try? FileManager.default.removeItem(at: file)
            return nil
        }
        return cache
    }

    func save(_ cache: ViewCache, epoch: Int) {
        guard epoch >= minEpoch else { return }
        guard let data = cache.encoded() else {
            try? FileManager.default.removeItem(at: file)
            return
        }
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            var d = dir
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? d.setResourceValues(values)
            try data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            // An atomic write puts a new file in place: mark it again.
            var f = file
            try? f.setResourceValues(values)
        } catch {
            // A cache only: the next save tries again.
        }
    }

    /// Deletes the file; saves from before `epoch` are dropped from now on.
    func clear(epoch: Int) {
        minEpoch = max(minEpoch, epoch)
        try? FileManager.default.removeItem(at: file)
    }
}
