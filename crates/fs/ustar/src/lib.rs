// SPDX-License-Identifier: MPL-2.0

//! Read-only parser for flat `ustar` archives.

#![no_std]

const BLOCK: usize = 512;

/// A regular file of the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Truncated,
    BadHeader,
}

/// Returns the regular files in `archive`, stopping after the first error.
pub fn entries(archive: &[u8]) -> Entries<'_> {
    Entries { rest: archive }
}

pub struct Entries<'a> {
    rest: &'a [u8],
}

impl<'a> Entries<'a> {
    fn parse(&mut self) -> Result<Option<Entry<'a>>, Error> {
        loop {
            let (header, rest) = self
                .rest
                .split_first_chunk::<BLOCK>()
                .ok_or(Error::Truncated)?;
            if header.iter().all(|&b| b == 0) {
                return Ok(None);
            }
            if &header[257..262] != b"ustar" || octal(&header[148..156])? != checksum(header) {
                return Err(Error::BadHeader);
            }

            let size = usize::try_from(octal(&header[124..136])?).map_err(|_| Error::BadHeader)?;
            let data = rest.get(..size).ok_or(Error::Truncated)?;
            let padded = size
                .checked_next_multiple_of(BLOCK)
                .ok_or(Error::Truncated)?;
            self.rest = rest.get(padded..).ok_or(Error::Truncated)?;

            if matches!(header[156], b'0' | 0) {
                let name = text(&header[..100])?;
                return Ok(Some(Entry { name, data }));
            }
        }
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.parse().transpose();
        if !matches!(item, Some(Ok(_))) {
            // An empty end block, so later calls return `None`.
            self.rest = &[0; BLOCK];
        }
        item
    }
}

fn text(field: &[u8]) -> Result<&str, Error> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    core::str::from_utf8(&field[..end]).map_err(|_| Error::BadHeader)
}

fn octal(field: &[u8]) -> Result<u64, Error> {
    let digits = text(field)?.trim_matches(' ');
    u64::from_str_radix(digits, 8).map_err(|_| Error::BadHeader)
}

/// Returns the sum of the header bytes, with the checksum field read as spaces.
fn checksum(header: &[u8; BLOCK]) -> u64 {
    header
        .iter()
        .enumerate()
        .map(|(i, &b)| match i {
            148..156 => u64::from(b' '),
            _ => u64::from(b),
        })
        .sum()
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::vec::Vec;

    fn file(name: &str, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut header = [0u8; BLOCK];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let size = std::format!("{:011o}", data.len());
        header[124..135].copy_from_slice(size.as_bytes());
        header[156] = kind;
        header[257..263].copy_from_slice(b"ustar\0");
        let sum = std::format!("{:06o}\0 ", checksum(&header));
        header[148..156].copy_from_slice(sum.as_bytes());

        let mut out = header.to_vec();
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(BLOCK), 0);
        out
    }

    fn archive(files: &[Vec<u8>]) -> Vec<u8> {
        let mut out = files.concat();
        out.resize(out.len() + 2 * BLOCK, 0);
        out
    }

    #[test]
    fn reads_regular_files_and_skips_others() {
        let big = [7u8; BLOCK + 1];
        let tar = archive(&[
            file("a", b'0', b"hello"),
            file("dir/", b'5', b""),
            file("big", b'0', &big),
            file("empty", b'0', b""),
        ]);
        let found: Vec<_> = entries(&tar).map(Result::unwrap).collect();
        let expected = [("a", &b"hello"[..]), ("big", &big), ("empty", b"")];
        assert_eq!(found, expected.map(|(name, data)| Entry { name, data }));
    }

    #[test]
    fn empty_archive_has_no_entries() {
        assert_eq!(entries(&archive(&[])).next(), None);
    }

    #[test]
    fn rejects_a_corrupt_header() {
        let mut tar = archive(&[file("a", b'0', b"x")]);
        tar[0] = b'b';
        let mut found = entries(&tar);
        assert_eq!(found.next(), Some(Err(Error::BadHeader)));
        assert_eq!(found.next(), None);
    }

    #[test]
    fn rejects_truncated_data() {
        let tar = file("a", b'0', &[1; 600]);
        assert_eq!(
            entries(&tar[..BLOCK * 2]).next(),
            Some(Err(Error::Truncated))
        );
    }
}
