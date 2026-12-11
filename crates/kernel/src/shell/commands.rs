// SPDX-License-Identifier: MPL-2.0

use super::{Shell, io::Status};
use crate::shell::coreutils;

/// Runs in the shell's own task, so it can change the shell: `cd`, `exit`.
pub type Builtin = fn(&mut Shell, &[&str]) -> Status;
/// Runs in a task of its own, reading and writing its descriptors 0, 1 and 2.
pub type Program = fn(&[&str]) -> Status;

#[derive(Clone, Copy)]
pub enum Kind {
    Builtin(Builtin),
    Program(Program),
}

pub const COMMANDS: &[(&str, Kind)] = &[
    ("cat", Kind::Program(coreutils::cat)),
    ("cd", Kind::Builtin(coreutils::cd)),
    ("clear", Kind::Program(coreutils::clear)),
    ("echo", Kind::Program(coreutils::echo)),
    ("exit", Kind::Builtin(coreutils::exit)),
    ("grep", Kind::Program(coreutils::grep)),
    ("head", Kind::Program(coreutils::head)),
    ("help", Kind::Program(coreutils::help)),
    ("ln", Kind::Program(coreutils::ln)),
    ("ls", Kind::Program(coreutils::ls)),
    ("mkdir", Kind::Program(coreutils::mkdir)),
    ("pwd", Kind::Program(coreutils::pwd)),
    ("rm", Kind::Program(coreutils::rm)),
    ("sleep", Kind::Program(coreutils::sleep)),
    ("tail", Kind::Program(coreutils::tail)),
    ("touch", Kind::Program(coreutils::touch)),
    ("xxd", Kind::Program(coreutils::xxd)),
];

pub fn find(name: &str) -> Option<Kind> {
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|&(_, kind)| kind)
}
