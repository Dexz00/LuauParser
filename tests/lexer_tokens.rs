//! Integration tests for `luau_parser::tokenize` — the lexer.
//!
//! These tests assert on the *structure and decoded values* of the token
//! stream, not merely that lexing produced no diagnostics. They encode correct
//! Luau lexical behavior per the official grammar (<https://luau.org/grammar>).
//!
//! Categories covered: numbers (int/float/hex/binary/underscore/exponent/`.5`)
//! with decoded `f64` values, quoted strings with every escape, long strings
//! `[[..]]`/`[==[..]==]` with leading-newline drop and `StringStyle::Long`,
//! line/block comments captured in `LexResult.comments`, interpolated-string
//! token sequences, longest-match operators, and contextual keywords lexing as
//! `TokenKind::Name`.

use luau_parser::token::{Comment, StringStyle, StringValue, Token, TokenKind};
use luau_parser::{tokenize, LexResult};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Lex `src` and assert there were no diagnostics, returning the `LexResult`.
fn lex_ok(src: &str) -> LexResult {
    let r = tokenize(src);
    assert!(
        r.diagnostics.is_empty(),
        "expected no lexer diagnostics for {src:?}, got: {:?}",
        r.diagnostics
    );
    r
}

/// The `TokenKind`s of `src`, *including* the trailing `Eof`.
fn kinds(src: &str) -> Vec<TokenKind> {
    lex_ok(src).tokens.into_iter().map(|t| t.kind).collect()
}

/// The `TokenKind`s of `src`, with the trailing `Eof` stripped.
fn kinds_no_eof(src: &str) -> Vec<TokenKind> {
    let mut k = kinds(src);
    let last = k.pop();
    assert_eq!(last, Some(TokenKind::Eof), "stream must end with Eof");
    k
}

/// Lex `src` (must be a single numeric literal + Eof) and return the decoded
/// `f64` value plus the preserved raw lexeme.
fn lex_number(src: &str) -> (f64, String) {
    let toks = lex_ok(src).tokens;
    assert_eq!(
        toks.len(),
        2,
        "expected exactly one number token + Eof for {src:?}: {toks:?}"
    );
    match &toks[0].kind {
        TokenKind::Number { raw, value } => (*value, raw.clone()),
        other => panic!("expected Number for {src:?}, got {other:?}"),
    }
}

/// Lex `src` (must be a single string literal + Eof) and return the decoded
/// string value and its style.
fn lex_string(src: &str) -> (String, StringStyle) {
    let toks = lex_ok(src).tokens;
    assert_eq!(
        toks.len(),
        2,
        "expected exactly one string token + Eof for {src:?}: {toks:?}"
    );
    match &toks[0].kind {
        TokenKind::Str(StringValue { value, style }) => (value.clone(), *style),
        other => panic!("expected Str for {src:?}, got {other:?}"),
    }
}

/// The single token (followed by Eof) of `src`.
fn single_token(src: &str) -> Token {
    let mut toks = lex_ok(src).tokens;
    assert_eq!(
        toks.len(),
        2,
        "expected one token + Eof for {src:?}: {toks:?}"
    );
    assert_eq!(toks[1].kind, TokenKind::Eof);
    toks.swap_remove(0)
}

// ---------------------------------------------------------------------------
// Numbers — decimal, integer & float
// ---------------------------------------------------------------------------

#[test]
fn integer_literal_value_and_raw() {
    let (v, raw) = lex_number("42");
    assert_eq!(v, 42.0);
    assert_eq!(raw, "42");
}

#[test]
fn zero_literal() {
    let (v, raw) = lex_number("0");
    assert_eq!(v, 0.0);
    assert_eq!(raw, "0");
}

#[test]
fn float_literal_value() {
    let (v, raw) = lex_number("123.456");
    assert_eq!(v, 123.456);
    assert_eq!(raw, "123.456");
}

#[test]
fn float_trailing_dot() {
    // `1.` is a valid Lua float meaning 1.0.
    let (v, raw) = lex_number("1.");
    assert_eq!(v, 1.0);
    assert_eq!(raw, "1.");
}

#[test]
fn float_leading_dot_point_five() {
    // `.5` is a valid float (0.5). Dispatch routes `.` + digit to lex_number.
    let (v, raw) = lex_number(".5");
    assert_eq!(v, 0.5);
    assert_eq!(raw, ".5");
}

#[test]
fn bare_dot_is_not_a_number() {
    // A `.` NOT followed by a digit is the Dot operator, never a number.
    assert_eq!(kinds_no_eof("."), vec![TokenKind::Dot]);
}

// ---------------------------------------------------------------------------
// Numbers — hex
// ---------------------------------------------------------------------------

#[test]
fn hex_literal_uppercase_digits() {
    let (v, raw) = lex_number("0xFF");
    assert_eq!(v, 255.0);
    assert_eq!(raw, "0xFF");
}

#[test]
fn hex_literal_lowercase() {
    let (v, _) = lex_number("0xff");
    assert_eq!(v, 255.0);
}

#[test]
fn hex_literal_capital_x_prefix() {
    // `0X` (capital X) is an accepted hex prefix.
    let (v, raw) = lex_number("0XdeadBEEF");
    assert_eq!(v, 0xDEADBEEFu64 as f64);
    assert_eq!(raw, "0XdeadBEEF");
}

#[test]
fn hex_large_value() {
    let (v, _) = lex_number("0x100000000");
    assert_eq!(v, 4294967296.0);
}

// ---------------------------------------------------------------------------
// Numbers — binary
// ---------------------------------------------------------------------------

#[test]
fn binary_literal_value() {
    let (v, raw) = lex_number("0b1010");
    assert_eq!(v, 10.0);
    assert_eq!(raw, "0b1010");
}

#[test]
fn binary_literal_capital_b() {
    let (v, _) = lex_number("0B1111");
    assert_eq!(v, 15.0);
}

#[test]
fn binary_all_ones_byte() {
    let (v, _) = lex_number("0b11111111");
    assert_eq!(v, 255.0);
}

// ---------------------------------------------------------------------------
// Numbers — underscores as digit separators
// ---------------------------------------------------------------------------

#[test]
fn underscore_separator_decimal() {
    let (v, raw) = lex_number("1_000");
    assert_eq!(v, 1000.0);
    // The raw lexeme PRESERVES the underscore separators.
    assert_eq!(raw, "1_000");
}

#[test]
fn underscore_separator_large() {
    let (v, raw) = lex_number("1_000_000");
    assert_eq!(v, 1_000_000.0);
    assert_eq!(raw, "1_000_000");
}

#[test]
fn underscore_separator_hex() {
    let (v, raw) = lex_number("0xFF_FF");
    assert_eq!(v, 65535.0);
    assert_eq!(raw, "0xFF_FF");
}

#[test]
fn underscore_separator_binary() {
    let (v, _) = lex_number("0b1010_1010");
    assert_eq!(v, 170.0);
}

#[test]
fn underscore_in_float() {
    let (v, _) = lex_number("3_000.5");
    assert_eq!(v, 3000.5);
}

// ---------------------------------------------------------------------------
// Numbers — exponents
// ---------------------------------------------------------------------------

#[test]
fn exponent_negative() {
    let (v, raw) = lex_number("1.5e-3");
    assert_eq!(v, 0.0015);
    assert_eq!(raw, "1.5e-3");
}

#[test]
fn exponent_positive_sign() {
    let (v, _) = lex_number("2e+3");
    assert_eq!(v, 2000.0);
}

#[test]
fn exponent_no_sign() {
    let (v, _) = lex_number("1e3");
    assert_eq!(v, 1000.0);
}

#[test]
fn exponent_capital_e() {
    let (v, _) = lex_number("1.5E2");
    assert_eq!(v, 150.0);
}

#[test]
fn exponent_on_integer_part_only() {
    let (v, _) = lex_number("5e0");
    assert_eq!(v, 5.0);
}

// ---------------------------------------------------------------------------
// Quoted strings — basic + style
// ---------------------------------------------------------------------------

#[test]
fn double_quoted_string_style_and_value() {
    let (v, style) = lex_string("\"hello\"");
    assert_eq!(v, "hello");
    assert_eq!(style, StringStyle::Double);
}

#[test]
fn single_quoted_string_style_and_value() {
    let (v, style) = lex_string("'world'");
    assert_eq!(v, "world");
    assert_eq!(style, StringStyle::Single);
}

#[test]
fn empty_string() {
    let (v, style) = lex_string("\"\"");
    assert_eq!(v, "");
    assert_eq!(style, StringStyle::Double);
}

#[test]
fn single_quote_can_hold_double_quote_unescaped() {
    let (v, _) = lex_string("'a\"b'");
    assert_eq!(v, "a\"b");
}

// ---------------------------------------------------------------------------
// Quoted strings — escapes
// ---------------------------------------------------------------------------

#[test]
fn escape_simple_control_chars() {
    let (v, _) = lex_string("\"\\n\\t\\r\"");
    assert_eq!(v, "\n\t\r");
}

#[test]
fn escape_audible_bell_backspace_formfeed_vtab() {
    let (v, _) = lex_string("\"\\a\\b\\f\\v\"");
    assert_eq!(v, "\u{0007}\u{0008}\u{000C}\u{000B}");
}

#[test]
fn escape_backslash_and_quotes() {
    let (v, _) = lex_string("\"\\\\ \\\" \\'\"");
    assert_eq!(v, "\\ \" '");
}

#[test]
fn escape_hex_x_byte() {
    // \x41 == 'A', \x7A == 'z'.
    let (v, _) = lex_string("\"\\x41\\x7A\"");
    assert_eq!(v, "Az");
}

#[test]
fn escape_hex_lower_and_upper_digits() {
    let (v, _) = lex_string("\"\\xab\\xCD\"");
    // \xab -> char::from(0xAB) = U+00AB, \xCD -> U+00CD.
    assert_eq!(v, "\u{00AB}\u{00CD}");
}

#[test]
fn escape_unicode_braces() {
    // \u{48}\u{49} == "HI"; \u{1F600} is an emoji codepoint.
    let (v, _) = lex_string("\"\\u{48}\\u{49}\\u{1F600}\"");
    assert_eq!(v, "HI\u{1F600}");
}

#[test]
fn escape_decimal_ddd() {
    // \65 == 'A', \66 == 'B', \67 == 'C' (1-3 decimal digits).
    let (v, _) = lex_string("\"\\65\\66\\67\"");
    assert_eq!(v, "ABC");
}

#[test]
fn escape_decimal_one_and_two_digits() {
    // \9 is a tab (decimal 9), \10 is newline.
    let (v, _) = lex_string("\"\\9\\10\"");
    assert_eq!(v, "\t\n");
}

#[test]
fn escape_decimal_max_255() {
    // \255 -> char::from(255) = U+00FF.
    let (v, _) = lex_string("\"\\255\"");
    assert_eq!(v, "\u{00FF}");
}

#[test]
fn escape_z_skips_whitespace() {
    // `\z` skips all following whitespace including newlines.
    let src = "\"a\\z   \n\t  b\"";
    let (v, _) = lex_string(src);
    assert_eq!(v, "ab");
}

#[test]
fn escape_line_continuation_backslash_newline() {
    // A backslash directly before a newline yields a literal '\n' in the value.
    let src = "\"line1\\\nline2\"";
    let (v, _) = lex_string(src);
    assert_eq!(v, "line1\nline2");
}

#[test]
fn escape_combination_round_trip() {
    let (v, style) = lex_string("\"tab=\\t nl=\\n hex=\\x21 dec=\\33 u=\\u{2764}\"");
    assert_eq!(v, "tab=\t nl=\n hex=! dec=! u=\u{2764}");
    assert_eq!(style, StringStyle::Double);
}

// ---------------------------------------------------------------------------
// Long strings  [[ ... ]] / [==[ ... ]==]
// ---------------------------------------------------------------------------

#[test]
fn long_string_level_zero() {
    let (v, style) = lex_string("[[hello]]");
    assert_eq!(v, "hello");
    assert_eq!(style, StringStyle::Long(0));
}

#[test]
fn long_string_level_two() {
    let (v, style) = lex_string("[==[hello]==]");
    assert_eq!(v, "hello");
    assert_eq!(style, StringStyle::Long(2));
}

#[test]
fn long_string_no_escape_processing() {
    // Long strings do NOT process escapes: `\n` stays as backslash-n.
    let (v, style) = lex_string("[[a\\n\\tb]]");
    assert_eq!(v, "a\\n\\tb");
    assert_eq!(style, StringStyle::Long(0));
}

#[test]
fn long_string_drops_single_leading_newline() {
    // Per Lua rules, a long string drops a single leading newline right after
    // the opening bracket.
    let (v, _) = lex_string("[[\nhello]]");
    assert_eq!(v, "hello");
}

#[test]
fn long_string_drops_only_one_leading_newline() {
    // Only ONE leading newline is dropped; a second is preserved.
    let (v, _) = lex_string("[[\n\nhello]]");
    assert_eq!(v, "\nhello");
}

#[test]
fn long_string_leading_crlf_dropped_as_one() {
    let (v, _) = lex_string("[[\r\nhello]]");
    assert_eq!(v, "hello");
}

#[test]
fn long_string_can_contain_lower_level_close_brackets() {
    // Inside a level-2 long string, `]]` (level 0 close) is just content.
    let (v, style) = lex_string("[==[contains ]] inside]==]");
    assert_eq!(v, "contains ]] inside");
    assert_eq!(style, StringStyle::Long(2));
}

#[test]
fn long_string_preserves_interior_newlines() {
    let (v, _) = lex_string("[[a\nb\nc]]");
    assert_eq!(v, "a\nb\nc");
}

// ---------------------------------------------------------------------------
// Comments captured in LexResult.comments
// ---------------------------------------------------------------------------

#[test]
fn line_comment_text_without_delimiter() {
    let r = lex_ok("-- hello world\n");
    assert_eq!(r.comments.len(), 1);
    let c: &Comment = &r.comments[0];
    // Text excludes the leading `--`.
    assert_eq!(c.text, " hello world");
    assert!(!c.is_block, "line comment must have is_block == false");
    // A line comment is not part of the token stream: only Eof remains.
    assert_eq!(
        r.tokens.iter().map(|t| &t.kind).collect::<Vec<_>>(),
        vec![&TokenKind::Eof]
    );
}

#[test]
fn line_comment_at_eof_no_newline() {
    let r = lex_ok("-- trailing");
    assert_eq!(r.comments.len(), 1);
    assert_eq!(r.comments[0].text, " trailing");
    assert!(!r.comments[0].is_block);
}

#[test]
fn block_comment_text_and_flag() {
    let r = lex_ok("--[[ a block ]]");
    assert_eq!(r.comments.len(), 1);
    let c = &r.comments[0];
    // Text excludes the `--[[` opener and `]]` closer.
    assert_eq!(c.text, " a block ");
    assert!(c.is_block, "block comment must have is_block == true");
}

#[test]
fn block_comment_with_level() {
    let r = lex_ok("--[==[ x ]] still ]==]");
    assert_eq!(r.comments.len(), 1);
    let c = &r.comments[0];
    assert_eq!(c.text, " x ]] still ");
    assert!(c.is_block);
}

#[test]
fn block_comment_multiline() {
    let r = lex_ok("--[[\nline a\nline b\n]]");
    assert_eq!(r.comments.len(), 1);
    // Leading newline after opener is dropped, like long strings.
    assert_eq!(r.comments[0].text, "line a\nline b\n");
    assert!(r.comments[0].is_block);
}

#[test]
fn comments_do_not_appear_in_token_stream() {
    let r = lex_ok("local x -- a comment\n= 1");
    // Comment captured separately.
    assert_eq!(r.comments.len(), 1);
    let token_kinds: Vec<&TokenKind> = r.tokens.iter().map(|t| &t.kind).collect();
    assert_eq!(
        token_kinds,
        vec![
            &TokenKind::Local,
            &TokenKind::Name("x".to_string()),
            &TokenKind::Assign,
            &TokenKind::Number {
                raw: "1".to_string(),
                value: 1.0
            },
            &TokenKind::Eof,
        ]
    );
}

#[test]
fn multiple_comments_in_source_order() {
    let r = lex_ok("-- first\n--[[ second ]]\n-- third");
    assert_eq!(r.comments.len(), 3);
    assert_eq!(r.comments[0].text, " first");
    assert!(!r.comments[0].is_block);
    assert_eq!(r.comments[1].text, " second ");
    assert!(r.comments[1].is_block);
    assert_eq!(r.comments[2].text, " third");
    assert!(!r.comments[2].is_block);
}

// ---------------------------------------------------------------------------
// Interpolated (backtick) strings
// ---------------------------------------------------------------------------

#[test]
fn interp_simple_no_holes() {
    // A backtick string with no `{}` lexes to a single InterpSimple.
    assert_eq!(
        kinds_no_eof("`hello`"),
        vec![TokenKind::InterpSimple("hello".to_string())]
    );
}

#[test]
fn interp_simple_empty() {
    assert_eq!(
        kinds_no_eof("``"),
        vec![TokenKind::InterpSimple(String::new())]
    );
}

#[test]
fn interp_one_hole_begin_end() {
    // `a {x} b` -> InterpBegin("a ") Name("x") InterpEnd(" b")
    assert_eq!(
        kinds_no_eof("`a {x} b`"),
        vec![
            TokenKind::InterpBegin("a ".to_string()),
            TokenKind::Name("x".to_string()),
            TokenKind::InterpEnd(" b".to_string()),
        ]
    );
}

#[test]
fn interp_two_holes_begin_mid_end() {
    // `a {x} b {y} c` -> Begin Name Mid Name End
    assert_eq!(
        kinds_no_eof("`a {x} b {y} c`"),
        vec![
            TokenKind::InterpBegin("a ".to_string()),
            TokenKind::Name("x".to_string()),
            TokenKind::InterpMid(" b ".to_string()),
            TokenKind::Name("y".to_string()),
            TokenKind::InterpEnd(" c".to_string()),
        ]
    );
}

#[test]
fn interp_hole_at_start() {
    // `{x}!` -> InterpBegin("") Name("x") InterpEnd("!")
    assert_eq!(
        kinds_no_eof("`{x}!`"),
        vec![
            TokenKind::InterpBegin(String::new()),
            TokenKind::Name("x".to_string()),
            TokenKind::InterpEnd("!".to_string()),
        ]
    );
}

#[test]
fn interp_hole_with_expression_tokens() {
    // The hole contains a full expression: `1 + 2`.
    assert_eq!(
        kinds_no_eof("`={1 + 2}`"),
        vec![
            TokenKind::InterpBegin("=".to_string()),
            TokenKind::Number {
                raw: "1".to_string(),
                value: 1.0
            },
            TokenKind::Plus,
            TokenKind::Number {
                raw: "2".to_string(),
                value: 2.0
            },
            TokenKind::InterpEnd(String::new()),
        ]
    );
}

#[test]
fn interp_escaped_brace_is_literal_not_hole() {
    // `\{` is a literal `{`, so this is a simple string with no hole.
    assert_eq!(
        kinds_no_eof("`a\\{b`"),
        vec![TokenKind::InterpSimple("a{b".to_string())]
    );
}

#[test]
fn interp_processes_escapes_in_literal_parts() {
    // Backtick strings process the same escapes as quoted strings.
    assert_eq!(
        kinds_no_eof("`tab\\tend`"),
        vec![TokenKind::InterpSimple("tab\tend".to_string())]
    );
}

#[test]
fn interp_nested_table_in_hole() {
    // A `{` for a table constructor inside a hole must NOT prematurely close the
    // interpolation: the brace stack distinguishes them.
    let k = kinds_no_eof("`{ {a = 1} }`");
    assert_eq!(
        k,
        vec![
            TokenKind::InterpBegin(String::new()),
            TokenKind::LBrace,
            TokenKind::Name("a".to_string()),
            TokenKind::Assign,
            TokenKind::Number {
                raw: "1".to_string(),
                value: 1.0
            },
            TokenKind::RBrace,
            TokenKind::InterpEnd(String::new()),
        ]
    );
}

// ---------------------------------------------------------------------------
// Longest-match operators
// ---------------------------------------------------------------------------

#[test]
fn dots_longest_match() {
    assert_eq!(kinds_no_eof("."), vec![TokenKind::Dot]);
    assert_eq!(kinds_no_eof(".."), vec![TokenKind::DotDot]);
    assert_eq!(kinds_no_eof("..."), vec![TokenKind::Ellipsis]);
    assert_eq!(kinds_no_eof("..="), vec![TokenKind::DotDotEq]);
}

#[test]
fn colon_longest_match() {
    assert_eq!(kinds_no_eof(":"), vec![TokenKind::Colon]);
    assert_eq!(kinds_no_eof("::"), vec![TokenKind::ColonColon]);
}

#[test]
fn minus_longest_match() {
    // `-` alone is Minus; `-=` MinusEq; `->` Arrow. (`--` is a comment.)
    assert_eq!(kinds_no_eof("-"), vec![TokenKind::Minus]);
    assert_eq!(kinds_no_eof("-="), vec![TokenKind::MinusEq]);
    assert_eq!(kinds_no_eof("->"), vec![TokenKind::Arrow]);
}

#[test]
fn double_dash_is_comment_not_two_minus() {
    // `--` begins a comment; it must NOT lex as two Minus tokens.
    let r = lex_ok("--x");
    assert_eq!(r.comments.len(), 1);
    assert_eq!(
        r.tokens.iter().map(|t| &t.kind).collect::<Vec<_>>(),
        vec![&TokenKind::Eof]
    );
}

#[test]
fn slash_longest_match() {
    assert_eq!(kinds_no_eof("/"), vec![TokenKind::Slash]);
    assert_eq!(kinds_no_eof("//"), vec![TokenKind::SlashSlash]);
    assert_eq!(kinds_no_eof("/="), vec![TokenKind::SlashEq]);
    assert_eq!(kinds_no_eof("//="), vec![TokenKind::SlashSlashEq]);
}

#[test]
fn comparison_longest_match() {
    assert_eq!(kinds_no_eof("<"), vec![TokenKind::Lt]);
    assert_eq!(kinds_no_eof("<="), vec![TokenKind::Le]);
    assert_eq!(kinds_no_eof(">"), vec![TokenKind::Gt]);
    assert_eq!(kinds_no_eof(">="), vec![TokenKind::Ge]);
}

#[test]
fn eq_and_ne_longest_match() {
    assert_eq!(kinds_no_eof("="), vec![TokenKind::Assign]);
    assert_eq!(kinds_no_eof("=="), vec![TokenKind::EqEq]);
    assert_eq!(kinds_no_eof("~="), vec![TokenKind::TildeEq]);
}

#[test]
fn compound_assign_operators() {
    assert_eq!(kinds_no_eof("+="), vec![TokenKind::PlusEq]);
    assert_eq!(kinds_no_eof("*="), vec![TokenKind::StarEq]);
    assert_eq!(kinds_no_eof("%="), vec![TokenKind::PercentEq]);
    assert_eq!(kinds_no_eof("^="), vec![TokenKind::CaretEq]);
}

#[test]
fn arithmetic_and_misc_single_char_operators() {
    assert_eq!(
        kinds_no_eof("+ * % ^ # & |"),
        vec![
            TokenKind::Plus,
            TokenKind::Star,
            TokenKind::Percent,
            TokenKind::Caret,
            TokenKind::Hash,
            TokenKind::Amp,
            TokenKind::Pipe,
        ]
    );
}

#[test]
fn brackets_braces_parens_punct() {
    assert_eq!(
        kinds_no_eof("(){};,?@"),
        vec![
            TokenKind::LParen,
            TokenKind::RParen,
            TokenKind::LBrace,
            TokenKind::RBrace,
            TokenKind::Semicolon,
            TokenKind::Comma,
            TokenKind::Question,
            TokenKind::At,
        ]
    );
}

#[test]
fn adjacent_operators_no_space() {
    // `a..b` must be one DotDot, not Dot Dot.  `1..2` likewise.
    assert_eq!(
        kinds_no_eof("a..b"),
        vec![
            TokenKind::Name("a".to_string()),
            TokenKind::DotDot,
            TokenKind::Name("b".to_string()),
        ]
    );
}

#[test]
fn single_left_bracket_is_lbracket_not_long_string() {
    // `[x]` — a bare `[` not followed by `=`*`[` is LBracket.
    assert_eq!(
        kinds_no_eof("[x]"),
        vec![
            TokenKind::LBracket,
            TokenKind::Name("x".to_string()),
            TokenKind::RBracket,
        ]
    );
}

// ---------------------------------------------------------------------------
// Contextual keywords lex as Name (NOT reserved keyword tokens)
// ---------------------------------------------------------------------------

#[test]
fn contextual_keywords_are_names() {
    for word in [
        "type", "continue", "export", "typeof", "read", "write", "const",
    ] {
        let toks = lex_ok(word).tokens;
        assert_eq!(
            toks[0].kind,
            TokenKind::Name(word.to_string()),
            "contextual keyword `{word}` must lex as Name, got {:?}",
            toks[0].kind
        );
    }
}

#[test]
fn reserved_keywords_are_keyword_tokens() {
    // Sanity contrast: real reserved words DO get dedicated tokens.
    assert_eq!(kinds_no_eof("local"), vec![TokenKind::Local]);
    assert_eq!(kinds_no_eof("function"), vec![TokenKind::Function]);
    assert_eq!(kinds_no_eof("and"), vec![TokenKind::And]);
    assert_eq!(kinds_no_eof("nil"), vec![TokenKind::Nil]);
    assert_eq!(kinds_no_eof("true"), vec![TokenKind::True]);
    assert_eq!(kinds_no_eof("false"), vec![TokenKind::False]);
}

#[test]
fn contextual_keyword_used_as_local_name() {
    // `local type = 5` is legal Luau: `type` here is an identifier.
    assert_eq!(
        kinds_no_eof("local type = 5"),
        vec![
            TokenKind::Local,
            TokenKind::Name("type".to_string()),
            TokenKind::Assign,
            TokenKind::Number {
                raw: "5".to_string(),
                value: 5.0
            },
        ]
    );
}

#[test]
fn names_with_digits_and_underscores() {
    assert_eq!(
        kinds_no_eof("_x9 abc_123 _"),
        vec![
            TokenKind::Name("_x9".to_string()),
            TokenKind::Name("abc_123".to_string()),
            TokenKind::Name("_".to_string()),
        ]
    );
}

// ---------------------------------------------------------------------------
// End-of-stream & spans
// ---------------------------------------------------------------------------

#[test]
fn empty_source_yields_only_eof() {
    let toks = lex_ok("").tokens;
    assert_eq!(toks.len(), 1);
    assert_eq!(toks[0].kind, TokenKind::Eof);
    // Eof is a zero-width span at offset 0.
    assert_eq!(toks[0].span.start.offset, 0);
    assert_eq!(toks[0].span.end.offset, 0);
    assert!(toks[0].span.is_empty());
}

#[test]
fn whitespace_only_yields_only_eof() {
    let toks = lex_ok("   \t\n  ").tokens;
    assert_eq!(toks.len(), 1);
    assert_eq!(toks[0].kind, TokenKind::Eof);
}

#[test]
fn stream_always_ends_with_eof() {
    for src in ["x", "1 + 2", "local a = `b`", "[[long]]", "-- c"] {
        let toks = lex_ok(src).tokens;
        assert_eq!(
            toks.last().map(|t| &t.kind),
            Some(&TokenKind::Eof),
            "stream for {src:?} must end with Eof"
        );
    }
}

#[test]
fn token_span_covers_lexeme_offsets() {
    // `  hello` — the Name token spans bytes 2..7.
    let tok = single_token("  hello");
    assert_eq!(tok.kind, TokenKind::Name("hello".to_string()));
    assert_eq!(tok.span.start.offset, 2);
    assert_eq!(tok.span.end.offset, 7);
    assert_eq!(tok.span.start.column, 3, "1-based column after 2 spaces");
    assert_eq!(tok.span.start.line, 1);
}

#[test]
fn span_line_tracking_across_newlines() {
    // The number on line 3 should report line 3.
    let r = lex_ok("\n\n42");
    let num = r
        .tokens
        .iter()
        .find(|t| matches!(t.kind, TokenKind::Number { .. }))
        .unwrap();
    assert_eq!(num.span.start.line, 3);
    assert_eq!(num.span.start.column, 1);
}

#[test]
fn number_token_span_length() {
    // `1_000` occupies 5 bytes.
    let tok = single_token("1_000");
    assert_eq!(tok.span.len(), 5);
    assert_eq!(tok.span.start.offset, 0);
    assert_eq!(tok.span.end.offset, 5);
}

#[test]
fn string_token_span_includes_quotes() {
    // `"hi"` spans all 4 bytes including the quotes.
    let tok = single_token("\"hi\"");
    assert_eq!(tok.span.start.offset, 0);
    assert_eq!(tok.span.end.offset, 4);
}

// ---------------------------------------------------------------------------
// A realistic mixed snippet
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Malformed numbers — empty hex/binary prefixes & digitless exponents
// ---------------------------------------------------------------------------

/// Assert that lexing `src` produced at least one diagnostic.
fn assert_has_diagnostic(src: &str) {
    let r = tokenize(src);
    assert!(
        !r.diagnostics.is_empty(),
        "expected a lexer diagnostic for {src:?}, got none; tokens: {:?}",
        r.tokens
    );
}

/// Assert that lexing `src` produced no diagnostics.
fn assert_no_diagnostic(src: &str) {
    let r = tokenize(src);
    assert!(
        r.diagnostics.is_empty(),
        "expected no lexer diagnostics for {src:?}, got: {:?}",
        r.diagnostics
    );
}

#[test]
fn empty_hex_prefix_is_malformed() {
    // `0x` with no following hex digit must be diagnosed (not silent 0.0).
    assert_has_diagnostic("0x");
    assert_has_diagnostic("0X");
    // A best-effort Number token is still produced spanning what was consumed.
    let r = tokenize("0x");
    assert!(
        r.tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Number { .. })),
        "expected a best-effort Number token for `0x`: {:?}",
        r.tokens
    );
}

#[test]
fn hex_immediately_followed_by_non_hex_is_malformed() {
    // `0x` then a non-hex char (e.g. `g`) is malformed.
    assert_has_diagnostic("0xg");
    // `0x1p4` — Luau has NO hex-float support; the trailing `p` makes it malformed.
    assert_has_diagnostic("0x1p4");
}

#[test]
fn empty_binary_prefix_is_malformed() {
    // `0b` / `0B` with no following binary digit must be diagnosed.
    assert_has_diagnostic("0b");
    assert_has_diagnostic("0B");
    let r = tokenize("0b");
    assert!(
        r.tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Number { .. })),
        "expected a best-effort Number token for `0b`: {:?}",
        r.tokens
    );
}

#[test]
fn binary_with_non_binary_digit_is_malformed() {
    // `0b2` — `2` is not a binary digit.
    assert_has_diagnostic("0b2");
}

#[test]
fn digitless_exponent_is_malformed() {
    // An exponent marker with no following digits is malformed.
    assert_has_diagnostic("1e");
    assert_has_diagnostic("1E");
    assert_has_diagnostic("1e+");
    assert_has_diagnostic("1e-");
    assert_has_diagnostic("1.5e");
    // Best-effort Number token still emitted.
    let r = tokenize("1e");
    assert!(
        r.tokens
            .iter()
            .any(|t| matches!(t.kind, TokenKind::Number { .. })),
        "expected a best-effort Number token for `1e`: {:?}",
        r.tokens
    );
}

#[test]
fn well_formed_exponents_have_no_diagnostic() {
    // Sanity: valid exponents must NOT regress into diagnostics.
    for src in ["1e3", "1e+3", "1e-3", "1.5e2", "2E10", "5e0"] {
        assert_no_diagnostic(src);
    }
}

#[test]
fn well_formed_hex_and_binary_have_no_diagnostic() {
    for src in ["0xFF", "0X1", "0b1010", "0B1", "0x0", "0b0"] {
        assert_no_diagnostic(src);
    }
}

// ---------------------------------------------------------------------------
// `\{` escape — valid only inside backtick interpolated strings
// ---------------------------------------------------------------------------

#[test]
fn brace_escape_in_quoted_string_is_unknown_escape() {
    // `\{` in an ordinary double-quoted string is an UNKNOWN escape and must
    // produce a diagnostic.
    assert_has_diagnostic("\"\\{\"");
    // Same for single-quoted strings.
    assert_has_diagnostic("'\\{'");
}

#[test]
fn brace_escape_in_backtick_string_is_valid() {
    // `\{` inside a backtick interpolated string is valid: it decodes to a
    // literal `{` with no diagnostic.
    assert_no_diagnostic("`\\{`");
    // And it decodes to a literal brace, not an interpolation hole.
    assert_eq!(
        kinds_no_eof("`\\{`"),
        vec![TokenKind::InterpSimple("{".to_string())]
    );
}

#[test]
fn mixed_snippet_token_sequence() {
    let r = lex_ok("local x = 0xFF + 1_000 // 3");
    let kinds: Vec<&TokenKind> = r.tokens.iter().map(|t| &t.kind).collect();
    assert_eq!(
        kinds,
        vec![
            &TokenKind::Local,
            &TokenKind::Name("x".to_string()),
            &TokenKind::Assign,
            &TokenKind::Number {
                raw: "0xFF".to_string(),
                value: 255.0
            },
            &TokenKind::Plus,
            &TokenKind::Number {
                raw: "1_000".to_string(),
                value: 1000.0
            },
            &TokenKind::SlashSlash,
            &TokenKind::Number {
                raw: "3".to_string(),
                value: 3.0
            },
            &TokenKind::Eof,
        ]
    );
}
