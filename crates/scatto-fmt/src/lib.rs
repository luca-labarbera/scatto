//! Canonical M1 formatting over the lossless Scatto syntax tree.

use std::error::Error;
use std::fmt;

use scatto_syntax::{SyntaxDiagnostic, SyntaxKind, SyntaxToken, parse};

const INDENT: &str = "    ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
    diagnostics: Vec<SyntaxDiagnostic>,
}

impl FormatError {
    pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        &self.diagnostics
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "cannot format source with {} syntax diagnostic(s)",
            self.diagnostics.len()
        )
    }
}

impl Error for FormatError {}

/// Formats LF-normalized or CRLF source that has no syntax diagnostics.
///
/// The formatter preserves explicit line breaks, comment text and token order.
/// It canonicalizes indentation and horizontal spacing and always returns LF
/// line endings.
pub fn format(text: &str) -> Result<String, FormatError> {
    let normalized = text.replace("\r\n", "\n");
    let parsed = parse(&normalized);
    if !parsed.diagnostics.is_empty() {
        return Err(FormatError {
            diagnostics: parsed.diagnostics,
        });
    }

    let mut formatter = Formatter::default();
    for element in parsed.syntax.descendants_with_tokens() {
        let Some(token) = element.into_token() else {
            continue;
        };
        formatter.token(&token);
    }
    Ok(formatter.finish())
}

#[derive(Debug, Clone, Copy)]
struct LastToken {
    kind: SyntaxKind,
    unary: bool,
}

#[derive(Debug)]
struct Formatter {
    output: String,
    depth: usize,
    at_line_start: bool,
    newline_run: usize,
    last_token: Option<LastToken>,
    after_comment: bool,
}

impl Default for Formatter {
    fn default() -> Self {
        Self {
            output: String::new(),
            depth: 0,
            at_line_start: true,
            newline_run: 0,
            last_token: None,
            after_comment: false,
        }
    }
}

impl Formatter {
    fn token(&mut self, token: &SyntaxToken) {
        let kind = token.kind();
        let text = token.text();
        match kind {
            SyntaxKind::WHITESPACE => {}
            SyntaxKind::NEWLINE => self.newline(),
            SyntaxKind::LINE_COMMENT | SyntaxKind::DOC_COMMENT | SyntaxKind::BLOCK_COMMENT => {
                self.comment(kind, text);
            }
            _ => self.significant(kind, text),
        }
    }

    fn newline(&mut self) {
        if self.output.is_empty() {
            return;
        }
        if self.newline_run < 2 {
            self.output.push('\n');
        }
        self.newline_run += 1;
        self.at_line_start = true;
        self.after_comment = false;
    }

    fn comment(&mut self, kind: SyntaxKind, text: &str) {
        let line_start = self.at_line_start;
        self.ensure_line_indent(false);
        if !line_start && !self.output.ends_with([' ', '\n']) {
            self.output.push(' ');
        }
        self.output.push_str(text);
        self.at_line_start = false;
        self.newline_run = 0;
        self.after_comment = true;
        if matches!(kind, SyntaxKind::LINE_COMMENT | SyntaxKind::DOC_COMMENT) {
            // The lexer excludes the newline from line comments.
            self.at_line_start = false;
        }
    }

    fn significant(&mut self, kind: SyntaxKind, text: &str) {
        let line_start = self.at_line_start;
        self.ensure_line_indent(is_closing(kind));
        if !line_start
            && (self.last_token.is_some_and(|last| needs_space(last, kind)) || self.after_comment)
            && !self.output.ends_with([' ', '\n'])
        {
            self.output.push(' ');
        }
        self.output.push_str(text);
        self.at_line_start = false;
        self.after_comment = false;
        self.newline_run = 0;

        let unary = matches!(kind, SyntaxKind::BANG)
            || (kind == SyntaxKind::MINUS
                && !self
                    .last_token
                    .is_some_and(|last| can_end_expression(last.kind)));
        self.last_token = Some(LastToken { kind, unary });

        if is_closing(kind) {
            self.depth = self.depth.saturating_sub(1);
        } else if is_opening(kind) {
            self.depth += 1;
        }
    }

    fn ensure_line_indent(&mut self, closing: bool) {
        if !self.at_line_start {
            return;
        }
        let indentation = self.depth.saturating_sub(usize::from(closing));
        for _ in 0..indentation {
            self.output.push_str(INDENT);
        }
        self.at_line_start = false;
    }

    fn finish(mut self) -> String {
        while self.output.ends_with([' ', '\n']) {
            self.output.pop();
        }
        if !self.output.is_empty() {
            self.output.push('\n');
        }
        self.output
    }
}

fn needs_space(last: LastToken, current: SyntaxKind) -> bool {
    if last.unary && can_start_expression(current) {
        return false;
    }
    if matches!(
        current,
        SyntaxKind::R_PAREN
            | SyntaxKind::R_BRACE
            | SyntaxKind::R_BRACKET
            | SyntaxKind::COMMA
            | SyntaxKind::SEMICOLON
            | SyntaxKind::COLON
            | SyntaxKind::DOT
            | SyntaxKind::QUESTION
    ) {
        return false;
    }
    if matches!(
        last.kind,
        SyntaxKind::L_PAREN | SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET | SyntaxKind::DOT
    ) {
        return false;
    }
    if last.kind == SyntaxKind::R_BRACE && current == SyntaxKind::ELSE {
        return true;
    }
    if current == SyntaxKind::QUESTION_QUESTION {
        return true;
    }
    if current == SyntaxKind::BANG && is_wordlike(last.kind) {
        return true;
    }
    match current {
        SyntaxKind::L_PAREN => return last.kind != SyntaxKind::IDENT,
        SyntaxKind::L_BRACKET => return last.kind == SyntaxKind::EFFECTS,
        SyntaxKind::L_BRACE => return last.kind != SyntaxKind::L_BRACE,
        _ => {}
    }
    if is_binary(last.kind)
        || is_binary(current)
        || matches!(
            last.kind,
            SyntaxKind::COMMA | SyntaxKind::SEMICOLON | SyntaxKind::COLON
        )
    {
        return true;
    }
    is_wordlike(last.kind) && is_wordlike(current)
}

fn is_opening(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::L_PAREN | SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET
    )
}

fn is_closing(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::R_PAREN | SyntaxKind::R_BRACE | SyntaxKind::R_BRACKET
    )
}

fn is_binary(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EQ
            | SyntaxKind::EQ_EQ
            | SyntaxKind::BANG_EQ
            | SyntaxKind::LT
            | SyntaxKind::LT_EQ
            | SyntaxKind::GT
            | SyntaxKind::GT_EQ
            | SyntaxKind::PLUS
            | SyntaxKind::MINUS
            | SyntaxKind::STAR
            | SyntaxKind::SLASH
            | SyntaxKind::PERCENT
            | SyntaxKind::AMP_AMP
            | SyntaxKind::PIPE_PIPE
            | SyntaxKind::ARROW
            | SyntaxKind::FAT_ARROW
    )
}

fn is_wordlike(kind: SyntaxKind) -> bool {
    kind.is_keyword()
        || matches!(
            kind,
            SyntaxKind::IDENT
                | SyntaxKind::INT_LITERAL
                | SyntaxKind::FLOAT_LITERAL
                | SyntaxKind::STRING_LITERAL
                | SyntaxKind::UNDERSCORE
        )
}

fn can_end_expression(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::IDENT
            | SyntaxKind::INT_LITERAL
            | SyntaxKind::FLOAT_LITERAL
            | SyntaxKind::STRING_LITERAL
            | SyntaxKind::TRUE
            | SyntaxKind::FALSE
            | SyntaxKind::R_PAREN
            | SyntaxKind::R_BRACKET
            | SyntaxKind::QUESTION
    )
}

fn can_start_expression(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::IDENT
            | SyntaxKind::INT_LITERAL
            | SyntaxKind::FLOAT_LITERAL
            | SyntaxKind::STRING_LITERAL
            | SyntaxKind::TRUE
            | SyntaxKind::FALSE
            | SyntaxKind::UNDERSCORE
            | SyntaxKind::L_PAREN
            | SyntaxKind::MINUS
            | SyntaxKind::BANG
            | SyntaxKind::QUESTION_QUESTION
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reparse(text: &str) {
        let parsed = parse(text);
        assert!(
            parsed.diagnostics.is_empty(),
            "formatted output has diagnostics: {:?}\n{text}",
            parsed.diagnostics
        );
    }

    #[test]
    fn canonicalizes_spacing_indentation_and_line_endings() {
        let source = "import   std.io\r\npub fn add( a :Int,b:Int)->Int{\r\nlet mut x:Int=0;\r\nx=a+b\r\nreturn x\r\n}\r\n";

        let formatted = format(source).unwrap();

        assert_eq!(
            formatted,
            "import std.io\npub fn add(a: Int, b: Int) -> Int {\n    let mut x: Int = 0;\n    x = a + b\n    return x\n}\n"
        );
        reparse(&formatted);
    }

    #[test]
    fn formatting_is_idempotent() {
        let source = "fn main()->Unit effects [Console]{\n io.print_int( 1+2*3 )\n}\n";

        let once = format(source).unwrap();
        let twice = format(&once).unwrap();

        assert_eq!(once, twice);
        assert_eq!(
            once,
            "fn main() -> Unit effects [Console] {\n    io.print_int(1 + 2 * 3)\n}\n"
        );
    }

    #[test]
    fn comments_are_preserved_and_indented() {
        let source = "/// docs\nfn main()->Unit{// trailing\n/* inline */ let x=-1\n!false\n}\n";

        let formatted = format(source).unwrap();

        assert_eq!(
            formatted,
            "/// docs\nfn main() -> Unit { // trailing\n    /* inline */ let x = -1\n    !false\n}\n"
        );
        reparse(&formatted);
    }

    #[test]
    fn binary_and_unary_minus_are_distinguished() {
        let source = "fn f()->Int{\nlet a=1- -2\nlet b=-3\nreturn a-b\n}\n";

        let formatted = format(source).unwrap();

        assert_eq!(
            formatted,
            "fn f() -> Int {\n    let a = 1 - -2\n    let b = -3\n    return a - b\n}\n"
        );
        reparse(&formatted);
    }

    #[test]
    fn keywords_before_unary_and_parenthesized_expressions_are_separated() {
        let source =
            "fn f(flag:Bool)->Bool{\nreturn !flag\n}\nfn g(value:Int)->Int{\nreturn (value)\n}\n";

        let formatted = format(source).unwrap();

        assert_eq!(
            formatted,
            "fn f(flag: Bool) -> Bool {\n    return !flag\n}\nfn g(value: Int) -> Int {\n    return (value)\n}\n"
        );
        reparse(&formatted);
    }

    #[test]
    fn multiline_delimiters_are_indented() {
        let source = "fn main() -> Unit effects [Console] {\nio.print_int(\n1\n)\n}\n";

        let formatted = format(source).unwrap();

        assert_eq!(
            formatted,
            "fn main() -> Unit effects [Console] {\n    io.print_int(\n        1\n    )\n}\n"
        );
        reparse(&formatted);
    }

    #[test]
    fn leading_and_excess_blank_lines_are_canonicalized() {
        let source = "\n\nimport std.io\n\n\n\nfn main() -> Unit {\n}\n\n\n";

        let formatted = format(source).unwrap();

        assert_eq!(formatted, "import std.io\n\nfn main() -> Unit {\n}\n");
        reparse(&formatted);
    }

    #[test]
    fn invalid_source_is_not_formatted() {
        let error = format("fn main( {\n").unwrap_err();

        assert!(!error.diagnostics().is_empty());
    }

    #[test]
    fn whitespace_only_source_stays_empty() {
        assert_eq!(format(" \n\n\t\n").unwrap(), "");
    }
}
