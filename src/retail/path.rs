//! Retail asset names.
//!
//! The original game ran on a case-insensitive filesystem and used Windows
//! separators. Inside the retail namespace every name is lowercase, uses `/`
//! and is relative to the installation root.

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid retail asset path {0:?}")]
pub struct RetailPathError(pub String);

pub fn normalize(raw: &str) -> Result<String, RetailPathError> {
    use std::borrow::Cow;
    normalized(raw).map(Cow::into_owned)
}

/// Queries of already canonical paths don't need to allocate.
pub(crate) fn normalized(raw: &str) -> Result<std::borrow::Cow<'_, str>, RetailPathError> {
    use std::borrow::Cow;
    if raw.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|c| c.is_ascii() && !c.is_ascii_uppercase() && c != b':' && c != b'\\')
    }) {
        return Ok(Cow::Borrowed(raw));
    }
    let mut path = String::new();
    for part in raw.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return Err(RetailPathError(raw.to_owned())),
            part if part.contains(':') => return Err(RetailPathError(raw.to_owned())),
            _ => {}
        }
        if !path.is_empty() {
            path.push('/');
        }
        if part.is_ascii() {
            path.extend(part.chars().map(|c| c.to_ascii_lowercase()));
        } else {
            path.push_str(&part.to_lowercase());
        }
    }
    if path.is_empty() {
        return Err(RetailPathError(raw.to_owned()));
    }
    Ok(Cow::Owned(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_case_and_separators() {
        assert_eq!(normalize("Levels\\Monastery\\./A.PVL").unwrap(), "levels/monastery/a.pvl");
        assert_eq!(normalize("/data//x").unwrap(), "data/x");
    }

    #[test]
    fn rejects_escapes_and_drives() {
        assert!(normalize("../x").is_err());
        assert!(normalize("C:\\x").is_err());
        assert!(normalize("\\").is_err());
    }
}
