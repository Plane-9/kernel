use alloc::{boxed::Box, format, string::String, vec::Vec};

use crate::lexer::{Part, Token};

#[derive(Debug, Clone)]
pub struct Command {
    pub args: Vec<String>,
    pub redir_in: Option<String>,
    pub redir_out: Option<RedirectionWrite>,
    pub redir_err: Option<RedirectionWrite>,
}

#[derive(Debug, Clone)]
pub enum RedirectionWrite {
    Truncate(String),
    Append(String),
}

#[derive(Debug, Clone)]
pub struct ListItem {
    pub node: AndOr,
    pub background: bool,
}

#[derive(Debug, Clone)]
pub enum AndOr {
    And { lhs: Box<AndOr>, rhs: Box<AndOr> },
    Or { lhs: Box<AndOr>, rhs: Box<AndOr> },
    Pipeline(Vec<Command>),
}

#[derive(Debug, Clone)]
pub struct List {
    pub nodes: Vec<ListItem>,
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    fn word_to_string(parts: Vec<Part>) -> String {
        let mut result = String::new();

        for part in parts {
            result.push_str(&part.text);
        }

        result
    }

    fn parse_command(&mut self) -> Result<Command, String> {
        let mut command = Command {
            args: Vec::new(),
            redir_in: None,
            redir_out: None,
            redir_err: None,
        };

        loop {
            match self.peek() {
                Some(Token::Word(_)) => {
                    if let Some(Token::Word(parts)) = self.next() {
                        command.args.push(Self::word_to_string(parts));
                    }
                }

                Some(Token::RedirIn) => {
                    self.next();
                    command.redir_in = Some(self.parse_redir_target()?);
                }

                Some(Token::RedirOut) => {
                    self.next();
                    command.redir_out =
                        Some(RedirectionWrite::Truncate(self.parse_redir_target()?));
                }
                Some(Token::RedirOutAppend) => {
                    self.next();
                    command.redir_out = Some(RedirectionWrite::Append(self.parse_redir_target()?));
                }

                Some(Token::RedirErr) => {
                    self.next();
                    command.redir_err =
                        Some(RedirectionWrite::Truncate(self.parse_redir_target()?));
                }
                Some(Token::RedirErrAppend) => {
                    self.next();
                    command.redir_err = Some(RedirectionWrite::Append(self.parse_redir_target()?));
                }

                _ => break,
            }
        }

        if command.args.is_empty()
            && command.redir_in.is_none()
            && command.redir_out.is_none()
            && command.redir_err.is_none()
        {
            return Err(format!("Expected command, found {:?}", self.peek()));
        }

        Ok(command)
    }

    fn parse_redir_target(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Token::Word(parts)) => Ok(Self::word_to_string(parts)),
            Some(token) => Err(format!("Expected redirection target, found {:?}", token)),
            None => Err(String::from(
                "Expected redirection target, found end of input",
            )),
        }
    }

    fn parse_pipeline(&mut self) -> Result<AndOr, String> {
        let mut nodes = Vec::new();

        nodes.push(self.parse_command()?);

        while matches!(self.peek(), Some(Token::Pipe)) {
            self.next();
            nodes.push(self.parse_command()?);
        }

        Ok(AndOr::Pipeline(nodes))
    }

    fn parse_and_or(&mut self) -> Result<AndOr, String> {
        let mut lhs = self.parse_pipeline()?;

        loop {
            match self.peek() {
                Some(Token::And) => {
                    self.next();
                    let rhs = self.parse_pipeline()?;

                    lhs = AndOr::And {
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    };
                }

                Some(Token::Or) => {
                    self.next();
                    let rhs = self.parse_pipeline()?;

                    lhs = AndOr::Or {
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    };
                }

                _ => break,
            }
        }

        Ok(lhs)
    }

    pub fn parse(&mut self) -> Result<List, String> {
        let mut list = List { nodes: Vec::new() };

        loop {
            // Ignore consecutive command separators.
            while matches!(self.peek(), Some(Token::Newline | Token::Semi)) {
                self.next();
            }

            if self.peek().is_none() {
                break;
            }

            let node = self.parse_and_or()?;

            // Background execution also separates commands.
            let background = if matches!(self.peek(), Some(Token::Background)) {
                self.next();
                true
            } else {
                false
            };

            list.nodes.push(ListItem { node, background });

            if background {
                continue;
            }

            match self.peek() {
                None => break,

                Some(Token::Newline | Token::Semi) => continue,

                // `&` already separated the previous command.
                Some(token) => {
                    return Err(format!("Unexpected token {:?}", token));
                }
            }
        }

        Ok(list)
    }
}
