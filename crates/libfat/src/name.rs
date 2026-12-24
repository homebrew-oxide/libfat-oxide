// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Long names in UTF-16, and the short names of eight and three characters that every file has.

use alloc::string::String;
use core::fmt::Write;

use crate::{Error, Result};

/// Longest name in UTF-16 units.
pub(crate) const MAX_LONG: usize = 255;

/// Units of a long name in one directory entry.
pub(crate) const UNITS_PER_ENTRY: usize = 13;

/// Entries of the longest name.
pub(crate) const MAX_LONG_ENTRIES: usize = MAX_LONG.div_ceil(UNITS_PER_ENTRY);

/// Largest number that makes a short name unique.
pub(crate) const MAX_TAIL: u32 = 999_999;

/// Upper half of code page 437, for short names from DOS.
const CODE_PAGE: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
                         └┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn from_code_page(byte: u8) -> char {
    match byte.checked_sub(0x80) {
        Some(index) => CODE_PAGE.chars().nth(index.into()).unwrap_or('_'),
        None => byte.into(),
    }
}

/// Text of a volume label.
pub(crate) fn label(bytes: &[u8; 11]) -> String {
    let text: String = bytes.iter().map(|b| from_code_page(*b)).collect();
    text.trim_end_matches([' ', '\0']).into()
}

/// Removes what FAT ignores at the end of names.
pub(crate) fn trim(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

/// Checks a new name that went through [`trim`], and returns its length in UTF-16 units.
#[doc(alias = "_FAT_directory_lfnLength")]
pub(crate) fn check(name: &str) -> Result<usize> {
    let is_allowed = |c: char| c >= ' ' && !"\\/:*?\"<>|".contains(c);
    let len = name.encode_utf16().count();
    if (1..=MAX_LONG).contains(&len) && name.chars().all(is_allowed) {
        Ok(len)
    } else {
        Err(Error::InvalidName)
    }
}

/// Whether two names stand for the same file.
#[doc(alias = "_FAT_directory_mbsncasecmp")]
fn is_same(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> bool {
    a.flat_map(char::to_lowercase).eq(b.flat_map(char::to_lowercase))
}

/// The name of eight and three characters in a directory entry, padded with spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShortName(pub [u8; 11]);

impl ShortName {
    pub const DOT: Self = Self(*b".          ");
    pub const DOT_DOT: Self = Self(*b"..         ");

    /// Writes the name with a period in it. The flags come from the entry and tell which part has
    /// small letters.
    #[doc(alias = "_FAT_directory_entryGetAlias")]
    fn chars(self, flags: u8) -> impl Iterator<Item = char> {
        const SMALL_BASE: u8 = 0x08;
        const SMALL_EXTENSION: u8 = 0x10;

        let mut bytes = self.0;
        // This stands for a letter that marks deleted entries.
        if bytes[0] == 0x05 {
            bytes[0] = 0xe5;
        }
        if flags & SMALL_BASE != 0 {
            bytes[..8].make_ascii_lowercase();
        }
        if flags & SMALL_EXTENSION != 0 {
            bytes[8..].make_ascii_lowercase();
        }
        let len = |part: &[u8]| part.iter().rposition(|b| *b != b' ').map_or(0, |last| last + 1);
        let (base, extension) = (len(&bytes[..8]), len(&bytes[8..]));
        let period = (extension > 0 && base > 0).then_some('.');
        let text = move |range: core::ops::Range<usize>| range.map(move |i| bytes[i]);
        text(0..base)
            .map(from_code_page)
            .chain(period)
            .chain(text(8..8 + extension).map(from_code_page))
    }

    #[doc(alias = "_FAT_directory_createAlias")]
    pub fn checksum(self) -> u8 {
        self.0.iter().fold(0, |sum: u8, byte| sum.rotate_right(1).wrapping_add(*byte))
    }

    /// The number at the end of the first part, if the name is otherwise the same as `base`.
    fn tail(self, base: Self) -> Option<u32> {
        let mark = self.0[..8].iter().rposition(|b| *b == b'~')?;
        let digits = &self.0[mark + 1..8];
        let is_number =
            matches!(digits, [b'1'..=b'9', rest @ ..] if rest.iter().all(u8::is_ascii_digit));
        let is_same = self.0[..mark] == base.0[..mark] && self.0[8..] == base.0[8..];
        (is_number && is_same)
            .then(|| digits.iter().fold(0, |number, digit| number * 10 + u32::from(digit - b'0')))
    }

    /// Puts a number of up to [`MAX_TAIL`] at the end of the first part.
    pub fn with_tail(mut self, number: u32) -> Self {
        let mut end = 7;
        let mut rest = number;
        while rest > 0 {
            self.0[end] = b'0' + (rest % 10) as u8;
            rest /= 10;
            end -= 1;
        }
        self.0[end] = b'~';
        self
    }
}

/// How a new file is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewName {
    /// The short name says it all.
    Short(ShortName),
    /// There is a long name, and the short name is the same in capital letters.
    Capitals(ShortName),
    /// There is a long name, and the short name needs a number.
    Numbered(ShortName),
}

/// The capital letter that stands for a character in a short name, or an underscore.
fn to_short(c: char) -> u8 {
    let mut capitals = c.to_uppercase();
    match (capitals.next(), capitals.next()) {
        (Some(c), None) if c.is_ascii() && !"\\/:;*?\"<>|&+,=[] ".contains(c) => c as u8,
        _ => b'_',
    }
}

impl NewName {
    /// Finds the short name for a name that went through [`check`].
    pub fn new(name: &str) -> Self {
        let mut short = [b' '; 11];
        let start = name.trim_start_matches('.');
        let (base, _) = start.split_once('.').unwrap_or((start, ""));
        let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);

        let letters = base.chars().filter(|c| *c != ' ').map(to_short);
        let len = short[..8].iter_mut().zip(letters).map(|(place, c)| *place = c).count();
        // Spaces do not appear, but take up a place.
        let letters = extension.chars().take(3).filter(|c| *c != ' ').map(to_short);
        let extension_len = short[8..].iter_mut().zip(letters).map(|(place, c)| *place = c).count();

        let bytes = |range: core::ops::Range<usize>| short[range].iter().map(|b| char::from(*b));
        let period = (extension_len > 0).then_some('.');
        let written = || bytes(0..len).chain(period).chain(bytes(8..8 + extension_len));
        if written().eq(name.chars()) {
            Self::Short(ShortName(short))
        } else if written().eq(name.chars().map(|c| c.to_ascii_uppercase())) {
            Self::Capitals(ShortName(short))
        } else {
            short[len..8].fill(b'_');
            Self::Numbered(ShortName(short))
        }
    }

    pub fn short(self) -> ShortName {
        match self {
            Self::Short(short) | Self::Capitals(short) | Self::Numbered(short) => short,
        }
    }
}

/// The name of a directory entry, as it was read.
pub(crate) struct FoundName {
    units: [u16; MAX_LONG_ENTRIES * UNITS_PER_ENTRY],
    /// Length of the long name, or 0 if there is none.
    len: usize,
    short: ShortName,
    flags: u8,
}

impl FoundName {
    pub const fn new() -> Self {
        Self {
            units: [0; MAX_LONG_ENTRIES * UNITS_PER_ENTRY],
            len: 0,
            short: ShortName([b' '; 11]),
            flags: 0,
        }
    }

    /// Stores a part of a long name. The last part comes first.
    pub fn set_part(&mut self, index: usize, units: [u16; UNITS_PER_ENTRY]) {
        self.units[index * UNITS_PER_ENTRY..][..UNITS_PER_ENTRY].copy_from_slice(&units);
    }

    /// Finishes the name. `parts` is the number of parts of the long name.
    pub fn finish(&mut self, parts: usize, short: ShortName, flags: u8) {
        let units = &self.units[..parts * UNITS_PER_ENTRY];
        let len = units.iter().position(|unit| *unit == 0).unwrap_or(units.len());
        // Text that is not valid cannot be written as a path. The short name can.
        let is_text = char::decode_utf16(units[..len].iter().copied()).all(|c| c.is_ok());
        self.len = if is_text && len <= MAX_LONG { len } else { 0 };
        self.short = short;
        self.flags = flags;
    }

    fn long_chars(&self) -> impl Iterator<Item = char> {
        char::decode_utf16(self.units[..self.len].iter().copied()).filter_map(|c| c.ok())
    }

    /// Whether the long or the short name is the same as one that went through [`trim`].
    pub fn matches(&self, name: &str) -> bool {
        let ignored = self.units[..self.len].iter().rev();
        let ignored = ignored.take_while(|unit| [0x2e, 0x20].contains(unit)).count();
        let long = char::decode_utf16(self.units[..self.len - ignored].iter().copied());
        self.len > 0 && is_same(long.filter_map(|c| c.ok()), name.chars())
            || is_same(self.short.chars(0), name.chars())
    }

    /// The numbers that the short and the long name take away from new short names.
    pub fn tails(&self, base: ShortName) -> [Option<u32>; 2] {
        let long = match (1..=12).contains(&self.len) {
            true => {
                let mut text = String::new();
                self.long_chars().for_each(|c| text.push(c));
                match NewName::new(&text) {
                    NewName::Short(short) | NewName::Capitals(short) => short.tail(base),
                    NewName::Numbered(_) => None,
                }
            }
            false => None,
        };
        [self.short.tail(base), long]
    }
}

/// Shows the long name, or the short one if there is no other.
impl core::fmt::Display for FoundName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.len > 0 {
            self.long_chars().try_for_each(|c| f.write_char(c))
        } else {
            self.short.chars(self.flags).try_for_each(|c| f.write_char(c))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::ToString;

    fn new(name: &str) -> (&'static str, [u8; 11]) {
        match NewName::new(name) {
            NewName::Short(short) => ("short", short.0),
            NewName::Capitals(short) => ("capitals", short.0),
            NewName::Numbered(short) => ("numbered", short.0),
        }
    }

    #[test]
    fn short_names() {
        for (name, kind, short) in [
            ("README.TXT", "short", b"README  TXT"),
            ("A", "short", b"A          "),
            ("12345678.123", "short", b"12345678123"),
            ("readme.txt", "capitals", b"README  TXT"),
            ("Boot", "capitals", b"BOOT       "),
            ("a long name.text", "numbered", b"ALONGNAMTEX"),
            ("123456789", "numbered", b"12345678   "),
            ("a.b.c", "numbered", b"A_______C  "),
            (".profile", "numbered", b"PROFILE_PRO"),
            ("a+b.t xt", "numbered", b"A_B_____TX "),
            ("höhe.ß", "numbered", b"H_HE_____  "),
            ("日本.txt", "numbered", b"________TXT"),
            ("ıſ", "numbered", b"IS______   "),
        ] {
            assert_eq!(new(name), (kind, *short), "{name}");
        }
    }

    #[test]
    fn numbers_make_names_unique() {
        let base = ShortName(*b"LONGFILETXT");
        assert_eq!(&base.with_tail(1).0, b"LONGFI~1TXT");
        assert_eq!(&base.with_tail(MAX_TAIL).0, b"L~999999TXT");
        for number in [1, 9, 10, 4711, MAX_TAIL] {
            assert_eq!(base.with_tail(number).tail(base), Some(number));
        }
        for other in
            [b"LONGFI~1TX ", b"LONGFA~1TXT", b"LONGFI~0TXT", b"LONGFILETXT", b"LONG~1  TXT"]
        {
            assert_eq!(ShortName(*other).tail(base), None);
        }

        let mut found = FoundName::new();
        let mut units = [0; UNITS_PER_ENTRY];
        units.iter_mut().zip("longfi~3.txt".encode_utf16()).for_each(|(unit, c)| *unit = c);
        found.set_part(0, units);
        found.finish(1, base.with_tail(12), 0);
        assert_eq!(found.tails(base), [Some(12), Some(3)]);
    }

    #[test]
    fn names_ignore_case() {
        let mut found = FoundName::new();
        found.finish(0, ShortName(*b"\x9aBER    TXT"), 0x18);
        assert_eq!(found.to_string(), "Über.txt");
        assert!(found.matches("ÜBER.TXT") && found.matches("über.txt"));
        assert!(!found.matches("über") && !found.matches("über.tx"));

        let mut units = [0xffff; UNITS_PER_ENTRY];
        let long = "Straße 🎮. ".encode_utf16().chain([0]);
        units.iter_mut().zip(long).for_each(|(unit, c)| *unit = c);
        found.set_part(0, units);
        found.finish(1, ShortName(*b"STRA_E~1   "), 0);
        assert_eq!(found.to_string(), "Straße 🎮. ");
        assert!(found.matches("STRAßE 🎮") && found.matches("stra_e~1"));

        // Half of a pair is no text.
        units[0] = 0xd83c;
        found.set_part(0, units);
        found.finish(1, ShortName(*b"STRA_E~1   "), 0);
        assert_eq!(found.to_string(), "STRA_E~1");
    }

    #[test]
    fn checks_names() {
        assert_eq!(check("ab ü🎮"), Ok(6));
        assert_eq!(check(&"x".repeat(255)), Ok(255));
        for name in ["", "a/b", "a\\b", "a:b", "a*", "?", "\"", "<", ">", "|", "a\n"] {
            assert_eq!(check(name), Err(Error::InvalidName));
        }
        assert_eq!(check(&"x".repeat(256)), Err(Error::InvalidName));
        assert_eq!((trim("a. ."), trim("..."), trim(" a")), ("a", "", " a"));
        assert_eq!(ShortName(*b"README  TXT").checksum(), 0x73);
        assert_eq!((ShortName::DOT.chars(0).count(), ShortName::DOT_DOT.chars(0).count()), (1, 2));
    }
}
