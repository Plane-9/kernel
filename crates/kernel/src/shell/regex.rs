use alloc::{boxed::Box, vec, vec::Vec};
use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// Basic: `\(`, `\|`, `\{`, `\+` and `\?` are operators; bare, they are literal.
    Basic,
    /// Extended: `(`, `|`, `{`, `+` and `?` are operators.
    Extended,
    /// Every character is literal.
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    UnmatchedParen,
    UnmatchedBracket,
    BadInterval,
    TrailingBackslash,
    UnknownClass,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::UnmatchedParen => "unmatched ( or )",
            Error::UnmatchedBracket => "unmatched [, [^, [:, [., or [=",
            Error::BadInterval => "invalid content of \\{\\}",
            Error::TrailingBackslash => "trailing backslash (\\)",
            Error::UnknownClass => "invalid character class",
        })
    }
}

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Set {
        negated: bool,
        items: Vec<SetItem>,
    },
    Start,
    End,
    /// Alternatives, each a sequence.
    Group(Vec<Vec<Node>>),
    Repeat(Box<Node>, usize, Option<usize>),
}

#[derive(Debug, Clone, Copy)]
enum SetItem {
    Range(char, char),
    Class(Class),
}

#[derive(Debug, Clone, Copy)]
enum Class {
    Alpha,
    Digit,
    Alnum,
    Upper,
    Lower,
    Space,
    Punct,
    Word,
}

impl Class {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "alpha" => Class::Alpha,
            "digit" => Class::Digit,
            "alnum" => Class::Alnum,
            "upper" => Class::Upper,
            "lower" => Class::Lower,
            "space" => Class::Space,
            "punct" => Class::Punct,
            _ => return None,
        })
    }

    fn contains(self, c: char) -> bool {
        match self {
            Class::Alpha => c.is_alphabetic(),
            Class::Digit => c.is_ascii_digit(),
            Class::Alnum => c.is_alphanumeric(),
            Class::Upper => c.is_uppercase(),
            Class::Lower => c.is_lowercase(),
            Class::Space => c.is_whitespace(),
            Class::Punct => c.is_ascii_punctuation(),
            Class::Word => is_word(c),
        }
    }
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
pub struct Regex {
    alternatives: Vec<Vec<Node>>,
    ignore_case: bool,
}

impl Regex {
    pub fn new(pattern: &str, syntax: Syntax, ignore_case: bool) -> Result<Self, Error> {
        let pattern: Vec<char> = if ignore_case {
            pattern.chars().map(fold).collect()
        } else {
            pattern.chars().collect()
        };
        let alternatives = if syntax == Syntax::Fixed {
            vec![pattern.into_iter().map(Node::Char).collect()]
        } else {
            let mut parser = Parser {
                chars: &pattern,
                pos: 0,
                extended: syntax == Syntax::Extended,
            };
            let alternatives = parser.alternatives(0)?;
            if parser.pos < pattern.len() {
                return Err(Error::UnmatchedParen);
            }
            alternatives
        };
        Ok(Self {
            alternatives,
            ignore_case,
        })
    }

    /// The leftmost match in `text` starting at or after `from` that `accept` takes,
    /// as a `(start, end)` range of char indexes.
    pub fn find(
        &self,
        text: &[char],
        from: usize,
        mut accept: impl FnMut(usize, usize) -> bool,
    ) -> Option<(usize, usize)> {
        let folded: Vec<char>;
        let text = if self.ignore_case {
            folded = text.iter().copied().map(fold).collect();
            &folded[..]
        } else {
            text
        };
        let matcher = Matcher { text };
        for start in from..=text.len() {
            let mut end = None;
            let found = self.alternatives.iter().any(|seq| {
                matcher.seq(seq, start, &mut |e| {
                    let ok = accept(start, e);
                    if ok {
                        end = Some(e);
                    }
                    ok
                })
            });
            if found {
                return end.map(|end| (start, end));
            }
        }
        None
    }
}

/// Case folding for `-i`.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

struct Parser<'a> {
    chars: &'a [char],
    pos: usize,
    extended: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek2(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    /// Whether the next token is the operator `op`, spelled `op` or `\op` depending on the syntax.
    fn at_op(&self, op: char) -> bool {
        if self.extended {
            self.peek() == Some(op)
        } else {
            self.peek() == Some('\\') && self.peek2() == Some(op)
        }
    }

    fn eat_op(&mut self) {
        self.pos += if self.extended { 1 } else { 2 };
    }

    fn alternatives(&mut self, depth: usize) -> Result<Vec<Vec<Node>>, Error> {
        let mut alternatives = vec![self.sequence(depth)?];
        while self.at_op('|') {
            self.eat_op();
            alternatives.push(self.sequence(depth)?);
        }
        Ok(alternatives)
    }

    fn sequence(&mut self, depth: usize) -> Result<Vec<Node>, Error> {
        let mut nodes = Vec::new();
        while self.peek().is_some() && !self.at_op('|') {
            if self.at_op(')') {
                if depth == 0 {
                    return Err(Error::UnmatchedParen);
                }
                break;
            }
            let atom = self.atom(nodes.is_empty(), depth)?;
            let atom = self.quantifiers(atom)?;
            nodes.push(atom);
        }
        Ok(nodes)
    }

    fn atom(&mut self, at_start: bool, depth: usize) -> Result<Node, Error> {
        if self.at_op('(') {
            self.eat_op();
            let alternatives = self.alternatives(depth + 1)?;
            if !self.at_op(')') {
                return Err(Error::UnmatchedParen);
            }
            self.eat_op();
            return Ok(Node::Group(alternatives));
        }
        let c = self.peek().expect("sequence checks for the end");
        self.pos += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '[' => self.set()?,
            // A leading `*` has nothing to repeat, so it is literal.
            '*' if at_start => Node::Char('*'),
            '\\' => {
                let Some(escaped) = self.peek() else {
                    return Err(Error::TrailingBackslash);
                };
                self.pos += 1;
                let class = |class, negated| Node::Set {
                    negated,
                    items: vec![SetItem::Class(class)],
                };
                match escaped {
                    'w' => class(Class::Word, false),
                    'W' => class(Class::Word, true),
                    's' => class(Class::Space, false),
                    'S' => class(Class::Space, true),
                    other => Node::Char(other),
                }
            }
            other => Node::Char(other),
        })
    }

    fn quantifiers(&mut self, mut atom: Node) -> Result<Node, Error> {
        loop {
            let (min, max) = if self.peek() == Some('*') {
                self.pos += 1;
                (0, None)
            } else if self.at_op('+') {
                self.eat_op();
                (1, None)
            } else if self.at_op('?') {
                self.eat_op();
                (0, Some(1))
            } else if self.at_op('{') {
                self.eat_op();
                self.interval()?
            } else {
                return Ok(atom);
            };
            atom = Node::Repeat(Box::new(atom), min, max);
        }
    }

    /// `{n}`, `{n,}`, `{,m}` or `{n,m}`, after the opening brace.
    fn interval(&mut self) -> Result<(usize, Option<usize>), Error> {
        let min = self.number();
        let max = if self.peek() == Some(',') {
            self.pos += 1;
            self.number()
        } else {
            Some(min.ok_or(Error::BadInterval)?)
        };
        if !self.at_op('}') {
            return Err(Error::BadInterval);
        }
        self.eat_op();
        let min = min.unwrap_or(0);
        if max.is_some_and(|max| max < min) {
            return Err(Error::BadInterval);
        }
        Ok((min, max))
    }

    fn number(&mut self) -> Option<usize> {
        let mut n: Option<usize> = None;
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            self.pos += 1;
            n = Some(
                n.unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit as usize),
            );
        }
        n
    }

    /// A bracket expression, after the `[`.
    fn set(&mut self) -> Result<Node, Error> {
        let negated = self.peek() == Some('^');
        if negated {
            self.pos += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or(Error::UnmatchedBracket)?;
            self.pos += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            if c == '[' && self.peek() == Some(':') {
                let rest = &self.chars[self.pos + 1..];
                let len = rest
                    .windows(2)
                    .position(|w| w == [':', ']'])
                    .ok_or(Error::UnmatchedBracket)?;
                let name: alloc::string::String = rest[..len].iter().collect();
                items.push(SetItem::Class(
                    Class::from_name(&name).ok_or(Error::UnknownClass)?,
                ));
                self.pos += 1 + len + 2;
                continue;
            }
            if self.peek() == Some('-') && self.peek2().is_some_and(|end| end != ']') {
                let end = self.peek2().expect("just checked");
                self.pos += 2;
                items.push(SetItem::Range(c, end));
            } else {
                items.push(SetItem::Range(c, c));
            }
        }
        Ok(Node::Set { negated, items })
    }
}

struct Matcher<'a> {
    text: &'a [char],
}

impl Matcher<'_> {
    /// Matches `nodes` at `pos`, then hands each possible end to `k` until it accepts one.
    fn seq(&self, nodes: &[Node], pos: usize, k: &mut dyn FnMut(usize) -> bool) -> bool {
        match nodes.split_first() {
            None => k(pos),
            Some((first, rest)) => self.node(first, pos, &mut |p| self.seq(rest, p, k)),
        }
    }

    fn node(&self, node: &Node, pos: usize, k: &mut dyn FnMut(usize) -> bool) -> bool {
        match node {
            Node::Start => pos == 0 && k(pos),
            Node::End => pos == self.text.len() && k(pos),
            Node::Group(alternatives) => alternatives.iter().any(|seq| self.seq(seq, pos, k)),
            Node::Repeat(inner, min, max) => self.repeat(inner, *min, *max, 0, pos, k),
            Node::Char(c) => self.text.get(pos) == Some(c) && k(pos + 1),
            Node::Any => pos < self.text.len() && k(pos + 1),
            Node::Set { negated, items } => {
                let Some(&c) = self.text.get(pos) else {
                    return false;
                };
                let inside = items.iter().any(|item| match *item {
                    SetItem::Range(lo, hi) => (lo..=hi).contains(&c),
                    SetItem::Class(class) => class.contains(c),
                });
                inside != *negated && k(pos + 1)
            }
        }
    }

    /// Greedy: tries one more repetition before stopping.
    fn repeat(
        &self,
        inner: &Node,
        min: usize,
        max: Option<usize>,
        count: usize,
        pos: usize,
        k: &mut dyn FnMut(usize) -> bool,
    ) -> bool {
        if max.is_none_or(|max| count < max)
            && self.node(inner, pos, &mut |p| {
                // An empty repetition past the minimum would loop forever.
                (p != pos || count < min) && self.repeat(inner, min, max, count + 1, p, k)
            })
        {
            return true;
        }
        count >= min && k(pos)
    }
}
