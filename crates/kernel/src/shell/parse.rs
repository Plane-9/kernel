// SPDX-License-Identifier: MPL-2.0

use alloc::{string::String, vec::Vec};
use core::{fmt, iter::Peekable, str::Chars};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redirect {
    In(String),
    Out(String),
    Append(String),
    /// `<<delimiter`; the shell fills `body` with the lines that follow.
    Here {
        delimiter: String,
        body: String,
    },
}

impl Redirect {
    pub fn target(&self) -> &str {
        match self {
            Redirect::In(target) | Redirect::Out(target) | Redirect::Append(target) => target,
            Redirect::Here { delimiter, .. } => delimiter,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Command {
    pub args: Vec<String>,
    pub redirects: Vec<Redirect>,
}

impl Command {
    fn is_empty(&self) -> bool {
        self.args.is_empty() && self.redirects.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Commands joined by `|`, each one's stdout feeding the next one's stdin.
    pub pipeline: Vec<Command>,
    /// Joined by `&&`: runs only if the previous step succeeded.
    pub only_if_ok: bool,
    /// Ended by `&`: runs without the shell waiting for it.
    pub background: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    UnclosedQuote,
    MissingTarget(&'static str),
    MissingCommand(&'static str),
    Unexpected(char),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::UnclosedQuote => write!(f, "unclosed quote"),
            ParseError::MissingTarget(op) => write!(f, "expected a file after '{op}'"),
            ParseError::MissingCommand(op) => write!(f, "expected a command around '{op}'"),
            ParseError::Unexpected(c) => write!(f, "unexpected '{c}'"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    In,
    HereDoc,
    Out,
    Append,
    And,
    Semi,
    Background,
    Pipe,
}

pub fn parse(line: &str) -> Result<Vec<Step>, ParseError> {
    let mut steps = Vec::new();
    let mut pipeline = Vec::new();
    let mut command = Command::default();
    let mut only_if_ok = false;
    let mut tokens = tokenize(line)?.into_iter();

    while let Some(token) = tokens.next() {
        let (redirect, op): (fn(String) -> Redirect, _) = match token {
            Token::Word(word) => {
                command.args.push(word);
                continue;
            }
            Token::In => (Redirect::In, "<"),
            Token::HereDoc => (
                |delimiter| Redirect::Here {
                    delimiter,
                    body: String::new(),
                },
                "<<",
            ),
            Token::Out => (Redirect::Out, ">"),
            Token::Append => (Redirect::Append, ">>"),
            Token::Pipe => {
                if command.is_empty() {
                    return Err(ParseError::MissingCommand("|"));
                }
                pipeline.push(core::mem::take(&mut command));
                continue;
            }
            Token::And | Token::Semi | Token::Background => {
                let and = token == Token::And;
                let background = token == Token::Background;
                if command.is_empty() {
                    if !pipeline.is_empty() {
                        return Err(ParseError::MissingCommand("|"));
                    }
                    if and {
                        return Err(ParseError::MissingCommand("&&"));
                    }
                    if background {
                        return Err(ParseError::MissingCommand("&"));
                    }
                } else {
                    pipeline.push(core::mem::take(&mut command));
                    steps.push(Step {
                        pipeline: core::mem::take(&mut pipeline),
                        only_if_ok,
                        background,
                    });
                }
                only_if_ok = and;
                continue;
            }
        };
        match tokens.next() {
            Some(Token::Word(target)) => command.redirects.push(redirect(target)),
            _ => return Err(ParseError::MissingTarget(op)),
        }
    }

    if !command.is_empty() {
        pipeline.push(command);
        steps.push(Step {
            pipeline,
            only_if_ok,
            background: false,
        });
    } else if !pipeline.is_empty() {
        return Err(ParseError::MissingCommand("|"));
    } else if only_if_ok {
        return Err(ParseError::MissingCommand("&&"));
    }
    Ok(steps)
}

fn tokenize(line: &str) -> Result<Vec<Token>, ParseError> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();

    while let Some(&c) = chars.peek() {
        let token = match c {
            c if c.is_whitespace() => {
                chars.next();
                continue;
            }
            '<' => {
                chars.next();
                if chars.next_if_eq(&'<').is_some() {
                    tokens.push(Token::HereDoc);
                } else {
                    tokens.push(Token::In);
                }
                continue;
            }
            '>' => {
                chars.next();
                if chars.next_if_eq(&'>').is_some() {
                    tokens.push(Token::Append);
                } else {
                    tokens.push(Token::Out);
                }
                continue;
            }
            ';' => Token::Semi,
            '&' => {
                chars.next();
                if chars.next_if_eq(&'&').is_some() {
                    tokens.push(Token::And);
                } else {
                    tokens.push(Token::Background);
                }
                continue;
            }
            '|' => Token::Pipe,
            _ => {
                tokens.push(Token::Word(word(&mut chars)?));
                continue;
            }
        };
        chars.next();
        tokens.push(token);
    }
    Ok(tokens)
}

fn is_operator(c: char) -> bool {
    matches!(c, '<' | '>' | ';' | '&' | '|')
}

/// Reads one word, joining quoted parts: `a"b c"'d'` is `ab cd`.
fn word(chars: &mut Peekable<Chars>) -> Result<String, ParseError> {
    let mut word = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || is_operator(c) {
            break;
        }
        chars.next();
        match c {
            '\'' => loop {
                match chars.next() {
                    Some('\'') => break,
                    Some(c) => word.push(c),
                    None => return Err(ParseError::UnclosedQuote),
                }
            },
            '"' => loop {
                match chars.next() {
                    Some('"') => break,
                    Some('\\') if matches!(chars.peek(), Some('"' | '\\')) => {
                        word.push(chars.next().unwrap())
                    }
                    Some(c) => word.push(c),
                    None => return Err(ParseError::UnclosedQuote),
                }
            },
            '\\' => word.extend(chars.next()),
            c => word.push(c),
        }
    }
    Ok(word)
}
