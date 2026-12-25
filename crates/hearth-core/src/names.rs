//! Names that come from somebody else and end up in URLs, paths, and terminals.
//!
//! The rules are stricter than those of any host, so that a name needs no
//! escaping and cannot leave the place where it is inserted.

/// What [`is_handle`] accepts, for error messages.
pub const HANDLE_FORMS: &str = "github:<user>, orcid:<id>, or domain:<host>/<user> \
     in ASCII letters, digits, and any of -._/, with at most 256 characters";

const MAX_HANDLE_BYTES: usize = 256;

/// Lowercase hexadecimal digits of exactly this length.
#[must_use]
pub fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A Git commit in full. Branches, tags, and short hashes can change meaning.
#[must_use]
pub fn is_commit(text: &str) -> bool {
    is_lower_hex(text, 40)
}

/// A single component of a path.
#[must_use]
pub fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Components separated by single slashes.
#[must_use]
pub fn is_file_path(path: &str) -> bool {
    path.split('/').all(is_file_name)
}

/// `<owner>/<name>` on Hugging Face or GitHub.
#[must_use]
pub fn is_repository(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(owner, name)| is_file_name(owner) && is_file_name(name))
}

/// The name of a person (RFC-0001 §3.1). Without an `@`, nothing in it can be mistaken for
/// the Guild in the ID of a member.
#[must_use]
pub fn is_handle(handle: &str) -> bool {
    let Some((namespace, name)) = handle.split_once(':') else {
        return false;
    };
    matches!(namespace, "github" | "orcid" | "domain")
        && !name.is_empty()
        && handle.len() <= MAX_HANDLE_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._/".contains(&b))
}

/// A DNS name in lowercase with at least two labels. It contains no `@`, so it
/// cannot be mistaken for the ID of a member.
#[must_use]
pub fn is_guild_domain(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
