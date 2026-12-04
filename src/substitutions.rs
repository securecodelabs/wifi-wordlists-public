//! Explicit, simultaneous substitutions applied after casing/transliteration.
use anyhow::{Result, ensure};

pub const LEET: [&str; 12] = [
    "A=4", "E=3", "I=1", "O=0", "S=5", "T=7", "a=4", "e=3", "i=1", "o=0", "s=5", "t=7",
];

pub fn resolve(leet: bool, custom: &[String]) -> Result<Vec<String>> {
    ensure!(
        !leet || custom.is_empty(),
        "Use either --leet or --substitute, not both"
    );
    let mut mappings = if leet {
        LEET.iter().map(|value| (*value).to_owned()).collect()
    } else {
        custom.to_vec()
    };
    ensure!(mappings.len() <= 52, "At most 52 substitutions are allowed");
    let mut seen = [false; 128];
    for mapping in &mappings {
        let bytes = mapping.as_bytes();
        ensure!(
            bytes.len() == 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b'='
                && (b' '..=b'~').contains(&bytes[2]),
            "Substitution must be an ASCII letter, =, and one printable ASCII character"
        );
        ensure!(bytes[0] != bytes[2], "Substitution must change its letter");
        ensure!(
            !std::mem::replace(&mut seen[usize::from(bytes[0])], true),
            "Substitution source letters must be unique"
        );
    }
    mappings.sort();
    Ok(mappings)
}

pub(crate) struct Mapping([u8; 128]);

impl Mapping {
    /// Input has already been checked and canonicalized by `resolve`.
    pub(crate) fn new(mappings: &[String]) -> Self {
        let mut lookup = std::array::from_fn(|i| i as u8);
        for mapping in mappings {
            let bytes = mapping.as_bytes();
            lookup[usize::from(bytes[0])] = bytes[2];
        }
        Self(lookup)
    }

    pub(crate) fn variant(&self, word: &str) -> Option<String> {
        let variant: String = word
            .chars()
            .map(|c| {
                if c.is_ascii() {
                    char::from(self.0[c as usize])
                } else {
                    c
                }
            })
            .collect();
        (variant != word).then_some(variant)
    }
}
