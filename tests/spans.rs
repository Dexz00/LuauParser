//! Integration tests for span / position accuracy.
//!
//! Focus: token spans carry correct line/column/offset; multi-line input
//! increments `line`; an AST node's span slices to exactly its source text
//! (via byte offsets against the original string); `column` counts characters
//! (Unicode scalar values), not bytes; and a Unicode scalar inside a string
//! literal does not corrupt the spans of later tokens / nodes.

use luau_parser::ast::{Block, Expr, ExprKind, Stat, StatKind};
use luau_parser::{parse, tokenize, Position, Span, Token, TokenKind};

// ---------------------------------------------------------------------------
// Helpers (private to this file)
// ---------------------------------------------------------------------------

/// Parse `src`, asserting it produced no error diagnostics, and return the chunk.
fn parse_ok(src: &str) -> luau_parser::ast::Chunk {
    let result = parse(src);
    assert!(
        !result.has_errors(),
        "expected no errors parsing {src:?}, got: {:?}",
        result.errors().collect::<Vec<_>>()
    );
    result.chunk
}

/// The first statement of a chunk parsed from `src` (asserting exactly one).
fn only_stmt(src: &str) -> Stat {
    let chunk = parse_ok(src);
    assert_eq!(
        chunk.block.stmts.len(),
        1,
        "expected exactly one statement in {src:?}, got {}",
        chunk.block.stmts.len()
    );
    chunk.block.stmts.into_iter().next().unwrap()
}

/// Tokenize and assert the lexer reported no error diagnostics.
fn tokenize_ok(src: &str) -> Vec<Token> {
    let lexed = tokenize(src);
    assert!(
        lexed.diagnostics.is_empty(),
        "expected no lex diagnostics for {src:?}, got: {:?}",
        lexed.diagnostics
    );
    lexed.tokens
}

/// Find the first token whose kind matches `pred`.
fn find_token(tokens: &[Token], pred: impl Fn(&TokenKind) -> bool) -> &Token {
    tokens
        .iter()
        .find(|t| pred(&t.kind))
        .expect("expected a token matching predicate")
}

/// Assert that a position has exactly these (offset, line, column) coordinates.
fn assert_pos(pos: Position, offset: usize, line: u32, column: u32) {
    assert_eq!(pos.offset, offset, "offset mismatch at {pos:?}");
    assert_eq!(pos.line, line, "line mismatch at {pos:?}");
    assert_eq!(pos.column, column, "column mismatch at {pos:?}");
}

/// Assert that `span` slices `src` to exactly `expected`.
fn assert_slice(span: Span, src: &str, expected: &str) {
    assert_eq!(
        span.slice(src),
        expected,
        "span {span:?} (offsets {}..{}) should slice to {expected:?}",
        span.start.offset,
        span.end.offset
    );
}

fn first_value_expr(block: &Block) -> &Expr {
    match &block.stmts[0].kind {
        StatKind::Local(local) => &local.values[0],
        StatKind::Assign(a) => &a.values[0],
        other => panic!("expected a local/assign statement, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Single-line token positions
// ---------------------------------------------------------------------------

#[test]
fn first_token_starts_at_origin() {
    let tokens = tokenize_ok("local x = 1");
    // The first token must begin at offset 0, line 1, column 1.
    assert_pos(tokens[0].span.start, 0, 1, 1);
    assert!(matches!(tokens[0].kind, TokenKind::Local));
    // `local` is 5 chars -> end at offset 5, column 6.
    assert_pos(tokens[0].span.end, 5, 1, 6);
}

#[test]
fn single_line_token_columns_are_exact() {
    let src = "local x = 1";
    //         0123456789(10)
    let tokens = tokenize_ok(src);

    // `local` 0..5
    let kw = &tokens[0];
    assert!(matches!(kw.kind, TokenKind::Local));
    assert_pos(kw.span.start, 0, 1, 1);
    assert_pos(kw.span.end, 5, 1, 6);
    assert_slice(kw.span, src, "local");

    // `x` 6..7
    let name = find_token(&tokens, |k| matches!(k, TokenKind::Name(_)));
    assert_pos(name.span.start, 6, 1, 7);
    assert_pos(name.span.end, 7, 1, 8);
    assert_slice(name.span, src, "x");

    // `=` 8..9
    let eq = find_token(&tokens, |k| matches!(k, TokenKind::Assign));
    assert_pos(eq.span.start, 8, 1, 9);
    assert_pos(eq.span.end, 9, 1, 10);
    assert_slice(eq.span, src, "=");

    // `1` 10..11
    let num = find_token(&tokens, |k| matches!(k, TokenKind::Number { .. }));
    assert_pos(num.span.start, 10, 1, 11);
    assert_pos(num.span.end, 11, 1, 12);
    assert_slice(num.span, src, "1");
}

#[test]
fn last_token_is_eof_with_zero_width_span_at_end() {
    let src = "local x = 1";
    let tokens = tokenize_ok(src);
    let eof = tokens.last().expect("at least one token");
    assert!(
        eof.kind.is_eof(),
        "last token must be Eof, got {:?}",
        eof.kind
    );
    // Eof sits at the end of the source: offset == source length, zero width.
    assert_eq!(eof.span.start.offset, src.len());
    assert_eq!(eof.span.end.offset, src.len());
    assert_pos(eof.span.start, src.len(), 1, (src.len() as u32) + 1);
}

#[test]
fn multi_char_operator_span_covers_both_chars() {
    let src = "x ..= y";
    //         0123456
    let tokens = tokenize_ok(src);
    let op = find_token(&tokens, |k| matches!(k, TokenKind::DotDotEq));
    // `..=` occupies offsets 2..5.
    assert_pos(op.span.start, 2, 1, 3);
    assert_pos(op.span.end, 5, 1, 6);
    assert_slice(op.span, src, "..=");
}

// ---------------------------------------------------------------------------
// Multi-line input increments line
// ---------------------------------------------------------------------------

#[test]
fn newline_increments_line_and_resets_column() {
    let src = "local a\nlocal b\nlocal c";
    let tokens = tokenize_ok(src);

    // Three `local` keywords, one per line.
    let locals: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Local))
        .collect();
    assert_eq!(locals.len(), 3, "expected 3 `local` keywords");

    assert_pos(locals[0].span.start, 0, 1, 1);
    // "local a\n" is 8 bytes -> second line starts at offset 8.
    assert_pos(locals[1].span.start, 8, 2, 1);
    // "local a\nlocal b\n" is 16 bytes -> third line at offset 16.
    assert_pos(locals[2].span.start, 16, 3, 1);

    // The names on each line are at column 7 of their respective lines.
    let names: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Name(_)))
        .collect();
    assert_eq!(names.len(), 3);
    assert_pos(names[0].span.start, 6, 1, 7);
    assert_pos(names[1].span.start, 14, 2, 7);
    assert_pos(names[2].span.start, 22, 3, 7);
}

#[test]
fn token_span_after_blank_lines_tracks_line_number() {
    // Two leading blank lines, then a statement on line 3.
    let src = "\n\nreturn 42";
    let tokens = tokenize_ok(src);
    let ret = find_token(&tokens, |k| matches!(k, TokenKind::Return));
    assert_pos(ret.span.start, 2, 3, 1);
    let num = find_token(&tokens, |k| matches!(k, TokenKind::Number { .. }));
    // "return " on line 3 is 7 chars; the number is at column 8.
    assert_pos(num.span.start, 9, 3, 8);
    assert_slice(num.span, src, "42");
}

#[test]
fn statement_span_covers_exact_source_across_multiple_lines() {
    // The `if` statement spans from `if` through the matching `end`.
    let src = "if x then\n  y()\nend";
    let chunk = parse_ok(src);
    assert_eq!(chunk.block.stmts.len(), 1);
    let stmt = &chunk.block.stmts[0];
    assert!(matches!(stmt.kind, StatKind::If(_)), "expected if stmt");
    // Whole statement covers the entire source string.
    assert_pos(stmt.span.start, 0, 1, 1);
    assert_pos(stmt.span.end, src.len(), 3, 4);
    assert_slice(stmt.span, src, src);
}

// ---------------------------------------------------------------------------
// Node span covers exactly its source (slice via offsets)
// ---------------------------------------------------------------------------

#[test]
fn binary_expr_and_operand_spans_slice_exactly() {
    let src = "local r = 10 + 20";
    let chunk = parse_ok(src);
    let value = first_value_expr(&chunk.block);
    let bin = match &*value.kind {
        ExprKind::Binary(b) => b,
        other => panic!("expected binary expr, got {other:?}"),
    };
    // Whole binary expression "10 + 20".
    assert_slice(value.span, src, "10 + 20");
    // Operands slice to their literals.
    assert_slice(bin.lhs.span, src, "10");
    assert_slice(bin.rhs.span, src, "20");
    // Operator token span covers just the `+`.
    assert_slice(bin.op_span, src, "+");
    // The lhs number value decoded correctly.
    match &*bin.lhs.kind {
        ExprKind::Number { value, raw } => {
            assert_eq!(*value, 10.0);
            assert_eq!(raw, "10");
        }
        other => panic!("expected number lhs, got {other:?}"),
    }
}

#[test]
fn call_expr_spans_slice_exactly() {
    let src = "print(a, b)";
    let stmt = only_stmt(src);
    let call_expr = match stmt.kind {
        StatKind::Call(e) => e,
        other => panic!("expected call statement, got {other:?}"),
    };
    // The whole call expression covers the entire `print(a, b)`.
    assert_slice(call_expr.span, src, "print(a, b)");
    let call = match &*call_expr.kind {
        ExprKind::Call(c) => c,
        other => panic!("expected ExprKind::Call, got {other:?}"),
    };
    // The callee `print`.
    assert_slice(call.func.span, src, "print");
}

#[test]
fn field_and_index_spans_slice_exactly() {
    let src = "local v = tbl.field[key]";
    let chunk = parse_ok(src);
    let value = first_value_expr(&chunk.block);
    // Outermost is the index expression `tbl.field[key]`.
    assert_slice(value.span, src, "tbl.field[key]");
    let index = match &*value.kind {
        ExprKind::Index(i) => i,
        other => panic!("expected index expr, got {other:?}"),
    };
    // Object of the index is `tbl.field`.
    assert_slice(index.object.span, src, "tbl.field");
    // Index key is `key`.
    assert_slice(index.index.span, src, "key");
    let field = match &*index.object.kind {
        ExprKind::Field(f) => f,
        other => panic!("expected field expr inside index, got {other:?}"),
    };
    assert_slice(field.object.span, src, "tbl");
    assert_eq!(field.name.text, "field");
    assert_slice(field.name.span, src, "field");
}

#[test]
fn string_literal_span_includes_quotes() {
    let src = "local s = \"hello\"";
    let chunk = parse_ok(src);
    let value = first_value_expr(&chunk.block);
    match &*value.kind {
        ExprKind::Str(sv) => assert_eq!(sv.value, "hello"),
        other => panic!("expected string literal, got {other:?}"),
    }
    // The span must include the surrounding quote characters.
    assert_slice(value.span, src, "\"hello\"");
}

#[test]
fn name_node_span_matches_identifier_text() {
    let src = "local longname = 1";
    let chunk = parse_ok(src);
    let local = match &chunk.block.stmts[0].kind {
        StatKind::Local(l) => l,
        other => panic!("expected local, got {other:?}"),
    };
    let binding = &local.bindings[0];
    assert_eq!(binding.name.text, "longname");
    assert_slice(binding.name.span, src, "longname");
    assert_pos(binding.name.span.start, 6, 1, 7);
    assert_pos(binding.name.span.end, 14, 1, 15);
}

// ---------------------------------------------------------------------------
// Column counts characters (Unicode scalar values), not bytes
// ---------------------------------------------------------------------------

#[test]
fn column_counts_characters_not_bytes_in_comment() {
    // A line comment containing multi-byte characters precedes a statement on
    // the same... no: comment ends the line. Put the comment on line 1 and the
    // statement on line 2, then verify offset (bytes) vs column (chars).
    // "café" has 4 characters but 5 bytes (é = 2 bytes).
    let src = "-- café\nlocal x = 1";
    let tokens = tokenize_ok(src);
    // Statement begins on line 2 regardless; verify offset accounts for the
    // 2-byte é, while line/column reset correctly.
    let kw = find_token(&tokens, |k| matches!(k, TokenKind::Local));
    // "-- café\n" : '-' '-' ' ' 'c' 'a' 'f' 'é'(2 bytes) '\n'
    //            = 7 chars but 8 bytes for "-- café", + 1 for '\n' = 9 bytes.
    // The keyword on line 2 therefore starts at byte offset 9, line 2, col 1.
    assert_pos(kw.span.start, 9, 2, 1);
}

#[test]
fn column_after_unicode_identifier_chars_counts_scalars() {
    // Identifiers must be ASCII in Luau; multi-byte chars only appear in strings
    // and comments. Use a string literal containing multi-byte characters and
    // verify the token AFTER it has a column counted in characters.
    // "αβγ" = 3 characters, 6 bytes (each Greek letter is 2 bytes in UTF-8).
    let src = "local s = \"αβγ\" local y = 2";
    let tokens = tokenize_ok(src);

    // The string literal token.
    let strtok = find_token(&tokens, |k| matches!(k, TokenKind::Str(_)));
    // `"αβγ"` starts at offset 10 (after "local s = "), column 11.
    assert_pos(strtok.span.start, 10, 1, 11);
    // Bytes: `"` (1) + αβγ (6) + `"` (1) = 8 bytes -> end offset 18.
    assert_eq!(strtok.span.end.offset, 18, "string end byte offset");
    // Columns count characters: `"` + 3 letters + `"` = 5 chars; start col 11
    // -> end col 16.
    assert_eq!(strtok.span.end.column, 16, "string end column (chars)");

    // The second `local` keyword: there is one space after the string.
    // offset = 18 (string end) + 1 (space) = 19; column = 16 + 1 = 17.
    let locals: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Local))
        .collect();
    assert_eq!(locals.len(), 2);
    assert_pos(locals[1].span.start, 19, 1, 17);
}

// ---------------------------------------------------------------------------
// Unicode in a string does not corrupt later spans
// ---------------------------------------------------------------------------

#[test]
fn unicode_in_string_does_not_corrupt_later_token_offsets() {
    // The string holds an emoji (4 UTF-8 bytes, 1 scalar value). The tokens that
    // follow must still have byte-accurate offsets and char-accurate columns.
    let src = "local a = \"😀\"\nlocal b = 5";
    let tokens = tokenize_ok(src);

    // Find both `local` keywords.
    let locals: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Local))
        .collect();
    assert_eq!(locals.len(), 2, "expected two local keywords");

    // First line: `local a = "😀"`
    // offsets: l(0)o c a l space(5) a(6) space(7) =(8) space(9) "(10) 😀(11..15) "(15)
    // The 😀 is 4 bytes (offsets 11..15), then closing quote at 15..16.
    let strtok = find_token(&tokens, |k| matches!(k, TokenKind::Str(_)));
    assert_pos(strtok.span.start, 10, 1, 11);
    assert_eq!(
        strtok.span.end.offset, 16,
        "string end byte offset after emoji"
    );
    // Columns: `"` (col 11) + emoji (1 scalar, col 12) + `"` (col 13) -> end col 14.
    assert_eq!(
        strtok.span.end.column, 14,
        "string end column counts emoji as 1"
    );

    // The newline is at offset 16; line 2 begins at offset 17.
    assert_pos(locals[1].span.start, 17, 2, 1);

    // And the number `5` on line 2 should slice correctly despite the emoji.
    let num = tokens
        .iter()
        .find(|t| matches!(t.kind, TokenKind::Number { .. }))
        .expect("a number token");
    assert_slice(num.span, src, "5");
    assert_pos(num.span.start, 27, 2, 11);
}

#[test]
fn ast_spans_after_unicode_string_slice_exactly() {
    // Verify AST node spans (not just tokens) remain byte-correct after a
    // string with multi-byte content. Decoded string value must be intact.
    let src = "local greeting = \"héllo wörld\"\nreturn greeting";
    let chunk = parse_ok(src);
    assert_eq!(chunk.block.stmts.len(), 2);

    // First statement: local greeting = "héllo wörld"
    let value = first_value_expr(&chunk.block);
    match &*value.kind {
        ExprKind::Str(sv) => assert_eq!(sv.value, "héllo wörld"),
        other => panic!("expected string literal, got {other:?}"),
    }
    assert_slice(value.span, src, "\"héllo wörld\"");

    // Second statement: return greeting -- its span must slice exactly even
    // though it follows multi-byte content on a prior line.
    let ret = &chunk.block.stmts[1];
    match &ret.kind {
        StatKind::Return(r) => {
            assert_eq!(r.exprs.len(), 1);
            match &*r.exprs[0].kind {
                ExprKind::Name(n) => {
                    assert_eq!(n.text, "greeting");
                    assert_slice(n.span, src, "greeting");
                }
                other => panic!("expected name in return, got {other:?}"),
            }
        }
        other => panic!("expected return statement, got {other:?}"),
    }
    assert_slice(ret.span, src, "return greeting");
}

#[test]
fn long_string_multiline_span_tracks_lines_and_offsets() {
    // A long string spanning multiple lines. The token after it must be on the
    // correct line, with offsets accounting for the embedded newlines.
    let src = "local s = [[a\nb]]\nlocal t = 1";
    let tokens = tokenize_ok(src);

    let strtok = find_token(&tokens, |k| matches!(k, TokenKind::Str(_)));
    // `[[a\nb]]` starts at offset 10, line 1, column 11.
    assert_pos(strtok.span.start, 10, 1, 11);
    // The long string contains a newline, so it ends on line 2.
    // "[[a\nb]]" = 7 bytes -> end offset 17. The string occupies line1 col11..
    // through line2 col4 ("b]]").
    assert_eq!(strtok.span.end.offset, 17, "long string end offset");
    assert_eq!(strtok.span.end.line, 2, "long string spans into line 2");

    // The second `local` is on line 3.
    let locals: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Local))
        .collect();
    assert_eq!(locals.len(), 2);
    assert_pos(locals[1].span.start, 18, 3, 1);

    // Verify the decoded long-string value too.
    match &strtok.kind {
        TokenKind::Str(sv) => assert_eq!(sv.value, "a\nb"),
        other => panic!("expected str token, got {other:?}"),
    }
}

#[test]
fn chunk_span_covers_whole_source() {
    let src = "local a = 1\nlocal b = 2\n";
    let chunk = parse_ok(src);
    // The chunk's span should begin at the very start of the file.
    assert_pos(chunk.span.start, 0, 1, 1);
    // And reach at least to the end of the last real token. The last
    // meaningful content ends at offset 23 (the `2`), before the trailing
    // newline. The chunk end offset must be within the source bounds and cover
    // the statements.
    assert!(
        chunk.span.end.offset >= 23,
        "chunk should cover through the last statement, end={:?}",
        chunk.span.end
    );
    assert!(
        chunk.span.end.offset <= src.len(),
        "chunk end offset within source bounds"
    );
}

#[test]
fn nested_paren_expr_spans_slice_exactly() {
    let src = "local v = ((1))";
    let chunk = parse_ok(src);
    let value = first_value_expr(&chunk.block);
    // Outer paren covers `((1))`.
    assert_slice(value.span, src, "((1))");
    let inner = match &*value.kind {
        ExprKind::Paren(e) => e,
        other => panic!("expected outer paren, got {other:?}"),
    };
    // Inner paren covers `(1)`.
    assert_slice(inner.span, src, "(1)");
    let innermost = match &*inner.kind {
        ExprKind::Paren(e) => e,
        other => panic!("expected inner paren, got {other:?}"),
    };
    assert_slice(innermost.span, src, "1");
}

#[test]
fn unary_op_span_and_operand_span() {
    let src = "local n = -x";
    let chunk = parse_ok(src);
    let value = first_value_expr(&chunk.block);
    let unary = match &*value.kind {
        ExprKind::Unary(u) => u,
        other => panic!("expected unary expr, got {other:?}"),
    };
    assert_slice(unary.op_span, src, "-");
    assert_slice(unary.expr.span, src, "x");
    // Whole unary expression `-x`.
    assert_slice(value.span, src, "-x");
}

#[test]
fn crlf_line_endings_increment_line_correctly() {
    // Windows-style CRLF: the lexer should still count one line break and the
    // byte offsets must include the \r.
    let src = "local a = 1\r\nlocal b = 2";
    let tokens = tokenize_ok(src);
    let locals: Vec<&Token> = tokens
        .iter()
        .filter(|t| matches!(t.kind, TokenKind::Local))
        .collect();
    assert_eq!(locals.len(), 2);
    assert_pos(locals[0].span.start, 0, 1, 1);
    // "local a = 1\r\n" is 13 bytes -> second line starts at offset 13, line 2.
    assert_pos(locals[1].span.start, 13, 2, 1);
}
