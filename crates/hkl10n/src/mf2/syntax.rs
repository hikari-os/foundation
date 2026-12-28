// SPDX-License-Identifier: MPL-2.0

//! Parsing MF2 source text into a [`Message`]. The parser follows the ABNF
//! grammar of MessageFormat 2 (Unicode LDML 47, part 9), and then checks
//! for the data model errors the specification defines.
//!
//! Names of variables, functions, options and keys are compared after NFC
//! normalization, so [`parse`] stores them normalized.

use icu_normalizer::ComposingNormalizerBorrowed;

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub declarations: Vec<Declaration>,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Declaration {
    /// `.input {$name ...}`, which annotates an argument.
    Input {
        name: String,
        expression: Expression,
    },
    /// `.local $name = {...}`.
    Local {
        name: String,
        expression: Expression,
    },
}

impl Declaration {
    pub fn name(&self) -> &str {
        match self {
            Declaration::Input { name, .. } | Declaration::Local { name, .. } => name,
        }
    }

    pub fn expression(&self) -> &Expression {
        match self {
            Declaration::Input { expression, .. } | Declaration::Local { expression, .. } => {
                expression
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Pattern(Pattern),
    Matcher {
        selectors: Vec<String>,
        variants: Vec<Variant>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub keys: Vec<Key>,
    pub pattern: Pattern,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Literal(String),
    /// `*`, the catch-all.
    Star,
}

pub type Pattern = Vec<Part>;

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Expression(Expression),
    Markup(Markup),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expression {
    pub operand: Option<Operand>,
    pub function: Option<Function>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Literal(String),
    Variable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub name: String,
    pub options: Vec<(String, Operand)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Copy)]
pub enum MarkupKind {
    Open,
    Standalone,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Markup {
    pub kind: MarkupKind,
    pub name: String,
    pub options: Vec<(String, Operand)>,
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub value: Option<String>,
}

/// Why a message is not valid MF2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not MF2 syntax, at this byte offset.
    Syntax(usize),
    /// A variant with a different number of keys than there are selectors.
    VariantKeyMismatch,
    /// No variant whose keys are all `*`.
    MissingFallbackVariant,
    /// A selector whose variable has no function annotation.
    MissingSelectorAnnotation,
    /// A variable declared twice, or after it was used.
    DuplicateDeclaration(String),
    /// An option given twice in one function or markup.
    DuplicateOptionName(String),
    /// Two variants with the same keys.
    DuplicateVariant,
}

pub fn parse(source: &str) -> Result<Message, Error> {
    let mut p = Parser { s: source, i: 0 };
    let message = p.message()?;
    check(&message)?;
    Ok(message)
}

fn nfc(s: &str) -> String {
    ComposingNormalizerBorrowed::new_nfc()
        .normalize(s)
        .into_owned()
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{3000}')
}

fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2066}'..='\u{2069}'
    )
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '_'
        || matches!(c,
            '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{61B}' | '\u{61D}'..='\u{1FFF}'
            | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}'
            | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFC}'
            | '\u{10000}'..='\u{EFFFF}')
}

fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || c.is_ascii_digit()
        || matches!(c, '-' | '.' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s[self.i..].chars().next()
    }

    fn peek2(&self) -> Option<char> {
        self.s[self.i..].chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.i += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), Error> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn error(&self) -> Error {
        Error::Syntax(self.i)
    }

    /// The grammar's `o`: optional whitespace and bidi marks.
    fn o(&mut self) {
        while self.peek().is_some_and(|c| is_ws(c) || is_bidi(c)) {
            self.bump();
        }
    }

    /// The grammar's `s`: required whitespace, which may have bidi marks
    /// around it. Returns whether any whitespace was there.
    fn s(&mut self) -> bool {
        let start = self.i;
        while self.peek().is_some_and(is_bidi) {
            self.bump();
        }
        if !self.peek().is_some_and(is_ws) {
            self.i = start;
            return false;
        }
        self.o();
        true
    }

    fn message(&mut self) -> Result<Message, Error> {
        let start = self.i;
        self.o();
        let complex =
            self.peek() == Some('.') || (self.peek() == Some('{') && self.peek2() == Some('{'));
        if !complex {
            // This is a simple message, so its leading whitespace is text.
            self.i = start;
            let pattern = self.pattern()?;
            if self.i != self.s.len() {
                return Err(self.error());
            }
            return Ok(Message {
                declarations: Vec::new(),
                body: Body::Pattern(pattern),
            });
        }
        let mut declarations = Vec::new();
        loop {
            self.o();
            if self.s[self.i..].starts_with(".input") {
                self.i += ".input".len();
                self.o();
                let at = self.i;
                let expression = self.expression()?;
                let Some(Operand::Variable(name)) = expression.operand.clone() else {
                    return Err(Error::Syntax(at));
                };
                declarations.push(Declaration::Input { name, expression });
            } else if self.s[self.i..].starts_with(".local") {
                self.i += ".local".len();
                if !self.s() {
                    return Err(self.error());
                }
                let name = self.variable()?;
                self.o();
                self.expect('=')?;
                self.o();
                let expression = self.expression()?;
                declarations.push(Declaration::Local { name, expression });
            } else {
                break;
            }
        }
        let body = if self.s[self.i..].starts_with(".match") {
            self.i += ".match".len();
            let mut selectors = Vec::new();
            loop {
                let save = self.i;
                if !self.s() || self.peek() != Some('$') {
                    self.i = save;
                    break;
                }
                selectors.push(self.variable()?);
            }
            if selectors.is_empty() {
                return Err(self.error());
            }
            let mut variants = Vec::new();
            loop {
                let save = self.i;
                // The first variant needs whitespace before it; later
                // ones don't.
                if variants.is_empty() {
                    if !self.s() {
                        return Err(self.error());
                    }
                } else {
                    self.o();
                }
                let starts_key = self.peek().is_some_and(|c| {
                    matches!(c, '*' | '|' | '-')
                        || c.is_ascii_digit()
                        || is_name_start(c)
                        || is_bidi(c)
                });
                if !starts_key {
                    self.i = save;
                    break;
                }
                variants.push(self.variant()?);
            }
            if variants.is_empty() {
                return Err(self.error());
            }
            Body::Matcher {
                selectors,
                variants,
            }
        } else {
            Body::Pattern(self.quoted_pattern()?)
        };
        self.o();
        if self.i != self.s.len() {
            return Err(self.error());
        }
        Ok(Message { declarations, body })
    }

    fn variant(&mut self) -> Result<Variant, Error> {
        let mut keys = vec![self.key()?];
        loop {
            let save = self.i;
            if self.s() && self.peek() != Some('{') {
                keys.push(self.key()?);
            } else {
                self.i = save;
                break;
            }
        }
        self.o();
        let pattern = self.quoted_pattern()?;
        Ok(Variant { keys, pattern })
    }

    fn key(&mut self) -> Result<Key, Error> {
        if self.eat('*') {
            Ok(Key::Star)
        } else {
            Ok(Key::Literal(self.literal()?))
        }
    }

    fn quoted_pattern(&mut self) -> Result<Pattern, Error> {
        if !self.s[self.i..].starts_with("{{") {
            return Err(self.error());
        }
        self.i += 2;
        let pattern = self.pattern()?;
        if !self.s[self.i..].starts_with("}}") {
            return Err(self.error());
        }
        self.i += 2;
        Ok(pattern)
    }

    /// Text and placeholders, up to `}` or the end.
    fn pattern(&mut self) -> Result<Pattern, Error> {
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            match self.peek() {
                None | Some('}') => break,
                Some('\\') => text.push(self.escape()?),
                Some('{') => {
                    if !text.is_empty() {
                        parts.push(Part::Text(core::mem::take(&mut text)));
                    }
                    parts.push(self.placeholder()?);
                }
                Some(c) if c != '\0' => {
                    self.bump();
                    text.push(c);
                }
                Some(_) => return Err(self.error()),
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(parts)
    }

    fn escape(&mut self) -> Result<char, Error> {
        self.expect('\\')?;
        match self.bump() {
            Some(c @ ('\\' | '{' | '|' | '}')) => Ok(c),
            _ => Err(self.error()),
        }
    }

    fn placeholder(&mut self) -> Result<Part, Error> {
        let save = self.i;
        self.expect('{')?;
        self.o();
        if matches!(self.peek(), Some('#' | '/')) {
            self.i = save;
            Ok(Part::Markup(self.markup()?))
        } else {
            self.i = save;
            Ok(Part::Expression(self.expression()?))
        }
    }

    fn markup(&mut self) -> Result<Markup, Error> {
        self.expect('{')?;
        self.o();
        let close = match self.bump() {
            Some('#') => false,
            Some('/') => true,
            _ => return Err(self.error()),
        };
        let name = self.identifier()?;
        let options = self.options()?;
        let attributes = self.attributes()?;
        self.o();
        let kind = if close {
            MarkupKind::Close
        } else if self.eat('/') {
            MarkupKind::Standalone
        } else {
            MarkupKind::Open
        };
        self.expect('}')?;
        Ok(Markup {
            kind,
            name,
            options,
            attributes,
        })
    }

    fn expression(&mut self) -> Result<Expression, Error> {
        self.expect('{')?;
        self.o();
        let operand = match self.peek() {
            Some(':') => None,
            Some('$') => Some(Operand::Variable(self.variable()?)),
            _ => Some(Operand::Literal(self.literal()?)),
        };
        let function = if operand.is_none() {
            Some(self.function()?)
        } else {
            let save = self.i;
            if self.s() && self.peek() == Some(':') {
                Some(self.function()?)
            } else {
                self.i = save;
                None
            }
        };
        let attributes = self.attributes()?;
        self.o();
        self.expect('}')?;
        Ok(Expression {
            operand,
            function,
            attributes,
        })
    }

    fn function(&mut self) -> Result<Function, Error> {
        self.expect(':')?;
        let name = self.identifier()?;
        let options = self.options()?;
        Ok(Function { name, options })
    }

    /// `*(s option)`.
    fn options(&mut self) -> Result<Vec<(String, Operand)>, Error> {
        let mut options = Vec::new();
        loop {
            let save = self.i;
            if !self.s() || !self.peek().is_some_and(|c| is_name_start(c) || is_bidi(c)) {
                self.i = save;
                return Ok(options);
            }
            let name = self.identifier()?;
            self.o();
            self.expect('=')?;
            self.o();
            let value = if self.peek() == Some('$') {
                Operand::Variable(self.variable()?)
            } else {
                Operand::Literal(self.literal()?)
            };
            options.push((name, value));
        }
    }

    /// `*(s attribute)`.
    fn attributes(&mut self) -> Result<Vec<Attribute>, Error> {
        let mut attributes = Vec::new();
        loop {
            let save = self.i;
            if !self.s() || self.peek() != Some('@') {
                self.i = save;
                return Ok(attributes);
            }
            self.bump();
            let name = self.identifier()?;
            let save = self.i;
            self.o();
            let value = if self.eat('=') {
                self.o();
                Some(self.literal()?)
            } else {
                self.i = save;
                None
            };
            attributes.push(Attribute { name, value });
        }
    }

    fn variable(&mut self) -> Result<String, Error> {
        self.expect('$')?;
        self.name()
    }

    /// `[namespace ":"] name`.
    fn identifier(&mut self) -> Result<String, Error> {
        let mut id = self.name()?;
        if self.peek() == Some(':') && self.peek2().is_some_and(|c| is_name_start(c) || is_bidi(c))
        {
            self.bump();
            id.push(':');
            id.push_str(&self.name()?);
        }
        Ok(id)
    }

    /// `[bidi] name-start *name-char [bidi]`, NFC.
    fn name(&mut self) -> Result<String, Error> {
        self.eat_bidi();
        let start = self.i;
        if !self.peek().is_some_and(is_name_start) {
            return Err(self.error());
        }
        while self.peek().is_some_and(is_name_char) {
            self.bump();
        }
        let name = nfc(&self.s[start..self.i]);
        self.eat_bidi();
        Ok(name)
    }

    fn eat_bidi(&mut self) {
        if self.peek().is_some_and(is_bidi) {
            self.bump();
        }
    }

    fn literal(&mut self) -> Result<String, Error> {
        if self.eat('|') {
            let mut value = String::new();
            loop {
                match self.peek() {
                    Some('|') => {
                        self.bump();
                        return Ok(value);
                    }
                    Some('\\') => value.push(self.escape()?),
                    Some(c) if c != '\0' => {
                        self.bump();
                        value.push(c);
                    }
                    _ => return Err(self.error()),
                }
            }
        }
        // An unquoted literal is a name or a number literal. Read a run of
        // name characters and `-`, `.`, `+` here, and check it afterwards.
        let start = self.i;
        self.eat_bidi();
        let body = self.i;
        while self.peek().is_some_and(|c| is_name_char(c) || c == '+') {
            self.bump();
        }
        let text = &self.s[body..self.i];
        if text.is_empty() {
            self.i = start;
            return Err(self.error());
        }
        let first = text.chars().next().unwrap();
        if is_name_start(first) && !text.contains('+') {
            let name = nfc(text);
            self.eat_bidi();
            return Ok(name);
        }
        if !is_number_literal(text) {
            return Err(Error::Syntax(body));
        }
        Ok(text.to_owned())
    }
}

/// `["-"] (%x30 / (%x31-39 *DIGIT)) ["." 1*DIGIT] [%i"e" ["-" / "+"] 1*DIGIT]`.
pub fn is_number_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if b.get(i) == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        let digits = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == digits {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'-' | b'+')) {
            i += 1;
        }
        let digits = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == digits {
            return false;
        }
    }
    i == b.len()
}

/// Checks for the data model errors.
fn check(message: &Message) -> Result<(), Error> {
    // No variable may be declared twice, or declared after it was used. A
    // use is one in an earlier declaration or in the declaration's own
    // expression, except that an .input's operand is the variable itself.
    let mut declared: Vec<&str> = Vec::new();
    let mut used: Vec<String> = Vec::new();
    for d in &message.declarations {
        let e = d.expression();
        let mut here = Vec::new();
        variables(e, &mut here);
        if let Declaration::Input { name, .. } = d {
            // Its operand is the argument it declares.
            if let Some(pos) = here.iter().position(|v| v == name) {
                here.remove(pos);
            }
        }
        used.extend(here.iter().cloned());
        let name = d.name();
        if declared.contains(&name) || used.iter().any(|v| v == name) {
            return Err(Error::DuplicateDeclaration(name.to_owned()));
        }
        declared.push(name);
        check_options(e.function.as_ref().map(|f| &f.options[..]))?;
    }
    let mut patterns = Vec::new();
    match &message.body {
        Body::Pattern(p) => patterns.push(p),
        Body::Matcher {
            selectors,
            variants,
        } => {
            for s in selectors {
                if !annotated(message, s) {
                    return Err(Error::MissingSelectorAnnotation);
                }
            }
            let mut seen: Vec<&Vec<Key>> = Vec::new();
            let mut fallback = false;
            for v in variants {
                if v.keys.len() != selectors.len() {
                    return Err(Error::VariantKeyMismatch);
                }
                if seen.contains(&&v.keys) {
                    return Err(Error::DuplicateVariant);
                }
                seen.push(&v.keys);
                fallback |= v.keys.iter().all(|k| *k == Key::Star);
                patterns.push(&v.pattern);
            }
            if !fallback {
                return Err(Error::MissingFallbackVariant);
            }
        }
    }
    for p in patterns {
        for part in p {
            match part {
                Part::Expression(e) => check_options(e.function.as_ref().map(|f| &f.options[..]))?,
                Part::Markup(m) => check_options(Some(&m.options))?,
                Part::Text(_) => {}
            }
        }
    }
    Ok(())
}

fn check_options(options: Option<&[(String, Operand)]>) -> Result<(), Error> {
    let options = options.unwrap_or_default();
    for (i, (name, _)) in options.iter().enumerate() {
        if options[..i].iter().any(|(n, _)| n == name) {
            return Err(Error::DuplicateOptionName(name.clone()));
        }
    }
    Ok(())
}

/// Collects the variables an expression uses, as its operand or as option
/// values.
fn variables(e: &Expression, out: &mut Vec<String>) {
    if let Some(Operand::Variable(v)) = &e.operand {
        out.push(v.clone());
    }
    if let Some(f) = &e.function {
        for (_, value) in &f.options {
            if let Operand::Variable(v) = value {
                out.push(v.clone());
            }
        }
    }
}

/// Whether a selector's variable is declared with a function, directly or
/// through other declarations.
fn annotated(message: &Message, name: &str) -> bool {
    let mut name = name;
    for _ in 0..=message.declarations.len() {
        let Some(d) = message.declarations.iter().find(|d| d.name() == name) else {
            return false;
        };
        let e = d.expression();
        if e.function.is_some() {
            return true;
        }
        match &e.operand {
            Some(Operand::Variable(v)) if matches!(d, Declaration::Local { .. }) => name = v,
            _ => return false,
        }
    }
    false
}
