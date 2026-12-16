import SplitGridKit
import SwiftUI

/// The composer's "+": photos, files, or what the clipboard holds. The clipboard is read only when Paste is picked.
struct AttachMenu: View {
    let photos: () -> Void
    let files: () -> Void
    let paste: () -> Void

    var body: some View {
        Menu {
            Button("Photo Library", systemImage: "photo.on.rectangle", action: photos)
            Button("Files", systemImage: "folder", action: files)
            Button("Paste", systemImage: "doc.on.clipboard", action: paste)
        } label: {
            Image(systemName: "plus").font(.body.weight(.semibold)).frame(width: 36, height: 36)
                .background(Circle().fill(Color.secondary.opacity(0.15)))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Attach")
        .accessibilityHint("Attach a photo, a file or what you copied")
    }
}

/// The attachments above the prompt field: a picture or an icon, the name and size, and how the upload goes.
struct AttachmentChips: View {
    let items: [SplitGridKit.Attachment]
    let remove: (String) -> Void
    let retry: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(items) { a in
                        AttachmentChip(item: a, remove: { remove(a.id) }, retry: { retry(a.id) })
                    }
                }
                .padding(.top, 6)
            }
            if let failed = items.first(where: { if case .failed = $0.state { true } else { false } }), case .failed(let why, _) = failed.state {
                StatusLine(kind: .error("\(failed.name): \(why)"))
            }
        }
    }
}

struct AttachmentChip: View {
    let item: SplitGridKit.Attachment
    let remove: () -> Void
    let retry: () -> Void
    @State private var thumb: CGImage?

    var body: some View {
        HStack(spacing: 8) {
            ZStack {
                if let thumb {
                    Image(decorative: thumb, scale: 1).resizable().scaledToFill()
                } else {
                    Image(systemName: icon).font(.title3).foregroundStyle(.secondary)
                }
                overlay
            }
            .frame(width: 44, height: 44)
            .background(Color.secondary.opacity(0.12))
            .clipShape(RoundedRectangle(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 2) {
                Text(item.name).font(.caption.weight(.medium)).lineLimit(1).truncationMode(.middle)
                Text(detail).font(.caption2).foregroundStyle(isFailed ? .red : .secondary).lineLimit(1)
            }
            .frame(maxWidth: 130, alignment: .leading)
            if case .failed(_, true) = item.state {
                Button("Retry", systemImage: "arrow.clockwise", action: retry)
                    .labelStyle(.iconOnly).font(.callout.weight(.semibold)).buttonStyle(.borderless)
            }
        }
        .padding(6)
        .padding(.trailing, 14)
        .background(RoundedRectangle(cornerRadius: 12).fill(Color.secondary.opacity(0.1)))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(isFailed ? Color.red.opacity(0.6) : .clear))
        .overlay(alignment: .topTrailing) {
            Button(action: remove) {
                Image(systemName: "xmark.circle.fill").font(.body).symbolRenderingMode(.palette).foregroundStyle(.white, Color.secondary)
            }
            .buttonStyle(.plain)
            .offset(x: 6, y: -6)
            .accessibilityLabel("Remove \(item.name)")
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(item.name), \(detail)")
        .task(id: item.localURL) {
            guard item.kind == .image, let url = item.localURL else { return }
            thumb = await Task.detached(priority: .utility) { imageThumbnail(url, maxSide: 132) }.value
        }
    }

    private var isFailed: Bool { if case .failed = item.state { true } else { false } }

    private var icon: String {
        switch item.kind {
        case .image: "photo"
        case .text: "doc.plaintext"
        case .file: "doc"
        }
    }

    @ViewBuilder private var overlay: some View {
        switch item.state {
        case .queued, .uploading:
            ZStack {
                Color.black.opacity(0.35)
                if case .uploading(let f) = item.state, f > 0 {
                    ProgressView(value: f).progressViewStyle(.circular).tint(.white)
                } else {
                    ProgressView().tint(.white)
                }
            }
        case .failed:
            ZStack {
                Color.black.opacity(0.35)
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
            }
        case .uploaded:
            EmptyView()
        }
    }

    private var detail: String {
        switch item.state {
        case .queued: "Waiting…"
        case .uploading(let f): f > 0 ? "Uploading \(Int(f * 100))%" : "Uploading…"
        case .uploaded: item.size > 0 ? fileSizeText(Double(item.size)) : "Ready"
        case .failed(let why, _): item.size > maxUploadBytes ? "\(fileSizeText(Double(item.size))), too large" : why
        }
    }
}
