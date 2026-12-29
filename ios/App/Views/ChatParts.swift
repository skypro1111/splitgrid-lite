import SplitGridKit
import SwiftUI

/// Markdown as native text: blocks from SplitGridKit, inline styling from `AttributedString`.
struct MarkdownText: View {
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(Markdown.blocks(text).enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
        }
        .textSelection(.enabled)
    }

    @ViewBuilder private func blockView(_ b: MDBlock) -> some View {
        switch b {
        case .paragraph(let t):
            Text(Markdown.inline(t))
        case .heading(let level, let t):
            Text(Markdown.inline(t)).font(level <= 1 ? .title3.bold() : level == 2 ? .headline : .subheadline.bold())
        case .listItem(let marker, let t, let depth):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(marker).foregroundStyle(.secondary).monospacedDigit()
                Text(Markdown.inline(t))
            }
            .padding(.leading, CGFloat(depth) * 14)
        case .quote(let t):
            HStack(spacing: 8) {
                RoundedRectangle(cornerRadius: 1.5).fill(.tertiary).frame(width: 3)
                Text(Markdown.inline(t)).foregroundStyle(.secondary)
            }
        case .code(_, let t):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(t).font(.callout.monospaced()).padding(10)
            }
            .background(.background.tertiary, in: RoundedRectangle(cornerRadius: 8))
        case .math(let t):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(t).font(.callout.monospaced()).padding(.horizontal, 12).padding(.vertical, 8)
            }
            .background(.background.tertiary, in: RoundedRectangle(cornerRadius: 8))
        case .table(let rows):
            ScrollView(.horizontal, showsIndicators: false) {
                Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { i, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                Text(Markdown.inline(cell)).font(i == 0 ? .callout.bold() : .callout)
                            }
                        }
                        if i == 0 { Divider() }
                    }
                }
                .padding(10)
            }
            .background(.background.tertiary, in: RoundedRectangle(cornerRadius: 8))
        case .rule:
            Divider()
        }
    }
}

struct MessageRow: View, Equatable {
    let item: Item
    /// The session the item is from, for opening the files it names.
    var sel: Selection? = nil

    var body: some View {
        switch item.kind {
        case "notice":
            Text(item.text ?? "")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 2)
        case "user":
            VStack(alignment: .trailing, spacing: 3) {
                let text = promptDisplayText(item.text ?? "", files: item.files ?? [])
                if !text.isEmpty {
                    MarkdownText(text: text)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(Color.accentColor.opacity(0.16), in: RoundedRectangle(cornerRadius: 16))
                }
                files
                time
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(.leading, 40)
        default:
            VStack(alignment: .leading, spacing: 3) {
                MarkdownText(text: item.text ?? "")
                files
                time
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder private var files: some View {
        if let f = item.files, !f.isEmpty {
            FileChips(files: f, sel: sel).padding(.top, 4)
        }
    }

    @ViewBuilder private var time: some View {
        if let ts = item.ts {
            Text(Date(timeIntervalSince1970: ts / 1000), format: .dateTime.hour().minute()).font(.caption2).foregroundStyle(.tertiary)
        }
    }
}

/// A tool call and its result, folded to one line.
struct ToolRow: View, Equatable {
    let call: Item?
    let result: Item?
    @State private var open = false

    nonisolated static func == (a: ToolRow, b: ToolRow) -> Bool { a.call == b.call && a.result == b.result }

    var body: some View {
        let name = call?.tool?.name ?? "Tool result"
        let summary = call?.tool?.summary ?? ""
        let input: String? = {
            switch call?.tool?.input {
            case nil, .null?: return nil
            case .string(let s)?: return s
            case let v?: return v.pretty()
            }
        }()
        DisclosureGroup(isExpanded: $open) {
            VStack(alignment: .leading, spacing: 6) {
                if let input {
                    Text("Input").font(.caption2.weight(.semibold)).foregroundStyle(.secondary).textCase(.uppercase)
                    codeBox(input)
                }
                if let result {
                    Text(result.isError == true ? "Error" : "Result").font(.caption2.weight(.semibold))
                        .foregroundStyle(result.isError == true ? .red : .secondary).textCase(.uppercase)
                    codeBox(result.text?.isEmpty == false ? result.text! : "(empty)")
                } else {
                    Text("Running…").font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(.top, 6)
        } label: {
            HStack(spacing: 8) {
                statusIcon
                Text(name).font(.footnote.weight(.semibold))
                Text(summary).font(.footnote.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
        }
        .tint(.secondary)
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 10))
    }

    @ViewBuilder private var statusIcon: some View {
        if result == nil {
            ProgressView().controlSize(.mini)
        } else if result?.isError == true {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red).font(.footnote)
        } else {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).font(.footnote)
        }
    }

    private func codeBox(_ s: String) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(s).font(.caption.monospaced()).textSelection(.enabled).padding(8)
        }
        .frame(maxHeight: 320)
        .background(.background.tertiary, in: RoundedRectangle(cornerRadius: 6))
    }
}

/// Two or more consecutive tool calls collapsed into a single summary row; tap to expand or collapse.
struct ToolGroupRow: View, Equatable {
    let tools: [ToolEntry]
    @State private var open = false

    nonisolated static func == (a: ToolGroupRow, b: ToolGroupRow) -> Bool { a.tools == b.tools }

    private var runningTool: ToolEntry? { tools.last(where: { $0.result == nil }) }
    private var errorCount: Int { tools.filter { $0.result?.isError == true }.count }
    private var preview: String {
        if let running = runningTool {
            return "Running \(running.call?.tool?.name ?? "tool")…"
        }
        var seen: [String] = []
        for t in tools {
            let name = t.call?.tool?.name ?? "Tool"
            if !seen.contains(name) { seen.append(name) }
            if seen.count == 3 { break }
        }
        return seen.joined(separator: ", ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.snappy(duration: 0.2)) { open.toggle() }
            } label: {
                HStack(spacing: 8) {
                    statusIcon
                    Text("\(tools.count) tool calls")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(.primary)
                    if errorCount > 0 {
                        Text("· \(errorCount) failed")
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(.red)
                    } else if !preview.isEmpty {
                        Text(preview)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.tail)
                    }
                    Spacer(minLength: 4)
                    Image(systemName: open ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(tools.count) tool calls, \(open ? "expanded" : "collapsed")")
            .accessibilityHint("Tap to \(open ? "collapse" : "expand") tool calls")

            if open {
                Divider().padding(.horizontal, 10)
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(tools) { entry in
                        ToolRow(call: entry.call, result: entry.result).equatable()
                    }
                }
                .padding(8)
            }
        }
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 12))
    }

    @ViewBuilder private var statusIcon: some View {
        if runningTool != nil {
            ProgressView().controlSize(.mini)
        } else if errorCount > 0 {
            Image(systemName: "xmark.circle.fill").foregroundStyle(.red).font(.footnote)
        } else {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).font(.footnote)
        }
    }
}
