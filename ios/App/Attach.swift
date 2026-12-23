import Foundation
import SplitGridKit
import UIKit
import UniformTypeIdentifiers

// Attachments for the composer (PROTOCOL.md, "Attachments"): photos, files and clipboard contents are copied into
// a temporary folder and uploaded at once; the queue (SplitGridKit) keeps their state per session.

/// Something the composer should do that started outside it: text a paste puts in, or a debug `send`.
struct ComposerEvent: Equatable {
    enum Kind: Equatable {
        case insert(String)
        case send
    }
    var seq: Int
    var key: String
    var kind: Kind
}

/// The composer and the window and session (with relay and account) an attachment is for.
struct AttachDest {
    var key: String
    var target: UploadTarget
}

/// Lets the uploader's request builder reach the model, which is made after it.
@MainActor final class ModelRef {
    weak var model: AppModel?
}

extension AppModel {
    /// Where attachments wait until they are sent.
    nonisolated static var attachFolder: URL { FileManager.default.temporaryDirectory.appending(path: "attachments", directoryHint: .isDirectory) }

    nonisolated static func removeAttachLeftovers() {
        try? FileManager.default.removeItem(at: attachFolder)
    }

    /// Drops every pending attachment (uploads stopped, copies deleted) when the relay or the account changes.
    func setUploadOrigin(_ origin: String?) {
        if origin != uploadOrigin || origin == nil { uploads.clearAll() }
        uploadOrigin = origin
        uploads.origin = origin
    }

    /// The signed `POST /api/upload` request; nil when not connected to a relay, signed out, or the attachment was
    /// made for another relay or account.
    func signedUpload(_ t: UploadTarget, ext: String, size: Int64, forceRefresh: Bool) async -> URLRequest? {
        guard let origin = uploadOrigin, t.origin == origin,
            let url = target?.uploadURL(producerId: t.producerId, sessionId: t.sessionId, ext: ext),
            let signed = await signed(url, forceRefresh: forceRefresh), uploadOrigin == origin
        else { return nil }
        var req = SplitGridKit.uploadRequest(url, size: size)
        req.setValue(signed.value(forHTTPHeaderField: "Authorization"), forHTTPHeaderField: "Authorization")
        return req
    }

    /// Whether the composer offers attaching: the window takes uploads and allows control.
    func canAttach(_ p: ProducerState, _ s: Session) -> Bool { p.uploads && p.control && s.parentId == nil }

    nonisolated private static func newAttachFile(ext: String) throws -> URL {
        let dir = attachFolder
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appending(path: "\(UUID().uuidString).\(ext)")
    }

    /// Where a pick or paste goes, taken when it is made (before any waiting), so that an attachment prepared while
    /// the account or relay changed is dropped instead of going to the new one (`UploadQueue.add` checks the origin).
    func attachDest(_ sel: Selection) -> AttachDest {
        AttachDest(key: sel.key, target: UploadTarget(producerId: sel.producerId, sessionId: sel.sessionId, origin: uploadOrigin ?? ""))
    }

    /// An image from the gallery or the clipboard: converted and scaled down off the main thread, then uploaded.
    func attachImage(_ data: Data, name: String, _ d: AttachDest) async {
        let prepared = await Task.detached(priority: .userInitiated) { () -> (URL, PreparedImage)? in
            guard let p = prepareImage(data), let url = try? Self.newAttachFile(ext: p.ext), (try? p.data.write(to: url)) != nil else { return nil }
            return (url, p)
        }.value
        guard let (url, p) = prepared else {
            uploads.add(key: d.key, target: d.target, name: name, kind: .image, ext: "jpg", file: nil, size: 0)
            return
        }
        let base = (name as NSString).deletingPathExtension
        uploads.add(key: d.key, target: d.target, name: "\(base).\(p.ext)", kind: .image, ext: p.ext, file: url, size: Int64(p.data.count))
    }

    /// A file picked in Files: copied as it is (inside its security scope), then uploaded. Over 25 MB is refused
    /// without copying.
    func attachFile(_ picked: URL, _ d: AttachDest) async {
        let name = picked.lastPathComponent
        let ext = uploadExt(forName: name)
        let copied = await Task.detached(priority: .userInitiated) { () -> (URL?, Int64) in
            let scoped = picked.startAccessingSecurityScopedResource()
            defer { if scoped { picked.stopAccessingSecurityScopedResource() } }
            let size = Int64((try? picked.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? -1)
            if size > maxUploadBytes { return (nil, size) }
            guard let dst = try? Self.newAttachFile(ext: ext), (try? FileManager.default.copyItem(at: picked, to: dst)) != nil else { return (nil, 0) }
            let real = Int64((try? dst.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
            return (dst, real)
        }.value
        let isImage = UTType(filenameExtension: ext)?.conforms(to: .image) == true
        uploads.add(key: d.key, target: d.target, name: name, kind: isImage ? .image : .file, ext: ext, file: copied.0, size: copied.1)
    }

    /// Long pasted text, as a `txt` file.
    func attachText(_ data: Data, _ d: AttachDest) {
        guard let url = try? Self.newAttachFile(ext: "txt"), (try? data.write(to: url)) != nil else {
            uploads.add(key: d.key, target: d.target, name: "Pasted text.txt", kind: .text, ext: "txt", file: nil, size: 0)
            return
        }
        uploads.add(key: d.key, target: d.target, name: "Pasted text.txt", kind: .text, ext: "txt", file: url, size: Int64(data.count))
    }

    /// What was pasted: images and files are attached, text goes into the composer, or is attached when it is long.
    /// The items come from the system's Paste (the button in "+", the field's own menu): iOS refuses, without a word,
    /// to let the app read the clipboard itself when another app filled it.
    func paste(_ providers: [NSItemProvider], _ sel: Selection) {
        let dest = attachDest(sel)
        Task {
            var texts: [String] = []
            for p in providers.prefix(10) {
                switch pasteKind(p.registeredContentTypes) {
                case .image(let type):
                    // A failed read still shows a chip, with its error.
                    await attachImage(await Self.data(p, type) ?? Data(), name: "Pasted image", dest)
                case .text(let type):
                    if let d = await Self.data(p, type), let t = pastedString(d, type), !t.isEmpty { texts.append(t) }
                case .file(let type):
                    let name = pastedFileName(p.suggestedName, type)
                    if let url = await Self.file(p, type, name: name) {
                        await attachFile(url, dest)
                        try? FileManager.default.removeItem(at: url.deletingLastPathComponent())
                    } else {
                        uploads.add(key: dest.key, target: dest.target, name: name, kind: .file, ext: uploadExt(forName: name), file: nil, size: 0)
                    }
                case nil: break
                }
            }
            guard !texts.isEmpty else { return }
            switch pastedText(texts.joined(separator: "\n")) {
            case .insert(let t): composerEvent = ComposerEvent(seq: (composerEvent?.seq ?? 0) + 1, key: sel.key, kind: .insert(t))
            case .attach(let data): attachText(data, dest)
            }
        }
    }

    private static func data(_ p: NSItemProvider, _ type: UTType) async -> Data? {
        await withCheckedContinuation { c in
            _ = p.loadDataRepresentation(for: type) { d, _ in c.resume(returning: d) }
        }
    }

    /// The pasted file, copied into a folder of its own: the system deletes its file when the handler returns.
    private static func file(_ p: NSItemProvider, _ type: UTType, name: String) async -> URL? {
        await withCheckedContinuation { c in
            _ = p.loadFileRepresentation(for: type, openInPlace: false) { url, _, _ in
                let dir = attachFolder.appending(path: "paste-\(UUID().uuidString)", directoryHint: .isDirectory)
                let dst = dir.appending(path: name)
                guard let url, (try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)) != nil,
                    (try? FileManager.default.copyItem(at: url, to: dst)) != nil
                else { return c.resume(returning: nil) }
                c.resume(returning: dst)
            }
        }
    }

    func debugComposerSend(_ sel: Selection) {
        composerEvent = ComposerEvent(seq: (composerEvent?.seq ?? 0) + 1, key: sel.key, kind: .send)
    }
}
