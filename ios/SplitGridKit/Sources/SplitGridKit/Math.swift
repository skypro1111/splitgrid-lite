import Foundation

// Renders LaTeX math (`$...$`, `$$...$$`, `\(...\)`, `\[...\]`) into readable Unicode math,
// matching what CLI agents (`agy`, Claude) show in the terminal, without touching currency (`$5`)
// or inline code spans (`` `$PATH` ``).

public enum MathText {
    private static let symbols: [String: String] = [
        // Greek lowercase
        "alpha": "α", "beta": "β", "gamma": "γ", "delta": "δ", "epsilon": "ε", "varepsilon": "ε",
        "zeta": "ζ", "eta": "η", "theta": "θ", "vartheta": "ϑ", "iota": "ι", "kappa": "κ",
        "lambda": "λ", "mu": "μ", "nu": "ν", "xi": "ξ", "pi": "π", "varpi": "ϖ",
        "rho": "ρ", "varrho": "ϱ", "sigma": "σ", "varsigma": "ς", "tau": "τ", "upsilon": "υ",
        "phi": "φ", "varphi": "φ", "chi": "χ", "psi": "ψ", "omega": "ω",
        // Greek uppercase
        "Gamma": "Γ", "Delta": "Δ", "Theta": "Θ", "Lambda": "Λ", "Xi": "Ξ", "Pi": "Π",
        "Sigma": "Σ", "Upsilon": "Υ", "Phi": "Φ", "Psi": "Ψ", "Omega": "Ω",
        // Operators, relations, arrows, sets (spaced so TeX macro-delimiting spaces still format cleanly)
        "times": " × ", "cdot": " · ", "cdots": " ⋯ ", "ldots": "…", "dots": "…", "vdots": "⋮", "ddots": "⋱",
        "pm": " ± ", "mp": " ∓ ", "div": " ÷ ", "ast": " ∗ ", "star": " ⋆ ", "circ": " ∘ ", "bullet": " • ",
        "oplus": " ⊕ ", "otimes": " ⊗ ", "odot": " ⊙ ",
        "le": " ≤ ", "leq": " ≤ ", "ge": " ≥ ", "geq": " ≥ ", "ne": " ≠ ", "neq": " ≠ ",
        "approx": " ≈ ", "equiv": " ≡ ", "sim": " ∼ ", "simeq": " ≃ ", "cong": " ≅ ", "propto": " ∝ ",
        "ll": " ≪ ", "gg": " ≫ ", "triangleq": " ≜ ",
        "to": " → ", "rightarrow": " → ", "leftarrow": " ← ", "leftrightarrow": " ↔ ",
        "Rightarrow": " ⇒ ", "Leftarrow": " ⇐ ", "Leftrightarrow": " ⇔ ", "iff": " ⇔ ", "implies": " ⇒ ",
        "mapsto": " ↦ ", "uparrow": "↑", "downarrow": "↓",
        "in": " ∈ ", "notin": " ∉ ", "ni": " ∋ ", "subset": " ⊂ ", "subseteq": " ⊆ ", "supset": " ⊃ ", "supseteq": " ⊇ ",
        "cup": " ∪ ", "cap": " ∩ ", "setminus": " ∖ ", "emptyset": "∅", "varnothing": "∅",
        "forall": "∀", "exists": "∃", "neg": "¬", "lnot": "¬", "land": " ∧ ", "lor": " ∨ ",
        "infty": "∞", "nabla": "∇", "partial": "∂", "sum": "∑", "prod": "∏", "int": "∫",
        "langle": "⟨", "rangle": "⟩", "lceil": "⌈", "rceil": "⌉", "lfloor": "⌊", "rfloor": "⌋",
        "mid": "|", "parallel": "∥", "perp": "⊥", "angle": "∠", "degree": "°",
        "prime": "′", "ell": "ℓ", "hbar": "ℏ", "Re": "ℜ", "Im": "ℑ", "aleph": "ℵ",
        "quad": " ", "qquad": "  ", "enspace": " ", "thinspace": " ", ",": " ", ";": " ", ":": " ", "!": "",
        "|": "‖", "{": "{", "}": "}", "%": "%", "&": "&", "_": "_", "$": "$", "#": "#",
    ]

    private static let blackboard: [Character: String] = [
        "R": "ℝ", "N": "ℕ", "Z": "ℤ", "Q": "ℚ", "C": "ℂ", "E": "𝔼", "P": "ℙ", "F": "𝔽", "H": "ℍ",
    ]

    private static let superscripts: [Character: Character] = [
        "0": "⁰", "1": "¹", "2": "²", "3": "³", "4": "⁴", "5": "⁵", "6": "⁶", "7": "⁷", "8": "⁸", "9": "⁹",
        "+": "⁺", "-": "⁻", "=": "⁼", "(": "⁽", ")": "⁾",
        "n": "ⁿ", "i": "ⁱ", "T": "ᵀ", "t": "ᵗ", "k": "ᵏ", "x": "ˣ", "y": "ʸ", "a": "ᵃ", "b": "ᵇ",
        "c": "ᶜ", "d": "ᵈ", "e": "ᵉ", "m": "ᵐ", "o": "ᵒ", "p": "ᵖ", "r": "ʳ", "s": "ˢ",
    ]

    private static let subscripts: [Character: Character] = [
        "0": "₀", "1": "₁", "2": "₂", "3": "₃", "4": "₄", "5": "₅", "6": "₆", "7": "₇", "8": "₈", "9": "₉",
        "+": "₊", "-": "₋", "=": "₌", "(": "₍", ")": "₎",
        "a": "ₐ", "e": "ₑ", "h": "ₕ", "i": "ᵢ", "j": "ⱼ", "k": "ₖ", "l": "ₗ", "m": "ₘ", "n": "ₙ",
        "o": "ₒ", "p": "ₚ", "r": "ᵣ", "s": "ₛ", "t": "ₜ", "u": "ᵤ", "v": "ᵥ", "x": "ₓ",
    ]

    /// Wrapper macros whose argument is rendered directly (e.g. `\mathbf{W}` → `W`, `\text{loss}` → `loss`).
    private static let textWrappers: Set<String> = [
        "text", "textrm", "textit", "textbf", "mathrm", "mathbf", "mathit", "mathsf", "mathtt",
        "mathcal", "mathscr", "mathfrak", "boldsymbol", "bm", "operatorname", "hat", "tilde", "bar", "vec", "overline", "underline",
    ]

    /// Known math functions that stay plain names (`\log`, `\exp`, `\arg\max`, ...).
    private static let plainFunctions: Set<String> = [
        "log", "ln", "exp", "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan",
        "sinh", "cosh", "tanh", "min", "max", "arg", "argmax", "argmin", "sup", "inf", "lim",
        "det", "dim", "ker", "deg", "gcd", "Pr", "softmax", "KL", "Tr", "tr", "diag", "rank", "span",
    ]

    /// Converts a LaTeX math expression (without surrounding `$` / `$$`) into readable Unicode math.
    public static func render(_ latex: String) -> String {
        let chars = Array(latex)
        var i = 0
        let out = parseSeq(chars, &i, stopAt: nil)
        return collapseSpaces(out).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Replaces inline LaTeX math (`$...$` and `\(...\)`) in `text` outside backtick code spans.
    /// Escapes Markdown metacharacters inside rendered math so `AttributedString(markdown:)` keeps them literal.
    public static func replaceInlineForMarkdown(_ text: String) -> String {
        guard text.contains("$") || text.contains("\\(") else { return text }
        let chars = Array(text)
        let n = chars.count
        var out = ""
        out.reserveCapacity(text.count)
        var i = 0

        while i < n {
            // Preserve inline code spans verbatim.
            if chars[i] == "`" {
                var ticks = 0
                while i + ticks < n && chars[i + ticks] == "`" { ticks += 1 }
                var j = i + ticks
                var foundClose: Int? = nil
                while j < n {
                    if chars[j] == "`" {
                        var c = 0
                        while j + c < n && chars[j + c] == "`" { c += 1 }
                        if c == ticks { foundClose = j + c; break }
                        j += c
                    } else {
                        j += 1
                    }
                }
                let end = foundClose ?? (i + ticks)
                out.append(contentsOf: chars[i..<end])
                i = end
                continue
            }

            // `\( ... \)` inline math.
            if chars[i] == "\\", i + 1 < n, chars[i + 1] == "(" {
                if let close = findEscapedClose(chars, from: i + 2, closeChar: ")") {
                    let expr = String(chars[(i + 2)..<close])
                    out.append(escapeMarkdown(render(expr)))
                    i = close + 2
                    continue
                }
            }

            // `$ ... $` inline math (not `\$`, not `$$`).
            if chars[i] == "$", (i == 0 || chars[i - 1] != "\\"), !(i + 1 < n && chars[i + 1] == "$") {
                if let close = findInlineDollarClose(chars, open: i) {
                    let expr = String(chars[(i + 1)..<close])
                    if looksLikeMath(expr) {
                        out.append(escapeMarkdown(render(expr)))
                        i = close + 1
                        continue
                    }
                }
            }

            out.append(chars[i])
            i += 1
        }
        return out
    }

    private static func findEscapedClose(_ chars: [Character], from start: Int, closeChar: Character) -> Int? {
        var j = start
        while j + 1 < chars.count {
            if chars[j] == "\n" { return nil }
            if chars[j] == "\\" && chars[j + 1] == closeChar { return j }
            j += 1
        }
        return nil
    }

    private static func findInlineDollarClose(_ chars: [Character], open: Int) -> Int? {
        let n = chars.count
        guard open + 1 < n else { return nil }
        let first = chars[open + 1]
        if first == " " || first == "\t" || first == "\n" || first == "$" { return nil }
        var j = open + 1
        while j < n {
            let c = chars[j]
            if c == "\n" { return nil }
            if c == "\\" {
                j += 2
                continue
            }
            if c == "$" {
                let prev = chars[j - 1]
                if prev == " " || prev == "\t" { return nil }
                // `$5 and $10`: a closing `$` followed immediately by a digit is currency, not math.
                if j + 1 < n, chars[j + 1].isASCII && chars[j + 1].isNumber { return nil }
                return j
            }
            j += 1
        }
        return nil
    }

    private static func looksLikeMath(_ expr: String) -> Bool {
        guard !expr.isEmpty else { return false }
        // Currency like "$5 to $10" starts with a digit and contains words separated by spaces without math operators.
        if let first = expr.first, first.isASCII && first.isNumber, expr.contains(" ") {
            let hasMath = expr.contains { "\\^_=<>+*/|".contains($0) }
            if !hasMath { return false }
        }
        return true
    }

    private static func escapeMarkdown(_ s: String) -> String {
        var out = ""
        out.reserveCapacity(s.count)
        for c in s {
            if "\\_*~`[]".contains(c) { out.append("\\") }
            out.append(c)
        }
        return out
    }

    // ── Recursive LaTeX parser ──────────────────────────────────────────────

    private static func parseSeq(_ chars: [Character], _ i: inout Int, stopAt: Character?) -> String {
        var out = ""
        while i < chars.count {
            let c = chars[i]
            if let stopAt, c == stopAt {
                i += 1
                break
            }
            switch c {
            case "{":
                i += 1
                out.append(parseSeq(chars, &i, stopAt: "}"))
            case "}":
                i += 1
            case "^":
                i += 1
                let arg = parseArg(chars, &i)
                out.append(formatScript(arg, table: superscripts, fallback: "^"))
            case "_":
                i += 1
                let arg = parseArg(chars, &i)
                out.append(formatScript(arg, table: subscripts, fallback: "_"))
            case "\\":
                i += 1
                out.append(parseCommand(chars, &i))
            case "~":
                i += 1
                out.append(" ")
            default:
                i += 1
                out.append(c)
            }
        }
        return out
    }

    private static func parseArg(_ chars: [Character], _ i: inout Int) -> String {
        while i < chars.count && (chars[i] == " " || chars[i] == "\t") { i += 1 }
        guard i < chars.count else { return "" }
        if chars[i] == "{" {
            i += 1
            return parseSeq(chars, &i, stopAt: "}")
        }
        if chars[i] == "\\" {
            i += 1
            return parseCommand(chars, &i)
        }
        let c = chars[i]
        i += 1
        return String(c)
    }

    private static func parseCommand(_ chars: [Character], _ i: inout Int) -> String {
        guard i < chars.count else { return "" }
        if !chars[i].isLetter {
            let sym = String(chars[i])
            i += 1
            if sym == "\\" { return "\n" }
            return symbols[sym] ?? sym
        }
        let start = i
        while i < chars.count && chars[i].isLetter { i += 1 }
        let cmd = String(chars[start..<i])
        // In TeX, spaces right after a control word delimit the macro name (e.g. `\Delta W` → `ΔW`).
        while i < chars.count && (chars[i] == " " || chars[i] == "\t") { i += 1 }

        switch cmd {
        case "left", "right", "big", "Big", "bigg", "Bigg", "displaystyle", "textstyle", "limits", "nolimits":
            // Skip trailing `.` used as invisible delimiter (`\left.` / `\right.`).
            if i < chars.count && chars[i] == "." { i += 1 }
            return ""
        case "frac", "dfrac", "tfrac":
            let num = parseArg(chars, &i).trimmingCharacters(in: .whitespaces)
            let den = parseArg(chars, &i).trimmingCharacters(in: .whitespaces)
            let n = needsParens(num) ? "(\(num))" : num
            let d = needsParens(den) ? "(\(den))" : den
            return "\(n)/\(d)"
        case "sqrt":
            var root = ""
            if i < chars.count && chars[i] == "[" {
                i += 1
                root = parseSeq(chars, &i, stopAt: "]")
            }
            let inner = parseArg(chars, &i).trimmingCharacters(in: .whitespaces)
            let prefix = root.isEmpty ? "√" : "\(formatScript(root, table: superscripts, fallback: "^"))√"
            return inner.count == 1 ? "\(prefix)\(inner)" : "\(prefix)(\(inner))"
        case "mathbb":
            let arg = parseArg(chars, &i)
            return String(arg.map { blackboard[$0] ?? String($0) }.joined())
        case "hat":
            let arg = parseArg(chars, &i)
            return arg.count == 1 ? "\(arg)\u{0302}" : "hat(\(arg))"
        case "bar", "overline":
            let arg = parseArg(chars, &i)
            return arg.count == 1 ? "\(arg)\u{0304}" : arg
        case "tilde":
            let arg = parseArg(chars, &i)
            return arg.count == 1 ? "\(arg)\u{0303}" : "~\(arg)"
        case "vec":
            let arg = parseArg(chars, &i)
            return arg.count == 1 ? "\(arg)\u{20D7}" : arg
        case let w where textWrappers.contains(w):
            return parseArg(chars, &i)
        case let f where plainFunctions.contains(f):
            return f
        default:
            if let s = symbols[cmd] { return s }
            return cmd
        }
    }

    private static func needsParens(_ s: String) -> Bool {
        s.contains(" ") || s.contains("+") || s.contains("-")
    }

    private static func formatScript(_ arg: String, table: [Character: Character], fallback: String) -> String {
        let trimmed = arg.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return "" }
        let mapped = trimmed.compactMap { table[$0] }
        if mapped.count == trimmed.count {
            return String(mapped)
        }
        return trimmed.count == 1 ? "\(fallback)\(trimmed)" : "\(fallback)(\(trimmed))"
    }

    private static func collapseSpaces(_ s: String) -> String {
        var out = ""
        out.reserveCapacity(s.count)
        var prevSpace = false
        for c in s {
            if c == " " || c == "\t" {
                if !prevSpace { out.append(" ") }
                prevSpace = true
            } else {
                prevSpace = false
                out.append(c)
            }
        }
        return out
    }
}
