use alloc::{boxed::Box, format, string::String, vec::Vec};

use crate::lexer::{Part, Token};

#[derive(Debug, Clone)]
pub struct Command {
    pub args: Vec<String>,
    pub redir_in: Option<String>,
    pub redir_out: Option<String>,
    pub redir_append: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pub nodes: Vec<Command>,
    pub background: bool,
}

#[derive(Debug, Clone)]
pub enum Node {
    And {
        lhs: Box<Node>,
        rhs: Box<Node>,
        background: bool,
    },
    Or {
        lhs: Box<Node>,
        rhs: Box<Node>,
        background: bool,
    },
    Pipeline(Pipeline),
}

#[derive(Debug, Clone)]
pub struct List {
    pub nodes: Vec<Node>,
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

    fn expect(&mut self, expected: &Token) -> Result<(), String> {
        match self.next() {
            Some(token) if &token == expected => Ok(()),
            Some(token) => Err(format!(
                "Expected {:?}, found {:?}",
                expected, token
            )),
            None => Err(format!(
                "Expected {:?}, found end of input",
                expected
            )),
        }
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
            redir_append: None,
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
                    command.redir_out = Some(self.parse_redir_target()?);
                }

                Some(Token::RedirAppend) => {
                    self.next();
                    command.redir_append = Some(self.parse_redir_target()?);
                }

                _ => break,
            }
        }

        if command.args.is_empty()
            && command.redir_in.is_none()
            && command.redir_out.is_none()
            && command.redir_append.is_none()
        {
            return Err(format!(
                "Expected command, found {:?}",
                self.peek()
            ));
        }

        Ok(command)
    }

    fn parse_redir_target(&mut self) -> Result<String, String> {
        match self.next() {
            Some(Token::Word(parts)) => Ok(Self::word_to_string(parts)),
            Some(token) => Err(format!(
                "Expected redirection target, found {:?}",
                token
            )),
            None => Err(String::from(
                "Expected redirection target, found end of input"
            )),
        }
    }

    fn parse_pipeline(&mut self) -> Result<Node, String> {
        let mut pipeline = Pipeline {
            nodes: Vec::new(),
            background: false,
        };

        pipeline.nodes.push(self.parse_command()?);

        while matches!(self.peek(), Some(Token::Pipe)) {
            self.next();
            pipeline.nodes.push(self.parse_command()?);
        }

        Ok(Node::Pipeline(pipeline))
    }

    fn parse_and_or(&mut self) -> Result<Node, String> {
        let mut lhs = self.parse_pipeline()?;

        loop {
            match self.peek() {
                Some(Token::And) => {
                    self.next();
                    let rhs = self.parse_pipeline()?;

                    lhs = Node::And {
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                        background: false,
                    };
                }

                Some(Token::Or) => {
                    self.next();
                    let rhs = self.parse_pipeline()?;

                    lhs = Node::Or {
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                        background: false,
                    };
                }

                _ => break,
            }
        }

        Ok(lhs)
    }

    fn mark_background(node: &mut Node) {
        match node {
            Node::And { background, .. }
            | Node::Or { background, .. } => {
                *background = true;
            }

            Node::Pipeline(pipeline) => {
                pipeline.background = true;
            }
        }
    }

    pub fn parse(&mut self) -> Result<List, String> {
        let mut list = List {
            nodes: Vec::new(),
        };

        loop {
            // Ignore consecutive command separators.
            while matches!(
                self.peek(),
                Some(Token::Newline | Token::Semi)
            ) {
                self.next();
            }

            if self.peek().is_none() {
                break;
            }

            let mut node = self.parse_and_or()?;

            // Background execution also separates commands.
            if matches!(self.peek(), Some(Token::Background)) {
                self.next();
                Self::mark_background(&mut node);
            }

            list.nodes.push(node);

            match self.peek() {
                None => break,

                Some(Token::Newline | Token::Semi) => continue,

                // `&` already separated the previous command.
                Some(token) => {
                    return Err(format!(
                        "Unexpected token {:?}",
                        token
                    ));
                }
            }
        }

        Ok(list)
    }
}
