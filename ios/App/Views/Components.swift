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

/// The toolbar's bell: mutes or unmutes notifications for this screen's workspace or session.
struct MuteButton: View {
    let muted: Bool
    let what: String
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            Label(muted ? "Unmute \(what)" : "Mute \(what)", systemImage: muted ? "bell.slash" : "bell")
        }
        .accessibilityHint(muted ? "Notifications come again." : "No notifications from it; it still shows here.")
    }
}
