// Renders LaTeX math (`$...$`, `$$...$$`, `\(...\)`, `\[...\]`) into readable Unicode math,
// matching `ios/SplitGridKit/Sources/SplitGridKit/Math.swift` without touching currency (`$5`)
// or inline code spans (`` `$PATH` ``).

fn symbol(cmd: &str) -> Option<&'static str> {
    match cmd {
        // Greek lowercase
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" | "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" => Some("θ"),
        "vartheta" => Some("ϑ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "pi" => Some("π"),
        "varpi" => Some("ϖ"),
        "rho" => Some("ρ"),
        "varrho" => Some("ϱ"),
        "sigma" => Some("σ"),
        "varsigma" => Some("ς"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" | "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),
        // Greek uppercase
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Upsilon" => Some("Υ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),
        // Operators, relations, arrows, sets
        "times" => Some(" × "),
        "cdot" => Some(" · "),
        "cdots" => Some(" ⋯ "),
        "ldots" | "dots" => Some("…"),
        "vdots" => Some("⋮"),
        "ddots" => Some("⋱"),
        "pm" => Some(" ± "),
        "mp" => Some(" ∓ "),
        "div" => Some(" ÷ "),
        "ast" => Some(" ∗ "),
        "star" => Some(" ⋆ "),
        "circ" => Some(" ∘ "),
        "bullet" => Some(" • "),
        "oplus" => Some(" ⊕ "),
        "otimes" => Some(" ⊗ "),
        "odot" => Some(" ⊙ "),
        "le" | "leq" => Some(" ≤ "),
        "ge" | "geq" => Some(" ≥ "),
        "ne" | "neq" => Some(" ≠ "),
        "approx" => Some(" ≈ "),
        "equiv" => Some(" ≡ "),
        "sim" => Some(" ∼ "),
        "simeq" => Some(" ≃ "),
        "cong" => Some(" ≅ "),
        "propto" => Some(" ∝ "),
        "ll" => Some(" ≪ "),
        "gg" => Some(" ≫ "),
        "triangleq" => Some(" ≜ "),
        "to" | "rightarrow" => Some(" → "),
        "leftarrow" => Some(" ← "),
        "leftrightarrow" => Some(" ↔ "),
        "Rightarrow" | "implies" => Some(" ⇒ "),
        "Leftarrow" => Some(" ⇐ "),
        "Leftrightarrow" | "iff" => Some(" ⇔ "),
        "mapsto" => Some(" ↦ "),
        "uparrow" => Some("↑"),
        "downarrow" => Some("↓"),
        "in" => Some(" ∈ "),
        "notin" => Some(" ∉ "),
        "ni" => Some(" ∋ "),
        "subset" => Some(" ⊂ "),
        "subseteq" => Some(" ⊆ "),
        "supset" => Some(" ⊃ "),
        "supseteq" => Some(" ⊇ "),
        "cup" => Some(" ∪ "),
        "cap" => Some(" ∩ "),
        "setminus" => Some(" ∖ "),
        "emptyset" | "varnothing" => Some("∅"),
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "neg" | "lnot" => Some("¬"),
        "land" => Some(" ∧ "),
        "lor" => Some(" ∨ "),
        "infty" => Some("∞"),
        "nabla" => Some("∇"),
        "partial" => Some("∂"),
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "int" => Some("∫"),
        "langle" => Some("⟨"),
        "rangle" => Some("⟩"),
        "lceil" => Some("⌈"),
        "rceil" => Some("⌉"),
        "lfloor" => Some("⌊"),
        "rfloor" => Some("⌋"),
        "mid" => Some("|"),
        "parallel" => Some("∥"),
        "perp" => Some("⊥"),
        "angle" => Some("∠"),
        "degree" => Some("°"),
        "prime" => Some("′"),
        "ell" => Some("ℓ"),
        "hbar" => Some("ℏ"),
        "Re" => Some("ℜ"),
        "Im" => Some("ℑ"),
        "aleph" => Some("ℵ"),
        "quad" | "enspace" | "thinspace" | "," | ";" | ":" => Some(" "),
        "qquad" => Some("  "),
        "!" => Some(""),
        "|" => Some("‖"),
        "{" => Some("{"),
        "}" => Some("}"),
        "%" => Some("%"),
        "&" => Some("&"),
        "_" => Some("_"),
        "$" => Some("$"),
        "#" => Some("#"),
        _ => None,
    }
}

fn blackboard(ch: char) -> Option<&'static str> {
    match ch {
        'R' => Some("ℝ"),
        'N' => Some("ℕ"),
        'Z' => Some("ℤ"),
        'Q' => Some("ℚ"),
        'C' => Some("ℂ"),
        'E' => Some("𝔼"),
        'P' => Some("ℙ"),
        'F' => Some("𝔽"),
        'H' => Some("ℍ"),
        _ => None,
    }
}

fn superscript(ch: char) -> Option<char> {
    match ch {
        '0' => Some('⁰'),
        '1' => Some('¹'),
        '2' => Some('²'),
        '3' => Some('³'),
        '4' => Some('⁴'),
        '5' => Some('⁵'),
        '6' => Some('⁶'),
        '7' => Some('⁷'),
        '8' => Some('⁸'),
        '9' => Some('⁹'),
        '+' => Some('⁺'),
        '-' => Some('⁻'),
        '=' => Some('⁼'),
        '(' => Some('⁽'),
        ')' => Some('⁾'),
        'n' => Some('ⁿ'),
        'i' => Some('ⁱ'),
        'T' => Some('ᵀ'),
        't' => Some('ᵗ'),
        'k' => Some('ᵏ'),
        'x' => Some('ˣ'),
        'y' => Some('ʸ'),
        'a' => Some('ᵃ'),
        'b' => Some('ᵇ'),
        'c' => Some('ᶜ'),
        'd' => Some('ᵈ'),
        'e' => Some('ᵉ'),
        'm' => Some('ᵐ'),
        'o' => Some('ᵒ'),
        'p' => Some('ᵖ'),
        'r' => Some('ʳ'),
        's' => Some('ˢ'),
        _ => None,
    }
}

fn subscript(ch: char) -> Option<char> {
    match ch {
        '0' => Some('₀'),
        '1' => Some('₁'),
        '2' => Some('₂'),
        '3' => Some('₃'),
        '4' => Some('₄'),
        '5' => Some('₅'),
        '6' => Some('₆'),
        '7' => Some('₇'),
        '8' => Some('₈'),
        '9' => Some('₉'),
        '+' => Some('₊'),
        '-' => Some('₋'),
        '=' => Some('₌'),
        '(' => Some('₍'),
        ')' => Some('₎'),
        'a' => Some('ₐ'),
        'e' => Some('ₑ'),
        'h' => Some('ₕ'),
        'i' => Some('ᵢ'),
        'j' => Some('ⱼ'),
        'k' => Some('ₖ'),
        'l' => Some('ₗ'),
        'm' => Some('ₘ'),
        'n' => Some('ₙ'),
        'o' => Some('ₒ'),
        'p' => Some('ₚ'),
        'r' => Some('ᵣ'),
        's' => Some('ₛ'),
        't' => Some('ₜ'),
        'u' => Some('ᵤ'),
        'v' => Some('ᵥ'),
        'x' => Some('ₓ'),
        _ => None,
    }
}

fn is_text_wrapper(cmd: &str) -> bool {
    matches!(
        cmd,
        "text"
            | "textrm"
            | "textit"
            | "textbf"
            | "mathrm"
            | "mathbf"
            | "mathit"
            | "mathsf"
            | "mathtt"
            | "mathcal"
            | "mathscr"
            | "mathfrak"
            | "boldsymbol"
            | "bm"
            | "operatorname"
            | "hat"
            | "tilde"
            | "bar"
            | "vec"
            | "overline"
            | "underline"
    )
}

fn is_plain_function(cmd: &str) -> bool {
    matches!(
        cmd,
        "log"
            | "ln"
            | "exp"
            | "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "min"
            | "max"
            | "arg"
            | "argmax"
            | "argmin"
            | "sup"
            | "inf"
            | "lim"
            | "det"
            | "dim"
            | "ker"
            | "deg"
            | "gcd"
            | "Pr"
            | "softmax"
            | "KL"
            | "Tr"
            | "tr"
            | "diag"
            | "rank"
            | "span"
    )
}

/// Converts a LaTeX math expression (without surrounding `$` / `$$`) into readable Unicode math.
#[uniffi::export]
pub fn render_math(latex: String) -> String {
    render_math_str(&latex)
}

pub(crate) fn render_math_str(latex: &str) -> String {
    let chars: Vec<char> = latex.chars().collect();
    let mut i = 0;
    let out = parse_seq(&chars, &mut i, None);
    collapse_spaces(&out).trim().to_string()
}

/// Replaces inline LaTeX math (`$...$` and `\(...\)`) in `text` outside backtick code spans.
/// Escapes Markdown metacharacters inside rendered math so downstream Markdown parsers keep them literal.
#[uniffi::export]
pub fn replace_inline_math_for_markdown(text: String) -> String {
    replace_inline_math_str(&text)
}

pub(crate) fn replace_inline_math_str(text: &str) -> String {
    if !text.contains('$') && !text.contains("\\(") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;

    while i < n {
        // Preserve inline code spans verbatim.
        if chars[i] == '`' {
            let mut ticks = 0;
            while i + ticks < n && chars[i + ticks] == '`' {
                ticks += 1;
            }
            let mut j = i + ticks;
            let mut found_close = None;
            while j < n {
                if chars[j] == '`' {
                    let mut c = 0;
                    while j + c < n && chars[j + c] == '`' {
                        c += 1;
                    }
                    if c == ticks {
                        found_close = Some(j + c);
                        break;
                    }
                    j += c;
                } else {
                    j += 1;
                }
            }
            let end = found_close.unwrap_or(i + ticks);
            for ch in &chars[i..end] {
                out.push(*ch);
            }
            i = end;
            continue;
        }

        // `\( ... \)` inline math.
        if chars[i] == '\\'
            && i + 1 < n
            && chars[i + 1] == '('
            && let Some(close) = find_escaped_close(&chars, i + 2, ')')
        {
            let expr: String = chars[i + 2..close].iter().collect();
            out.push_str(&escape_markdown(&render_math_str(&expr)));
            i = close + 2;
            continue;
        }

        // `$ ... $` inline math (not `\$`, not `$$`).
        if chars[i] == '$'
            && (i == 0 || chars[i - 1] != '\\')
            && !(i + 1 < n && chars[i + 1] == '$')
            && let Some(close) = find_inline_dollar_close(&chars, i)
        {
            let expr: String = chars[i + 1..close].iter().collect();
            if looks_like_math(&expr) {
                out.push_str(&escape_markdown(&render_math_str(&expr)));
                i = close + 1;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }
    out
}

fn find_escaped_close(chars: &[char], start: usize, close_char: char) -> Option<usize> {
    let mut j = start;
    while j + 1 < chars.len() {
        if chars[j] == '\n' {
            return None;
        }
        if chars[j] == '\\' && chars[j + 1] == close_char {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn find_inline_dollar_close(chars: &[char], open: usize) -> Option<usize> {
    let n = chars.len();
    if open + 1 >= n {
        return None;
    }
    let first = chars[open + 1];
    if matches!(first, ' ' | '\t' | '\n' | '$') {
        return None;
    }
    let mut j = open + 1;
    while j < n {
        let c = chars[j];
        if c == '\n' {
            return None;
        }
        if c == '\\' {
            j += 2;
            continue;
        }
        if c == '$' {
            let prev = chars[j - 1];
            if matches!(prev, ' ' | '\t') {
                return None;
            }
            // `$5 and $10`: a closing `$` followed immediately by a digit is currency, not math.
            if j + 1 < n && chars[j + 1].is_ascii_digit() {
                return None;
            }
            return Some(j);
        }
        j += 1;
    }
    None
}

fn looks_like_math(expr: &str) -> bool {
    if expr.is_empty() {
        return false;
    }
    if expr.chars().next().is_some_and(|c| c.is_ascii_digit()) && expr.contains(' ') {
        let has_math = expr.chars().any(|c| "\\^_=<>+*/|".contains(c));
        if !has_math {
            return false;
        }
    }
    true
}

fn escape_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\_*~`[]".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ── Recursive LaTeX parser ───────────────────────────────────────────────────

fn parse_seq(chars: &[char], i: &mut usize, stop_at: Option<char>) -> String {
    let mut out = String::new();
    while *i < chars.len() {
        let c = chars[*i];
        if stop_at == Some(c) {
            *i += 1;
            break;
        }
        match c {
            '{' => {
                *i += 1;
                out.push_str(&parse_seq(chars, i, Some('}')));
            }
            '}' => {
                *i += 1;
            }
            '^' => {
                *i += 1;
                let arg = parse_arg(chars, i);
                out.push_str(&format_script(&arg, superscript, "^"));
            }
            '_' => {
                *i += 1;
                let arg = parse_arg(chars, i);
                out.push_str(&format_script(&arg, subscript, "_"));
            }
            '\\' => {
                *i += 1;
                out.push_str(&parse_command(chars, i));
            }
            '~' => {
                *i += 1;
                out.push(' ');
            }
            _ => {
                *i += 1;
                out.push(c);
            }
        }
    }
    out
}

fn parse_arg(chars: &[char], i: &mut usize) -> String {
    while *i < chars.len() && matches!(chars[*i], ' ' | '\t') {
        *i += 1;
    }
    if *i >= chars.len() {
        return String::new();
    }
    if chars[*i] == '{' {
        *i += 1;
        return parse_seq(chars, i, Some('}'));
    }
    if chars[*i] == '\\' {
        *i += 1;
        return parse_command(chars, i);
    }
    let c = chars[*i];
    *i += 1;
    c.to_string()
}

fn parse_command(chars: &[char], i: &mut usize) -> String {
    if *i >= chars.len() {
        return String::new();
    }
    if !chars[*i].is_alphabetic() {
        let sym = chars[*i].to_string();
        *i += 1;
        if sym == "\\" {
            return "\n".to_string();
        }
        return symbol(&sym).map(ToOwned::to_owned).unwrap_or(sym);
    }
    let start = *i;
    while *i < chars.len() && chars[*i].is_alphabetic() {
        *i += 1;
    }
    let cmd: String = chars[start..*i].iter().collect();
    // In TeX, spaces right after a control word delimit the macro name (e.g. `\Delta W` → `ΔW`).
    while *i < chars.len() && matches!(chars[*i], ' ' | '\t') {
        *i += 1;
    }

    match cmd.as_str() {
        "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle" | "textstyle" | "limits" | "nolimits" => {
            if *i < chars.len() && chars[*i] == '.' {
                *i += 1;
            }
            String::new()
        }
        "frac" | "dfrac" | "tfrac" => {
            let num = parse_arg(chars, i);
            let num = num.trim_matches(|c| matches!(c, ' ' | '\t'));
            let den = parse_arg(chars, i);
            let den = den.trim_matches(|c| matches!(c, ' ' | '\t'));
            let n = if needs_parens(num) { format!("({num})") } else { num.to_string() };
            let d = if needs_parens(den) { format!("({den})") } else { den.to_string() };
            format!("{n}/{d}")
        }
        "sqrt" => {
            let mut root = String::new();
            if *i < chars.len() && chars[*i] == '[' {
                *i += 1;
                root = parse_seq(chars, i, Some(']'));
            }
            let inner = parse_arg(chars, i);
            let inner = inner.trim_matches(|c| matches!(c, ' ' | '\t'));
            let prefix = if root.is_empty() {
                "√".to_string()
            } else {
                format!("{}√", format_script(&root, superscript, "^"))
            };
            if inner.chars().count() == 1 {
                format!("{prefix}{inner}")
            } else {
                format!("{prefix}({inner})")
            }
        }
        "mathbb" => {
            let arg = parse_arg(chars, i);
            let mut out = String::new();
            for c in arg.chars() {
                if let Some(b) = blackboard(c) {
                    out.push_str(b);
                } else {
                    out.push(c);
                }
            }
            out
        }
        "hat" => {
            let arg = parse_arg(chars, i);
            if arg.chars().count() == 1 {
                format!("{arg}\u{0302}")
            } else {
                format!("hat({arg})")
            }
        }
        "bar" | "overline" => {
            let arg = parse_arg(chars, i);
            if arg.chars().count() == 1 {
                format!("{arg}\u{0304}")
            } else {
                arg
            }
        }
        "tilde" => {
            let arg = parse_arg(chars, i);
            if arg.chars().count() == 1 {
                format!("{arg}\u{0303}")
            } else {
                format!("~{arg}")
            }
        }
        "vec" => {
            let arg = parse_arg(chars, i);
            if arg.chars().count() == 1 {
                format!("{arg}\u{20D7}")
            } else {
                arg
            }
        }
        w if is_text_wrapper(w) => parse_arg(chars, i),
        f if is_plain_function(f) => f.to_string(),
        other => symbol(other).map(ToOwned::to_owned).unwrap_or(cmd),
    }
}

fn needs_parens(s: &str) -> bool {
    s.contains(' ') || s.contains('+') || s.contains('-')
}

fn format_script<F>(arg: &str, table: F, fallback: &str) -> String
where
    F: Fn(char) -> Option<char>,
{
    let trimmed = arg.trim_matches(|c| matches!(c, ' ' | '\t'));
    if trimmed.is_empty() {
        return String::new();
    }
    let mut mapped = String::with_capacity(trimmed.len());
    let mut all_mapped = true;
    for c in trimmed.chars() {
        if let Some(m) = table(c) {
            mapped.push(m);
        } else {
            all_mapped = false;
            break;
        }
    }
    if all_mapped {
        return mapped;
    }
    if trimmed.chars().count() == 1 {
        format!("{fallback}{trimmed}")
    } else {
        format!("{fallback}({trimmed})")
    }
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t') {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            prev_space = false;
            out.push(c);
        }
    }
    out
}
