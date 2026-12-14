use alloc::{string::String, vec::Vec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexError {
    ReadNextLine,
    UnmatchedQuote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Word(Vec<Part>),
    Pipe,
    Or,
    And,
    Background,
    Newline,
    Semi,
    RedirIn,
    RedirOut,
    RedirOutAppend,
    RedirErr,
    RedirErrAppend,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    pub quote: Option<char>,
}

fn push(word: &mut Vec<Part>, c: char, quote: Option<char>) {
    match word.last_mut() {
        Some(p) if p.quote == quote => p.text.push(c),
        _ => word.push(Part {
            text: c.into(),
            quote,
        }),
    }
}

pub fn lex(input: &str) -> Result<Vec<Token>, LexError> {
    let mut chars = input.chars().peekable();
    let (mut tokens, mut word) = (Vec::new(), Vec::new());

    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                // Keeps empty strings like '' as an argument.
                word.push(Part {
                    text: String::new(),
                    quote: Some(c),
                });
                loop {
                    match chars.next().ok_or(LexError::UnmatchedQuote)? {
                        q if q == c => break,
                        '\\' if c == '"' && matches!(chars.peek(), Some('"' | '\\' | '$')) => {
                            push(&mut word, chars.next().unwrap(), Some('\''));
                        }
                        ch => push(&mut word, ch, Some(c)),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') if chars.peek().is_none() => return Err(LexError::ReadNextLine),
                Some('\n') => {} // line continuation
                Some(ch) => push(&mut word, ch, Some('\'')),
                None => return Err(LexError::ReadNextLine),
            },
            '2' if word.is_empty() && chars.peek() == Some(&'>') => {
                chars.next();
                tokens.push(if chars.next_if_eq(&'>').is_some() {
                    Token::RedirErrAppend
                } else {
                    Token::RedirErr
                });
            }
            '#' if word.is_empty() => while chars.next_if(|&ch| ch != '\n').is_some() {},
            ' ' | '\t' | '\n' | '|' | '&' | ';' | '<' | '>' => {
                if !word.is_empty() {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                }
                tokens.push(match c {
                    ' ' | '\t' => continue,
                    '\n' => Token::Newline,
                    '|' if chars.next_if_eq(&'|').is_some() => Token::Or,
                    '|' => Token::Pipe,
                    '&' if chars.next_if_eq(&'&').is_some() => Token::And,
                    '&' => Token::Background,
                    ';' => Token::Semi,
                    '<' => Token::RedirIn,
                    '>' if chars.next_if_eq(&'>').is_some() => Token::RedirOutAppend,
                    '>' => Token::RedirOut,
                    _ => unreachable!(),
                });
            }
            _ => push(&mut word, c, None),
        }
    }
    if !word.is_empty() {
        tokens.push(Token::Word(word));
    }
    Ok(tokens)
}
