//! The hand-written Luau lexer.
//!
//! [`tokenize`] turns a UTF-8 source string into a flat [`Vec`] of [`Token`]s
//! (always terminated by a single [`TokenKind::Eof`]), collecting comments on
//! the side and recording any lexical problems as [`Diagnostic`]s rather than
//! panicking.
//!
//! ## Design
//!
//! The lexer walks the source as a vector of `(byte_offset, char)` pairs,
//! tracking a 1-based `line`/`column` cursor alongside the byte `offset` so it
//! can build accurate [`Span`]s. It is *resilient*: every error path emits a
//! diagnostic and resynchronizes (usually by consuming to a sensible boundary)
//! so the parser still receives a complete, terminated token stream.
//!
//! ## Interpolated strings & the brace stack
//!
//! Backtick strings such as `` `a {x} b` `` are the only construct that needs
//! state to span multiple tokens. When the lexer reads interpolation content
//! and hits an unescaped `{`, it emits an [`TokenKind::InterpBegin`] /
//! [`TokenKind::InterpMid`] fragment and pushes an [`Brace::Interp`] marker on
//! [`Lexer::braces`]. Ordinary `{` table constructors push [`Brace::Normal`].
//! A `}` then either closes a normal brace ([`TokenKind::RBrace`]) or — if the
//! top marker is `Interp` — resumes reading interpolation content, producing the
//! next [`TokenKind::InterpMid`]/[`TokenKind::InterpEnd`] fragment.

use crate::error::Diagnostic;
use crate::position::{Position, Span};
use crate::token::{Comment, StringStyle, StringValue, Token, TokenKind};

/// The result of lexing a source string.
#[derive(Clone, Debug)]
pub struct LexResult {
    /// The token stream, always ending with a single [`TokenKind::Eof`].
    pub tokens: Vec<Token>,
    /// Comments captured on the side, in source order.
    pub comments: Vec<Comment>,
    /// Lexical diagnostics, in source order.
    pub diagnostics: Vec<Diagnostic>,
}

/// What kind of `{` opened the current brace nesting level, so the matching
/// `}` knows whether to emit a plain [`TokenKind::RBrace`] or to resume reading
/// interpolated-string content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Brace {
    /// A `{` from a table constructor / ordinary block of braces.
    Normal,
    /// A `{` that began an interpolation hole inside a backtick string.
    Interp,
}

/// Lex `source` into a [`LexResult`].
///
/// Never panics: malformed input produces diagnostics and a best-effort token
/// stream. The returned `tokens` always ends with exactly one
/// [`TokenKind::Eof`] carrying a zero-width span at end of input.
pub fn tokenize(source: &str) -> LexResult {
    Lexer::new(source).run()
}

/// The lexer state machine. Prefer the [`tokenize`] free function; this is
/// exposed for callers that want to drive lexing manually.
#[derive(Debug)]
pub struct Lexer<'a> {
    /// The original source (kept for slicing raw lexemes).
    source: &'a str,
    /// `(byte_offset, char)` for every scalar in the source.
    chars: Vec<(usize, char)>,
    /// Index into `chars` of the next unconsumed character.
    idx: usize,
    /// 1-based current line.
    line: u32,
    /// 1-based current column (counted in characters).
    column: u32,
    /// Accumulated tokens.
    tokens: Vec<Token>,
    /// Accumulated comments.
    comments: Vec<Comment>,
    /// Accumulated diagnostics.
    diagnostics: Vec<Diagnostic>,
    /// Brace-nesting stack used to disambiguate `}` (see module docs).
    braces: Vec<Brace>,
}

impl<'a> Lexer<'a> {
    /// Build a lexer over `source`.
    pub fn new(source: &'a str) -> Lexer<'a> {
        Lexer {
            source,
            chars: source.char_indices().collect(),
            idx: 0,
            line: 1,
            column: 1,
            tokens: Vec::new(),
            comments: Vec::new(),
            diagnostics: Vec::new(),
            braces: Vec::new(),
        }
    }

    /// Run the lexer to completion, returning the full [`LexResult`].
    pub fn run(mut self) -> LexResult {
        loop {
            self.skip_trivia();
            if self.at_end() {
                break;
            }
            self.lex_token();
        }
        // Always finish with a zero-width Eof at end of input.
        let eof_pos = self.cur_pos();
        self.tokens
            .push(Token::new(TokenKind::Eof, Span::at(eof_pos)));
        LexResult {
            tokens: self.tokens,
            comments: self.comments,
            diagnostics: self.diagnostics,
        }
    }

    // ---- cursor primitives -------------------------------------------------

    /// `true` if there are no more characters.
    #[inline]
    fn at_end(&self) -> bool {
        self.idx >= self.chars.len()
    }

    /// The character `n` positions ahead without consuming, or `None` past EOF.
    #[inline]
    fn peek_n(&self, n: usize) -> Option<char> {
        self.chars.get(self.idx + n).map(|&(_, c)| c)
    }

    /// The next character without consuming, or `None` at EOF.
    #[inline]
    fn peek(&self) -> Option<char> {
        self.peek_n(0)
    }

    /// The current source position (byte offset + line/column). At EOF the byte
    /// offset is `source.len()`.
    #[inline]
    fn cur_pos(&self) -> Position {
        let offset = match self.chars.get(self.idx) {
            Some(&(off, _)) => off,
            None => self.source.len(),
        };
        Position::new(offset, self.line, self.column)
    }

    /// Consume and return the next character, advancing line/column. Newlines
    /// (`\n`) bump the line and reset the column; `\r` is treated as a
    /// column-resetting newline only when not part of a `\r\n` pair (the `\n`
    /// of `\r\n` does the line bump).
    fn advance(&mut self) -> Option<char> {
        let &(_, c) = self.chars.get(self.idx)?;
        self.idx += 1;
        if c == '\n' {
            self.line += 1;
            self.column = 1;
        } else if c == '\r' {
            // A lone `\r` (old Mac line ending) also starts a new line; if the
            // next char is `\n` we let that handle the line bump to avoid
            // double-counting a `\r\n` sequence.
            if self.peek() != Some('\n') {
                self.line += 1;
                self.column = 1;
            } else {
                self.column += 1;
            }
        } else {
            self.column += 1;
        }
        Some(c)
    }

    /// Consume the next character if it equals `expected`.
    #[inline]
    fn eat(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    // ---- diagnostics -------------------------------------------------------

    /// Record an error diagnostic over `span`.
    fn error(&mut self, msg: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(msg, span));
    }

    // ---- whitespace & comments --------------------------------------------

    /// Skip whitespace and comments, accumulating any comments encountered.
    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(' ') | Some('\t') | Some('\r') | Some('\n') | Some('\u{000B}')
                | Some('\u{000C}') => {
                    self.advance();
                }
                Some('-') if self.peek_n(1) == Some('-') => {
                    self.lex_comment();
                }
                _ => break,
            }
        }
    }

    /// Lex a `--` comment (already known to start with `--`). Decides between a
    /// long/block comment (`--[==[ ... ]==]`) and a line comment.
    fn lex_comment(&mut self) {
        let start = self.cur_pos();
        // Consume the two dashes.
        self.advance();
        self.advance();

        // A long comment requires `[` `=`* `[` immediately after `--`.
        if self.peek() == Some('[') {
            if let Some(level) = self.try_long_bracket_open() {
                let (text, _terminated) = self.read_long_string_body(level, start);
                let span = Span::new(start, self.cur_pos());
                self.comments.push(Comment {
                    text,
                    is_block: true,
                    span,
                });
                return;
            }
        }

        // Otherwise it's a line comment: everything to (but not including) the
        // end of line.
        let text_start_idx = self.idx;
        while let Some(c) = self.peek() {
            if c == '\n' || c == '\r' {
                break;
            }
            self.advance();
        }
        let text = self.slice(text_start_idx, self.idx);
        let span = Span::new(start, self.cur_pos());
        self.comments.push(Comment {
            text,
            is_block: false,
            span,
        });
    }

    // ---- long brackets -----------------------------------------------------

    /// If the cursor is at a long-bracket opener `[` `=`* `[`, consume it and
    /// return the level (number of `=`). Otherwise consume nothing and return
    /// `None`.
    ///
    /// The caller must have already verified `peek() == Some('[')` is plausible;
    /// this method itself re-checks and only commits if the full opener is
    /// present (so a bare `[` or `[==` followed by something else is left
    /// untouched).
    fn try_long_bracket_open(&mut self) -> Option<usize> {
        debug_assert_eq!(self.peek(), Some('['));
        // Count `=` after the first `[`.
        let mut level = 0;
        loop {
            match self.peek_n(1 + level) {
                Some('=') => level += 1,
                Some('[') => {
                    // It's a real opener: consume `[`, the `=`s, and the `[`.
                    self.advance(); // [
                    for _ in 0..level {
                        self.advance();
                    }
                    self.advance(); // [
                    return Some(level);
                }
                _ => return None,
            }
        }
    }

    /// Read the body of a long string/comment until the matching close
    /// `]` `=`{level} `]`. Assumes the opening bracket has already been
    /// consumed. Returns `(content, terminated)` where `content` excludes the
    /// closing bracket and, per Lua rules, drops a single leading newline.
    ///
    /// On EOF before a close, emits an "unterminated" diagnostic spanning from
    /// `open_start`, consumes to EOF, and returns `terminated = false`.
    fn read_long_string_body(&mut self, level: usize, open_start: Position) -> (String, bool) {
        // Lua drops a leading newline immediately after the opening bracket.
        if self.peek() == Some('\r') {
            self.advance();
            if self.peek() == Some('\n') {
                self.advance();
            }
        } else if self.peek() == Some('\n') {
            self.advance();
        }

        let body_start_idx = self.idx;
        loop {
            match self.peek() {
                None => {
                    // Unterminated.
                    let content = self.slice(body_start_idx, self.idx);
                    let span = Span::new(open_start, self.cur_pos());
                    self.error("unterminated long bracket (missing closing `]`)", span);
                    return (content, false);
                }
                Some(']') => {
                    // Possible close: `]` `=`{n} `]`.
                    let close_idx = self.idx;
                    let mut n = 0;
                    while self.peek_n(1 + n) == Some('=') {
                        n += 1;
                    }
                    if n == level && self.peek_n(1 + n) == Some(']') {
                        let content = self.slice(body_start_idx, close_idx);
                        // Consume `]` `=`{level} `]`.
                        self.advance();
                        for _ in 0..level {
                            self.advance();
                        }
                        self.advance();
                        return (content, true);
                    }
                    // Not a matching close: consume the `]` and keep scanning.
                    self.advance();
                }
                Some(_) => {
                    self.advance();
                }
            }
        }
    }

    // ---- token dispatch ----------------------------------------------------

    /// Lex a single non-trivia token (the cursor is known not to be at EOF and
    /// not at whitespace/comment).
    fn lex_token(&mut self) {
        let c = self.peek().expect("lex_token called at EOF");
        match c {
            '"' | '\'' => self.lex_quoted_string(c),
            '`' => self.lex_interp_start(),
            '[' => self.lex_open_bracket(),
            '0'..='9' => self.lex_number(),
            '.' if matches!(self.peek_n(1), Some('0'..='9')) => self.lex_number(),
            c if is_name_start(c) => self.lex_name(),
            _ => self.lex_symbol(),
        }
    }

    /// Handle `[`: either a long string opener or a bare `[` (LBracket).
    fn lex_open_bracket(&mut self) {
        let start = self.cur_pos();
        if let Some(level) = self.try_long_bracket_open() {
            let (content, _terminated) = self.read_long_string_body(level, start);
            let span = Span::new(start, self.cur_pos());
            self.push(
                TokenKind::Str(StringValue {
                    value: content,
                    style: StringStyle::Long(level),
                }),
                span,
            );
        } else {
            // Plain `[`.
            self.advance();
            self.push1(TokenKind::LBracket, start);
        }
    }

    // ---- identifiers & keywords -------------------------------------------

    /// Lex a name / reserved keyword (`[A-Za-z_][A-Za-z0-9_]*`).
    fn lex_name(&mut self) {
        let start = self.cur_pos();
        let start_idx = self.idx;
        self.advance(); // the start char
        while matches!(self.peek(), Some(c) if is_name_continue(c)) {
            self.advance();
        }
        let text = self.slice(start_idx, self.idx);
        let span = Span::new(start, self.cur_pos());
        let kind = TokenKind::keyword_from_str(&text).unwrap_or(TokenKind::Name(text));
        self.push(kind, span);
    }

    // ---- numbers -----------------------------------------------------------

    /// Lex a numeric literal: hex (`0x`), binary (`0b`), or decimal (incl.
    /// `.5` forms). Underscores are accepted as digit separators and stripped
    /// before computing the value.
    fn lex_number(&mut self) {
        let start = self.cur_pos();
        let start_idx = self.idx;

        // Detect a base prefix.
        if self.peek() == Some('0') && matches!(self.peek_n(1), Some('x') | Some('X')) {
            self.advance(); // 0
            self.advance(); // x
                            // Require at least one hex digit after the prefix.
            let has_digit = matches!(self.peek(), Some(c) if c.is_ascii_hexdigit());
            self.consume_digits(|c| c.is_ascii_hexdigit() || c == '_');
            self.finish_number(start, start_idx, NumberBase::Hex, has_digit);
            return;
        }
        if self.peek() == Some('0') && matches!(self.peek_n(1), Some('b') | Some('B')) {
            self.advance(); // 0
            self.advance(); // b
                            // Require at least one binary digit after the prefix.
            let has_digit = matches!(self.peek(), Some('0') | Some('1'));
            self.consume_digits(|c| c == '0' || c == '1' || c == '_');
            self.finish_number(start, start_idx, NumberBase::Bin, has_digit);
            return;
        }

        // Decimal: integer part, optional fraction, optional exponent.
        let mut ok = true;
        self.consume_digits(|c| c.is_ascii_digit() || c == '_');
        if self.peek() == Some('.') {
            self.advance();
            self.consume_digits(|c| c.is_ascii_digit() || c == '_');
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            self.advance();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.advance();
            }
            // An exponent marker (and optional sign) must be followed by at
            // least one decimal digit, e.g. `1e`, `1e+`, `1.5e` are malformed.
            let has_exp_digit = matches!(self.peek(), Some(c) if c.is_ascii_digit());
            self.consume_digits(|c| c.is_ascii_digit() || c == '_');
            ok = has_exp_digit;
        }
        self.finish_number(start, start_idx, NumberBase::Dec, ok);
    }

    /// Consume a run of characters matching `pred` (used for digit + separator
    /// runs).
    fn consume_digits(&mut self, pred: impl Fn(char) -> bool) {
        while matches!(self.peek(), Some(c) if pred(c)) {
            self.advance();
        }
    }

    /// Finalize a number: detect a trailing identifier run (malformed, e.g.
    /// `1abc`/`0xZ`), compute the value, and push a [`TokenKind::Number`]
    /// spanning the whole run including any trailing junk.
    ///
    /// `digits_ok` is `false` when a required digit was missing (an empty
    /// hex/binary prefix like `0x`/`0b`, or a digitless exponent like `1e`),
    /// which is also a malformed number.
    fn finish_number(
        &mut self,
        start: Position,
        start_idx: usize,
        base: NumberBase,
        digits_ok: bool,
    ) {
        // If an identifier character follows with no separator, the literal is
        // malformed. Consume the trailing run so the token spans it all.
        let mut malformed = !digits_ok;
        while matches!(self.peek(), Some(c) if is_name_continue(c) || c == '.') {
            // A `.` here would only appear after an exponent/second dot; treat
            // any continuation as part of the malformed run.
            malformed = true;
            self.advance();
        }

        let raw = self.slice(start_idx, self.idx);
        let span = Span::new(start, self.cur_pos());
        if malformed {
            self.error(format!("malformed number near `{}`", raw), span);
        }

        let value = compute_number_value(&raw, base);
        self.push(TokenKind::Number { raw, value }, span);
    }

    // ---- quoted strings ----------------------------------------------------

    /// Lex a `'`/`"` quoted string, processing escape sequences. The opening
    /// quote character is `quote`.
    fn lex_quoted_string(&mut self, quote: char) {
        let start = self.cur_pos();
        self.advance(); // opening quote
        let mut value = String::new();
        let style = if quote == '"' {
            StringStyle::Double
        } else {
            StringStyle::Single
        };

        loop {
            match self.peek() {
                None => {
                    let span = Span::new(start, self.cur_pos());
                    self.error("unterminated string literal", span);
                    break;
                }
                Some('\n') | Some('\r') => {
                    // A raw newline ends the string with an error.
                    let span = Span::new(start, self.cur_pos());
                    self.error("unfinished string (unescaped newline)", span);
                    break;
                }
                Some(c) if c == quote => {
                    self.advance(); // closing quote
                    break;
                }
                Some('\\') => {
                    self.lex_escape(&mut value, false);
                }
                Some(c) => {
                    self.advance();
                    value.push(c);
                }
            }
        }

        let span = Span::new(start, self.cur_pos());
        self.push(TokenKind::Str(StringValue { value, style }), span);
    }

    /// Process a single escape sequence (the cursor is on the `\`), appending
    /// the decoded result to `out`. Shared by quoted and interpolated strings.
    ///
    /// `interp` is `true` only for backtick interpolated strings, where `\{`
    /// is a valid escape decoding to a literal `{`. In ordinary quoted strings
    /// `\{` is an unknown escape and is diagnosed like any other.
    fn lex_escape(&mut self, out: &mut String, interp: bool) {
        let esc_start = self.cur_pos();
        self.advance(); // backslash
        match self.peek() {
            None => {
                // Trailing backslash at EOF; the surrounding loop will report
                // the unterminated string.
            }
            Some(c) => match c {
                'a' => {
                    self.advance();
                    out.push('\u{0007}');
                }
                'b' => {
                    self.advance();
                    out.push('\u{0008}');
                }
                'f' => {
                    self.advance();
                    out.push('\u{000C}');
                }
                'n' => {
                    self.advance();
                    out.push('\n');
                }
                'r' => {
                    self.advance();
                    out.push('\r');
                }
                't' => {
                    self.advance();
                    out.push('\t');
                }
                'v' => {
                    self.advance();
                    out.push('\u{000B}');
                }
                '\\' => {
                    self.advance();
                    out.push('\\');
                }
                '"' => {
                    self.advance();
                    out.push('"');
                }
                '\'' => {
                    self.advance();
                    out.push('\'');
                }
                '`' => {
                    self.advance();
                    out.push('`');
                }
                '{' if interp => {
                    // `\{` is a literal brace, valid only inside interpolated
                    // (backtick) strings.
                    self.advance();
                    out.push('{');
                }
                '\n' | '\r' => {
                    // Line continuation: a backslash before a newline yields a
                    // literal newline in the value.
                    // Consume a full `\r\n`/`\n`/`\r` as one line break.
                    if self.peek() == Some('\r') {
                        self.advance();
                        if self.peek() == Some('\n') {
                            self.advance();
                        }
                    } else {
                        self.advance();
                    }
                    out.push('\n');
                }
                'z' => {
                    // `\z` skips all following whitespace (including newlines).
                    self.advance();
                    while matches!(
                        self.peek(),
                        Some(' ')
                            | Some('\t')
                            | Some('\r')
                            | Some('\n')
                            | Some('\u{000B}')
                            | Some('\u{000C}')
                    ) {
                        self.advance();
                    }
                }
                'x' => {
                    // `\xHH` — exactly two hex digits -> one byte.
                    self.advance();
                    let mut val: u32 = 0;
                    let mut n = 0;
                    while n < 2 {
                        match self.peek().and_then(|c| c.to_digit(16)) {
                            Some(d) => {
                                val = val * 16 + d;
                                self.advance();
                                n += 1;
                            }
                            None => break,
                        }
                    }
                    if n < 2 {
                        let span = Span::new(esc_start, self.cur_pos());
                        self.error("`\\x` escape needs two hex digits", span);
                    }
                    out.push(char::from(val as u8));
                }
                'u' => {
                    // `\u{...}` — hex codepoint.
                    self.advance(); // u
                    if self.peek() != Some('{') {
                        let span = Span::new(esc_start, self.cur_pos());
                        self.error("`\\u` escape needs `{...}`", span);
                    } else {
                        self.advance(); // {
                        let mut val: u32 = 0;
                        let mut any = false;
                        let mut overflow = false;
                        while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                            any = true;
                            val = val.saturating_mul(16).saturating_add(d);
                            if val > 0x10_FFFF {
                                overflow = true;
                            }
                            self.advance();
                        }
                        if self.peek() == Some('}') {
                            self.advance();
                        } else {
                            let span = Span::new(esc_start, self.cur_pos());
                            self.error("unterminated `\\u{...}` escape (missing `}`)", span);
                        }
                        let span = Span::new(esc_start, self.cur_pos());
                        if !any {
                            self.error("`\\u{...}` escape needs at least one hex digit", span);
                        } else if overflow {
                            self.error("`\\u{...}` codepoint out of range", span);
                        } else {
                            match char::from_u32(val) {
                                Some(ch) => out.push(ch),
                                None => self
                                    .error("`\\u{...}` is not a valid Unicode scalar value", span),
                            }
                        }
                    }
                }
                '0'..='9' => {
                    // `\ddd` — 1-3 decimal digits -> one byte.
                    let mut val: u32 = 0;
                    let mut n = 0;
                    while n < 3 {
                        match self.peek().and_then(|c| c.to_digit(10)) {
                            Some(d) => {
                                val = val * 10 + d;
                                self.advance();
                                n += 1;
                            }
                            None => break,
                        }
                    }
                    if val > 255 {
                        let span = Span::new(esc_start, self.cur_pos());
                        self.error("decimal escape `\\ddd` out of range (max 255)", span);
                    }
                    out.push(char::from((val & 0xFF) as u8));
                }
                other => {
                    // Unknown escape: diagnose and keep the char literally.
                    self.advance();
                    let span = Span::new(esc_start, self.cur_pos());
                    self.error(format!("invalid escape sequence `\\{}`", other), span);
                    out.push(other);
                }
            },
        }
    }

    // ---- interpolated (backtick) strings ----------------------------------

    /// Lex the start of a backtick string (cursor on the opening `` ` ``).
    /// Produces either [`TokenKind::InterpSimple`] (no holes) or
    /// [`TokenKind::InterpBegin`] (followed by expression tokens). In the
    /// latter case, pushes [`Brace::Interp`] so the closing `}` resumes here.
    fn lex_interp_start(&mut self) {
        let start = self.cur_pos();
        self.advance(); // opening backtick
        let (content, end) = self.read_interp_content();
        let span = Span::new(start, self.cur_pos());
        match end {
            InterpEnd::Backtick => self.push(TokenKind::InterpSimple(content), span),
            InterpEnd::Brace => {
                self.push(TokenKind::InterpBegin(content), span);
                self.braces.push(Brace::Interp);
            }
            InterpEnd::Error => {
                // An error fragment is still emitted (as a simple/closed
                // string) so the parser sees something sensible; the diagnostic
                // was already recorded.
                self.push(TokenKind::InterpSimple(content), span);
            }
        }
    }

    /// Resume a backtick string after an interpolation hole closes (the closing
    /// `}` has just been consumed by [`Self::lex_symbol`]). Produces
    /// [`TokenKind::InterpMid`] (another hole follows) or
    /// [`TokenKind::InterpEnd`] (string complete).
    fn lex_interp_resume(&mut self, start: Position) {
        let (content, end) = self.read_interp_content();
        let span = Span::new(start, self.cur_pos());
        match end {
            InterpEnd::Backtick => self.push(TokenKind::InterpEnd(content), span),
            InterpEnd::Brace => {
                self.push(TokenKind::InterpMid(content), span);
                self.braces.push(Brace::Interp);
            }
            InterpEnd::Error => {
                // Treat as the trailing fragment; diagnostic already recorded.
                self.push(TokenKind::InterpEnd(content), span);
            }
        }
    }

    /// Read cooked interpolated-string content until a closing backtick, an
    /// unescaped `{`, or an error (raw newline / EOF). The terminating `` ` ``
    /// or `{` is consumed; on error nothing further is consumed past the
    /// offending point. Returns the decoded content and the reason it stopped.
    fn read_interp_content(&mut self) -> (String, InterpEnd) {
        let frag_start = self.cur_pos();
        let mut value = String::new();
        loop {
            match self.peek() {
                None => {
                    let span = Span::new(frag_start, self.cur_pos());
                    self.error("unterminated interpolated string", span);
                    return (value, InterpEnd::Error);
                }
                Some('\n') | Some('\r') => {
                    let span = Span::new(frag_start, self.cur_pos());
                    self.error("unfinished interpolated string (unescaped newline)", span);
                    return (value, InterpEnd::Error);
                }
                Some('`') => {
                    self.advance();
                    return (value, InterpEnd::Backtick);
                }
                Some('{') => {
                    self.advance();
                    return (value, InterpEnd::Brace);
                }
                Some('\\') => {
                    self.lex_escape(&mut value, true);
                }
                Some(c) => {
                    self.advance();
                    value.push(c);
                }
            }
        }
    }

    // ---- symbols / operators ----------------------------------------------

    /// Lex an operator, punctuation, or brace token (longest match wins). Also
    /// handles the `{`/`}` brace-stack bookkeeping and any unexpected char.
    fn lex_symbol(&mut self) {
        let start = self.cur_pos();
        let c = self.peek().expect("lex_symbol called at EOF");
        match c {
            '+' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::PlusEq, start);
                } else {
                    self.push1(TokenKind::Plus, start);
                }
            }
            '-' => {
                // (Block/line comments are handled in skip_trivia; a `-` here is
                // arithmetic or `-=` or `->`.)
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::MinusEq, start);
                } else if self.eat('>') {
                    self.push1(TokenKind::Arrow, start);
                } else {
                    self.push1(TokenKind::Minus, start);
                }
            }
            '*' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::StarEq, start);
                } else {
                    self.push1(TokenKind::Star, start);
                }
            }
            '/' => {
                self.advance();
                if self.eat('/') {
                    if self.eat('=') {
                        self.push1(TokenKind::SlashSlashEq, start);
                    } else {
                        self.push1(TokenKind::SlashSlash, start);
                    }
                } else if self.eat('=') {
                    self.push1(TokenKind::SlashEq, start);
                } else {
                    self.push1(TokenKind::Slash, start);
                }
            }
            '%' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::PercentEq, start);
                } else {
                    self.push1(TokenKind::Percent, start);
                }
            }
            '^' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::CaretEq, start);
                } else {
                    self.push1(TokenKind::Caret, start);
                }
            }
            '#' => {
                self.advance();
                self.push1(TokenKind::Hash, start);
            }
            '&' => {
                self.advance();
                self.push1(TokenKind::Amp, start);
            }
            '|' => {
                self.advance();
                self.push1(TokenKind::Pipe, start);
            }
            '~' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::TildeEq, start);
                } else {
                    // A lone `~` is not a valid Luau operator.
                    let span = Span::new(start, self.cur_pos());
                    self.error("unexpected `~` (did you mean `~=`?)", span);
                    self.push1(TokenKind::Tilde, start);
                }
            }
            '=' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::EqEq, start);
                } else {
                    self.push1(TokenKind::Assign, start);
                }
            }
            '<' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::Le, start);
                } else {
                    self.push1(TokenKind::Lt, start);
                }
            }
            '>' => {
                self.advance();
                if self.eat('=') {
                    self.push1(TokenKind::Ge, start);
                } else {
                    self.push1(TokenKind::Gt, start);
                }
            }
            '(' => {
                self.advance();
                self.push1(TokenKind::LParen, start);
            }
            ')' => {
                self.advance();
                self.push1(TokenKind::RParen, start);
            }
            '[' => {
                // Long-bracket handling lives in lex_open_bracket; this arm only
                // fires if dispatch routed a `[` here, so treat it as LBracket.
                self.advance();
                self.push1(TokenKind::LBracket, start);
            }
            ']' => {
                self.advance();
                self.push1(TokenKind::RBracket, start);
            }
            '{' => {
                self.advance();
                self.braces.push(Brace::Normal);
                self.push1(TokenKind::LBrace, start);
            }
            '}' => {
                self.advance();
                match self.braces.pop() {
                    Some(Brace::Interp) => {
                        // Resume reading interpolated-string content. The
                        // fragment span begins at the `}` so it covers the
                        // whole `} ... {`/`} ... \`` slice.
                        self.lex_interp_resume(start);
                    }
                    // Normal brace (or a stray `}` with empty stack): emit RBrace.
                    Some(Brace::Normal) | None => {
                        self.push1(TokenKind::RBrace, start);
                    }
                }
            }
            ';' => {
                self.advance();
                self.push1(TokenKind::Semicolon, start);
            }
            ':' => {
                self.advance();
                if self.eat(':') {
                    self.push1(TokenKind::ColonColon, start);
                } else {
                    self.push1(TokenKind::Colon, start);
                }
            }
            ',' => {
                self.advance();
                self.push1(TokenKind::Comma, start);
            }
            '.' => {
                self.advance();
                if self.eat('.') {
                    if self.eat('.') {
                        self.push1(TokenKind::Ellipsis, start);
                    } else if self.eat('=') {
                        self.push1(TokenKind::DotDotEq, start);
                    } else {
                        self.push1(TokenKind::DotDot, start);
                    }
                } else {
                    self.push1(TokenKind::Dot, start);
                }
            }
            '?' => {
                self.advance();
                self.push1(TokenKind::Question, start);
            }
            '@' => {
                self.advance();
                self.push1(TokenKind::At, start);
            }
            other => {
                // Any other character is unexpected; diagnose and skip it.
                self.advance();
                let span = Span::new(start, self.cur_pos());
                self.error(format!("unexpected character `{}`", other), span);
            }
        }
    }

    // ---- helpers -----------------------------------------------------------

    /// Slice the original source between two `chars` indices, by byte offset.
    fn slice(&self, from_idx: usize, to_idx: usize) -> String {
        let from = self
            .chars
            .get(from_idx)
            .map(|&(o, _)| o)
            .unwrap_or(self.source.len());
        let to = self
            .chars
            .get(to_idx)
            .map(|&(o, _)| o)
            .unwrap_or(self.source.len());
        self.source.get(from..to).unwrap_or("").to_string()
    }

    /// Push a token with an explicit span.
    #[inline]
    fn push(&mut self, kind: TokenKind, span: Span) {
        self.tokens.push(Token::new(kind, span));
    }

    /// Push a token spanning from `start` to the current position (for tokens
    /// whose end is "right now").
    #[inline]
    fn push1(&mut self, kind: TokenKind, start: Position) {
        let span = Span::new(start, self.cur_pos());
        self.tokens.push(Token::new(kind, span));
    }
}

/// Why [`Lexer::read_interp_content`] stopped reading.
enum InterpEnd {
    /// Hit the closing backtick.
    Backtick,
    /// Hit an unescaped `{` (an interpolation hole follows).
    Brace,
    /// Hit a raw newline or EOF (diagnostic already emitted).
    Error,
}

/// The base of a numeric literal, used to decode its value.
#[derive(Clone, Copy)]
enum NumberBase {
    Dec,
    Hex,
    Bin,
}

/// `true` if `c` may start an identifier.
#[inline]
fn is_name_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

/// `true` if `c` may continue an identifier.
#[inline]
fn is_name_continue(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

/// Decode a numeric literal's `raw` lexeme (with separators) into the `f64`
/// value Luau would use. Underscores are stripped first. Integer hex/binary
/// values that overflow `u64` saturate. Anything unparseable falls back to a
/// `NaN`-free best effort (`0.0`), but well-formed input always parses.
fn compute_number_value(raw: &str, base: NumberBase) -> f64 {
    // Strip `_` separators.
    let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
    match base {
        NumberBase::Hex => {
            // Skip the `0x`/`0X` prefix.
            let digits = &cleaned[2.min(cleaned.len())..];
            // Trim any trailing non-hex junk (from malformed literals) so we
            // still produce a sensible value.
            let valid: String = digits
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            match u64::from_str_radix(&valid, 16) {
                Ok(v) => v as f64,
                Err(_) => {
                    // Overflow: saturate to u64::MAX.
                    if valid.is_empty() {
                        0.0
                    } else {
                        u64::MAX as f64
                    }
                }
            }
        }
        NumberBase::Bin => {
            let digits = &cleaned[2.min(cleaned.len())..];
            let valid: String = digits
                .chars()
                .take_while(|&c| c == '0' || c == '1')
                .collect();
            match u64::from_str_radix(&valid, 2) {
                Ok(v) => v as f64,
                Err(_) => {
                    if valid.is_empty() {
                        0.0
                    } else {
                        u64::MAX as f64
                    }
                }
            }
        }
        NumberBase::Dec => {
            // Trim trailing identifier junk from malformed literals so the
            // numeric prefix still yields a value.
            let valid = trim_decimal(&cleaned);
            valid.parse::<f64>().unwrap_or(0.0)
        }
    }
}

/// Take the longest leading substring of `s` that is a valid `f64` decimal
/// literal (digits, one `.`, one exponent). Used to salvage a value from a
/// malformed literal like `1abc`.
fn trim_decimal(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut seen_dot = false;
    let mut seen_exp = false;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'0'..=b'9' => i += 1,
            b'.' if !seen_dot && !seen_exp => {
                seen_dot = true;
                i += 1;
            }
            b'e' | b'E' if !seen_exp => {
                seen_exp = true;
                i += 1;
                if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
            }
            _ => break,
        }
    }
    &s[..i]
}
