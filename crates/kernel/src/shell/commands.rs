// SPDX-License-Identifier: MPL-2.0

use super::{
    Shell,
    io::{Io, Status},
};
use crate::shell::coreutils;

pub type Command = fn(&mut Shell, &mut Io, &[&str]) -> Status;

pub const COMMANDS: &[(&str, Command)] = &[
    ("cat", coreutils::cat),
    ("cd", coreutils::cd),
    ("clear", coreutils::clear),
    ("echo", coreutils::echo),
    ("exit", coreutils::exit),
    ("help", coreutils::help),
    ("ls", coreutils::ls),
    ("mkdir", coreutils::mkdir),
    ("pwd", coreutils::pwd),
    ("rm", coreutils::rm),
    ("touch", coreutils::touch),
];

pub fn find(name: &str) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|&(_, command)| command)
}
