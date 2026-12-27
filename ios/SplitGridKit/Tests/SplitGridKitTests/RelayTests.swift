import Foundation
import Testing
@testable import SplitGridKit

@Suite struct RelayTargetTests {
    @Test func aRealRelayGoesOverTLS() throws {
        #expect(try relayTarget("https://stream.splitgrid.dev", devMode: false) == .authenticated(URL(string: "wss://stream.splitgrid.dev/ws/viewer")!))
        #expect(try relayTarget(" https://relay.example.com:8443/some/path/ ", devMode: true) == .authenticated(URL(string: "wss://relay.example.com:8443/ws/viewer")!))
        #expect(try relayTarget("wss://relay.example.com", devMode: false).socketURL.absoluteString == "wss://relay.example.com/ws/viewer")
    }

    @Test func plainHttpOnlyToLocalhostInDevMode() throws {
        #expect(try relayTarget("http://localhost:3123", devMode: true) == .dev(URL(string: "ws://localhost:3123/ws/viewer")!))
        #expect(throws: RelayURLError.insecure) { try relayTarget("http://localhost:3123", devMode: false) }
        #expect(throws: RelayURLError.insecure) { try relayTarget("http://example.com", devMode: true) }
        #expect(throws: RelayURLError.insecure) { try relayTarget("http://localhost.evil.com", devMode: true) }
        #expect(throws: RelayURLError.invalid) { try relayTarget("", devMode: true) }
        #expect(throws: RelayURLError.invalid) { try relayTarget("stream.splitgrid.dev", devMode: false) }
        #expect(throws: RelayURLError.invalid) { try relayTarget("ftp://x.dev", devMode: false) }
    }

    @Test func backoffDoublesToFifteenSecondsWithJitter() {
        #expect(backoffDelay(attempt: 1, random: 0.5) == 1)
        #expect(backoffDelay(attempt: 2, random: 0.5) == 2)
        #expect(backoffDelay(attempt: 4, random: 0.5) == 8)
        #expect(backoffDelay(attempt: 5, random: 0.5) == 15)
        #expect(backoffDelay(attempt: 50, random: 0.5) == 15)
        #expect(backoffDelay(attempt: 1, random: 0) == 0.75)
        #expect(backoffDelay(attempt: 5, random: 0.999).rounded() == 19)
    }
}

@Suite struct MarkdownTests {
    @Test func splitsBlocks() {
        let md = """
            # Title
            Some *text*
            on two lines.

            - one
            - [x] two
              more of two
            1. first
            > quoted
            > still

            ```swift
            let x = 1
            ```
            ---
            | a | b |
            |---|:-:|
            | 1 | 2 |
            """
        #expect(Markdown.blocks(md) == [
            .heading(level: 1, text: "Title"),
            .paragraph("Some *text*\non two lines."),
            .listItem(marker: "•", text: "one", depth: 0),
            .listItem(marker: "•", text: "☑ two\nmore of two", depth: 0),
            .listItem(marker: "1.", text: "first", depth: 0),
            .quote("quoted\nstill"),
            .code(lang: "swift", text: "let x = 1"),
            .rule,
            .table([["a", "b"], ["1", "2"]]),
        ])
        #expect(Markdown.blocks("```\nunclosed") == [.code(lang: nil, text: "unclosed")])
        #expect(Markdown.blocks("#hashtag") == [.paragraph("#hashtag")])
    }

    @Test func inlineKeepsSafeLinksOnly() {
        let s = Markdown.inline("see [docs](https://example.com) and [bad](javascript:alert(1)) and **bold**")
        let links = s.runs.compactMap(\.link)
        #expect(links == [URL(string: "https://example.com")!])
        #expect(String(s.characters).contains("bold") && !String(s.characters).contains("**"))
    }

    @Test func imagesBecomeLinks() {
        let s = Markdown.inline("![a cat](https://example.com/cat.png)")
        #expect(String(s.characters) == "[image: a cat]")
        #expect(s.runs.compactMap(\.link) == [URL(string: "https://example.com/cat.png")!])
        #expect(s.runs.allSatisfy { $0.imageURL == nil })
    }

    @Test func rawHtmlStaysText() {
        #expect(String(Markdown.inline("<b>hi</b>").characters) == "<b>hi</b>")
    }

    @Test func latexMathRendersCleanlyWithoutTouchingCurrencyOrCode() {
        #expect(String(Markdown.inline("вектор ($\\Delta h_L$) і топ-$k$ та $\\Delta W$").characters) == "вектор (Δh_L) і топ-k та ΔW")
        #expect(String(Markdown.inline("формула $\\alpha \\cdot x^2 + \\beta_i \\approx \\frac{a}{b}$").characters) == "формула α · x² + βᵢ ≈ a/b")
        #expect(String(Markdown.inline("простір $\\mathbb{R}^{d \\times k}$ і $\\|x\\|_2$").characters) == "простір ℝ^(d × k) і ‖x‖₂")
        #expect(String(Markdown.inline("inline \\(\\nabla L\\) too").characters) == "inline ∇L too")
        // Currency and code spans stay untouched.
        #expect(String(Markdown.inline("Costs $5 to $10 per month").characters) == "Costs $5 to $10 per month")
        #expect(String(Markdown.inline("run `$PATH` and `$HOME`").characters) == "run $PATH and $HOME")
        // Display math block.
        #expect(Markdown.blocks("$$\n\\Delta W = A \\cdot B^T\n$$") == [.math("ΔW = A · Bᵀ")])
        #expect(Markdown.blocks("$$\\sum_{i=1}^{n} x_i$$") == [.math("∑ᵢ₌₁ⁿ xᵢ")])
    }
}
