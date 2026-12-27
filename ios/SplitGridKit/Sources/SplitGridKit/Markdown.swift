import Foundation

// Agent text as markdown, for SwiftUI `Text`: the text is split into blocks here (paragraphs, headings, lists,
// quotes, fenced code, tables, rules) and each block's inline markdown becomes an `AttributedString`.
// Like the web (Markdown.tsx): raw HTML is never rendered (it stays text), images are shown as links (no remote
// fetches from agent text), and only http, https and mailto links are kept.

public enum MDBlock: Sendable, Equatable {
    case paragraph(String)
    case heading(level: Int, text: String)
    /// `marker`: "•" or "1." etc.; `depth`: nesting from the indent.
    case listItem(marker: String, text: String, depth: Int)
    case quote(String)
    case code(lang: String?, text: String)
    /// Display LaTeX math (`$$...$$` or `\[...\]`), rendered to Unicode math.
    case math(String)
    /// A GFM table, its cells by row (the separator row dropped).
    case table([[String]])
    case rule
}

public enum Markdown {
    public static func blocks(_ text: String) -> [MDBlock] {
        var out: [MDBlock] = []
        var para: [String] = []
        var quote: [String] = []
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var i = 0

        func flushPara() {
            if !para.isEmpty {
                out.append(.paragraph(para.joined(separator: "\n")))
                para = []
            }
        }
        func flushQuote() {
            if !quote.isEmpty {
                out.append(.quote(quote.joined(separator: "\n")))
                quote = []
            }
        }

        while i < lines.count {
            let line = lines[i]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            // Fenced code: ``` or ~~~, closed by the same fence (or the end of the text).
            if let fence = fenceOf(trimmed) {
                flushPara()
                flushQuote()
                let lang = String(trimmed.dropFirst(fence.count)).trimmingCharacters(in: .whitespaces)
                var body: [String] = []
                i += 1
                while i < lines.count, !lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                    body.append(lines[i])
                    i += 1
                }
                out.append(.code(lang: lang.isEmpty ? nil : lang, text: body.joined(separator: "\n")))
                i += 1
                continue
            }
            // Display math block: `$$...$$` (single or multi-line) or `\[...\]`.
            if trimmed.hasPrefix("$$") {
                flushPara()
                flushQuote()
                let rest = String(trimmed.dropFirst(2))
                if rest.hasSuffix("$$") && rest.count >= 2 {
                    let expr = String(rest.dropLast(2))
                    out.append(.math(MathText.render(expr)))
                    i += 1
                    continue
                }
                var body: [String] = []
                if !rest.isEmpty { body.append(rest) }
                i += 1
                while i < lines.count {
                    let cur = lines[i].trimmingCharacters(in: .whitespaces)
                    if cur.hasSuffix("$$") {
                        let before = String(cur.dropLast(2)).trimmingCharacters(in: .whitespaces)
                        if !before.isEmpty { body.append(before) }
                        i += 1
                        break
                    }
                    body.append(lines[i])
                    i += 1
                }
                out.append(.math(MathText.render(body.joined(separator: "\n"))))
                continue
            }
            if trimmed.hasPrefix("\\[") {
                flushPara()
                flushQuote()
                let rest = String(trimmed.dropFirst(2))
                if rest.hasSuffix("\\]") && rest.count >= 2 {
                    out.append(.math(MathText.render(String(rest.dropLast(2)))))
                    i += 1
                    continue
                }
                var body: [String] = []
                if !rest.isEmpty { body.append(rest) }
                i += 1
                while i < lines.count {
                    let cur = lines[i].trimmingCharacters(in: .whitespaces)
                    if cur.hasSuffix("\\]") {
                        let before = String(cur.dropLast(2)).trimmingCharacters(in: .whitespaces)
                        if !before.isEmpty { body.append(before) }
                        i += 1
                        break
                    }
                    body.append(lines[i])
                    i += 1
                }
                out.append(.math(MathText.render(body.joined(separator: "\n"))))
                continue
            }
            if trimmed.isEmpty {
                flushPara()
                flushQuote()
                i += 1
                continue
            }
            if trimmed.hasPrefix(">") {
                flushPara()
                var q = trimmed.dropFirst()
                if q.first == " " { q = q.dropFirst() }
                quote.append(String(q))
                i += 1
                continue
            }
            flushQuote()
            if let (level, text) = heading(trimmed) {
                flushPara()
                out.append(.heading(level: level, text: text))
                i += 1
                continue
            }
            if isRule(trimmed) {
                flushPara()
                out.append(.rule)
                i += 1
                continue
            }
            // A table: a row of cells, then a separator row of dashes.
            if trimmed.contains("|"), i + 1 < lines.count, isTableSeparator(lines[i + 1]) {
                flushPara()
                var rows = [cells(trimmed)]
                i += 2
                while i < lines.count, lines[i].contains("|"), !lines[i].trimmingCharacters(in: .whitespaces).isEmpty {
                    rows.append(cells(lines[i].trimmingCharacters(in: .whitespaces)))
                    i += 1
                }
                out.append(.table(rows))
                continue
            }
            if let (marker, text) = listItem(trimmed) {
                flushPara()
                let indent = line.prefix(while: { $0 == " " || $0 == "\t" }).reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
                out.append(.listItem(marker: marker, text: text, depth: min(indent / 2, 4)))
                i += 1
                continue
            }
            // A continuation line of a list item joins it.
            if para.isEmpty, case .listItem(let m, let t, let d)? = out.last, line.hasPrefix("  ") {
                out[out.count - 1] = .listItem(marker: m, text: t + "\n" + trimmed, depth: d)
                i += 1
                continue
            }
            para.append(line)
            i += 1
        }
        flushPara()
        flushQuote()
        return out
    }

    static func fenceOf(_ trimmed: String) -> String? {
        for f in ["```", "~~~"] where trimmed.hasPrefix(f) { return f }
        return nil
    }

    static func heading(_ s: String) -> (Int, String)? {
        let hashes = s.prefix(while: { $0 == "#" }).count
        guard (1...6).contains(hashes) else { return nil }
        let rest = s.dropFirst(hashes)
        guard rest.isEmpty || rest.first == " " else { return nil }
        var text = rest.trimmingCharacters(in: .whitespaces)
        while text.hasSuffix("#") { text.removeLast() }
        return (hashes, text.trimmingCharacters(in: .whitespaces))
    }

    static func isRule(_ s: String) -> Bool {
        let chars = s.filter { $0 != " " }
        guard chars.count >= 3, let c = chars.first, "-*_".contains(c) else { return false }
        return chars.allSatisfy { $0 == c }
    }

    static func listItem(_ s: String) -> (String, String)? {
        if let c = s.first, "-*+".contains(c), s.dropFirst().first == " " {
            var text = String(s.dropFirst(2))
            // Task list items.
            if text.hasPrefix("[ ] ") {
                text = "☐ " + text.dropFirst(4)
            } else if text.hasPrefix("[x] ") || text.hasPrefix("[X] ") {
                text = "☑ " + text.dropFirst(4)
            }
            return ("•", text)
        }
        let digits = s.prefix(while: \.isNumber)
        if !digits.isEmpty, digits.count <= 9 {
            let rest = s.dropFirst(digits.count)
            if let d = rest.first, d == "." || d == ")", rest.dropFirst().first == " " {
                return ("\(digits).", String(rest.dropFirst(2)))
            }
        }
        return nil
    }

    static func isTableSeparator(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard t.contains("-"), t.contains("|") || t.hasPrefix("-") else { return false }
        return t.allSatisfy { "|-: ".contains($0) }
    }

    static func cells(_ row: String) -> [String] {
        var r = Substring(row)
        if r.hasPrefix("|") { r = r.dropFirst() }
        if r.hasSuffix("|") { r = r.dropLast() }
        return r.split(separator: "|", omittingEmptySubsequences: false).map { $0.trimmingCharacters(in: .whitespaces) }
    }

    /// Inline markdown (emphasis, code, links, inline LaTeX math) as an attributed string; whitespace and line breaks kept.
    public static func inline(_ text: String) -> AttributedString {
        let source = MathText.replaceInlineForMarkdown(imagesAsLinks(text))
        let opts = AttributedString.MarkdownParsingOptions(
            allowsExtendedAttributes: false, interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
        var s = (try? AttributedString(markdown: source, options: opts)) ?? AttributedString(text)
        for run in s.runs {
            if let url = run.link, !safeLink(url) { s[run.range].link = nil }
            if run.imageURL != nil { s[run.range].imageURL = nil }
        }
        return s
    }

    /// Only web and mail links open; `javascript:` and the like are dropped.
    public static func safeLink(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased() else { return false }
        return scheme == "http" || scheme == "https" || scheme == "mailto"
    }

    /// `![alt](src)` → a link reading "[image: alt]", so no image is fetched.
    static func imagesAsLinks(_ text: String) -> String {
        guard text.contains("![") else { return text }
        let re = /!\[([^\]\n]*)\]\(([^)\s]*)[^)\n]*\)/
        return text.replacing(re) { m in
            let alt = String(m.output.1)
            let label = alt.isEmpty ? "\\[image\\]" : "\\[image: \(alt)\\]"
            return "[\(label)](\(m.output.2))"
        }
    }
}
