import SplitGridKit
import SwiftUI
import UIKit

/// Puts the keyboard away, whichever field has it.
@MainActor func hideKeyboard() {
    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
}

/// The color of a session state; unknown states are grey.
func stateColor(_ state: String) -> Color {
    switch state {
    case "working": .blue
    case "waiting": .orange
    case "done": .green
    case "ready": .teal
    case "ended": .secondary
    default: .gray
    }
}

struct StateDot: View {
    let state: String
    var body: some View {
        Circle()
            .fill(stateColor(state))
            .frame(width: 9, height: 9)
            .overlay {
                if state == "waiting" { Circle().stroke(stateColor(state).opacity(0.35), lineWidth: 4) }
            }
            .accessibilityLabel(state)
    }
}

/// Agents with a mark in the asset catalog (`agent-<name>`).
let agentMarks: Set<String> = ["claude", "codex", "antigravity"]

/// The agent a session runs in, as its mark: Claude Code, Codex or Antigravity, else a terminal. Decorative, as the
/// agent's name stands beside it or is part of the row's label.
/// The marks are from lobe-icons (MIT, github.com/lobehub/lobe-icons) and belong to their owners.
struct AgentIcon: View {
    let agent: String
    var size: CGFloat = 16
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        Group {
            switch agent {
            case "claude": Image("agent-claude").resizable().foregroundStyle(Color(red: 0.85, green: 0.47, blue: 0.34))
            case "codex": Image("agent-codex").resizable().foregroundStyle(.primary)
            case "antigravity": Image("agent-antigravity").resizable().foregroundStyle(Color(red: 0.26, green: 0.52, blue: 0.96))
            default: Image(systemName: "terminal").resizable().foregroundStyle(.secondary)
            }
        }
        .scaledToFit()
        .frame(width: size * scale, height: size * scale)
        .accessibilityHidden(true)
    }
}

struct StateBadge: View {
    let state: String
    var body: some View {
        Text(state.isEmpty ? "unknown" : state)
            .font(.caption2.weight(.semibold))
            .textCase(.uppercase)
            .padding(.horizontal, 7)
            .padding(.vertical, 3)
            .foregroundStyle(stateColor(state))
            .background(stateColor(state).opacity(0.14), in: Capsule())
    }
}

/// How many sessions wait for the person.
struct WaitingBadge: View {
    let n: Int
    var body: some View {
        if n > 0 {
            Text("\(n)")
                .font(.caption.weight(.bold).monospacedDigit())
                .foregroundStyle(.white)
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(.orange, in: Capsule())
                .accessibilityLabel("\(n) waiting for you")
        }
    }
}

struct Tag: View {
    let text: String
    var color: Color = .secondary
    var body: some View {
        Text(text)
            .font(.caption2.weight(.semibold))
            .lineLimit(1)
            .fixedSize()
            .foregroundStyle(color)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .overlay(Capsule().stroke(color.opacity(0.5), lineWidth: 1))
    }
}

func taskSymbol(_ kind: String) -> String { kind == "subagent" ? "person.crop.square" : "terminal" }

/// The connection's state above a screen, when it is not open.
struct ConnectionBanner: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let st = model.view.status
        if st != .open && model.authPhase != .signedOut {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                VStack(alignment: .leading, spacing: 2) {
                    Text(st == .connecting ? "Connecting…" : "Reconnecting…").font(.subheadline.weight(.medium))
                    if let p = model.problem { Text(p).font(.caption).foregroundStyle(.secondary) }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity)
            .background(.bar)
            .accessibilityElement(children: .combine)
        }
    }
}

/// Shown when one or more online Mac windows run an older SplitGrid Lite protocol version.
struct OutdatedLiteBanner: View {
    let devices: [String]
    var onDismiss: (() -> Void)?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.subheadline.weight(.semibold))
                Text("Update and restart SplitGrid Lite on your Mac for full session sync and attachments.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            if let onDismiss {
                Button("Dismiss", systemImage: "xmark", action: onDismiss)
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 2)
    }

    private var title: String {
        if devices.count == 1, let first = devices.first {
            return "Update SplitGrid Lite on \(first)"
        }
        return "Update SplitGrid Lite on \(devices.count) Macs"
    }
}

/// A one-line status under a row or form: progress, or an error that can be dismissed.
struct StatusLine: View {
    enum Kind { case progress(String), error(String) }
    let kind: Kind
    var onDismiss: (() -> Void)?

    var body: some View {
        switch kind {
        case .progress(let text):
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(text).font(.footnote).foregroundStyle(.secondary)
            }
        case .error(let text):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                Text(text).font(.footnote).foregroundStyle(.red)
                Spacer(minLength: 0)
                if let onDismiss {
                    Button("Dismiss", systemImage: "xmark", action: onDismiss)
                        .labelStyle(.iconOnly)
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }
}

/// A muted session or workspace (no push, no notification; it still shows and counts).
struct MutedMark: View {
    var body: some View {
        Image(systemName: "bell.slash.fill").font(.caption).foregroundStyle(.secondary).accessibilityLabel("Muted")
    }
}

extension View {
    /// Mute / Unmute on a row: a swipe from the leading edge and the long-press menu.
    func muteActions(muted: Bool, _ toggle: @escaping () -> Void) -> some View {
        swipeActions(edge: .leading) {
            Button(muted ? "Unmute" : "Mute", systemImage: muted ? "bell" : "bell.slash", action: toggle).tint(.indigo)
        }
        .contextMenu {
            Button(muted ? "Unmute notifications" : "Mute notifications", systemImage: muted ? "bell" : "bell.slash", action: toggle)
        }
    }
}

/// Shown in lists when global "Mute all notifications" is active, with a 1-tap Unmute action.
struct MutedAllBanner: View {
    let onUnmute: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "bell.slash.fill")
                .foregroundStyle(.orange)
            VStack(alignment: .leading, spacing: 2) {
                Text("All notifications muted")
                    .font(.subheadline.weight(.semibold))
                Text("Synced across SplitGrid Lite and your devices.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Button("Unmute", action: onUnmute)
                .font(.footnote.weight(.semibold))
                .buttonStyle(.bordered)
                .controlSize(.small)
        }
        .padding(.vertical, 2)
    }
}

/// The toolbar's bell: mutes or unmutes notifications for this screen's workspace, session, or all notifications.
struct MuteButton: View {
    let muted: Bool
    let what: String
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            Label(muted ? "Unmute \(what)" : "Mute \(what)", systemImage: muted ? "bell.slash.fill" : "bell")
        }
        .tint(muted ? .orange : nil)
        .accessibilityHint(muted ? "Notifications come again." : "No notifications from it; it still shows here.")
    }
}

/// While on screen, a tap anywhere in its window outside a text field ends editing (hides the keyboard). The tap
/// still reaches what it landed on, and a tap into another field just moves the focus there.
struct KeyboardDismissOnTap: UIViewRepresentable {
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeUIView(context: Context) -> Host {
        let v = Host()
        v.coordinator = context.coordinator
        v.isUserInteractionEnabled = false
        return v
    }
    func updateUIView(_ uiView: Host, context: Context) {}
    static func dismantleUIView(_ uiView: Host, coordinator: Coordinator) { coordinator.detach() }

    final class Host: UIView {
        weak var coordinator: Coordinator?
        override func didMoveToWindow() {
            super.didMoveToWindow()
            if let window { coordinator?.attach(to: window) } else { coordinator?.detach() }
        }
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        private var tap: UITapGestureRecognizer?

        func attach(to window: UIWindow) {
            guard tap?.view !== window else { return }
            detach()
            let t = UITapGestureRecognizer(target: self, action: #selector(tapped))
            t.cancelsTouchesInView = false
            t.delegate = self
            window.addGestureRecognizer(t)
            tap = t
        }

        func detach() {
            if let t = tap { t.view?.removeGestureRecognizer(t) }
            tap = nil
        }

        @objc private func tapped(_ t: UITapGestureRecognizer) { t.view?.endEditing(true) }

        func gestureRecognizer(_ g: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            var v = touch.view
            while let cur = v {
                if cur is UITextField || cur is UITextView { return false }
                v = cur.superview
            }
            return true
        }

        func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
    }
}
