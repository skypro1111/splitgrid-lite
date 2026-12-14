//! Syntax highlighting for the Code pane's editor: gpui-component's tree-sitter `SyntaxHighlighter`, used on its
//! own (it is incremental, takes the edits as `InputEdit`s and a parse budget), over the same ropey `Rope` the
//! editor model (`sg-editor`) holds.

#[cfg(test)]
mod tests {
    use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
    use gpui_kit::component::input::Rope;

    #[test]
    fn the_highlighter_works_without_the_editor() {
        let code = "fn main() {\n    let x = \"hi\";\n}\n";
        let rope = Rope::from_str(code);
        let mut h = SyntaxHighlighter::new("rust");
        assert!(h.update(None, &rope, None));
        let theme = HighlightTheme::default_dark();
        let styles = h.styles(&(0..code.len()), &*theme);
        let colored: Vec<&str> = styles.iter().filter(|(_, s)| s.color.is_some()).map(|(r, _)| &code[r.clone()]).collect();
        assert!(colored.contains(&"fn") && colored.contains(&"\"hi\""), "{colored:?}");
    }
}
