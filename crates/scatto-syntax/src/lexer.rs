use scatto_diagnostics::DiagnosticCode;

use crate::{ByteRange, DiagnosticSink, SyntaxDiagnostic, SyntaxKind, SyntaxLimits, keyword_kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexToken {
    pub kind: SyntaxKind,
    pub range: ByteRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexed {
    pub tokens: Vec<LexToken>,
    pub diagnostics: Vec<SyntaxDiagnostic>,
}

pub fn lex(text: &str) -> Lexed {
    lex_with_limits(text, SyntaxLimits::default())
}

pub fn lex_with_limits(text: &str, limits: SyntaxLimits) -> Lexed {
    Lexer::new(text, limits.bounded()).run()
}

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    limits: SyntaxLimits,
    tokens: Vec<LexToken>,
    diagnostics: DiagnosticSink,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str, limits: SyntaxLimits) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            limits,
            tokens: Vec::new(),
            diagnostics: DiagnosticSink::new(limits.max_diagnostics),
        }
    }

    fn run(mut self) -> Lexed {
        while self.pos < self.bytes.len() {
            if self.tokens.len() + 1 >= self.limits.max_tokens {
                let range = ByteRange::new(self.pos, self.bytes.len())
                    .expect("lexer cursor cannot exceed source length");
                self.diagnostics.push(SyntaxDiagnostic::new(
                    DiagnosticCode::E0004,
                    "token limit reached; remaining source is not tokenized",
                    range,
                ));
                self.push(SyntaxKind::ERROR_TOKEN, self.pos, self.bytes.len());
                self.pos = self.bytes.len();
                break;
            }

            let start = self.pos;
            match self.bytes[self.pos] {
                b' ' | b'\t' => {
                    self.pos += 1;
                    while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t')) {
                        self.pos += 1;
                    }
                    self.push(SyntaxKind::WHITESPACE, start, self.pos);
                }
                b'\n' => {
                    self.pos += 1;
                    self.push(SyntaxKind::NEWLINE, start, self.pos);
                }
                b'/' if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                    self.line_comment(start);
                }
                b'/' if self.bytes.get(self.pos + 1) == Some(&b'*') => {
                    self.block_comment(start);
                }
                b'"' => self.string_literal(start),
                b'0'..=b'9' => self.number(start),
                byte if is_ident_start(byte) => self.identifier(start),
                _ => self.punctuation_or_error(start),
            }
        }

        Lexed {
            tokens: self.tokens,
            diagnostics: self.diagnostics.into_vec(),
        }
    }

    fn line_comment(&mut self, start: usize) {
        let kind = if self.text[start..].starts_with("///") {
            SyntaxKind::DOC_COMMENT
        } else {
            SyntaxKind::LINE_COMMENT
        };
        self.pos += 2;
        while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
            self.pos += 1;
        }
        self.push(kind, start, self.pos);
    }

    fn block_comment(&mut self, start: usize) {
        self.pos += 2;
        let mut depth = 1usize;
        let mut depth_limited = false;
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos..].starts_with(b"/*") {
                depth += 1;
                self.pos += 2;
                if depth > self.limits.max_comment_depth && !depth_limited {
                    depth_limited = true;
                    self.diagnostics.push(SyntaxDiagnostic::new(
                        DiagnosticCode::E0004,
                        "block comment nesting limit reached",
                        ByteRange::new(start, self.pos).expect("comment range must be ordered"),
                    ));
                }
            } else if self.bytes[self.pos..].starts_with(b"*/") {
                self.pos += 2;
                depth -= 1;
                if depth == 0 {
                    self.push(SyntaxKind::BLOCK_COMMENT, start, self.pos);
                    return;
                }
            } else {
                self.pos += 1;
            }
        }

        self.diagnostics.push(SyntaxDiagnostic::new(
            DiagnosticCode::E0001,
            "unterminated block comment",
            ByteRange::new(start, self.pos).expect("comment range must be ordered"),
        ));
        self.push(SyntaxKind::BLOCK_COMMENT, start, self.pos);
    }

    fn string_literal(&mut self, start: usize) {
        self.pos += 1;
        let mut terminated = false;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'"' => {
                    self.pos += 1;
                    terminated = true;
                    break;
                }
                b'\n' | b'\r' => {
                    self.diagnostics.push(SyntaxDiagnostic::new(
                        DiagnosticCode::E0001,
                        "unescaped newline in string literal",
                        ByteRange::new(self.pos, self.pos + 1)
                            .expect("newline range must be ordered"),
                    ));
                    break;
                }
                b'\\' => self.string_escape(),
                byte if byte < 0x20 || byte == 0x7F => {
                    self.diagnostics.push(SyntaxDiagnostic::new(
                        DiagnosticCode::E0001,
                        "control character in string literal",
                        ByteRange::new(self.pos, self.pos + 1)
                            .expect("control range must be ordered"),
                    ));
                    self.pos += 1;
                }
                byte if byte.is_ascii() => self.pos += 1,
                _ => {
                    let character = self.text[self.pos..]
                        .chars()
                        .next()
                        .expect("valid UTF-8 source has a next character");
                    self.pos += character.len_utf8();
                }
            }
        }

        if !terminated && self.pos == self.bytes.len() {
            self.diagnostics.push(SyntaxDiagnostic::new(
                DiagnosticCode::E0001,
                "unterminated string literal",
                ByteRange::new(start, self.pos).expect("string range must be ordered"),
            ));
        }
        self.push(SyntaxKind::STRING_LITERAL, start, self.pos);
    }

    fn string_escape(&mut self) {
        let escape_start = self.pos;
        self.pos += 1;
        let Some(&escaped) = self.bytes.get(self.pos) else {
            return;
        };
        match escaped {
            b'n' | b'r' | b't' | b'\\' | b'"' => self.pos += 1,
            b'u' => {
                self.pos += 1;
                if self.bytes.get(self.pos) != Some(&b'{') {
                    self.invalid_escape(escape_start, self.pos);
                    return;
                }
                self.pos += 1;
                let digits_start = self.pos;
                let mut digits = 0;
                while matches!(
                    self.bytes.get(self.pos),
                    Some(b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F')
                ) {
                    self.pos += 1;
                    digits += 1;
                }
                let valid_close = self.bytes.get(self.pos) == Some(&b'}');
                let value = if digits > 0 && digits <= 6 {
                    u32::from_str_radix(&self.text[digits_start..self.pos], 16)
                        .ok()
                        .and_then(char::from_u32)
                } else {
                    None
                };
                if !valid_close || value.is_none() {
                    self.invalid_escape(escape_start, self.pos);
                }
                if valid_close {
                    self.pos += 1;
                }
            }
            _ => {
                self.invalid_escape(escape_start, self.pos + 1);
                self.pos += 1;
            }
        }
    }

    fn invalid_escape(&mut self, start: usize, end: usize) {
        self.diagnostics.push(SyntaxDiagnostic::new(
            DiagnosticCode::E0001,
            "invalid string escape",
            ByteRange::new(start, end).expect("escape range must be ordered"),
        ));
    }

    fn number(&mut self, start: usize) {
        self.scan_digits();
        let mut float = false;
        if self.bytes.get(self.pos) == Some(&b'.')
            && matches!(self.bytes.get(self.pos + 1), Some(b'0'..=b'9'))
        {
            float = true;
            self.pos += 1;
            self.scan_digits();
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            float = true;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exponent_start = self.pos;
            self.scan_digits();
            if exponent_start == self.pos {
                self.diagnostics.push(SyntaxDiagnostic::new(
                    DiagnosticCode::E0004,
                    "numeric exponent requires at least one digit",
                    ByteRange::new(start, self.pos).expect("number range must be ordered"),
                ));
            }
        }

        let kind = if float {
            SyntaxKind::FLOAT_LITERAL
        } else {
            SyntaxKind::INT_LITERAL
        };
        self.push(kind, start, self.pos);
    }

    fn scan_digits(&mut self) {
        while let Some(&byte) = self.bytes.get(self.pos) {
            if byte.is_ascii_digit() {
                self.pos += 1;
            } else if byte == b'_' {
                let previous_is_digit = self.pos > 0 && self.bytes[self.pos - 1].is_ascii_digit();
                let next_is_digit = matches!(self.bytes.get(self.pos + 1), Some(b'0'..=b'9'));
                if !previous_is_digit || !next_is_digit {
                    self.diagnostics.push(SyntaxDiagnostic::new(
                        DiagnosticCode::E0004,
                        "numeric underscores must separate digits",
                        ByteRange::new(self.pos, self.pos + 1)
                            .expect("underscore range must be ordered"),
                    ));
                }
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn identifier(&mut self, start: usize) {
        self.pos += 1;
        while matches!(self.bytes.get(self.pos), Some(byte) if is_ident_continue(*byte)) {
            self.pos += 1;
        }
        let text = &self.text[start..self.pos];
        let kind = if text == "_" {
            SyntaxKind::UNDERSCORE
        } else {
            keyword_kind(text).unwrap_or(SyntaxKind::IDENT)
        };
        self.push(kind, start, self.pos);
    }

    fn punctuation_or_error(&mut self, start: usize) {
        if self.bytes.get(start..start + 3) == Some(b"..=") {
            self.pos += 3;
            self.push(SyntaxKind::DOT_DOT_EQ, start, self.pos);
            return;
        }

        let pair = self.bytes.get(start..start + 2);
        let kind = match pair {
            Some(b"??") => Some(SyntaxKind::QUESTION_QUESTION),
            Some(b"..=") => Some(SyntaxKind::DOT_DOT_EQ),
            Some(b"->") => Some(SyntaxKind::ARROW),
            Some(b"=>") => Some(SyntaxKind::FAT_ARROW),
            Some(b"==") => Some(SyntaxKind::EQ_EQ),
            Some(b"!=") => Some(SyntaxKind::BANG_EQ),
            Some(b"<=") => Some(SyntaxKind::LT_EQ),
            Some(b">=") => Some(SyntaxKind::GT_EQ),
            Some(b"&&") => Some(SyntaxKind::AMP_AMP),
            Some(b"||") => Some(SyntaxKind::PIPE_PIPE),
            _ => None,
        };
        if let Some(kind) = kind {
            self.pos += 2;
            self.push(kind, start, self.pos);
            return;
        }

        let kind = match self.bytes[self.pos] {
            b'(' => SyntaxKind::L_PAREN,
            b')' => SyntaxKind::R_PAREN,
            b'{' => SyntaxKind::L_BRACE,
            b'}' => SyntaxKind::R_BRACE,
            b'[' => SyntaxKind::L_BRACKET,
            b']' => SyntaxKind::R_BRACKET,
            b',' => SyntaxKind::COMMA,
            b';' => SyntaxKind::SEMICOLON,
            b':' => SyntaxKind::COLON,
            b'.' => SyntaxKind::DOT,
            b'=' => SyntaxKind::EQ,
            b'!' => SyntaxKind::BANG,
            b'<' => SyntaxKind::LT,
            b'>' => SyntaxKind::GT,
            b'+' => SyntaxKind::PLUS,
            b'-' => SyntaxKind::MINUS,
            b'*' => SyntaxKind::STAR,
            b'/' => SyntaxKind::SLASH,
            b'%' => SyntaxKind::PERCENT,
            b'?' => SyntaxKind::QUESTION,
            _ => {
                let length = self.text[self.pos..]
                    .chars()
                    .next()
                    .expect("lexer cursor is inside source")
                    .len_utf8();
                self.diagnostics.push(SyntaxDiagnostic::new(
                    DiagnosticCode::E0001,
                    "invalid source character",
                    ByteRange::new(self.pos, self.pos + length)
                        .expect("character range must be ordered"),
                ));
                self.pos += length;
                self.push(SyntaxKind::ERROR_TOKEN, start, self.pos);
                return;
            }
        };
        self.pos += 1;
        self.push(kind, start, self.pos);
    }

    fn push(&mut self, kind: SyntaxKind, start: usize, end: usize) {
        self.tokens.push(LexToken {
            kind,
            range: ByteRange::new(start, end).expect("lexer ranges are ordered"),
        });
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<SyntaxKind> {
        lex(text)
            .tokens
            .into_iter()
            .map(|token| token.kind)
            .collect()
    }

    #[test]
    fn keywords_identifiers_and_longest_operators_are_distinct() {
        assert_eq!(
            kinds("fn foo _ iffy true??x..=1 -> => == != <= >= && ||"),
            [
                SyntaxKind::FN,
                SyntaxKind::WHITESPACE,
                SyntaxKind::IDENT,
                SyntaxKind::WHITESPACE,
                SyntaxKind::UNDERSCORE,
                SyntaxKind::WHITESPACE,
                SyntaxKind::IDENT,
                SyntaxKind::WHITESPACE,
                SyntaxKind::TRUE,
                SyntaxKind::QUESTION_QUESTION,
                SyntaxKind::IDENT,
                SyntaxKind::DOT_DOT_EQ,
                SyntaxKind::INT_LITERAL,
                SyntaxKind::WHITESPACE,
                SyntaxKind::ARROW,
                SyntaxKind::WHITESPACE,
                SyntaxKind::FAT_ARROW,
                SyntaxKind::WHITESPACE,
                SyntaxKind::EQ_EQ,
                SyntaxKind::WHITESPACE,
                SyntaxKind::BANG_EQ,
                SyntaxKind::WHITESPACE,
                SyntaxKind::LT_EQ,
                SyntaxKind::WHITESPACE,
                SyntaxKind::GT_EQ,
                SyntaxKind::WHITESPACE,
                SyntaxKind::AMP_AMP,
                SyntaxKind::WHITESPACE,
                SyntaxKind::PIPE_PIPE,
            ]
        );
    }

    #[test]
    fn source_is_losslessly_covered_by_token_ranges() {
        let text = "a\r\n";
        let lexed = lex(text);
        let mut end = 0;
        for token in &lexed.tokens {
            assert_eq!(token.range.start(), end);
            end = token.range.end();
        }
        assert_eq!(end, text.len());
        assert!(lexed.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::E0001
                && diagnostic.message == "invalid source character"
        }));
    }

    #[test]
    fn comments_newlines_and_doc_comments_are_preserved() {
        let text = "/// docs\n/* a /* nested */ b */\n// line";
        let lexed = lex(text);

        assert_eq!(
            lexed
                .tokens
                .iter()
                .filter(|token| token.kind.is_comment())
                .map(|token| &text[token.range.start()..token.range.end()])
                .collect::<Vec<_>>(),
            ["/// docs", "/* a /* nested */ b */", "// line"]
        );
        assert!(lexed.diagnostics.is_empty());
    }

    #[test]
    fn unterminated_comment_and_string_report_exact_starts() {
        let comment = lex("/* open");
        assert_eq!(
            comment.diagnostics[0],
            SyntaxDiagnostic::new(
                DiagnosticCode::E0001,
                "unterminated block comment",
                ByteRange::new(0, 7).unwrap()
            )
        );

        let string = lex("\"open");
        assert_eq!(
            string.diagnostics[0],
            SyntaxDiagnostic::new(
                DiagnosticCode::E0001,
                "unterminated string literal",
                ByteRange::new(0, 5).unwrap()
            )
        );
        assert_eq!(string.tokens[0].kind, SyntaxKind::STRING_LITERAL);
    }

    #[test]
    fn string_escapes_and_unicode_scalars_are_validated() {
        let valid = lex("\"a\\n\\u{1F600}\\\"\"");
        assert!(valid.diagnostics.is_empty());
        assert_eq!(valid.tokens[0].kind, SyntaxKind::STRING_LITERAL);

        for invalid in ["\"\\u{d800}\"", "\"\\u{110000}\"", "\"\\q\""] {
            let lexed = lex(invalid);
            assert!(
                lexed
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == DiagnosticCode::E0001),
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn numbers_handle_underscores_and_exponents() {
        let lexed = lex("1_000 1.5 2e10 3.0e-2 4_ 1__2 1e");
        let significant = lexed
            .tokens
            .iter()
            .filter(|token| !token.kind.is_trivia())
            .map(|token| token.kind)
            .collect::<Vec<_>>();

        assert_eq!(
            significant,
            [
                SyntaxKind::INT_LITERAL,
                SyntaxKind::FLOAT_LITERAL,
                SyntaxKind::FLOAT_LITERAL,
                SyntaxKind::FLOAT_LITERAL,
                SyntaxKind::INT_LITERAL,
                SyntaxKind::INT_LITERAL,
                SyntaxKind::FLOAT_LITERAL,
            ]
        );
        assert_eq!(
            lexed
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == DiagnosticCode::E0004)
                .count(),
            4
        );
    }

    #[test]
    fn comment_depth_and_token_count_are_bounded_without_losing_source() {
        let nested = format!("{}x{}", "/*".repeat(70), "*/".repeat(70));
        let lexed = lex(&nested);
        assert!(
            lexed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::E0004)
        );

        let limits = SyntaxLimits {
            max_tokens: 5,
            ..SyntaxLimits::default()
        };
        let bounded = lex_with_limits("a a a a a a", limits);
        assert_eq!(bounded.tokens.last().unwrap().kind, SyntaxKind::ERROR_TOKEN);
        assert_eq!(bounded.tokens.last().unwrap().range.end(), 11);
        assert!(
            bounded
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::E0004)
        );
    }

    #[test]
    fn no_ascii_source_panics_smoke() {
        let mut state = 0x1234_5678u32;
        for _ in 0..256 {
            let mut text = String::new();
            for _ in 0..64 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push((32 + (state % 95) as u8) as char);
            }
            let _ = lex(&text);
        }
    }

    #[test]
    fn every_keyword_and_punctuation_token_is_recognized_exactly() {
        let keywords = [
            ("import", SyntaxKind::IMPORT),
            ("as", SyntaxKind::AS),
            ("pub", SyntaxKind::PUB),
            ("fn", SyntaxKind::FN),
            ("struct", SyntaxKind::STRUCT),
            ("enum", SyntaxKind::ENUM),
            ("type", SyntaxKind::TYPE),
            ("const", SyntaxKind::CONST),
            ("let", SyntaxKind::LET),
            ("mut", SyntaxKind::MUT),
            ("return", SyntaxKind::RETURN),
            ("if", SyntaxKind::IF),
            ("else", SyntaxKind::ELSE),
            ("while", SyntaxKind::WHILE),
            ("break", SyntaxKind::BREAK),
            ("continue", SyntaxKind::CONTINUE),
            ("match", SyntaxKind::MATCH),
            ("true", SyntaxKind::TRUE),
            ("false", SyntaxKind::FALSE),
            ("effects", SyntaxKind::EFFECTS),
            ("using", SyntaxKind::USING),
            ("async", SyntaxKind::ASYNC),
            ("await", SyntaxKind::AWAIT),
            ("for", SyntaxKind::FOR),
            ("in", SyntaxKind::IN),
            ("where", SyntaxKind::WHERE),
            ("distinct", SyntaxKind::DISTINCT),
            ("spawn", SyntaxKind::SPAWN),
            ("extern", SyntaxKind::EXTERN),
            ("unsafe", SyntaxKind::UNSAFE),
            ("trait", SyntaxKind::TRAIT),
            ("impl", SyntaxKind::IMPL),
            ("class", SyntaxKind::CLASS),
            ("null", SyntaxKind::NULL),
            ("throw", SyntaxKind::THROW),
            ("try", SyntaxKind::TRY),
            ("macro", SyntaxKind::MACRO),
            ("yield", SyntaxKind::YIELD),
            ("switch", SyntaxKind::SWITCH),
            ("do", SyntaxKind::DO),
            ("defer", SyntaxKind::DEFER),
        ];
        for (text, expected) in keywords {
            let lexed = lex(text);
            assert_eq!(lexed.tokens.len(), 1, "{text}");
            assert_eq!(lexed.tokens[0].kind, expected, "{text}");
        }

        let punctuation = [
            ("(", SyntaxKind::L_PAREN),
            (")", SyntaxKind::R_PAREN),
            ("{", SyntaxKind::L_BRACE),
            ("}", SyntaxKind::R_BRACE),
            ("[", SyntaxKind::L_BRACKET),
            ("]", SyntaxKind::R_BRACKET),
            (",", SyntaxKind::COMMA),
            (";", SyntaxKind::SEMICOLON),
            (":", SyntaxKind::COLON),
            ("->", SyntaxKind::ARROW),
            ("=>", SyntaxKind::FAT_ARROW),
            (".", SyntaxKind::DOT),
            ("..=", SyntaxKind::DOT_DOT_EQ),
            ("=", SyntaxKind::EQ),
            ("==", SyntaxKind::EQ_EQ),
            ("!", SyntaxKind::BANG),
            ("!=", SyntaxKind::BANG_EQ),
            ("<", SyntaxKind::LT),
            ("<=", SyntaxKind::LT_EQ),
            (">", SyntaxKind::GT),
            (">=", SyntaxKind::GT_EQ),
            ("+", SyntaxKind::PLUS),
            ("-", SyntaxKind::MINUS),
            ("*", SyntaxKind::STAR),
            ("/", SyntaxKind::SLASH),
            ("%", SyntaxKind::PERCENT),
            ("&&", SyntaxKind::AMP_AMP),
            ("||", SyntaxKind::PIPE_PIPE),
            ("?", SyntaxKind::QUESTION),
            ("??", SyntaxKind::QUESTION_QUESTION),
            ("_", SyntaxKind::UNDERSCORE),
        ];
        for (text, expected) in punctuation {
            let lexed = lex(text);
            assert_eq!(lexed.tokens.len(), 1, "{text}");
            assert_eq!(lexed.tokens[0].kind, expected, "{text}");
        }
    }
}
