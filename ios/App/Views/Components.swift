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
