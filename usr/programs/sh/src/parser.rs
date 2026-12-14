use alloc::{boxed::Box, string::String, vec::Vec};

pub struct Command {
    pub args: Vec<String>,
    pub redir_in: Option<String>,
    pub redir_out: Option<String>,
    pub redir_append: Option<String>,
}

struct Pipeline {
    pub nodes: Vec<Command>,
    pub background: bool,
}

enum Node {
    And { lhs: Box<Node>, rhs: Box<Node>, background: bool },
    Or { lhs: Box<Node>, rhs: Box<Node>, background: bool },
    Pipeline(Pipeline),
}

pub struct List {
    pub nodes: Vec<Node>,
}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}