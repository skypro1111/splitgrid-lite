import SplitGridKit
import SwiftUI

/// The composer's "+": photos, files, or what the clipboard holds. A popover and not a menu, because only the system's
/// paste button, which a menu can't hold, reads the clipboard without asking; it is grey when there is nothing to paste.
struct AttachMenu: View {
    let photos: () -> Void
    let files: () -> Void
    let paste: ([NSItemProvider]) -> Void
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            Image(systemName: "plus").font(.body.weight(.semibold)).foregroundStyle(.secondary).frame(width: 32, height: 32)
                .background(Circle().fill(Color.secondary.opacity(0.14)))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Attach")
        .accessibilityHint("Attach a photo, a file or what you copied")
        .popover(isPresented: $open) {
            VStack(alignment: .leading, spacing: 4) {
                row("Photo Library", "photo.on.rectangle", photos)
                row("Files", "folder", files)
                PasteButton(supportedContentTypes: [.item]) { items in
                    open = false
                    paste(items)
                }
                .labelStyle(.titleAndIcon)
                .buttonBorderShape(.capsule)
                .padding(.horizontal, 8)
                .padding(.top, 4)
            }
            .padding(12)
            .presentationCompactAdaptation(.popover)
        }
    }

    private func row(_ title: String, _ symbol: String, _ action: @escaping () -> Void) -> some View {
        Button {
            open = false
            // A picker asked for while the popover is still closing never opens.
            Task {
                try? await Task.sleep(for: .milliseconds(600))
                action()
            }
        } label: {
            Label(title, systemImage: symbol).padding(.horizontal, 8).frame(minWidth: 180, minHeight: 44, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// The prompt's text field: grows to six lines, and its own Paste (hold the field, or ⌘V) also takes pictures, files
/// and long text, which SwiftUI's TextField doesn't offer. `onPaste` nil: text only.
struct PromptField: UIViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    let placeholder: String
    let enabled: Bool
    let onPaste: (([NSItemProvider]) -> Void)?

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> PasteTextView {
        let v = PasteTextView()
        v.delegate = context.coordinator
        v.font = .preferredFont(forTextStyle: .body)
        v.adjustsFontForContentSizeCategory = true
        v.backgroundColor = .clear
        v.textContainerInset = .zero
        v.textContainer.lineFragmentPadding = 0
        v.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        v.hint.font = v.font
        v.hint.adjustsFontForContentSizeCategory = true
        v.hint.textColor = .placeholderText
        v.hint.isAccessibilityElement = false
        v.addSubview(v.hint)
        v.accessibilityLabel = "Prompt"
        return v
    }

    func updateUIView(_ v: PasteTextView, context: Context) {
        context.coordinator.parent = self
        // Not while a word is being composed (marked text): setting the text would end it.
        if v.text != text, v.markedTextRange == nil { v.text = text }
        v.hint.text = placeholder
        v.hint.isHidden = !v.text.isEmpty
        v.accessibilityHint = placeholder
        v.onPaste = onPaste
        v.isEditable = enabled
        v.isSelectable = enabled
        v.setNeedsLayout()
        if focused != v.isFirstResponder {
            let want = focused && enabled
            Task { @MainActor in
                if want, !v.isFirstResponder { v.becomeFirstResponder() } else if !want, v.isFirstResponder { v.resignFirstResponder() }
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView v: PasteTextView, context: Context) -> CGSize? {
        guard let w = proposal.width, w > 0, w.isFinite else { return nil }
        let line = v.font?.lineHeight ?? 20
        let full = v.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude)).height
        return CGSize(width: w, height: ceil(min(max(full, line), line * 6)))
    }

    @MainActor final class Coordinator: NSObject, UITextViewDelegate {
        var parent: PromptField
        init(_ p: PromptField) { parent = p }
        func textViewDidChange(_ v: UITextView) {
            (v as? PasteTextView)?.hint.isHidden = !v.text.isEmpty
            parent.text = v.text
        }
        func textViewDidBeginEditing(_ v: UITextView) { if !parent.focused { parent.focused = true } }
        func textViewDidEndEditing(_ v: UITextView) { if parent.focused { parent.focused = false } }
    }
}

final class PasteTextView: UITextView {
    let hint = UILabel()
    var onPaste: (([NSItemProvider]) -> Void)?

    override func layoutSubviews() {
        super.layoutSubviews()
        hint.frame = CGRect(x: 0, y: 0, width: bounds.width, height: ceil(hint.font.lineHeight))
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        // Counting the items doesn't read them, so iOS doesn't ask.
        if action == #selector(paste(_:)), onPaste != nil, isEditable, UIPasteboard.general.numberOfItems > 0 { return true }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        let items = UIPasteboard.general.itemProviders
        if let onPaste, items.contains(where: { pasteKind($0.registeredContentTypes)?.isText == false }) { return onPaste(items) }
        if let onPaste, let t = UIPasteboard.general.string, case .attach = pastedText(t) { return onPaste(items) }
        super.paste(sender)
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
