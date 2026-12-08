use std::fmt;

use scatto_diagnostics::{Diagnostic, DiagnosticCode, Span};

mod lexer;
mod parser;

pub use lexer::{LexToken, Lexed, lex, lex_with_limits};
pub use parser::{Parse, ParseSnapshot, checked_tokens, parse, parse_with_limits};

pub const DEFAULT_MAX_TOKENS: usize = 1_000_000;
pub const DEFAULT_MAX_COMMENT_DEPTH: usize = 64;
pub const DEFAULT_MAX_PARSER_DEPTH: usize = 256;
pub const DEFAULT_MAX_DIAGNOSTICS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxLimits {
    pub max_tokens: usize,
    pub max_comment_depth: usize,
    pub max_parser_depth: usize,
    pub max_diagnostics: usize,
}

impl Default for SyntaxLimits {
    fn default() -> Self {
        Self {
            max_tokens: DEFAULT_MAX_TOKENS,
            max_comment_depth: DEFAULT_MAX_COMMENT_DEPTH,
            max_parser_depth: DEFAULT_MAX_PARSER_DEPTH,
            max_diagnostics: DEFAULT_MAX_DIAGNOSTICS,
        }
    }
}

impl SyntaxLimits {
    pub(crate) fn bounded(self) -> Self {
        Self {
            max_tokens: self.max_tokens.clamp(2, 4_000_000),
            max_comment_depth: self.max_comment_depth.clamp(1, 1_024),
            max_parser_depth: self.max_parser_depth.clamp(1, 4_096),
            max_diagnostics: self.max_diagnostics.clamp(1, 10_000),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ByteRange {
    start: usize,
    end: usize,
}

impl ByteRange {
    pub fn new(start: usize, end: usize) -> Option<Self> {
        (start <= end).then_some(Self { start, end })
    }

    pub const fn start(self) -> usize {
        self.start
    }

    pub const fn end(self) -> usize {
        self.end
    }

    pub const fn len(self) -> usize {
        self.end - self.start
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxDiagnostic {
    pub code: DiagnosticCode,
    pub message: String,
    pub range: ByteRange,
}

impl SyntaxDiagnostic {
    pub fn new(code: DiagnosticCode, message: impl Into<String>, range: ByteRange) -> Self {
        Self {
            code,
            message: message.into(),
            range,
        }
    }

    pub fn to_diagnostic(
        &self,
        path: &str,
    ) -> Result<Diagnostic, scatto_diagnostics::DiagnosticError> {
        Ok(Diagnostic::error(
            self.code,
            self.message.clone(),
            Some(Span::new(path, self.range.start(), self.range.end())?),
        ))
    }
}

impl fmt::Display for SyntaxDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}[{}..{}]: {}",
            self.code,
            self.range.start(),
            self.range.end(),
            self.message
        )
    }
}

pub(crate) struct DiagnosticSink {
    max: usize,
    limit_reported: bool,
    diagnostics: Vec<SyntaxDiagnostic>,
}

impl DiagnosticSink {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            limit_reported: false,
            diagnostics: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, diagnostic: SyntaxDiagnostic) {
        if self.diagnostics.len() < self.max {
            self.diagnostics.push(diagnostic);
            return;
        }
        if self.limit_reported {
            return;
        }

        self.limit_reported = true;
        self.diagnostics.pop();
        self.diagnostics.push(SyntaxDiagnostic::new(
            DiagnosticCode::E0004,
            "syntax diagnostic limit reached",
            diagnostic.range,
        ));
    }

    pub(crate) fn into_vec(self) -> Vec<SyntaxDiagnostic> {
        self.diagnostics
    }
}

macro_rules! define_syntax_kinds {
    ($($kind:ident),* $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u16)]
        pub enum SyntaxKind {
            $($kind),*
        }

        impl SyntaxKind {
            pub const ALL: &'static [Self] = &[$(Self::$kind),*];

            pub fn from_raw_value(raw: u16) -> Self {
                Self::ALL
                    .get(raw as usize)
                    .copied()
                    .unwrap_or(Self::ERROR_TOKEN)
            }

            pub fn is_trivia(self) -> bool {
                matches!(
                    self,
                    Self::WHITESPACE
                        | Self::NEWLINE
                        | Self::LINE_COMMENT
                        | Self::BLOCK_COMMENT
                        | Self::DOC_COMMENT
                )
            }

            pub fn is_comment(self) -> bool {
                matches!(
                    self,
                    Self::LINE_COMMENT | Self::BLOCK_COMMENT | Self::DOC_COMMENT
                )
            }

            pub fn is_keyword(self) -> bool {
                matches!(
                    self,
                    Self::IMPORT
                        | Self::AS
                        | Self::PUB
                        | Self::FN
                        | Self::STRUCT
                        | Self::ENUM
                        | Self::TYPE
                        | Self::CONST
                        | Self::LET
                        | Self::MUT
                        | Self::RETURN
                        | Self::IF
                        | Self::ELSE
                        | Self::WHILE
                        | Self::FOR
                        | Self::IN
                        | Self::BREAK
                        | Self::CONTINUE
                        | Self::MATCH
                        | Self::TRUE
                        | Self::FALSE
                        | Self::EFFECTS
                        | Self::USING
                        | Self::ASYNC
                        | Self::AWAIT
                        | Self::WHERE
                        | Self::DISTINCT
                        | Self::SPAWN
                        | Self::EXTERN
                        | Self::UNSAFE
                        | Self::TRAIT
                        | Self::IMPL
                        | Self::CLASS
                        | Self::NULL
                        | Self::THROW
                        | Self::TRY
                        | Self::MACRO
                        | Self::YIELD
                        | Self::SWITCH
                        | Self::DO
                        | Self::DEFER
                )
            }
        }
    };
}

define_syntax_kinds!(
    EOF,
    ERROR_TOKEN,
    WHITESPACE,
    NEWLINE,
    LINE_COMMENT,
    BLOCK_COMMENT,
    DOC_COMMENT,
    IDENT,
    INT_LITERAL,
    FLOAT_LITERAL,
    STRING_LITERAL,
    UNDERSCORE,
    IMPORT,
    AS,
    PUB,
    FN,
    STRUCT,
    ENUM,
    TYPE,
    CONST,
    LET,
    MUT,
    RETURN,
    IF,
    ELSE,
    WHILE,
    BREAK,
    CONTINUE,
    MATCH,
    TRUE,
    FALSE,
    EFFECTS,
    USING,
    ASYNC,
    AWAIT,
    FOR,
    IN,
    WHERE,
    DISTINCT,
    SPAWN,
    EXTERN,
    UNSAFE,
    TRAIT,
    IMPL,
    CLASS,
    NULL,
    THROW,
    TRY,
    MACRO,
    YIELD,
    SWITCH,
    DO,
    DEFER,
    L_PAREN,
    R_PAREN,
    L_BRACE,
    R_BRACE,
    L_BRACKET,
    R_BRACKET,
    COMMA,
    SEMICOLON,
    COLON,
    ARROW,
    FAT_ARROW,
    DOT,
    DOT_DOT_EQ,
    EQ,
    EQ_EQ,
    BANG,
    BANG_EQ,
    LT,
    LT_EQ,
    GT,
    GT_EQ,
    PLUS,
    MINUS,
    STAR,
    SLASH,
    PERCENT,
    AMP_AMP,
    PIPE_PIPE,
    QUESTION,
    QUESTION_QUESTION,
    PATH,
    NAME,
    ALIAS,
    ARG_LIST,
    SOURCE_FILE,
    IMPORT_DECL,
    FUNCTION_DECL,
    PARAM_LIST,
    PARAM,
    EFFECT_SET,
    TYPE_REF,
    TYPE_ARG_LIST,
    TYPE_PARAM_LIST,
    TYPE_PARAM,
    BLOCK,
    USING_STMT,
    LET_STMT,
    ASSIGN_STMT,
    RETURN_STMT,
    IF_STMT,
    WHILE_STMT,
    FOR_STMT,
    BREAK_STMT,
    CONTINUE_STMT,
    EXPR_STMT,
    STRUCT_DECL,
    ENUM_DECL,
    TYPE_ALIAS_DECL,
    DISTINCT_TYPE_DECL,
    REFINEMENT_PREDICATE,
    REFINEMENT_CONSTRAINT,
    FIELD_DECL,
    VARIANT_DECL,
    PATH_EXPR,
    CALL_EXPR,
    PAREN_EXPR,
    UNIT_EXPR,
    LITERAL_EXPR,
    UNARY_EXPR,
    BINARY_EXPR,
    TUPLE_EXPR,
    RECORD_EXPR,
    RECORD_FIELD,
    FIELD_EXPR,
    TUPLE_FIELD,
    TRY_EXPR,
    HOLE_EXPR,
    MATCH_EXPR,
    MATCH_ARM,
    PATTERN,
    PATTERN_BINDING,
    PATTERN_TUPLE,
    PATTERN_VARIANT,
    PATTERN_PAYLOAD,
    ERROR,
    UNSUPPORTED,
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScattoLanguage {}

impl rowan::Language for ScattoLanguage {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> Self::Kind {
        SyntaxKind::from_raw_value(raw.0)
    }

    fn kind_to_raw(kind: Self::Kind) -> rowan::SyntaxKind {
        rowan::SyntaxKind(kind as u16)
    }
}

pub type SyntaxNode = rowan::SyntaxNode<ScattoLanguage>;
pub type SyntaxToken = rowan::SyntaxToken<ScattoLanguage>;
pub type SyntaxElement = rowan::SyntaxElement<ScattoLanguage>;

pub(crate) fn keyword_kind(text: &str) -> Option<SyntaxKind> {
    Some(match text {
        "import" => SyntaxKind::IMPORT,
        "as" => SyntaxKind::AS,
        "pub" => SyntaxKind::PUB,
        "fn" => SyntaxKind::FN,
        "struct" => SyntaxKind::STRUCT,
        "enum" => SyntaxKind::ENUM,
        "type" => SyntaxKind::TYPE,
        "const" => SyntaxKind::CONST,
        "let" => SyntaxKind::LET,
        "mut" => SyntaxKind::MUT,
        "return" => SyntaxKind::RETURN,
        "if" => SyntaxKind::IF,
        "else" => SyntaxKind::ELSE,
        "while" => SyntaxKind::WHILE,
        "break" => SyntaxKind::BREAK,
        "continue" => SyntaxKind::CONTINUE,
        "match" => SyntaxKind::MATCH,
        "true" => SyntaxKind::TRUE,
        "false" => SyntaxKind::FALSE,
        "effects" => SyntaxKind::EFFECTS,
        "using" => SyntaxKind::USING,
        "async" => SyntaxKind::ASYNC,
        "await" => SyntaxKind::AWAIT,
        "for" => SyntaxKind::FOR,
        "in" => SyntaxKind::IN,
        "where" => SyntaxKind::WHERE,
        "distinct" => SyntaxKind::DISTINCT,
        "spawn" => SyntaxKind::SPAWN,
        "extern" => SyntaxKind::EXTERN,
        "unsafe" => SyntaxKind::UNSAFE,
        "trait" => SyntaxKind::TRAIT,
        "impl" => SyntaxKind::IMPL,
        "class" => SyntaxKind::CLASS,
        "null" => SyntaxKind::NULL,
        "throw" => SyntaxKind::THROW,
        "try" => SyntaxKind::TRY,
        "macro" => SyntaxKind::MACRO,
        "yield" => SyntaxKind::YIELD,
        "switch" => SyntaxKind::SWITCH,
        "do" => SyntaxKind::DO,
        "defer" => SyntaxKind::DEFER,
        _ => return None,
    })
}
