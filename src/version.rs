//! Server versions and database-specs' version ranges (README, "Conventions": `since` inclusive, `until`
//! exclusive, `"8"` means `8.0.0`).

use std::fmt;

use crate::error::{Error, Result};

/// A server version: major, minor, patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Version {
            major,
            minor,
            patch,
        }
    }

    pub(crate) fn parts(self) -> [u32; 3] {
        [self.major, self.minor, self.patch]
    }
}

/// `8`, `8.0` or `8.0.13`; missing components are 0. Fails with `InvalidArgument`.
impl std::str::FromStr for Version {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        parse_version(text, "version")
            .map_err(|_| Error::InvalidArgument(format!("not a version: {text:?}")))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The components of a version in the bundle (`common.schema.json` `version`: `8`, `8.0` or `8.0.13`).
/// `field` names the place for the error message.
pub(crate) fn parse_components(text: &str, field: &str) -> Result<Vec<u32>> {
    let parts: Option<Vec<u32>> = text
        .split('.')
        .map(|p| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        })
        .collect();
    match parts {
        Some(parts) if parts.len() <= 3 => Ok(parts),
        _ => Err(Error::Parse(format!("{field}: not a version: {text:?}"))),
    }
}

/// A version in the bundle as a full version; missing components are 0.
pub(crate) fn parse_version(text: &str, field: &str) -> Result<Version> {
    let parts = parse_components(text, field)?;
    let part = |i: usize| parts.get(i).copied().unwrap_or(0);
    Ok(Version::new(part(0), part(1), part(2)))
}

/// A `since` / `until` range; both ends optional.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) since: Option<Version>,
    pub(crate) until: Option<Version>,
}

impl Range {
    pub(crate) fn parse(since: Option<&str>, until: Option<&str>, field: &str) -> Result<Self> {
        Ok(Range {
            since: since
                .map(|s| parse_version(s, &format!("{field}.since")))
                .transpose()?,
            until: until
                .map(|s| parse_version(s, &format!("{field}.until")))
                .transpose()?,
        })
    }

    pub(crate) fn contains(&self, version: Version) -> bool {
        self.since.is_none_or(|since| version >= since)
            && self.until.is_none_or(|until| version < until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_versions() {
        assert_eq!("8.0".parse::<Version>().unwrap(), Version::new(8, 0, 0));
        assert_eq!("8.0.36".parse::<Version>().unwrap(), Version::new(8, 0, 36));
        for bad in ["", "8.", "x", "1.2.3.4", "8.0-beta"] {
            assert!(
                matches!(bad.parse::<Version>(), Err(Error::InvalidArgument(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn parses_bundle_versions() {
        assert_eq!(parse_version("8", "f").unwrap(), Version::new(8, 0, 0));
        assert_eq!(
            parse_version("17.12", "f").unwrap(),
            Version::new(17, 12, 0)
        );
        assert_eq!(
            parse_version("14.0.3570", "f").unwrap(),
            Version::new(14, 0, 3570)
        );
        assert_eq!(parse_components("8.0.46", "f").unwrap(), [8, 0, 46]);
        for bad in ["", "8.", ".8", "8.0.0.1", "8a", "-1", "99999999999"] {
            let err = parse_version(bad, "x.since").unwrap_err();
            assert!(
                matches!(err, Error::Parse(ref m) if m.starts_with("x.since")),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn since_is_inclusive_until_exclusive() {
        let range = Range::parse(Some("8.0.16"), Some("9"), "f").unwrap();
        assert!(!range.contains(Version::new(8, 0, 15)));
        assert!(range.contains(Version::new(8, 0, 16)));
        assert!(range.contains(Version::new(8, 99, 0)));
        assert!(!range.contains(Version::new(9, 0, 0)));
        assert!(Range::default().contains(Version::new(0, 0, 0)));
    }
}
