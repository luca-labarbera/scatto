use rowan::{Checkpoint, GreenNode, GreenNodeBuilder};
use scatto_diagnostics::DiagnosticCode;
use scatto_effects::Effect;

use crate::{
    ByteRange, DiagnosticSink, LexToken, Lexed, SyntaxDiagnostic, SyntaxKind, SyntaxLimits,
    SyntaxNode, lex_with_limits,
};

/// Lossless syntax tree and diagnostics produced from one source snapshot.
///
/// The tree always concatenates back to the input text, including comments and
/// whitespace. Callers must treat any diagnostic as a failed parse even when a
/// recovered tree is available for editor tooling.
#[derive(Debug, Clone)]
pub struct Parse {
    pub syntax: SyntaxNode,
    pub diagnostics: Vec<SyntaxDiagnostic>,
}

impl Parse {
    /// Returns true when lexing or parsing produced at least one diagnostic.
    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Send-safe immutable syntax snapshot suitable for semantic-query storage.
///
/// Rowan cursor nodes are thread-affine and cannot be stored in Salsa outputs.
/// The green tree is immutable and cheap to clone; a cursor-backed tree is
/// reconstructed only when a consumer needs to traverse it.
#[derive(Debug, Clone)]
pub struct ParseSnapshot {
    green: GreenNode,
    diagnostics: Vec<SyntaxDiagnostic>,
}

impl ParseSnapshot {
    pub fn new(parse: Parse) -> Self {
        Self {
            green: parse.syntax.green().into_owned(),
            diagnostics: parse.diagnostics,
        }
    }

    pub fn syntax(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        &self.diagnostics
    }

    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

impl From<Parse> for ParseSnapshot {
    fn from(parse: Parse) -> Self {
        Self::new(parse)
    }
}

/// Parses LF-normalized Scatto source with the default syntax limits.
pub fn parse(text: &str) -> Parse {
    parse_with_limits(text, SyntaxLimits::default())
}

/// Parses LF-normalized Scatto source with explicit bounded syntax limits.
///
/// Lexer and parser diagnostics are combined, sorted by byte span and capped
/// by `limits.max_diagnostics`.
pub fn parse_with_limits(text: &str, limits: SyntaxLimits) -> Parse {
    let mut builder = GreenNodeBuilder::new();
    builder.start_node(to_raw(SyntaxKind::SOURCE_FILE));
    let lexed = parse_input(text, limits, &mut builder);
    builder.finish_node();

    Parse {
        syntax: SyntaxNode::new_root(builder.finish()),
        diagnostics: lexed.diagnostics,
    }
}

/// Returns lossless tokens after running the same lexer and parser as [parse],
/// without allocating a syntax tree. The input must be LF-normalized.
pub fn checked_tokens(text: &str) -> Result<Vec<LexToken>, Vec<SyntaxDiagnostic>> {
    let lexed = parse_input(text, SyntaxLimits::default(), &mut NoTree);
    if lexed.diagnostics.is_empty() {
        Ok(lexed.tokens)
    } else {
        Err(lexed.diagnostics)
    }
}

fn parse_input(text: &str, limits: SyntaxLimits, builder: &mut impl SyntaxSink) -> Lexed {
    let limits = limits.bounded();
    let mut lexed = lex_with_limits(text, limits);
    let mut diagnostic_sink = DiagnosticSink::new(limits.max_diagnostics);
    {
        let mut parser = Parser {
            text,
            tokens: &lexed.tokens,
            index: 0,
            builder,
            limits,
            diagnostics: &mut diagnostic_sink,
            depth: 0,
            delimiter_depth: 0,
            seen_non_import: false,
        };
        parser.source_file();
    }

    let diagnostics = &mut lexed.diagnostics;
    diagnostics.extend(diagnostic_sink.into_vec());
    diagnostics.sort_by_key(|diagnostic| {
        (
            diagnostic.range.start(),
            diagnostic.range.end(),
            diagnostic.code,
        )
    });
    if diagnostics.len() > limits.max_diagnostics {
        let last_in_budget = diagnostics[limits.max_diagnostics - 1].range;
        diagnostics.truncate(limits.max_diagnostics - 1);
        diagnostics.push(SyntaxDiagnostic::new(
            DiagnosticCode::E0004,
            "syntax diagnostic limit reached",
            last_in_budget,
        ));
    }

    lexed
}

trait SyntaxSink {
    type Checkpoint: Copy;

    fn checkpoint(&self) -> Self::Checkpoint;
    fn start_node(&mut self, kind: SyntaxKind);
    fn start_node_at(&mut self, checkpoint: Self::Checkpoint, kind: SyntaxKind);
    fn finish_node(&mut self);
    fn token(&mut self, text: &str, token: LexToken);
}

impl SyntaxSink for GreenNodeBuilder<'static> {
    type Checkpoint = Checkpoint;

    fn checkpoint(&self) -> Checkpoint {
        self.checkpoint()
    }

    fn start_node(&mut self, kind: SyntaxKind) {
        self.start_node(to_raw(kind));
    }

    fn start_node_at(&mut self, checkpoint: Checkpoint, kind: SyntaxKind) {
        self.start_node_at(checkpoint, to_raw(kind));
    }

    fn finish_node(&mut self) {
        self.finish_node();
    }

    fn token(&mut self, text: &str, token: LexToken) {
        self.token(
            to_raw(token.kind),
            &text[token.range.start()..token.range.end()],
        );
    }
}

struct NoTree;

impl SyntaxSink for NoTree {
    type Checkpoint = ();

    fn checkpoint(&self) {}
    fn start_node(&mut self, _: SyntaxKind) {}
    fn start_node_at(&mut self, _: (), _: SyntaxKind) {}
    fn finish_node(&mut self) {}
    fn token(&mut self, _: &str, _: LexToken) {}
}

struct Parser<'a, 'b, B> {
    text: &'a str,
    tokens: &'a [crate::LexToken],
    index: usize,
    builder: &'b mut B,
    limits: SyntaxLimits,
    diagnostics: &'b mut DiagnosticSink,
    depth: usize,
    delimiter_depth: usize,
    seen_non_import: bool,
}

impl<B: SyntaxSink> Parser<'_, '_, B> {
    fn source_file(&mut self) {
        let mut first_item = true;
        loop {
            let separators = self.consume_separators();
            if self.at_eof() {
                break;
            }
            if !first_item && separators == 0 {
                self.error_current(
                    DiagnosticCode::E0002,
                    "expected a newline or semicolon between declarations",
                );
            }
            first_item = false;

            let before = self.index;
            if self.at(SyntaxKind::IMPORT) {
                if self.seen_non_import {
                    self.error_current(
                        DiagnosticCode::E0002,
                        "imports must precede other declarations",
                    );
                }
                self.parse_import();
            } else if self.starts_function() {
                self.seen_non_import = true;
                self.parse_function();
            } else if self.starts_struct() {
                self.seen_non_import = true;
                self.parse_struct();
            } else if self.starts_enum() {
                self.seen_non_import = true;
                self.parse_enum();
            } else if self.starts_type_decl() {
                self.seen_non_import = true;
                if self.starts_distinct_type_decl() {
                    self.parse_distinct_type_decl();
                } else {
                    self.parse_type_alias_decl();
                }
            } else if self.unsupported_declaration_marker().is_some() {
                self.seen_non_import = true;
                self.parse_unsupported_declaration();
            } else {
                self.seen_non_import = true;
                self.error_current(DiagnosticCode::E0002, "expected an import or declaration");
                self.consume_error_token();
            }

            if self.index == before {
                self.error_current(
                    DiagnosticCode::E0002,
                    "parser could not make progress at this token",
                );
                self.consume_error_token();
            }
        }
    }

    fn parse_import(&mut self) {
        self.start(SyntaxKind::IMPORT_DECL);
        self.expect(SyntaxKind::IMPORT, "expected `import`");
        self.parse_path();
        if self.at(SyntaxKind::AS) {
            self.start(SyntaxKind::ALIAS);
            self.bump();
            self.parse_name();
            self.finish();
        }
        self.finish();
    }

    fn parse_function(&mut self) {
        self.start(SyntaxKind::FUNCTION_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }

        if self.at(SyntaxKind::ASYNC) {
            self.bump();
        }

        self.expect(SyntaxKind::FN, "expected `fn`");
        self.parse_name();

        if self.at(SyntaxKind::LT) {
            self.parse_type_param_list();
        }

        self.parse_param_list();
        self.expect(SyntaxKind::ARROW, "expected `->` after function parameters");
        if !self.at(SyntaxKind::L_BRACE) && !self.at(SyntaxKind::EFFECTS) {
            self.parse_type();
        }
        if self.at(SyntaxKind::EFFECTS) {
            self.parse_effect_set();
        }

        // Newlines are explicitly allowed between the completed signature and `{`.
        self.bump_trivia();
        if self.at(SyntaxKind::L_BRACE) {
            self.parse_block();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected function body");
        }
        self.finish();
    }

    fn parse_struct(&mut self) {
        self.start(SyntaxKind::STRUCT_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }
        self.expect(SyntaxKind::STRUCT, "expected `struct`");
        self.parse_name();

        if self.at(SyntaxKind::LT) {
            self.parse_type_param_list();
        }

        if !self.expect(SyntaxKind::L_BRACE, "expected `{` after struct name") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_BRACE) {
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            self.parse_field_decl();
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_BRACE) {
                    break;
                }
                continue;
            }
            self.error_current(DiagnosticCode::E0002, "expected `,` between struct fields");
            break;
        }

        self.expect(SyntaxKind::R_BRACE, "expected `}` after struct fields");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_field_decl(&mut self) {
        self.start(SyntaxKind::FIELD_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }
        self.parse_name();
        self.expect(SyntaxKind::COLON, "expected `:` after field name");
        self.parse_type();
        self.finish();
    }

    fn parse_enum(&mut self) {
        self.start(SyntaxKind::ENUM_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }
        self.expect(SyntaxKind::ENUM, "expected `enum`");
        self.parse_name();

        if self.at(SyntaxKind::LT) {
            self.parse_type_param_list();
        }

        if !self.expect(SyntaxKind::L_BRACE, "expected `{` after enum name") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_BRACE) {
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            self.parse_variant_decl();
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_BRACE) {
                    break;
                }
                continue;
            }
            self.error_current(DiagnosticCode::E0002, "expected `,` between enum variants");
            break;
        }

        self.expect(SyntaxKind::R_BRACE, "expected `}` after enum variants");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_distinct_type_decl(&mut self) {
        self.start(SyntaxKind::DISTINCT_TYPE_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }
        self.expect(SyntaxKind::TYPE, "expected `type`");
        self.parse_name();
        self.expect(SyntaxKind::EQ, "expected `=` after type name");
        self.expect(SyntaxKind::DISTINCT, "expected `distinct`");
        self.parse_type();
        if self.at(SyntaxKind::WHERE) {
            let range = self.current_range();
            self.error(
                DiagnosticCode::E0003,
                "refinements are declared as `type Name = Type where ...` without `distinct`",
                range,
            );
            self.consume_until_declaration_end();
        }
        self.finish();
    }

    fn parse_refinement_predicate(&mut self) {
        self.start(SyntaxKind::REFINEMENT_PREDICATE);
        loop {
            self.start(SyntaxKind::REFINEMENT_CONSTRAINT);
            self.parse_refinement_subject();
            if self.at(SyntaxKind::IN) {
                self.bump();
                self.parse_refinement_literal();
                self.expect(
                    SyntaxKind::DOT_DOT_EQ,
                    "expected `..=` in the refinement range",
                );
                self.parse_refinement_literal();
                self.finish();
                if !self.at(SyntaxKind::AMP_AMP) {
                    break;
                }
                self.bump();
                continue;
            }
            if !matches!(
                self.current_kind(),
                SyntaxKind::LT
                    | SyntaxKind::LT_EQ
                    | SyntaxKind::GT
                    | SyntaxKind::GT_EQ
                    | SyntaxKind::EQ_EQ
                    | SyntaxKind::BANG_EQ
            ) {
                self.error_current(
                    DiagnosticCode::E0002,
                    "expected a refinement comparison operator",
                );
            } else {
                self.bump();
            }
            self.parse_refinement_literal();
            self.finish();
            if !self.at(SyntaxKind::AMP_AMP) {
                break;
            }
            self.bump();
        }
        self.finish();
    }

    fn parse_refinement_subject(&mut self) {
        if !self.at(SyntaxKind::IDENT) {
            self.error_current(
                DiagnosticCode::E0002,
                "expected `self` in the refinement predicate",
            );
            return;
        }
        let index = self.current_significant_index().expect("identifier index");
        let range = self.tokens[index].range;
        if &self.text[range.start()..range.end()] != "self" {
            self.error(
                DiagnosticCode::E0003,
                "refinement predicates may only compare `self` or `self.len`",
                range,
            );
        }
        self.bump();
        if !self.at(SyntaxKind::DOT) {
            return;
        }
        self.bump();
        if !self.at(SyntaxKind::IDENT) {
            self.error_current(DiagnosticCode::E0002, "expected `len` after `self.`");
            return;
        }
        let index = self.current_significant_index().expect("identifier index");
        let range = self.tokens[index].range;
        if &self.text[range.start()..range.end()] != "len" {
            self.error(
                DiagnosticCode::E0003,
                "refinement predicates may only compare `self.len`",
                range,
            );
        }
        self.bump();
    }

    fn parse_refinement_literal(&mut self) {
        if self.at(SyntaxKind::MINUS) {
            self.bump();
        }
        if !self.at(SyntaxKind::INT_LITERAL) {
            self.error_current(
                DiagnosticCode::E0002,
                "expected an integer literal in the refinement predicate",
            );
        } else {
            self.bump();
        }
    }

    fn parse_type_alias_decl(&mut self) {
        self.start(SyntaxKind::TYPE_ALIAS_DECL);
        if self.at(SyntaxKind::PUB) {
            self.bump();
        }
        self.expect(SyntaxKind::TYPE, "expected `type`");
        self.parse_name();
        if self.at(SyntaxKind::LT) {
            let range = self.current_range();
            self.error(
                DiagnosticCode::E0003,
                "generic type aliases are not available in this M5.1 slice",
                range,
            );
            self.consume_until_declaration_end();
            self.finish();
            return;
        }
        self.expect(SyntaxKind::EQ, "expected `=` after type name");
        self.parse_type();
        if self.at(SyntaxKind::WHERE) {
            self.bump();
            self.parse_refinement_predicate();
        }
        self.finish();
    }

    fn parse_variant_decl(&mut self) {
        self.start(SyntaxKind::VARIANT_DECL);
        self.parse_name();
        if self.at(SyntaxKind::L_PAREN) {
            self.bump();
            self.delimiter_depth += 1;
            self.bump_trivia();
            if self.at(SyntaxKind::R_PAREN) {
                self.error_current(
                    DiagnosticCode::E0002,
                    "enum variant payloads require at least one type",
                );
            }
            while !self.at(SyntaxKind::R_PAREN) && !self.at_eof() {
                self.parse_type();
                if self.at(SyntaxKind::COMMA) {
                    self.bump();
                    self.bump_trivia();
                    if self.at(SyntaxKind::R_PAREN) {
                        self.error_current(
                            DiagnosticCode::E0002,
                            "trailing commas are not allowed in variant payloads",
                        );
                        break;
                    }
                    continue;
                }
                break;
            }
            self.expect(SyntaxKind::R_PAREN, "expected `)` after variant payload");
            self.delimiter_depth -= 1;
        }
        self.finish();
    }

    fn parse_param_list(&mut self) {
        self.start(SyntaxKind::PARAM_LIST);
        if !self.expect(SyntaxKind::L_PAREN, "expected `(` before parameters") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_PAREN) {
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            self.parse_param();
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_PAREN) {
                    break;
                }
                continue;
            }
            break;
        }

        self.expect(SyntaxKind::R_PAREN, "expected `)` after parameters");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_param(&mut self) {
        self.start(SyntaxKind::PARAM);
        self.parse_name();
        self.expect(SyntaxKind::COLON, "expected `:` after parameter name");
        self.parse_type();
        self.finish();
    }

    fn parse_effect_set(&mut self) {
        self.start(SyntaxKind::EFFECT_SET);
        self.bump();
        if !self.expect(SyntaxKind::L_BRACKET, "expected `[` after `effects`") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_BRACKET) {
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            let path_start = self.index;
            self.parse_path();
            let range = self.significant_range_since(path_start);
            let effect_name = self.path_text_since(path_start);
            if Effect::from_name(&effect_name).is_none() {
                self.error(
                    DiagnosticCode::E0003,
                    format!("effect `{effect_name}` is not in the closed M3 effect set"),
                    range,
                );
            }

            if self.at(SyntaxKind::COMMA) {
                self.bump();
                if self.at(SyntaxKind::R_BRACKET) {
                    self.error_current(
                        DiagnosticCode::E0002,
                        "trailing commas are not allowed in effect sets",
                    );
                    break;
                }
                continue;
            }
            break;
        }

        self.expect(SyntaxKind::R_BRACKET, "expected `]` after effects");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_type(&mut self) {
        self.start(SyntaxKind::TYPE_REF);
        if self.at(SyntaxKind::L_PAREN) {
            self.bump();
            self.delimiter_depth += 1;
            self.bump_trivia();
            self.parse_type();
            if !self.at(SyntaxKind::COMMA) {
                self.error_current(
                    DiagnosticCode::E0002,
                    "tuple types require at least two elements",
                );
            }
            while self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_PAREN) {
                    break;
                }
                self.parse_type();
            }
            self.expect(SyntaxKind::R_PAREN, "expected `)` after tuple type");
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }
        if self.at(SyntaxKind::L_BRACKET) {
            let range = self.consume_balanced_group();
            self.error(
                DiagnosticCode::E0003,
                "array types are not available in M1",
                range,
            );
            self.finish();
            return;
        }
        if !self.at(SyntaxKind::IDENT) {
            self.error_current(DiagnosticCode::E0002, "expected a type name");
            self.finish();
            return;
        }

        self.parse_path();
        if self.at(SyntaxKind::LT) {
            self.parse_type_arg_list();
        }
        if self.at(SyntaxKind::QUESTION) {
            self.bump();
        }
        self.finish();
    }

    fn parse_type_arg_list(&mut self) -> ByteRange {
        self.start(SyntaxKind::TYPE_ARG_LIST);
        let start = self.index;
        self.expect(SyntaxKind::LT, "expected `<`");
        self.delimiter_depth += 1;
        self.bump_trivia();
        let mut count = 0usize;
        loop {
            let argument_start = self.index;
            self.parse_type();
            count += 1;
            if count == 65 {
                self.error(
                    DiagnosticCode::E0004,
                    "type argument list exceeds the 64-argument limit",
                    self.significant_range_since(argument_start),
                );
            }
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::GT) {
                    self.error_current(
                        DiagnosticCode::E0002,
                        "trailing commas are not allowed in type arguments",
                    );
                    break;
                }
                continue;
            }
            break;
        }
        self.expect(SyntaxKind::GT, "expected `>` after type arguments");
        self.delimiter_depth -= 1;
        self.finish();
        self.significant_range_since(start)
    }

    fn parse_block(&mut self) {
        self.start(SyntaxKind::BLOCK);
        if !self.enter_depth() {
            if self.at(SyntaxKind::L_BRACE) {
                self.consume_balanced_group();
            }
            self.finish();
            return;
        }

        if !self.expect(SyntaxKind::L_BRACE, "expected `{`") {
            self.leave_depth();
            self.finish();
            return;
        }
        self.bump_trivia();

        loop {
            self.consume_separators();
            if self.at(SyntaxKind::R_BRACE) {
                self.bump();
                break;
            }
            if self.at_eof() {
                self.error_current(DiagnosticCode::E0002, "unterminated block");
                break;
            }

            let before = self.index;
            self.parse_statement();
            if self.index == before {
                self.error_current(
                    DiagnosticCode::E0002,
                    "parser could not make progress in block",
                );
                self.consume_error_token();
            }

            if !self.at(SyntaxKind::R_BRACE) && !self.at_eof() && !self.has_separator_before_next()
            {
                self.error_current(
                    DiagnosticCode::E0002,
                    "expected a newline or semicolon between statements",
                );
            }
        }

        self.leave_depth();
        self.finish();
    }

    fn parse_statement(&mut self) {
        match self.current_kind() {
            SyntaxKind::LET => self.parse_let(),
            SyntaxKind::RETURN => self.parse_return(),
            SyntaxKind::IF => self.parse_if(),
            SyntaxKind::WHILE => self.parse_while(),
            SyntaxKind::FOR => self.parse_for(),
            SyntaxKind::BREAK => self.parse_break(),
            SyntaxKind::CONTINUE => self.parse_continue(),
            SyntaxKind::USING => self.parse_using(),
            SyntaxKind::ASYNC
            | SyntaxKind::SPAWN
            | SyntaxKind::EXTERN
            | SyntaxKind::UNSAFE
            | SyntaxKind::TRAIT
            | SyntaxKind::IMPL
            | SyntaxKind::CLASS
            | SyntaxKind::THROW
            | SyntaxKind::TRY
            | SyntaxKind::MACRO
            | SyntaxKind::YIELD
            | SyntaxKind::SWITCH
            | SyntaxKind::DO
            | SyntaxKind::DEFER
            | SyntaxKind::DISTINCT
            | SyntaxKind::WHERE => self.parse_unsupported_statement(),
            SyntaxKind::IDENT if self.assignment_ahead() => self.parse_assignment(),
            _ => self.parse_expression_statement(),
        }
    }

    fn parse_using(&mut self) {
        self.start(SyntaxKind::USING_STMT);
        self.bump();
        if self.at(SyntaxKind::IDENT) {
            self.parse_name();
        } else {
            self.error_current(
                DiagnosticCode::E0002,
                "expected a binding name after `using`",
            );
            self.consume_until_statement_end();
            self.finish();
            return;
        }
        self.expect(SyntaxKind::EQ, "expected `=` in using binding");
        self.parse_expression();
        self.finish();
    }

    fn parse_let(&mut self) {
        self.start(SyntaxKind::LET_STMT);
        self.bump();
        if self.at(SyntaxKind::MUT) {
            self.bump();
        }
        if self.at(SyntaxKind::IDENT) {
            self.parse_name();
        } else if self.at(SyntaxKind::UNDERSCORE) {
            self.bump();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected a binding name after `let`");
        }
        if self.at(SyntaxKind::COLON) {
            self.bump();
            self.parse_type();
        }
        self.expect(SyntaxKind::EQ, "expected `=` in let binding");
        self.parse_expression();
        self.finish();
    }

    fn parse_assignment(&mut self) {
        self.start(SyntaxKind::ASSIGN_STMT);
        self.parse_name();
        self.expect(SyntaxKind::EQ, "expected `=` in assignment");
        self.parse_expression();
        self.finish();
    }

    fn parse_return(&mut self) {
        self.start(SyntaxKind::RETURN_STMT);
        self.bump();
        if self.expression_starts() && !self.has_separator_before_next() {
            self.parse_expression();
        }
        self.finish();
    }

    fn parse_if(&mut self) {
        self.start(SyntaxKind::IF_STMT);
        self.bump();
        self.parse_expression_without_record_literal();
        if self.at(SyntaxKind::L_BRACE) {
            if self.has_newline_before_current() {
                self.error_current(
                    DiagnosticCode::E0002,
                    "newline before the if block is not a continuation",
                );
            }
            self.parse_block();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected `{` after if condition");
        }

        if self.next_significant_kind() == Some(SyntaxKind::ELSE) {
            self.bump_trivia();
            self.bump();
            if self.at(SyntaxKind::IF) {
                self.parse_if();
            } else if self.at(SyntaxKind::L_BRACE) {
                self.parse_block();
            } else {
                self.error_current(DiagnosticCode::E0002, "expected block after `else`");
            }
        }
        self.finish();
    }

    fn parse_while(&mut self) {
        self.start(SyntaxKind::WHILE_STMT);
        self.bump();
        self.parse_expression_without_record_literal();
        if self.at(SyntaxKind::L_BRACE) {
            if self.has_newline_before_current() {
                self.error_current(
                    DiagnosticCode::E0002,
                    "newline before the while block is not a continuation",
                );
            }
            self.parse_block();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected `{` after while condition");
        }
        self.finish();
    }

    fn parse_for(&mut self) {
        self.start(SyntaxKind::FOR_STMT);
        self.bump();
        if self.at(SyntaxKind::IDENT) {
            self.parse_name();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected a binding name after `for`");
        }
        self.expect(SyntaxKind::IN, "expected `in` after the loop binding");
        self.parse_expression_without_record_literal();
        if self.at(SyntaxKind::L_BRACE) {
            if self.has_newline_before_current() {
                self.error_current(
                    DiagnosticCode::E0002,
                    "newline before the for block is not a continuation",
                );
            }
            self.parse_block();
        } else {
            self.error_current(DiagnosticCode::E0002, "expected `{` after for iterable");
        }
        self.finish();
    }

    fn parse_break(&mut self) {
        self.start(SyntaxKind::BREAK_STMT);
        self.bump();
        self.finish();
    }

    fn parse_continue(&mut self) {
        self.start(SyntaxKind::CONTINUE_STMT);
        self.bump();
        self.finish();
    }

    fn parse_unsupported_statement(&mut self) {
        let start = self.index;
        self.start(SyntaxKind::UNSUPPORTED);
        self.consume_until_statement_end();
        let range = self.significant_range_since(start);
        self.error(
            DiagnosticCode::E0003,
            "this statement form is not available in M1",
            range,
        );
        self.finish();
    }

    fn parse_expression_statement(&mut self) {
        self.start(SyntaxKind::EXPR_STMT);
        self.parse_expression();
        self.finish();
    }

    fn parse_expression(&mut self) {
        self.parse_expression_with_record_literal(true);
    }

    fn parse_expression_without_record_literal(&mut self) {
        self.parse_expression_with_record_literal(false);
    }

    fn parse_expression_with_record_literal(&mut self, allow_record_literal: bool) {
        if !self.enter_depth() {
            self.consume_error_token();
            return;
        }
        self.parse_binary_expression(0, allow_record_literal);
        self.leave_depth();
    }

    fn parse_binary_expression(&mut self, min_precedence: u8, allow_record_literal: bool) {
        self.bump_trivia();
        let checkpoint = self.builder.checkpoint();
        self.parse_unary_expression(allow_record_literal);
        let mut previous_nonassoc = None;

        loop {
            if self.delimiter_depth == 0 && self.has_newline_before_current() {
                break;
            }
            let operator = self.current_kind();
            let Some((precedence, associativity)) = binding_power(operator) else {
                break;
            };
            if precedence < min_precedence {
                break;
            }
            if previous_nonassoc == Some(precedence) {
                self.error(
                    DiagnosticCode::E0003,
                    "chained comparisons are not available in M1",
                    self.current_range(),
                );
            }

            self.bump();
            self.parse_binary_expression(precedence + 1, allow_record_literal);
            self.builder
                .start_node_at(checkpoint, SyntaxKind::BINARY_EXPR);
            self.finish();

            if associativity == Associativity::NonAssociative {
                previous_nonassoc = Some(precedence);
            }
        }
    }

    fn parse_unary_expression(&mut self, allow_record_literal: bool) {
        let prefix = matches!(
            self.current_kind(),
            SyntaxKind::MINUS | SyntaxKind::BANG | SyntaxKind::AWAIT
        );
        if !prefix {
            self.parse_postfix_expression(allow_record_literal);
            return;
        }
        if !self.enter_depth() {
            self.consume_error_token();
            return;
        }

        self.start(SyntaxKind::UNARY_EXPR);
        self.bump();
        self.bump_trivia();
        self.parse_unary_expression(allow_record_literal);
        self.finish();
        self.leave_depth();
    }

    fn parse_postfix_expression(&mut self, allow_record_literal: bool) {
        let checkpoint = self.builder.checkpoint();
        let mut callee_is_path = self.at(SyntaxKind::IDENT);
        self.parse_primary_expression();

        loop {
            if self.delimiter_depth == 0 && self.has_newline_before_current() {
                break;
            }
            match self.current_kind() {
                SyntaxKind::L_PAREN => {
                    if callee_is_path {
                        self.builder
                            .start_node_at(checkpoint, SyntaxKind::CALL_EXPR);
                        self.parse_argument_list();
                        self.finish();
                        callee_is_path = false;
                    } else {
                        self.builder
                            .start_node_at(checkpoint, SyntaxKind::UNSUPPORTED);
                        let start = self.index;
                        self.parse_argument_list();
                        let range = self.significant_range_since(start);
                        self.error(
                            DiagnosticCode::E0003,
                            "first-class function calls are not available in M1",
                            range,
                        );
                        self.finish();
                    }
                }
                SyntaxKind::QUESTION => {
                    self.builder.start_node_at(checkpoint, SyntaxKind::TRY_EXPR);
                    self.bump();
                    self.finish();
                    callee_is_path = false;
                }
                SyntaxKind::DOT => {
                    self.bump();
                    if self.at(SyntaxKind::IDENT) {
                        self.builder
                            .start_node_at(checkpoint, SyntaxKind::FIELD_EXPR);
                        self.parse_name();
                        self.finish();
                    } else if self.at(SyntaxKind::INT_LITERAL) {
                        self.builder
                            .start_node_at(checkpoint, SyntaxKind::TUPLE_FIELD);
                        self.bump();
                        self.finish();
                    } else {
                        self.error_current(
                            DiagnosticCode::E0002,
                            "expected a field name or tuple index after `.`",
                        );
                    }
                    callee_is_path = false;
                }
                SyntaxKind::L_BRACKET => {
                    self.builder
                        .start_node_at(checkpoint, SyntaxKind::UNSUPPORTED);
                    let range = self.consume_balanced_group();
                    self.error(
                        DiagnosticCode::E0003,
                        "indexing is not available in M1",
                        range,
                    );
                    self.finish();
                }
                SyntaxKind::LT if self.generic_call_ahead().is_some() => {
                    self.builder
                        .start_node_at(checkpoint, SyntaxKind::CALL_EXPR);
                    self.parse_type_arg_list();
                    if self.at(SyntaxKind::L_PAREN) {
                        self.parse_argument_list();
                    } else {
                        self.error_current(
                            DiagnosticCode::E0002,
                            "expected arguments after explicit type arguments",
                        );
                    }
                    self.finish();
                    callee_is_path = false;
                }
                SyntaxKind::L_BRACE if allow_record_literal => {
                    self.builder
                        .start_node_at(checkpoint, SyntaxKind::RECORD_EXPR);
                    self.parse_record_fields();
                    self.finish();
                    callee_is_path = false;
                }
                _ => break,
            }
        }
    }

    fn parse_primary_expression(&mut self) {
        match self.current_kind() {
            SyntaxKind::INT_LITERAL
            | SyntaxKind::FLOAT_LITERAL
            | SyntaxKind::TRUE
            | SyntaxKind::FALSE => {
                self.start(SyntaxKind::LITERAL_EXPR);
                self.bump();
                self.finish();
            }
            SyntaxKind::STRING_LITERAL => {
                self.start(SyntaxKind::LITERAL_EXPR);
                self.bump();
                self.finish();
            }
            SyntaxKind::IDENT => {
                self.start(SyntaxKind::PATH_EXPR);
                self.parse_path();
                self.finish();
            }
            SyntaxKind::L_PAREN => self.parse_parenthesized_expression(),
            SyntaxKind::MATCH => self.parse_match(),
            SyntaxKind::QUESTION_QUESTION => self.parse_hole(),
            SyntaxKind::L_BRACKET => {
                self.start(SyntaxKind::UNSUPPORTED);
                let range = self.consume_balanced_group();
                self.error(
                    DiagnosticCode::E0003,
                    "array literals are not available in M1",
                    range,
                );
                self.finish();
            }
            SyntaxKind::NULL
            | SyntaxKind::THROW
            | SyntaxKind::TRY
            | SyntaxKind::SPAWN
            | SyntaxKind::YIELD
            | SyntaxKind::SWITCH
            | SyntaxKind::DO
            | SyntaxKind::DEFER
            | SyntaxKind::EXTERN
            | SyntaxKind::UNSAFE => {
                self.start(SyntaxKind::UNSUPPORTED);
                let range = self.current_range();
                self.bump();
                self.error(
                    DiagnosticCode::E0003,
                    "this expression form is not available in M1",
                    range,
                );
                self.finish();
            }
            _ => {
                self.error_current(DiagnosticCode::E0002, "expected an expression");
                self.consume_error_token();
            }
        }
    }

    fn parse_parenthesized_expression(&mut self) {
        match self.parenthesized_shape() {
            ParenthesizedShape::Empty => {
                self.start(SyntaxKind::UNIT_EXPR);
                self.bump();
                self.bump();
                self.finish();
            }
            ParenthesizedShape::Tuple => {
                self.start(SyntaxKind::TUPLE_EXPR);
                self.bump();
                self.delimiter_depth += 1;
                self.bump_trivia();
                loop {
                    self.parse_expression();
                    if self.at(SyntaxKind::COMMA) {
                        self.bump();
                        self.bump_trivia();
                        if self.at(SyntaxKind::R_PAREN) {
                            break;
                        }
                        continue;
                    }
                    break;
                }
                self.expect(SyntaxKind::R_PAREN, "expected `)` after tuple");
                self.delimiter_depth -= 1;
                self.finish();
            }
            ParenthesizedShape::Group => {
                self.start(SyntaxKind::PAREN_EXPR);
                self.bump();
                self.delimiter_depth += 1;
                self.parse_expression();
                self.expect(SyntaxKind::R_PAREN, "expected `)` after expression");
                self.delimiter_depth -= 1;
                self.finish();
            }
        }
    }

    fn parse_argument_list(&mut self) {
        self.start(SyntaxKind::ARG_LIST);
        if !self.expect(SyntaxKind::L_PAREN, "expected `(` before arguments") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_PAREN) {
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            self.parse_expression();
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                if self.at(SyntaxKind::R_PAREN) {
                    self.error_current(
                        DiagnosticCode::E0002,
                        "trailing commas are not allowed in call arguments",
                    );
                    break;
                }
                continue;
            }
            break;
        }

        self.expect(SyntaxKind::R_PAREN, "expected `)` after arguments");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_record_fields(&mut self) {
        if !self.expect(SyntaxKind::L_BRACE, "expected `{` in record expression") {
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_BRACE) {
            self.bump();
            self.delimiter_depth -= 1;
            return;
        }
        loop {
            self.start(SyntaxKind::RECORD_FIELD);
            self.parse_name();
            self.expect(SyntaxKind::COLON, "expected `:` after record field name");
            self.parse_expression();
            self.finish();

            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_BRACE) {
                    break;
                }
                continue;
            }
            break;
        }
        self.expect(SyntaxKind::R_BRACE, "expected `}` after record fields");
        self.delimiter_depth -= 1;
    }

    fn parse_match(&mut self) {
        self.start(SyntaxKind::MATCH_EXPR);
        self.bump();
        self.parse_expression_without_record_literal();
        self.bump_trivia();
        if !self.expect(SyntaxKind::L_BRACE, "expected `{` after match scrutinee") {
            self.finish();
            return;
        }
        self.delimiter_depth += 1;
        self.bump_trivia();
        if self.at(SyntaxKind::R_BRACE) {
            self.error_current(
                DiagnosticCode::E0002,
                "match expressions require at least one arm",
            );
            self.bump();
            self.delimiter_depth -= 1;
            self.finish();
            return;
        }

        loop {
            self.start(SyntaxKind::MATCH_ARM);
            self.parse_pattern();
            self.bump_trivia();
            self.expect(SyntaxKind::FAT_ARROW, "expected `=>` after pattern");
            self.parse_expression();
            self.finish();

            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::R_BRACE) {
                    break;
                }
                continue;
            }
            if self.at(SyntaxKind::R_BRACE) {
                break;
            }
            self.error_current(DiagnosticCode::E0002, "expected `,` between match arms");
            break;
        }

        self.expect(SyntaxKind::R_BRACE, "expected `}` after match arms");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_pattern(&mut self) {
        if !self.enter_depth() {
            self.consume_error_token();
            return;
        }
        self.start(SyntaxKind::PATTERN);
        match self.current_kind() {
            SyntaxKind::UNDERSCORE => {
                self.bump();
            }
            SyntaxKind::INT_LITERAL | SyntaxKind::TRUE | SyntaxKind::FALSE => {
                self.bump();
            }
            SyntaxKind::MINUS => {
                self.bump();
                if !self.expect(
                    SyntaxKind::INT_LITERAL,
                    "expected an integer after `-` in pattern",
                ) {
                    self.finish();
                    self.leave_depth();
                    return;
                }
            }
            SyntaxKind::IDENT => {
                let checkpoint = self.builder.checkpoint();
                let binding = self.pattern_path_is_binding();
                self.parse_path();
                if binding {
                    self.builder
                        .start_node_at(checkpoint, SyntaxKind::PATTERN_BINDING);
                    self.finish();
                } else if self.at(SyntaxKind::L_PAREN) {
                    self.start(SyntaxKind::PATTERN_PAYLOAD);
                    self.bump();
                    self.delimiter_depth += 1;
                    self.bump_trivia();
                    if self.at(SyntaxKind::R_PAREN) {
                        self.error_current(
                            DiagnosticCode::E0002,
                            "variant patterns require a payload pattern",
                        );
                    }
                    while !self.at(SyntaxKind::R_PAREN) && !self.at_eof() {
                        self.parse_pattern();
                        if self.at(SyntaxKind::COMMA) {
                            self.bump();
                            self.bump_trivia();
                            if self.at(SyntaxKind::R_PAREN) {
                                self.error_current(
                                    DiagnosticCode::E0002,
                                    "trailing commas are not allowed in variant patterns",
                                );
                                break;
                            }
                            continue;
                        }
                        break;
                    }
                    self.expect(SyntaxKind::R_PAREN, "expected `)` after variant pattern");
                    self.delimiter_depth -= 1;
                    self.finish();
                    self.builder
                        .start_node_at(checkpoint, SyntaxKind::PATTERN_VARIANT);
                    self.finish();
                }
            }
            SyntaxKind::L_PAREN => self.parse_tuple_pattern(),
            _ => {
                self.error_current(DiagnosticCode::E0002, "expected a pattern");
                self.consume_error_token();
            }
        }
        self.finish();
        self.leave_depth();
    }

    fn parse_tuple_pattern(&mut self) {
        self.start(SyntaxKind::PATTERN_TUPLE);
        self.bump();
        self.delimiter_depth += 1;
        self.bump_trivia();
        self.parse_pattern();
        if !self.at(SyntaxKind::COMMA) {
            self.error_current(
                DiagnosticCode::E0002,
                "tuple patterns require at least two elements",
            );
        }
        while self.at(SyntaxKind::COMMA) {
            self.bump();
            self.bump_trivia();
            if self.at(SyntaxKind::R_PAREN) {
                break;
            }
            self.parse_pattern();
        }
        self.expect(SyntaxKind::R_PAREN, "expected `)` after tuple pattern");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn pattern_path_is_binding(&self) -> bool {
        let Some(index) = self.current_significant_index() else {
            return false;
        };
        let Some(token) = self.tokens.get(index) else {
            return false;
        };
        let text = &self.text[token.range.start()..token.range.end()];
        if !text.chars().next().is_some_and(char::is_lowercase) {
            return false;
        }
        let next = self.tokens[index + 1..]
            .iter()
            .find(|token| !token.kind.is_trivia())
            .map(|token| token.kind);
        !matches!(next, Some(SyntaxKind::DOT | SyntaxKind::L_PAREN))
    }

    fn parse_hole(&mut self) {
        self.start(SyntaxKind::HOLE_EXPR);
        self.bump();
        self.expect(SyntaxKind::IDENT, "expected a name after `??`");
        self.finish();
    }

    fn parse_path(&mut self) {
        self.bump_trivia();
        self.start(SyntaxKind::PATH);
        if !self.expect(SyntaxKind::IDENT, "expected name") {
            self.finish();
            return;
        }
        loop {
            if !self.at(SyntaxKind::DOT) {
                break;
            }
            if self.delimiter_depth == 0 && self.has_newline_before_current() {
                break;
            }
            let dot = match self.current_significant_index() {
                Some(index) => index,
                None => break,
            };
            let next = self.tokens[dot + 1..]
                .iter()
                .find(|token| !token.kind.is_trivia())
                .map(|token| token.kind);
            if next != Some(SyntaxKind::IDENT) {
                break;
            }
            self.bump();
            if !self.expect(SyntaxKind::IDENT, "expected name after `.`") {
                break;
            }
        }
        self.finish();
    }

    fn parse_name(&mut self) {
        self.bump_trivia();
        self.start(SyntaxKind::NAME);
        self.expect(SyntaxKind::IDENT, "expected identifier");
        self.finish();
    }

    fn parse_type_param_list(&mut self) {
        self.start(SyntaxKind::TYPE_PARAM_LIST);
        self.expect(SyntaxKind::LT, "expected `<`");
        self.delimiter_depth += 1;
        self.bump_trivia();
        loop {
            self.parse_type_param();
            if self.at(SyntaxKind::COMMA) {
                self.bump();
                self.bump_trivia();
                if self.at(SyntaxKind::GT) {
                    self.error_current(
                        DiagnosticCode::E0002,
                        "trailing commas are not allowed in type parameters",
                    );
                    break;
                }
                continue;
            }
            break;
        }
        self.expect(SyntaxKind::GT, "expected `>` after type parameters");
        self.delimiter_depth -= 1;
        self.finish();
    }

    fn parse_type_param(&mut self) {
        self.start(SyntaxKind::TYPE_PARAM);
        self.parse_name();
        if self.at(SyntaxKind::COLON) {
            self.bump();
            self.bump_trivia();
            if self.at(SyntaxKind::IDENT) {
                let range = self.current_range();
                self.error(
                    DiagnosticCode::E0003,
                    "generic capability bounds are not available in M2.2",
                    range,
                );
                self.bump();
            } else {
                self.error_current(
                    DiagnosticCode::E0002,
                    "expected a capability name after `:`",
                );
            }
        }
        self.finish();
    }

    fn parse_unsupported_declaration(&mut self) {
        let marker = self
            .unsupported_declaration_marker()
            .unwrap_or(self.current_range());
        let marker_kind = self
            .tokens
            .iter()
            .find(|token| token.range == marker)
            .map(|token| token.kind);
        self.start(SyntaxKind::UNSUPPORTED);
        self.consume_until_declaration_end();
        let message = if marker_kind == Some(SyntaxKind::TYPE) {
            "generic type aliases and generic distinct declarations are not available in this M5.1 slice"
        } else {
            "this declaration is not available in M1"
        };
        self.error(DiagnosticCode::E0003, message, marker);
        self.finish();
    }

    fn starts_function(&self) -> bool {
        match self.current_kind() {
            SyntaxKind::FN | SyntaxKind::ASYNC => true,
            SyntaxKind::PUB => matches!(
                self.next_significant_kind_after_current(),
                Some(SyntaxKind::FN | SyntaxKind::ASYNC)
            ),
            _ => false,
        }
    }

    fn starts_struct(&self) -> bool {
        match self.current_kind() {
            SyntaxKind::STRUCT => true,
            SyntaxKind::PUB => {
                self.next_significant_kind_after_current() == Some(SyntaxKind::STRUCT)
            }
            _ => false,
        }
    }

    fn starts_enum(&self) -> bool {
        match self.current_kind() {
            SyntaxKind::ENUM => true,
            SyntaxKind::PUB => self.next_significant_kind_after_current() == Some(SyntaxKind::ENUM),
            _ => false,
        }
    }

    fn starts_type_decl(&self) -> bool {
        let Some(type_index) = (if self.at(SyntaxKind::PUB) {
            self.next_significant()
        } else {
            self.current_significant_index()
        }) else {
            return false;
        };
        if self.tokens.get(type_index).map(|token| token.kind) != Some(SyntaxKind::TYPE) {
            return false;
        }
        let Some(name_index) = self.next_significant_after(type_index) else {
            return false;
        };
        if self.tokens.get(name_index).map(|token| token.kind) != Some(SyntaxKind::IDENT) {
            return false;
        }
        let Some(eq_index) = self.next_significant_after(name_index) else {
            return false;
        };
        if self.tokens.get(eq_index).map(|token| token.kind) != Some(SyntaxKind::EQ) {
            return false;
        }
        true
    }

    fn starts_distinct_type_decl(&self) -> bool {
        let Some(type_index) = (if self.at(SyntaxKind::PUB) {
            self.next_significant()
        } else {
            self.current_significant_index()
        }) else {
            return false;
        };
        let Some(name_index) = self.next_significant_after(type_index) else {
            return false;
        };
        let Some(eq_index) = self.next_significant_after(name_index) else {
            return false;
        };
        self.next_significant_after(eq_index)
            .and_then(|index| self.tokens.get(index))
            .is_some_and(|token| token.kind == SyntaxKind::DISTINCT)
    }

    fn unsupported_declaration_marker(&self) -> Option<ByteRange> {
        let declaration = if self.at(SyntaxKind::PUB) {
            self.next_significant()?
        } else {
            self.current_significant_index()?
        };
        let kind = self.tokens.get(declaration)?.kind;
        if matches!(
            kind,
            SyntaxKind::TYPE
                | SyntaxKind::CONST
                | SyntaxKind::TRAIT
                | SyntaxKind::IMPL
                | SyntaxKind::CLASS
                | SyntaxKind::MACRO
                | SyntaxKind::EXTERN
                | SyntaxKind::UNSAFE
                | SyntaxKind::SPAWN
                | SyntaxKind::NULL
                | SyntaxKind::THROW
                | SyntaxKind::TRY
                | SyntaxKind::YIELD
                | SyntaxKind::SWITCH
                | SyntaxKind::DO
                | SyntaxKind::DEFER
        ) {
            Some(self.tokens[declaration].range)
        } else {
            None
        }
    }

    fn consume_until_declaration_end(&mut self) {
        let mut brace_depth = 0usize;
        while !self.at_eof() {
            if brace_depth == 0 && self.has_separator_before_next() {
                break;
            }
            match self.current_kind() {
                SyntaxKind::L_BRACE => {
                    brace_depth += 1;
                    self.bump();
                }
                SyntaxKind::R_BRACE if brace_depth == 0 => break,
                SyntaxKind::R_BRACE => {
                    brace_depth -= 1;
                    self.bump();
                }
                SyntaxKind::SEMICOLON if brace_depth == 0 => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn consume_until_statement_end(&mut self) {
        let mut depth = 0usize;
        while !self.at_eof() {
            if depth == 0 && self.has_separator_before_next() {
                break;
            }
            match self.current_kind() {
                SyntaxKind::L_PAREN | SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET => {
                    depth += 1;
                    self.bump();
                }
                SyntaxKind::R_PAREN | SyntaxKind::R_BRACKET if depth > 0 => {
                    depth -= 1;
                    self.bump();
                }
                SyntaxKind::R_BRACE if depth > 0 => {
                    depth -= 1;
                    self.bump();
                }
                SyntaxKind::R_BRACE => break,
                SyntaxKind::SEMICOLON if depth == 0 => {
                    self.bump();
                    break;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn consume_balanced_group(&mut self) -> ByteRange {
        let start = self.index;
        let Some(open) = self.current_kind().group_open() else {
            self.error_current(DiagnosticCode::E0002, "expected a delimiter");
            return self.current_range();
        };
        let mut stack = vec![open.group_close()];
        self.bump();

        while let Some(&expected) = stack.last() {
            if self.at_eof() {
                self.error_current(DiagnosticCode::E0002, "unterminated delimiter");
                break;
            }
            let kind = self.current_kind();
            if kind == expected {
                stack.pop();
                self.bump();
                continue;
            }
            if let Some(close) = kind.group_open() {
                stack.push(close.group_close());
            }
            self.bump();
        }
        self.significant_range_since(start)
    }

    fn parenthesized_shape(&self) -> ParenthesizedShape {
        let Some(start) = self.current_significant_index() else {
            return ParenthesizedShape::Group;
        };
        let mut depth = 0usize;
        let mut saw_content = false;
        for token in &self.tokens[start..] {
            if token.kind.is_trivia() {
                continue;
            }
            match token.kind {
                SyntaxKind::L_PAREN => {
                    depth += 1;
                    if depth > 1 {
                        saw_content = true;
                    }
                }
                SyntaxKind::R_PAREN => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return if saw_content {
                            ParenthesizedShape::Group
                        } else {
                            ParenthesizedShape::Empty
                        };
                    }
                }
                SyntaxKind::COMMA if depth == 1 => return ParenthesizedShape::Tuple,
                _ if depth >= 1 => saw_content = true,
                _ => {}
            }
        }
        ParenthesizedShape::Group
    }

    fn generic_call_ahead(&self) -> Option<ByteRange> {
        let start = self.current_significant_index()?;
        if self.tokens.get(start)?.kind != SyntaxKind::LT {
            return None;
        }
        let mut depth = 0usize;
        let mut tuples = Vec::new();
        let mut previous = SyntaxKind::LT;
        let mut end = None;
        let mut inspected = 0usize;
        for (offset, token) in self.tokens[start..].iter().enumerate() {
            if token.kind.is_trivia() {
                continue;
            }
            inspected += 1;
            if inspected > 256 {
                return None;
            }
            match token.kind {
                SyntaxKind::LT => depth += 1,
                SyntaxKind::GT => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        if !tuples.is_empty() {
                            return None;
                        }
                        end = Some(start + offset);
                        break;
                    }
                }
                SyntaxKind::L_PAREN
                    if matches!(
                        previous,
                        SyntaxKind::LT | SyntaxKind::COMMA | SyntaxKind::L_PAREN
                    ) =>
                {
                    tuples.push((depth, false));
                }
                SyntaxKind::R_PAREN => {
                    if tuples.pop() != Some((depth, true)) {
                        return None;
                    }
                }
                SyntaxKind::COMMA => {
                    if let Some((tuple_depth, comma)) = tuples.last_mut()
                        && *tuple_depth == depth
                    {
                        *comma = true;
                    }
                }
                SyntaxKind::IDENT
                | SyntaxKind::DOT
                | SyntaxKind::QUESTION
                | SyntaxKind::L_BRACKET
                | SyntaxKind::R_BRACKET => {}
                _ => return None,
            }
            previous = token.kind;
        }
        let end = end?;
        let next = self.tokens[end + 1..]
            .iter()
            .find(|token| !token.kind.is_trivia())?;
        if next.kind != SyntaxKind::L_PAREN {
            return None;
        }
        ByteRange::new(
            self.tokens[start].range.start(),
            self.tokens[end].range.end(),
        )
    }

    fn assignment_ahead(&self) -> bool {
        let Some(index) = self.current_significant_index() else {
            return false;
        };
        self.tokens[index..]
            .iter()
            .filter(|token| !token.kind.is_trivia())
            .nth(1)
            .is_some_and(|token| token.kind == SyntaxKind::EQ)
    }

    fn expression_starts(&self) -> bool {
        matches!(
            self.current_kind(),
            SyntaxKind::INT_LITERAL
                | SyntaxKind::FLOAT_LITERAL
                | SyntaxKind::STRING_LITERAL
                | SyntaxKind::TRUE
                | SyntaxKind::FALSE
                | SyntaxKind::IDENT
                | SyntaxKind::L_PAREN
                | SyntaxKind::L_BRACKET
                | SyntaxKind::MINUS
                | SyntaxKind::BANG
                | SyntaxKind::AWAIT
                | SyntaxKind::MATCH
                | SyntaxKind::QUESTION_QUESTION
                | SyntaxKind::NULL
                | SyntaxKind::THROW
                | SyntaxKind::TRY
                | SyntaxKind::SPAWN
                | SyntaxKind::YIELD
                | SyntaxKind::SWITCH
                | SyntaxKind::DO
                | SyntaxKind::DEFER
                | SyntaxKind::EXTERN
                | SyntaxKind::UNSAFE
        )
    }

    fn consume_separators(&mut self) -> usize {
        let mut count = 0usize;
        loop {
            while let Some(token) = self.tokens.get(self.index) {
                if !token.kind.is_trivia() {
                    break;
                }
                if token.kind == SyntaxKind::NEWLINE {
                    count += 1;
                }
                self.emit_token(self.index);
                self.index += 1;
            }
            if self.at(SyntaxKind::SEMICOLON) {
                self.bump();
                count += 1;
                continue;
            }
            break;
        }
        count
    }

    fn has_separator_before_next(&self) -> bool {
        let mut saw_newline = false;
        for token in &self.tokens[self.index..] {
            if token.kind.is_trivia() {
                saw_newline |= token.kind == SyntaxKind::NEWLINE;
                continue;
            }
            return saw_newline || token.kind == SyntaxKind::SEMICOLON;
        }
        saw_newline
    }

    fn has_newline_before_current(&self) -> bool {
        self.tokens[self.index..]
            .iter()
            .take_while(|token| token.kind.is_trivia())
            .any(|token| token.kind == SyntaxKind::NEWLINE)
    }

    fn bump_trivia(&mut self) {
        while self
            .tokens
            .get(self.index)
            .is_some_and(|token| token.kind.is_trivia())
        {
            self.emit_token(self.index);
            self.index += 1;
        }
    }

    fn bump(&mut self) -> Option<ByteRange> {
        self.bump_trivia();
        let token = self.tokens.get(self.index)?;
        let range = token.range;
        self.emit_token(self.index);
        self.index += 1;
        Some(range)
    }

    fn emit_token(&mut self, index: usize) {
        self.builder.token(self.text, self.tokens[index]);
    }

    fn start(&mut self, kind: SyntaxKind) {
        self.builder.start_node(kind);
    }

    fn finish(&mut self) {
        self.builder.finish_node();
    }

    fn expect(&mut self, kind: SyntaxKind, message: &'static str) -> bool {
        if self.at(kind) {
            self.bump();
            true
        } else {
            self.error_current(DiagnosticCode::E0002, message);
            false
        }
    }

    fn consume_error_token(&mut self) {
        self.bump_trivia();
        if self.at_eof() {
            return;
        }
        self.start(SyntaxKind::ERROR);
        self.bump();
        self.finish();
    }

    fn error_current(&mut self, code: DiagnosticCode, message: impl Into<String>) {
        let range = self.current_range();
        self.error(code, message, range);
    }

    fn error(&mut self, code: DiagnosticCode, message: impl Into<String>, range: ByteRange) {
        self.diagnostics
            .push(SyntaxDiagnostic::new(code, message, range));
    }

    fn enter_depth(&mut self) -> bool {
        if self.depth >= self.limits.max_parser_depth {
            self.error_current(DiagnosticCode::E0004, "parser nesting limit reached");
            return false;
        }
        self.depth += 1;
        true
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn at(&self, kind: SyntaxKind) -> bool {
        self.current_kind() == kind
    }

    fn at_eof(&self) -> bool {
        self.current_kind() == SyntaxKind::EOF
    }

    fn current_kind(&self) -> SyntaxKind {
        self.current_significant_index()
            .and_then(|index| self.tokens.get(index))
            .map_or(SyntaxKind::EOF, |token| token.kind)
    }

    fn current_range(&self) -> ByteRange {
        self.current_significant_index()
            .and_then(|index| self.tokens.get(index))
            .map_or_else(
                || ByteRange::new(self.text.len(), self.text.len()).expect("empty range"),
                |token| token.range,
            )
    }

    fn current_significant_index(&self) -> Option<usize> {
        self.tokens[self.index..]
            .iter()
            .position(|token| !token.kind.is_trivia())
            .map(|offset| self.index + offset)
    }

    fn next_significant(&self) -> Option<usize> {
        self.current_significant_index().and_then(|current| {
            self.tokens[current + 1..]
                .iter()
                .position(|token| !token.kind.is_trivia())
                .map(|offset| current + 1 + offset)
        })
    }

    fn next_significant_after(&self, index: usize) -> Option<usize> {
        self.tokens
            .get(index + 1..)?
            .iter()
            .position(|token| !token.kind.is_trivia())
            .map(|offset| index + 1 + offset)
    }

    fn next_significant_kind(&self) -> Option<SyntaxKind> {
        self.tokens[self.index..]
            .iter()
            .find(|token| !token.kind.is_trivia())
            .map(|token| token.kind)
    }

    fn next_significant_kind_after_current(&self) -> Option<SyntaxKind> {
        self.next_significant()
            .and_then(|index| self.tokens.get(index))
            .map(|token| token.kind)
    }

    fn significant_range_since(&self, start_index: usize) -> ByteRange {
        let first = self.tokens[start_index..self.index]
            .iter()
            .find(|token| !token.kind.is_trivia())
            .or_else(|| self.tokens.get(start_index))
            .map(|token| token.range);
        let last = self.tokens[..self.index]
            .iter()
            .rev()
            .find(|token| !token.kind.is_trivia())
            .map(|token| token.range);
        match (first, last) {
            (Some(first), Some(last)) if first.start() <= last.end() => {
                ByteRange::new(first.start(), last.end()).expect("range is ordered")
            }
            _ => self.current_range(),
        }
    }

    fn path_text_since(&self, start_index: usize) -> String {
        let mut path = String::new();
        for token in &self.tokens[start_index..self.index] {
            if !token.kind.is_trivia() {
                path.push_str(&self.text[token.range.start()..token.range.end()]);
            }
        }
        path
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParenthesizedShape {
    Empty,
    Group,
    Tuple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Associativity {
    Left,
    NonAssociative,
}

fn binding_power(kind: SyntaxKind) -> Option<(u8, Associativity)> {
    Some(match kind {
        SyntaxKind::STAR | SyntaxKind::SLASH | SyntaxKind::PERCENT => (70, Associativity::Left),
        SyntaxKind::PLUS | SyntaxKind::MINUS => (60, Associativity::Left),
        SyntaxKind::LT | SyntaxKind::LT_EQ | SyntaxKind::GT | SyntaxKind::GT_EQ => {
            (50, Associativity::NonAssociative)
        }
        SyntaxKind::EQ_EQ | SyntaxKind::BANG_EQ => (40, Associativity::NonAssociative),
        SyntaxKind::AMP_AMP => (30, Associativity::Left),
        SyntaxKind::PIPE_PIPE => (20, Associativity::Left),
        _ => return None,
    })
}

fn to_raw(kind: SyntaxKind) -> rowan::SyntaxKind {
    <ScattoLanguage as rowan::Language>::kind_to_raw(kind)
}

use crate::ScattoLanguage;

trait DelimiterKind {
    fn group_open(self) -> Option<Self>
    where
        Self: Sized;
    fn group_close(self) -> Self;
}

impl DelimiterKind for SyntaxKind {
    fn group_open(self) -> Option<Self> {
        match self {
            SyntaxKind::L_PAREN => Some(SyntaxKind::L_PAREN),
            SyntaxKind::L_BRACE => Some(SyntaxKind::L_BRACE),
            SyntaxKind::L_BRACKET => Some(SyntaxKind::L_BRACKET),
            _ => None,
        }
    }

    fn group_close(self) -> Self {
        match self {
            SyntaxKind::L_PAREN => SyntaxKind::R_PAREN,
            SyntaxKind::L_BRACE => SyntaxKind::R_BRACE,
            SyntaxKind::L_BRACKET => SyntaxKind::R_BRACKET,
            _ => self,
        }
    }
}
