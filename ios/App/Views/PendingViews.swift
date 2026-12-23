import SplitGridKit
import SwiftUI

/// What happened to the answer sent from the form.
enum SendStatus: Equatable {
    case pending, ok, offline
    case error(String?)
}

struct SendLine: View {
    let status: SendStatus?
    let okText: String

    var body: some View {
        switch status {
        case nil: EmptyView()
        case .pending?: StatusLine(kind: .progress("Sending…"))
        case .ok?: Label(okText, systemImage: "checkmark").font(.footnote).foregroundStyle(.green)
        case .offline?: StatusLine(kind: .error("Not connected to the relay. Try again once the app reconnects."))
        case .error(let e)?: StatusLine(kind: .error(cmdErrorText(e)))
        }
    }
}

/// What the session waits on: a live form when it can be answered from here, else a read-only card.
struct PendingSection: View {
    let pending: Pending
    let session: Session
    let canControl: Bool
    let why: String?
    let status: SendStatus?
    let onPermission: (Int) -> Void
    let onNo: () -> Void
    let onAnswer: ([Answer]) -> Void

    var body: some View {
        let live = session.state == "waiting" && canControl && answerable(pending)
        Group {
            if live {
                switch pending {
                case .permission(_, let tool, let summary, let options):
                    PermissionForm(tool: tool, summary: summary, options: options, status: status, onOption: onPermission, onNo: onNo)
                case .question(_, let qs):
                    QuestionFormView(questions: qs, status: status, onSubmit: onAnswer)
                }
            } else {
                PendingCard(pending: pending, hint: pending.key != nil && session.state == "waiting" && why != nil ? "\(why!) Answer it in SplitGrid Lite." : nil)
            }
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 14).fill(Color.orange.opacity(0.08)))
        .overlay(RoundedRectangle(cornerRadius: 14).stroke(Color.orange.opacity(0.45), lineWidth: 1))
    }
}

struct PendingCard: View {
    let pending: Pending
    let hint: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch pending {
            case .permission(_, let tool, let summary, _):
                Label("Waiting for permission", systemImage: "hand.raised.fill").font(.headline).foregroundStyle(.orange)
                Text(tool).font(.subheadline.weight(.semibold))
                summaryBox(summary)
                Text(hint ?? "Approve or deny it in SplitGrid Lite.").font(.footnote).foregroundStyle(.secondary)
            case .question(_, let qs):
                Label("Waiting for your answer", systemImage: "questionmark.bubble.fill").font(.headline).foregroundStyle(.orange)
                ForEach(Array(qs.enumerated()), id: \.offset) { _, q in
                    VStack(alignment: .leading, spacing: 4) {
                        if let h = q.header { Text(h).font(.caption.weight(.semibold)).foregroundStyle(.secondary) }
                        Text(q.question).font(.subheadline)
                        ForEach(Array(q.options.enumerated()), id: \.offset) { j, o in
                            Text("\(j + 1). \(o.label)\(o.description.map { " — \($0)" } ?? "")").font(.footnote)
                        }
                        if q.multi { Text("Several choices allowed.").font(.caption).foregroundStyle(.secondary) }
                    }
                }
                Text(hint ?? "Pick an option in SplitGrid Lite, or type an answer below.").font(.footnote).foregroundStyle(.secondary)
            }
        }
    }
}

func summaryBox(_ s: String) -> some View {
    ScrollView(.horizontal, showsIndicators: false) {
        Text(s).font(.callout.monospaced()).textSelection(.enabled).padding(10)
    }
    .frame(maxHeight: 220)
    .background(.background, in: RoundedRectangle(cornerRadius: 8))
}

struct PermissionForm: View {
    let tool: String
    let summary: String
    let options: [PermissionOption]?
    let status: SendStatus?
    let onOption: (Int) -> Void
    let onNo: () -> Void
    @State private var chosen: Int?  // -1: No

    var body: some View {
        let busy = status == .pending || status == .ok
        let opts = (options?.isEmpty == false ? options! : [PermissionOption(n: 1, label: "Yes")])
        VStack(alignment: .leading, spacing: 10) {
            Label("Permission needed", systemImage: "hand.raised.fill").font(.headline).foregroundStyle(.orange)
            Text(tool).font(.subheadline.weight(.semibold))
            summaryBox(summary)
            ForEach(opts, id: \.n) { o in
                Button {
                    chosen = o.n
                    onOption(o.n)
                } label: {
                    HStack(spacing: 10) {
                        Text("\(o.n)").font(.callout.monospacedDigit().weight(.bold)).frame(width: 22, height: 22)
                            .background(Circle().fill(Color.accentColor.opacity(0.18)))
                        Text(o.label).multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        if chosen == o.n && status == .pending { ProgressView().controlSize(.small) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.bordered)
                .tint(chosen == o.n ? .accentColor : nil)
                .disabled(busy)
            }
            Button(role: .destructive) {
                chosen = -1
                onNo()
            } label: {
                HStack(spacing: 10) {
                    Text("Esc").font(.caption.monospaced().weight(.bold)).frame(height: 22)
                    Text("No")
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .buttonStyle(.bordered)
            .disabled(busy)
            .accessibilityHint("Sends Esc, which rejects the tool call")
            SendLine(status: status, okText: chosen == -1 ? "Rejected. Claude stops this tool call." : "Sent. Waiting for Claude to go on…")
        }
    }
}

struct QuestionFormView: View {
    let questions: [Question]
    let status: SendStatus?
    let onSubmit: ([Answer]) -> Void
    @State private var form: [QuestionForm] = []

    var body: some View {
        let busy = status == .pending || status == .ok
        let f = form.count == questions.count ? form : emptyForm(questions.count)
        let answers = buildAnswers(questions, f)
        let left = zip(questions, f).filter { !isAnswered($0, $1) }.count
        let tooLong = f.contains { $0.other && utf8Bytes($0.otherText) > maxOtherBytes }
        VStack(alignment: .leading, spacing: 14) {
            Label(questions.count > 1 ? "\(questions.count) questions" : "Question", systemImage: "questionmark.bubble.fill")
                .font(.headline).foregroundStyle(.orange)
            ForEach(Array(questions.enumerated()), id: \.offset) { i, q in
                QuestionBlock(q: q, f: binding(i)).disabled(busy)
                if i < questions.count - 1 { Divider() }
            }
            HStack {
                Button {
                    if let answers, !busy { onSubmit(answers) }
                } label: {
                    if status == .pending { ProgressView() } else { Text("Submit").frame(minWidth: 80) }
                }
                .buttonStyle(.borderedProminent)
                .disabled(answers == nil || busy)
                if answers == nil && !busy {
                    Text(tooLong ? "The \"Other\" text is longer than 2 KiB" : left == 1 && questions.count == 1 ? "Pick an answer" : "\(left) of \(questions.count) unanswered")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            SendLine(status: status, okText: "Sent. Waiting for Claude to go on…")
        }
        .onAppear { if form.count != questions.count { form = emptyForm(questions.count) } }
    }

    private func binding(_ i: Int) -> Binding<QuestionForm> {
        Binding(
            get: { form.indices.contains(i) ? form[i] : QuestionForm() },
            set: { v in
                if form.count != questions.count { form = emptyForm(questions.count) }
                form[i] = v
            })
    }
}

struct QuestionBlock: View {
    let q: Question
    @Binding var f: QuestionForm
    @FocusState private var otherFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let h = q.header {
                Text(h).font(.caption.weight(.semibold)).padding(.horizontal, 7).padding(.vertical, 2).background(.quaternary, in: Capsule())
            }
            Text(q.question).font(.body.weight(.medium))
            Text(q.multi ? "Choose any" : "Choose one").font(.caption).foregroundStyle(.secondary)
            ForEach(Array(q.options.enumerated()), id: \.offset) { j, o in
                let n = j + 1
                let on = !f.other && f.picks.contains(n)
                Button {
                    f = toggle(q, f, n)
                    otherFocused = false
                } label: {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: q.multi ? (on ? "checkmark.square.fill" : "square") : (on ? "largecircle.fill.circle" : "circle"))
                            .foregroundStyle(on ? Color.accentColor : .secondary)
                            .font(.title3)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(o.label).foregroundStyle(.primary)
                            if let d = o.description { Text(d).font(.footnote).foregroundStyle(.secondary) }
                        }
                        .multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
            if canTypeOther(q) {
                HStack(spacing: 10) {
                    Button {
                        f = chooseOther(f)
                        otherFocused = true
                    } label: {
                        Image(systemName: f.other ? "largecircle.fill.circle" : "circle")
                            .foregroundStyle(f.other ? Color.accentColor : .secondary)
                            .font(.title3)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Other")
                    TextField("Other…", text: Binding(get: { f.otherText }, set: { v in
                        var next = chooseOther(f)
                        next.otherText = v
                        f = next
                    }))
                    .focused($otherFocused)
                    .textFieldStyle(.roundedBorder)
                    .submitLabel(.done)
                    .onChange(of: otherFocused) { _, focused in if focused && !f.other { f = chooseOther(f) } }
                }
            }
        }
    }
}
