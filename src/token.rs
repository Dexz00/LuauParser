//! Tokens produced by the [`crate::lexer::Lexer`].
//!
//! A [`Token`] is a [`TokenKind`] plus the [`Span`] it covers. Value-bearing
//! tokens (names, numbers, strings, interpolated-string fragments) own their
//! decoded payload so the parser never has to re-slice the source.
//!
//! ## Reserved vs. contextual keywords
//!
//! Only the Lua 5.1 reserved words are lexed as dedicated keyword tokens (see
//! [`TokenKind::keyword_from_str`]). Luau's *contextual* keywords — `type`,
//! `export`, `continue`, `typeof`, `read`, `write`, `const` — are lexed as
//! [`TokenKind::Name`] and recognized by the parser based on position, because
//! they remain usable as ordinary identifiers (`local type = 5` is legal Luau).

use crate::position::Span;
use std::fmt;

/// How a string literal was written in source. Long-string variants remember
/// their bracket level (the number of `=` signs, e.g. `[==[` is level 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StringStyle {
    /// `'single quoted'`
    Single,
    /// `"double quoted"`
    Double,
    /// `[[ long ]]` / `[==[ long ]==]`; payload is the bracket level.
    Long(usize),
}

/// A decoded string literal: the *cooked* value (escapes resolved) plus the
/// style it was written in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StringValue {
    /// The decoded contents (escape sequences already resolved). Stored as a
    /// `String`; Luau strings are byte strings, but the common case is UTF-8
    /// and escapes like `\xFF` are emitted as their byte mapped through
    /// `char::from(u8)`.
    pub value: String,
    pub style: StringStyle,
}

/// The lexical category of a [`Token`].
#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    // ---- literals & identifiers -------------------------------------------
    /// An identifier or contextual keyword. Payload is the raw text.
    Name(String),
    /// A numeric literal. Payload is `(raw_lexeme, decoded_value)`. The raw
    /// lexeme preserves `_` separators and the original base; the value is the
    /// IEEE-754 double Luau would use.
    Number {
        raw: String,
        value: f64,
    },
    /// A quoted or long string literal (NOT a backtick/interpolated string).
    Str(StringValue),

    // ---- interpolated strings ---------------------------------------------
    // A backtick string `a {x} b {y} c` lexes to:
    //   InterpBegin("a ")  <expr x>  InterpMid(" b ")  <expr y>  InterpEnd(" c")
    // A backtick string with no `{}` lexes to a single InterpSimple.
    /// Leading fragment of an interpolated string, ending right before `{`.
    InterpBegin(String),
    /// Middle fragment of an interpolated string, between `}` and the next `{`.
    InterpMid(String),
    /// Trailing fragment of an interpolated string, after the last `}`.
    InterpEnd(String),
    /// A complete backtick string that contained no interpolation.
    InterpSimple(String),

    // ---- reserved keywords (Lua 5.1 set) ----------------------------------
    And,
    Break,
    Do,
    Else,
    Elseif,
    End,
    False,
    For,
    Function,
    If,
    In,
    Local,
    Nil,
    Not,
    Or,
    Repeat,
    Return,
    Then,
    True,
    Until,
    While,

    // ---- symbols / operators ----------------------------------------------
    Plus,       // +
    Minus,      // -
    Star,       // *
    Slash,      // /
    SlashSlash, // //
    Percent,    // %
    Caret,      // ^
    Hash,       // #
    Amp,        // &
    Pipe,       // |
    Tilde,      // ~  (only ever appears as part of ~=, kept for diagnostics)
    EqEq,       // ==
    TildeEq,    // ~=
    Lt,         // <
    Le,         // <=
    Gt,         // >
    Ge,         // >=
    Assign,     // =
    LParen,     // (
    RParen,     // )
    LBrace,     // {
    RBrace,     // }
    LBracket,   // [
    RBracket,   // ]
    Semicolon,  // ;
    Colon,      // :
    ColonColon, // ::
    Comma,      // ,
    Dot,        // .
    DotDot,     // ..
    Ellipsis,   // ...
    Arrow,      // ->
    Question,   // ?
    At,         // @

    // ---- compound assignment ----------------------------------------------
    PlusEq,       // +=
    MinusEq,      // -=
    StarEq,       // *=
    SlashEq,      // /=
    SlashSlashEq, // //=
    PercentEq,    // %=
    CaretEq,      // ^=
    DotDotEq,     // ..=

    /// End of input. Always the final token.
    Eof,
}

impl TokenKind {
    /// Map an identifier to its reserved-keyword token, if it is one.
    ///
    /// Only the Lua 5.1 reserved words are returned. Contextual keywords
    /// (`type`, `continue`, ...) are intentionally absent — they stay
    /// [`TokenKind::Name`].
    pub fn keyword_from_str(s: &str) -> Option<TokenKind> {
        Some(match s {
            "and" => TokenKind::And,
            "break" => TokenKind::Break,
            "do" => TokenKind::Do,
            "else" => TokenKind::Else,
            "elseif" => TokenKind::Elseif,
            "end" => TokenKind::End,
            "false" => TokenKind::False,
            "for" => TokenKind::For,
            "function" => TokenKind::Function,
            "if" => TokenKind::If,
            "in" => TokenKind::In,
            "local" => TokenKind::Local,
            "nil" => TokenKind::Nil,
            "not" => TokenKind::Not,
            "or" => TokenKind::Or,
            "repeat" => TokenKind::Repeat,
            "return" => TokenKind::Return,
            "then" => TokenKind::Then,
            "true" => TokenKind::True,
            "until" => TokenKind::Until,
            "while" => TokenKind::While,
            _ => return None,
        })
    }

    /// A short, human-readable description used in diagnostics
    /// (e.g. "`end`", "identifier", "`->`").
    pub fn describe(&self) -> &'static str {
        match self {
            TokenKind::Name(_) => "identifier",
            TokenKind::Number { .. } => "number",
            TokenKind::Str(_) => "string",
            TokenKind::InterpBegin(_)
            | TokenKind::InterpMid(_)
            | TokenKind::InterpEnd(_)
            | TokenKind::InterpSimple(_) => "interpolated string",
            TokenKind::And => "`and`",
            TokenKind::Break => "`break`",
            TokenKind::Do => "`do`",
            TokenKind::Else => "`else`",
            TokenKind::Elseif => "`elseif`",
            TokenKind::End => "`end`",
            TokenKind::False => "`false`",
            TokenKind::For => "`for`",
            TokenKind::Function => "`function`",
            TokenKind::If => "`if`",
            TokenKind::In => "`in`",
            TokenKind::Local => "`local`",
            TokenKind::Nil => "`nil`",
            TokenKind::Not => "`not`",
            TokenKind::Or => "`or`",
            TokenKind::Repeat => "`repeat`",
            TokenKind::Return => "`return`",
            TokenKind::Then => "`then`",
            TokenKind::True => "`true`",
            TokenKind::Until => "`until`",
            TokenKind::While => "`while`",
            TokenKind::Plus => "`+`",
            TokenKind::Minus => "`-`",
            TokenKind::Star => "`*`",
            TokenKind::Slash => "`/`",
            TokenKind::SlashSlash => "`//`",
            TokenKind::Percent => "`%`",
            TokenKind::Caret => "`^`",
            TokenKind::Hash => "`#`",
            TokenKind::Amp => "`&`",
            TokenKind::Pipe => "`|`",
            TokenKind::Tilde => "`~`",
            TokenKind::EqEq => "`==`",
            TokenKind::TildeEq => "`~=`",
            TokenKind::Lt => "`<`",
            TokenKind::Le => "`<=`",
            TokenKind::Gt => "`>`",
            TokenKind::Ge => "`>=`",
            TokenKind::Assign => "`=`",
            TokenKind::LParen => "`(`",
            TokenKind::RParen => "`)`",
            TokenKind::LBrace => "`{`",
            TokenKind::RBrace => "`}`",
            TokenKind::LBracket => "`[`",
            TokenKind::RBracket => "`]`",
            TokenKind::Semicolon => "`;`",
            TokenKind::Colon => "`:`",
            TokenKind::ColonColon => "`::`",
            TokenKind::Comma => "`,`",
            TokenKind::Dot => "`.`",
            TokenKind::DotDot => "`..`",
            TokenKind::Ellipsis => "`...`",
            TokenKind::Arrow => "`->`",
            TokenKind::Question => "`?`",
            TokenKind::At => "`@`",
            TokenKind::PlusEq => "`+=`",
            TokenKind::MinusEq => "`-=`",
            TokenKind::StarEq => "`*=`",
            TokenKind::SlashEq => "`/=`",
            TokenKind::SlashSlashEq => "`//=`",
            TokenKind::PercentEq => "`%=`",
            TokenKind::CaretEq => "`^=`",
            TokenKind::DotDotEq => "`..=`",
            TokenKind::Eof => "end of file",
        }
    }

    /// Whether this token is the reserved word with the given lowercase text.
    /// (Convenience for the parser; contextual keywords use `Name` checks.)
    pub fn is_eof(&self) -> bool {
        matches!(self, TokenKind::Eof)
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.describe())
    }
}

/// A lexed token: its [`TokenKind`] and the [`Span`] it occupies in source.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Token {
        Token { kind, span }
    }
}

/// A comment captured by the lexer. Comments are *not* part of the token
/// stream the parser consumes; they are collected on the side for tooling
/// (formatters, doc extractors).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    /// The comment text *without* the leading `--` (or `--[[`/`]]`).
    pub text: String,
    /// `true` for `--[[ block ]]` comments, `false` for `-- line` comments.
    pub is_block: bool,
    pub span: Span,
}
