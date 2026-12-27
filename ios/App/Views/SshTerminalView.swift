import SplitGridKit
import SwiftTerm
import SwiftUI
import UIKit

/// Resize mode for an SSH pane opened on iPhone.
enum SshSizeMode: String, CaseIterable {
    /// Fit the terminal grid to the iPhone viewport and restore the Mac's size when closed.
    case fitPhone
    /// Keep the Mac pane's width untouched (scroll horizontally on iPhone when wider than the screen).
    case macWidth
}

/// Full interactive SSH terminal streamed through SplitGrid Lite (SwiftTerm).
struct SshTerminalView: View {
    @Environment(AppModel.self) private var model
    let producerId: String
    let paneId: String

    @AppStorage("sg.ssh.fontSize") private var fontSize: Double = 12
    @State private var sizeMode: SshSizeMode = .fitPhone
    @State private var closing = false
    @State private var reconnectCmd: TrackedCmd?
    @State private var termTitle: String?
    @State private var controller = SshTerminalController()
    @State private var lastSentSize: (cols: Int, rows: Int)?

    private var producer: ProducerState? { model.view.producers[producerId] }
    private var pane: SshPane? { model.sshPane(producerId: producerId, paneId: paneId) }
    private var canControl: Bool { model.canControl(producerId) }

    var body: some View {
        VStack(spacing: 0) {
            statusBanner
            GeometryReader { geo in
                terminalArea(viewport: geo.size)
            }
            .background(SwiftUI.Color.sgBackground)
        }
        .background(SwiftUI.Color.sgBackground.ignoresSafeArea())
        .toolbar(.hidden, for: .tabBar)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    HStack(spacing: 6) {
                        Circle().fill(stateColor).frame(width: 7, height: 7)
                        Text(headerTitle)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                    }
                    if let sub = headerSubtitle {
                        Text(sub)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    toggleSizeMode()
                } label: {
                    Label(
                        sizeMode == .fitPhone ? "Fit" : "Mac",
                        systemImage: sizeMode == .fitPhone ? "iphone" : "macwindow"
                    )
                    .labelStyle(.titleAndIcon)
                    .font(.caption.weight(.medium))
                }
                .disabled(!canControl)
                .accessibilityLabel(sizeMode == .fitPhone ? "Fit phone width" : "Keep Mac width")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Section("Text size (\(Int(fontSize)) pt)") {
                        Button("Larger", systemImage: "textformat.size.larger") {
                            fontSize = min(22, fontSize + 1)
                        }
                        Button("Smaller", systemImage: "textformat.size.smaller") {
                            fontSize = max(8, fontSize - 1)
                        }
                        Button("Reset size", systemImage: "arrow.counterclockwise") {
                            fontSize = 12
                        }
                    }
                    if canControl {
                        Section {
                            Button("Send Ctrl-C", systemImage: "stop.circle") {
                                model.termInput(producerId: producerId, paneId: paneId, data: Data([0x03]))
                            }
                            Button("Paste", systemImage: "doc.on.clipboard") {
                                if let s = UIPasteboard.general.string, !s.isEmpty {
                                    model.termInput(producerId: producerId, paneId: paneId, data: Data(s.utf8))
                                }
                            }
                            Button("Reconnect", systemImage: "arrow.clockwise") {
                                reconnectCmd = model.track(.sshReconnect(paneId: paneId), producerId: producerId)
                            }
                        }
                        Section {
                            Button("Close SSH pane", systemImage: "xmark", role: .destructive) {
                                closing = true
                            }
                        }
                    }
                } label: {
                    Label("Terminal actions", systemImage: "ellipsis.circle")
                }
            }
        }
        .confirmationDialog("Close \(headerTitle)?", isPresented: $closing, titleVisibility: .visible) {
            Button("Close SSH pane", role: .destructive) {
                model.closeSshPane(producerId: producerId, paneId: paneId)
            }
        } message: {
            Text("The SSH session ends and the pane closes in SplitGrid Lite.")
        }
        .onAppear {
            model.registerTermSink(producerId: producerId, paneId: paneId) { chunk in
                controller.receive(chunk)
            }
            openStream()
        }
        .onDisappear {
            model.unregisterTermSink(producerId: producerId, paneId: paneId)
            model.termClose(producerId: producerId, paneId: paneId)
        }
        .onChange(of: model.view.opens) { _, _ in
            if model.connected { openStream() }
        }
        .onChange(of: producer?.online) { _, online in
            if online == true { openStream() }
        }
    }

    @ViewBuilder
    private func terminalArea(viewport: CGSize) -> some View {
        let term = SshTerminalRepresentable(
            controller: controller,
            fontSize: CGFloat(fontSize),
            interactive: canControl,
            onInput: { bytes in
                guard canControl else { return }
                model.termInput(producerId: producerId, paneId: paneId, data: bytes)
            },
            onSizeChanged: { cols, rows in
                guard cols >= 10, rows >= 4 else { return }
                if sizeMode == .fitPhone && canControl {
                    if lastSentSize?.cols != cols || lastSentSize?.rows != rows {
                        lastSentSize = (cols, rows)
                        model.termResize(producerId: producerId, paneId: paneId, cols: cols, rows: rows)
                    }
                }
            },
            onTitleChanged: { title in
                if !title.isEmpty { termTitle = title }
            }
        )
        if sizeMode == .macWidth {
            let macCols = max(40, pane?.cols ?? 100)
            let charW = ceil(UIFont.monospacedSystemFont(ofSize: CGFloat(fontSize), weight: .regular).lineHeight * 0.62)
            let targetWidth = max(viewport.width, CGFloat(macCols) * charW + 12)
            ScrollView(.horizontal, showsIndicators: true) {
                term.frame(width: targetWidth, height: max(1, viewport.height))
            }
        } else {
            term.frame(width: max(1, viewport.width), height: max(1, viewport.height))
        }
    }

    @ViewBuilder
    private var statusBanner: some View {
        if let p = producer, !p.online {
            bannerRow(icon: "wifi.slash", color: .secondary, text: "Window offline — SSH disconnected.", actionTitle: nil, action: nil)
        } else if let pane {
            switch pane.state {
            case "connecting":
                bannerRow(icon: "network", color: .orange, text: "Connecting to \(pane.address ?? pane.title)…", actionTitle: nil, action: nil)
            case "failed":
                bannerRow(
                    icon: "exclamationmark.triangle.fill", color: .red,
                    text: pane.error?.isEmpty == false ? pane.error! : "Connection failed.",
                    actionTitle: canControl ? "Reconnect" : nil
                ) {
                    reconnectCmd = model.track(.sshReconnect(paneId: paneId), producerId: producerId)
                }
            case "closed", "disconnected":
                bannerRow(
                    icon: "bolt.slash", color: .secondary,
                    text: pane.state == "closed" ? "SSH session closed." : "SSH pane not connected yet.",
                    actionTitle: canControl ? "Connect" : nil
                ) {
                    reconnectCmd = model.track(.sshReconnect(paneId: paneId), producerId: producerId)
                }
            default:
                if !canControl {
                    bannerRow(icon: "eye", color: .secondary, text: "Control is off in SplitGrid Lite — view only.", actionTitle: nil, action: nil)
                }
            }
        }
        if let t = reconnectCmd, let ph = model.phase(t) {
            if case .error = ph {
                bannerRow(icon: "exclamationmark.circle", color: .red, text: ph.errorText ?? "Reconnect failed", actionTitle: "Dismiss") {
                    reconnectCmd = nil
                }
            }
        }
    }

    private func bannerRow(icon: String, color: SwiftUI.Color, text: String, actionTitle: String?, action: (() -> Void)?) -> some View {
        HStack(spacing: 8) {
            Image(systemName: icon).foregroundStyle(color).font(.caption)
            Text(text).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            Spacer(minLength: 4)
            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .font(.caption.weight(.semibold))
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(SwiftUI.Color.sgSurface)
    }

    private var headerTitle: String {
        if let t = pane?.title, !t.isEmpty { return t }
        if let t = termTitle, !t.isEmpty { return t }
        return "SSH"
    }

    private var headerSubtitle: String? {
        if let addr = pane?.address, !addr.isEmpty {
            if let c = pane?.cols, let r = pane?.rows, sizeMode == .macWidth {
                return "\(addr) · \(c)×\(r)"
            }
            return addr
        }
        return pane?.state
    }

    private var stateColor: SwiftUI.Color {
        guard producer?.online == true else { return .secondary }
        switch pane?.state {
        case "connected": return .green
        case "connecting": return .orange
        case "failed": return .red
        default: return .secondary
        }
    }

    private func toggleSizeMode() {
        sizeMode = sizeMode == .fitPhone ? .macWidth : .fitPhone
        guard canControl else { return }
        if sizeMode == .macWidth {
            lastSentSize = nil
            model.termResize(producerId: producerId, paneId: paneId, cols: 0, rows: 0)
        } else if let dims = controller.currentDims, dims.cols >= 10, dims.rows >= 4 {
            lastSentSize = dims
            model.termResize(producerId: producerId, paneId: paneId, cols: dims.cols, rows: dims.rows)
        }
    }

    private func openStream() {
        let dims = sizeMode == .fitPhone ? controller.currentDims : nil
        if let dims { lastSentSize = dims }
        model.termOpen(producerId: producerId, paneId: paneId, cols: dims?.cols, rows: dims?.rows)
    }
}

/// Bridges live `TermChunk` deliveries into the mounted `SwiftTerm.TerminalView` without SwiftUI state diffs.
@MainActor
final class SshTerminalController {
    weak var view: TerminalView?
    var currentDims: (cols: Int, rows: Int)?
    private var pending: [TermChunk] = []

    func attach(_ v: TerminalView) {
        view = v
        if !pending.isEmpty {
            let queued = pending
            pending.removeAll()
            for chunk in queued { apply(chunk, to: v) }
        }
    }

    func receive(_ chunk: TermChunk) {
        guard let v = view else {
            if chunk.reset { pending.removeAll() }
            pending.append(chunk)
            return
        }
        apply(chunk, to: v)
    }

    private func apply(_ chunk: TermChunk, to v: TerminalView) {
        if chunk.reset {
            // RIS (ESC c) + erase scrollback (CSI 3 J) before replaying the fresh snapshot.
            let clear: [UInt8] = [0x1b, 0x63, 0x1b, 0x5b, 0x33, 0x4a]
            v.feed(byteArray: clear[...])
        }
        if !chunk.data.isEmpty {
            let bytes = [UInt8](chunk.data)
            v.feed(byteArray: bytes[...])
        }
    }
}

/// UIKit wrapper for SwiftTerm's iOS `TerminalView` with keyboard accessory bar and safe Metal teardown.
private struct SshTerminalRepresentable: UIViewRepresentable {
    let controller: SshTerminalController
    let fontSize: CGFloat
    let interactive: Bool
    let onInput: (Data) -> Void
    let onSizeChanged: (Int, Int) -> Void
    let onTitleChanged: (String) -> Void

    func makeUIView(context: Context) -> TerminalView {
        let v = TerminalView(frame: .zero)
        v.terminalDelegate = context.coordinator
        v.allowMouseReporting = true
        applyStyle(v)
        let accessory = TerminalAccessory(frame: CGRect(x: 0, y: 0, width: 320, height: 38), inputViewStyle: .keyboard, container: v)
        v.inputAccessoryView = accessory
        controller.attach(v)
        return v
    }

    func updateUIView(_ uiView: TerminalView, context: Context) {
        context.coordinator.onInput = onInput
        context.coordinator.onSizeChanged = onSizeChanged
        context.coordinator.onTitleChanged = onTitleChanged
        context.coordinator.interactive = interactive
        if uiView.font.pointSize != fontSize {
            uiView.font = UIFont(name: "Menlo-Regular", size: fontSize) ?? UIFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        }
        uiView.setNeedsLayout()
    }

    static func dismantleUIView(_ uiView: TerminalView, coordinator: Coordinator) {
        uiView.resignFirstResponder()
    }

    private func applyStyle(_ v: TerminalView) {
        v.font = UIFont(name: "Menlo-Regular", size: fontSize) ?? UIFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        let bg = UIColor(red: 20.0 / 255.0, green: 20.0 / 255.0, blue: 20.0 / 255.0, alpha: 1.0)
        let fg = UIColor(red: 230.0 / 255.0, green: 230.0 / 255.0, blue: 230.0 / 255.0, alpha: 1.0)
        v.backgroundColor = bg
        v.nativeBackgroundColor = bg
        v.nativeForegroundColor = fg
        v.caretColor = UIColor(red: 110.0 / 255.0, green: 168.0 / 255.0, blue: 254.0 / 255.0, alpha: 1.0)
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(controller: controller, interactive: interactive, onInput: onInput, onSizeChanged: onSizeChanged, onTitleChanged: onTitleChanged)
    }

    @MainActor
    final class Coordinator: NSObject, TerminalViewDelegate {
        let controller: SshTerminalController
        var interactive: Bool
        var onInput: (Data) -> Void
        var onSizeChanged: (Int, Int) -> Void
        var onTitleChanged: (String) -> Void

        init(
            controller: SshTerminalController,
            interactive: Bool,
            onInput: @escaping (Data) -> Void,
            onSizeChanged: @escaping (Int, Int) -> Void,
            onTitleChanged: @escaping (String) -> Void
        ) {
            self.controller = controller
            self.interactive = interactive
            self.onInput = onInput
            self.onSizeChanged = onSizeChanged
            self.onTitleChanged = onTitleChanged
        }

        func sizeChanged(source: TerminalView, newCols: Int, newRows: Int) {
            controller.currentDims = (newCols, newRows)
            onSizeChanged(newCols, newRows)
        }

        func setTerminalTitle(source: TerminalView, title: String) {
            onTitleChanged(title)
        }

        func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {}

        func send(source: TerminalView, data: ArraySlice<UInt8>) {
            guard interactive, !data.isEmpty else { return }
            onInput(Data(data))
        }

        func scrolled(source: TerminalView, position: Double) {}

        func requestOpenLink(source: TerminalView, request: TerminalLinkRequest) {
            if let url = URL(string: request.link), ["http", "https"].contains(url.scheme?.lowercased()) {
                UIApplication.shared.open(url)
            }
        }

        func bell(source: TerminalView) {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
        }

        func clipboardCopy(source: TerminalView, content: Data) {
            if let str = String(data: content, encoding: .utf8) {
                UIPasteboard.general.string = str
            }
        }

        func clipboardRead(source: TerminalView) -> Data? {
            UIPasteboard.general.string.map { Data($0.utf8) }
        }

        func iTermContent(source: TerminalView, content: ArraySlice<UInt8>) {}
        func rangeChanged(source: TerminalView, startY: Int, endY: Int) {}
    }
}
