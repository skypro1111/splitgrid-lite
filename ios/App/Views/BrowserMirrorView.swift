import SplitGridKit
import SwiftUI
import UIKit

/// Live interactive mirror of an embedded browser pane running in SplitGrid Lite.
struct BrowserMirrorView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openURL) private var openURL
    let producerId: String
    let paneId: String

    @State private var frame: BrowserFrame?
    @State private var image: UIImage?
    @State private var urlText = ""
    @State private var showKeyboardBar = false
    @State private var typeText = ""
    @State private var closing = false
    @State private var scale: CGFloat = 1
    @State private var baseScale: CGFloat = 1
    @State private var offset: CGSize = .zero
    @State private var dragStartOffset: CGSize = .zero
    @State private var lastDragLocation: CGPoint?
    @State private var lastScrollSentAt = Date.distantPast
    @State private var pendingScrollDx: Double = 0
    @State private var pendingScrollDy: Double = 0
    @State private var tapMarker: (id: UUID, point: CGPoint)?

    @FocusState private var urlFocused: Bool
    @FocusState private var typeFocused: Bool

    private var producer: ProducerState? { model.view.producers[producerId] }
    private var pane: BrowserPane? { model.browserPane(producerId: producerId, paneId: paneId) }
    private var canControl: Bool { model.canControl(producerId) }

    private var currentUrl: String {
        if let f = frame, !f.url.isEmpty { return f.url }
        return pane?.url ?? ""
    }

    private var currentTitle: String {
        if let f = frame, !f.title.isEmpty { return f.title }
        if let p = pane, !p.title.isEmpty { return p.title }
        return cleanUrlHost(currentUrl) ?? "Browser"
    }

    private var isLoading: Bool {
        frame?.loading ?? pane?.loading ?? false
    }

    private var canBack: Bool {
        frame?.canBack ?? pane?.canBack ?? false
    }

    private var canForward: Bool {
        frame?.canForward ?? pane?.canForward ?? false
    }

    var body: some View {
        VStack(spacing: 0) {
            statusBanner
            addressBar
            Divider()
            GeometryReader { geo in
                canvas(in: geo.size)
            }
            .background(Color.black)
            if showKeyboardBar && canControl {
                Divider()
                keyboardBar
            }
        }
        .background(Color.sgBackground.ignoresSafeArea())
        .toolbar(.hidden, for: .tabBar)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    HStack(spacing: 5) {
                        if isLoading {
                            ProgressView().controlSize(.mini)
                        }
                        Text(currentTitle)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                    }
                    if let host = cleanUrlHost(currentUrl) {
                        Text(host)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
            }
            if canControl {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        withAnimation(.snappy) {
                            showKeyboardBar.toggle()
                            if showKeyboardBar { typeFocused = true } else { typeFocused = false }
                        }
                    } label: {
                        Image(systemName: showKeyboardBar ? "keyboard.chevron.compact.down" : "keyboard")
                    }
                    .accessibilityLabel(showKeyboardBar ? "Hide keyboard bar" : "Type into page")
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    if let url = URL(string: currentUrl), url.scheme == "http" || url.scheme == "https" {
                        Button("Open in Safari", systemImage: "safari") {
                            openURL(url)
                        }
                        Button("Copy URL", systemImage: "doc.on.doc") {
                            UIPasteboard.general.string = currentUrl
                        }
                    }
                    if scale > 1.01 {
                        Button("Reset zoom", systemImage: "arrow.down.right.and.arrow.up.left") {
                            withAnimation(.snappy) {
                                scale = 1
                                baseScale = 1
                                offset = .zero
                            }
                        }
                    }
                    if canControl {
                        Section {
                            Button("Reload", systemImage: "arrow.clockwise") {
                                send(.reload)
                            }
                            Button("Close browser pane", systemImage: "xmark", role: .destructive) {
                                closing = true
                            }
                        }
                    }
                } label: {
                    Label("Browser actions", systemImage: "ellipsis.circle")
                }
            }
        }
        .confirmationDialog("Close \(currentTitle)?", isPresented: $closing, titleVisibility: .visible) {
            Button("Close browser pane", role: .destructive) {
                model.closeBrowserPane(producerId: producerId, paneId: paneId)
            }
        } message: {
            Text("The browser pane closes in SplitGrid Lite.")
        }
        .onAppear {
            urlText = currentUrl
            model.registerBrowserSink(producerId: producerId, paneId: paneId) { incoming in
                frame = incoming
                if let decoded = UIImage(data: incoming.data) {
                    image = decoded
                }
                if !urlFocused && !incoming.url.isEmpty {
                    urlText = incoming.url
                }
            }
            openMirror()
        }
        .onDisappear {
            model.unregisterBrowserSink(producerId: producerId, paneId: paneId)
            model.browserClose(producerId: producerId, paneId: paneId)
        }
        .onChange(of: model.view.opens) { _, _ in
            if model.connected { openMirror() }
        }
        .onChange(of: producer?.online) { _, online in
            if online == true { openMirror() }
        }
        .onChange(of: pane?.url) { _, newUrl in
            if !urlFocused, let newUrl, !newUrl.isEmpty, frame == nil {
                urlText = newUrl
            }
        }
    }

    @ViewBuilder
    private var statusBanner: some View {
        if let p = producer, !p.online {
            bannerRow(icon: "wifi.slash", text: "Window offline — browser preview paused.")
        } else if let p = producer, !p.browser {
            bannerRow(icon: "exclamationmark.triangle", text: "Update SplitGrid Lite to stream browser panes.")
        } else if !canControl {
            bannerRow(icon: "eye", text: "Control is off in SplitGrid Lite — view only.")
        }
    }

    private func bannerRow(icon: String, text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: icon).foregroundStyle(.secondary).font(.caption)
            Text(text).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            Spacer(minLength: 4)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(Color.sgSurface)
    }

    private var addressBar: some View {
        HStack(spacing: 8) {
            Button {
                send(.back)
            } label: {
                Image(systemName: "chevron.left")
                    .frame(width: 28, height: 28)
            }
            .disabled(!canControl || !canBack)

            Button {
                send(.forward)
            } label: {
                Image(systemName: "chevron.right")
                    .frame(width: 28, height: 28)
            }
            .disabled(!canControl || !canForward)

            HStack(spacing: 6) {
                TextField("URL", text: $urlText)
                    .font(.caption.monospaced())
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .submitLabel(.go)
                    .focused($urlFocused)
                    .disabled(!canControl)
                    .onSubmit {
                        let target = urlText.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !target.isEmpty else { return }
                        urlFocused = false
                        send(.navigate(url: target))
                    }
                if urlFocused && !urlText.isEmpty {
                    Button {
                        urlText = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color.sgSurface, in: RoundedRectangle(cornerRadius: 8))

            Button {
                send(.reload)
            } label: {
                Image(systemName: "arrow.clockwise")
                    .frame(width: 28, height: 28)
            }
            .disabled(!canControl)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(Color.sgBackground)
    }

    @ViewBuilder
    private func canvas(in viewport: CGSize) -> some View {
        ZStack {
            if let image {
                let rect = fittedImageRect(imageSize: image.size, in: viewport)
                Image(uiImage: image)
                    .resizable()
                    .interpolation(.high)
                    .frame(width: rect.width, height: rect.height)
                    .scaleEffect(scale)
                    .offset(offset)
                    .frame(width: viewport.width, height: viewport.height)
                    .clipped()
                    .contentShape(Rectangle())
                    .overlay {
                        if let marker = tapMarker {
                            Circle()
                                .strokeBorder(Color.accentColor, lineWidth: 2.5)
                                .background(Circle().fill(Color.accentColor.opacity(0.22)))
                                .frame(width: 28, height: 28)
                                .position(marker.point)
                                .transition(.scale.combined(with: .opacity))
                                .allowsHitTesting(false)
                        }
                    }
                    .gesture(
                        MagnifyGesture()
                            .onChanged { value in
                                let next = min(4.0, max(1.0, baseScale * value.magnification))
                                scale = next
                                if next <= 1.01 {
                                    offset = .zero
                                } else {
                                    offset = clampedOffset(offset, rect: rect, viewport: viewport, scale: next)
                                }
                            }
                            .onEnded { _ in
                                baseScale = scale
                                if scale <= 1.02 {
                                    withAnimation(.snappy) {
                                        scale = 1
                                        baseScale = 1
                                        offset = .zero
                                    }
                                }
                            }
                    )
                    .simultaneousGesture(
                        DragGesture(minimumDistance: 6, coordinateSpace: .local)
                            .onChanged { value in
                                if scale > 1.01 {
                                    let next = CGSize(
                                        width: dragStartOffset.width + value.translation.width,
                                        height: dragStartOffset.height + value.translation.height
                                    )
                                    offset = clampedOffset(next, rect: rect, viewport: viewport, scale: scale)
                                } else if canControl {
                                    let prev = lastDragLocation ?? value.startLocation
                                    let dx = value.location.x - prev.x
                                    let dy = value.location.y - prev.y
                                    lastDragLocation = value.location
                                    // Natural touch scroll: drag up -> scroll page down (positive dy).
                                    pendingScrollDx += Double(-dx) * 1.8
                                    pendingScrollDy += Double(-dy) * 1.8
                                    let now = Date()
                                    if now.timeIntervalSince(lastScrollSentAt) >= 0.08 {
                                        flushScroll(at: value.startLocation, rect: rect, viewport: viewport)
                                    }
                                }
                            }
                            .onEnded { value in
                                if scale > 1.01 {
                                    dragStartOffset = offset
                                } else if canControl {
                                    flushScroll(at: value.startLocation, rect: rect, viewport: viewport)
                                }
                                lastDragLocation = nil
                            }
                    )
                    .onTapGesture(count: 2) {
                        withAnimation(.snappy) {
                            if scale > 1.01 {
                                scale = 1
                                baseScale = 1
                                offset = .zero
                                dragStartOffset = .zero
                            } else {
                                scale = 2.0
                                baseScale = 2.0
                                offset = .zero
                                dragStartOffset = .zero
                            }
                        }
                    }
                    .onTapGesture(count: 1) { location in
                        urlFocused = false
                        guard canControl else { return }
                        guard let norm = normalizedPoint(location, rect: rect, viewport: viewport) else { return }
                        send(.click(x: norm.x, y: norm.y))
                        showTapFeedback(at: location)
                    }

                if scale > 1.01 {
                    VStack {
                        HStack {
                            Spacer()
                            Button {
                                withAnimation(.snappy) {
                                    scale = 1
                                    baseScale = 1
                                    offset = .zero
                                    dragStartOffset = .zero
                                }
                            } label: {
                                Text("\(String(format: "%.1f", scale))× · Reset")
                                    .font(.caption2.weight(.semibold).monospacedDigit())
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 5)
                                    .background(.ultraThinMaterial, in: Capsule())
                            }
                            .padding(10)
                        }
                        Spacer()
                    }
                }
            } else {
                VStack(spacing: 12) {
                    ProgressView()
                    Text(producer?.online == false ? "Window offline" : "Waiting for browser frame…")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(width: viewport.width, height: viewport.height)
            }
        }
    }

    private var keyboardBar: some View {
        VStack(spacing: 6) {
            HStack(spacing: 8) {
                TextField("Type into focused field…", text: $typeText)
                    .font(.subheadline)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.send)
                    .focused($typeFocused)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 7)
                    .background(Color.sgSurface, in: RoundedRectangle(cornerRadius: 8))
                    .onSubmit { sendTypedText() }

                Button("Send") { sendTypedText() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(typeText.isEmpty)
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    quickKey("Return", key: "Enter")
                    quickKey("⌫", key: "Backspace")
                    quickKey("Tab", key: "Tab")
                    quickKey("Esc", key: "Escape")
                    quickKey("↑", key: "ArrowUp")
                    quickKey("↓", key: "ArrowDown")
                    quickKey("Space", key: " ")
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(Color.sgBackground)
    }

    private func quickKey(_ label: String, key: String) -> some View {
        Button(label) {
            send(.key(key: key))
        }
        .font(.caption.weight(.medium))
        .buttonStyle(.bordered)
        .controlSize(.mini)
    }

    private func sendTypedText() {
        let text = typeText
        guard !text.isEmpty else { return }
        typeText = ""
        send(.type(text: text))
    }

    private func openMirror() {
        let screenWidth = Int((UIScreen.main.bounds.width * min(UIScreen.main.scale, 2.0)).rounded())
        let maxWidth = min(1200, max(640, screenWidth))
        model.browserOpen(producerId: producerId, paneId: paneId, maxWidth: maxWidth)
    }

    private func send(_ action: BrowserAction) {
        guard canControl else { return }
        model.browserAction(producerId: producerId, paneId: paneId, action: action)
    }

    private func flushScroll(at point: CGPoint, rect: CGRect, viewport: CGSize) {
        let dx = pendingScrollDx
        let dy = pendingScrollDy
        pendingScrollDx = 0
        pendingScrollDy = 0
        guard abs(dx) >= 1 || abs(dy) >= 1 else { return }
        lastScrollSentAt = Date()
        let norm = normalizedPoint(point, rect: rect, viewport: viewport) ?? (x: 0.5, y: 0.5)
        send(.scroll(x: norm.x, y: norm.y, dx: dx, dy: dy))
    }

    private func showTapFeedback(at point: CGPoint) {
        let id = UUID()
        withAnimation(.easeOut(duration: 0.14)) {
            tapMarker = (id, point)
        }
        Task {
            try? await Task.sleep(for: .milliseconds(360))
            if tapMarker?.id == id {
                withAnimation(.easeIn(duration: 0.16)) {
                    tapMarker = nil
                }
            }
        }
    }

    private func fittedImageRect(imageSize: CGSize, in viewport: CGSize) -> CGRect {
        guard imageSize.width > 0, imageSize.height > 0, viewport.width > 0, viewport.height > 0 else {
            return CGRect(origin: .zero, size: viewport)
        }
        let ratio = min(viewport.width / imageSize.width, viewport.height / imageSize.height)
        let w = imageSize.width * ratio
        let h = imageSize.height * ratio
        return CGRect(x: (viewport.width - w) / 2, y: (viewport.height - h) / 2, width: w, height: h)
    }

    private func normalizedPoint(_ location: CGPoint, rect: CGRect, viewport: CGSize) -> (x: Double, y: Double)? {
        let center = CGPoint(x: viewport.width / 2, y: viewport.height / 2)
        // Invert `.scaleEffect(scale)` (about center) followed by `.offset(offset)`.
        let unshiftedX = (location.x - offset.width - center.x) / scale + center.x
        let unshiftedY = (location.y - offset.height - center.y) / scale + center.y
        guard rect.width > 0, rect.height > 0 else { return nil }
        let nx = Double((unshiftedX - rect.minX) / rect.width)
        let ny = Double((unshiftedY - rect.minY) / rect.height)
        guard nx >= 0, nx <= 1, ny >= 0, ny <= 1 else { return nil }
        return (nx, ny)
    }

    private func clampedOffset(_ raw: CGSize, rect: CGRect, viewport: CGSize, scale: CGFloat) -> CGSize {
        let scaledW = rect.width * scale
        let scaledH = rect.height * scale
        let maxX = max(0, (scaledW - viewport.width) / 2)
        let maxY = max(0, (scaledH - viewport.height) / 2)
        return CGSize(
            width: min(maxX, max(-maxX, raw.width)),
            height: min(maxY, max(-maxY, raw.height))
        )
    }

    private func cleanUrlHost(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let u = URL(string: trimmed), let host = u.host, !host.isEmpty {
            if let port = u.port { return "\(host):\(port)" }
            return host
        }
        return trimmed
    }
}
