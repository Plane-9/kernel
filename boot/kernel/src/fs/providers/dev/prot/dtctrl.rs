//! Defines the Data-Ctrl protocol for devices.
//!
//! This protocol provides a way for devices to expose a control interface and a
//! data interface as two separate files. The files are "data" and "ctrl".
//!
//! To implement this protocol, the DataCtrlProtocol trait must be implemented.
//! Implementing this trail will automatically implement the Device trait.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::fs::providers::dev::Device;

pub trait DataCtrlProtocol: Send + Sync {
    fn data_permisions(&self) -> fsp::Permissions {
        fsp::Permissions::from_octal(0o600)
    }

    fn ctrl_permisions(&self) -> fsp::Permissions {
        fsp::Permissions::from_octal(0o444)
    }

    fn data_size(&self) -> u64;
    fn data_poll(&self) -> u32 {
        fsp::POLL_IN | fsp::POLL_OUT
    }

    fn data_read(&self, offset: u64, buf: &mut [u8]) -> fsp::Result<usize>;
    fn data_write(&self, offset: u64, buf: &[u8]) -> fsp::Result<usize>;

    fn ctrl_read(&self) -> Control;
    fn ctrl_write(&self, requests: Vec<ControlRequest>) -> fsp::Result<()>;
}

const FILES: &[&str] = &["data", "ctrl"];
const DATA: usize = 0;
const CTRL: usize = 1;

impl<T: DataCtrlProtocol> Device for T {
    fn files(&self) -> Option<&'static [&'static str]> {
        Some(FILES)
    }

    fn perms(&self, file: usize) -> fsp::Permissions {
        match file {
            DATA => self.data_permisions(),
            CTRL => self.ctrl_permisions(),
            _ => fsp::Permissions::from_octal(0o444),
        }
    }

    fn size(&self, file: usize) -> Option<u64> {
        if file == CTRL {
            None
        } else {
            Some(self.data_size())
        }
    }

    fn poll(&self, file: usize) -> u32 {
        match file {
            DATA => self.data_poll(),
            _ => fsp::POLL_IN | fsp::POLL_OUT,
        }
    }

    fn read(&self, file: usize, offset: u64, buf: &mut [u8]) -> fsp::Result<usize> {
        match file {
            CTRL => {
                let data = self.ctrl_read().build();
                let start = (offset as usize).min(data.len());
                let len = (data.len() - start).min(buf.len());

                buf[..len].copy_from_slice(&data.as_bytes()[start..start + len]);
                Ok(len)
            }
            DATA => self.data_read(offset, buf),
            _ => unreachable!(),
        }
    }

    fn write(&self, file: usize, offset: u64, buf: &[u8]) -> fsp::Result<usize> {
        match file {
            CTRL => {
                let data = String::from_utf8_lossy(buf);
                self.ctrl_write(ControlRequest::parse(&data))
                    .map(|_| buf.len())
            }
            DATA => self.data_write(offset, buf),
            _ => unreachable!(),
        }
    }
}

pub struct ControlRequest {
    pub key: String,
    pub value: Option<String>,
}

impl ControlRequest {
    /// One `key=value` request per line; empty lines are skipped.
    pub fn parse(data: &str) -> Vec<Self> {
        data.split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| match line.split_once('=') {
                Some((key, value)) => Self {
                    key: key.to_string(),
                    value: Some(unescape(value)),
                },
                None => Self {
                    key: line.to_string(),
                    value: None,
                },
            })
            .collect()
    }
}

/// Keeps a value on one line: a newline is written `\n`, a backslash `\\`.
fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

pub struct Control {
    data: String,
}

impl Control {
    pub fn new() -> Self {
        Self {
            data: String::new(),
        }
    }

    pub fn add(&mut self, key: &str, value: Option<&str>) {
        let line = match value {
            Some(value) => format!("{key}={}\n", escape(value)),
            None => format!("{key}=\n"),
        };
        self.data.push_str(&line);
    }

    pub fn build(self) -> String {
        self.data
    }
}
