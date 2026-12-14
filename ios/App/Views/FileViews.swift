import Foundation
import SplitGridKit
import SwiftUI

/// Files the agents named: fetched from the Mac through the relay into a temporary folder, then shown by Quick Look
/// (images, audio, video, PDF, office documents). One shown at a time; its folder goes when Quick Look closes.
@MainActor
@Observable
final class FileFetcher {
    enum Phase: Equatable {
        /// 0…1, or nil while the size isn't known yet.
        case loading(Double?)
        case failed(String)
    }

    /// By the file's path on the Mac.
    private(set) var phases: [String: Phase] = [:]
    /// The local copy Quick Look shows.
    var preview: URL? {
        didSet {
            if preview == nil, let old = oldValue { try? FileManager.default.removeItem(at: old.deletingLastPathComponent()) }
        }
    }

    @ObservationIgnored weak var model: AppModel?
    @ObservationIgnored private var tasks: [String: Task<Void, Never>] = [:]

    nonisolated static var folder: URL { FileManager.default.temporaryDirectory.appending(path: "sg-files", directoryHint: .isDirectory) }

    /// Copies left by an earlier run (the app was killed while one was shown).
    nonisolated static func removeLeftovers() {
        try? FileManager.default.removeItem(at: folder)
    }

    func open(_ file: ItemFile, _ sel: Selection) {
        if case .loading = phases[file.path] { return }
        if file.size > maxFileBytes {
            phases[file.path] = .failed(fileFailure(status: 413, error: nil))
            return
        }
        phases[file.path] = .loading(nil)
        tasks[file.path] = Task { [weak self] in
            let result = await self?.fetch(file, sel)
            guard let self, !Task.isCancelled else { return }
            self.tasks[file.path] = nil
            switch result {
            case .success(let url):
                self.phases[file.path] = nil
                self.preview = url
            case .failure(let why):
                self.phases[file.path] = .failed(why.text)
            case nil:
                self.phases[file.path] = nil
            }
        }
    }

    func cancel(_ path: String) {
        tasks.removeValue(forKey: path)?.cancel()
        phases[path] = nil
    }

    struct Failure: Error { let text: String }

    private func fetch(_ file: ItemFile, _ sel: Selection) async -> Result<URL, Failure> {
        var refreshed = false
        while true {
            guard let req = await model?.fileRequest(file, sel, forceRefresh: refreshed) else {
                return .failure(Failure(text: "Not connected to the relay."))
            }
            let box = TaskBox()
            // Progress from the task's own counters (a per-task delegate isn't told of a download's bytes).
            let poll = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(250))
                    guard let t = box.task, let self, case .loading = self.phases[file.path] else { continue }
                    let total = t.countOfBytesExpectedToReceive
                    self.phases[file.path] = .loading(total > 0 ? min(1, Double(t.countOfBytesReceived) / Double(total)) : nil)
                }
            }
            defer { poll.cancel() }
            let downloaded: URL
            let response: URLResponse
            do {
                (downloaded, response) = try await Self.download(req, box)
            } catch {
                if Task.isCancelled { return .failure(Failure(text: "Cancelled.")) }
                return .failure(Failure(text: "The download broke off: \(error.localizedDescription)"))
            }
            defer { try? FileManager.default.removeItem(at: downloaded) }
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            if status == 401, !refreshed {
                refreshed = true
                continue
            }
            if status != 200 {
                let body = try? Data(contentsOf: downloaded)
                let error = body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }?["error"] as? String
                return .failure(Failure(text: fileFailure(status: status, error: error)))
            }
            // A pull that broke off after the headers ends short of its Content-Length.
            let got = (try? FileManager.default.attributesOfItem(atPath: downloaded.path())[.size] as? Int) ?? -1
            if response.expectedContentLength >= 0, Int64(got) != response.expectedContentLength {
                return .failure(Failure(text: "The download broke off; try again."))
            }
            let dir = Self.folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
            let dest = dir.appending(path: localFileName(file.name))
            do {
                try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                try FileManager.default.moveItem(at: downloaded, to: dest)
            } catch {
                return .failure(Failure(text: "Couldn't keep the file: \(error.localizedDescription)"))
            }
            return .success(dest)
        }
    }
}

final class TaskBox: @unchecked Sendable {
    var task: URLSessionDownloadTask?
}

extension FileFetcher {
    /// A download task (cancelled with the calling task); the file is moved out of URLSession's hands first.
    nonisolated static func download(_ req: URLRequest, _ box: TaskBox) async throws -> (URL, URLResponse) {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (cont: CheckedContinuation<(URL, URLResponse), Error>) in
                let t = URLSession.shared.downloadTask(with: req) { url, resp, err in
                    guard let url, let resp else { return cont.resume(throwing: err ?? URLError(.unknown)) }
                    let keep = FileManager.default.temporaryDirectory.appending(path: "sg-dl-\(UUID().uuidString)")
                    do {
                        try FileManager.default.moveItem(at: url, to: keep)
                        cont.resume(returning: (keep, resp))
                    } catch {
                        cont.resume(throwing: error)
                    }
                }
                box.task = t
                t.resume()
            }
        } onCancel: {
            box.task?.cancel()
        }
    }
}

/// The files a message names, one row each: tap to open, tap again while loading to cancel.
struct FileChips: View {
    let files: [ItemFile]
    let sel: Selection?
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(files, id: \.path) { f in
                FileChip(file: f, phase: model.files.phases[f.path]) {
                    guard let sel else { return }
                    if case .loading = model.files.phases[f.path] { model.files.cancel(f.path) } else { model.files.open(f, sel) }
                }
            }
        }
    }
}

private struct FileChip: View {
    let file: ItemFile
    let phase: FileFetcher.Phase?
    let tap: () -> Void

    private var icon: String {
        switch file.kind {
        case "image": "photo"
        case "audio": "waveform"
        case "video": "film"
        default: "doc.richtext"
        }
    }

    var body: some View {
        Button(action: tap) {
            HStack(spacing: 10) {
                Image(systemName: icon).font(.title3).foregroundStyle(.tint).frame(width: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text(file.name).font(.callout).lineLimit(1).truncationMode(.middle).foregroundStyle(.primary)
                    switch phase {
                    case .failed(let why):
                        Text(why).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    case .loading:
                        Text("Getting it from the Mac… tap to cancel").font(.caption).foregroundStyle(.secondary)
                    case nil:
                        Text(fileSizeText(file.size)).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 4)
                switch phase {
                case .loading(let p?): ProgressView(value: p).progressViewStyle(.circular).controlSize(.small)
                case .loading(nil): ProgressView().controlSize(.small)
                default: Image(systemName: "eye").foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(Color.secondary.opacity(0.1), in: RoundedRectangle(cornerRadius: 12))
            .contentShape(RoundedRectangle(cornerRadius: 12))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open \(file.name)")
    }
}
