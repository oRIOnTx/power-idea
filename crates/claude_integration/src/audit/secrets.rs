//! Recognizes secrets without ever returning them: secret-looking variable names with literal
//! values, and well-known token formats in free text.

use std::sync::LazyLock;

use regex::Regex;

/// Token formats with a distinctive prefix, so prose does not match.
static TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"sk-ant-[A-Za-z0-9_-]{20,}|sk-(?:proj-)?[A-Za-z0-9]{32,}|gh[pousr]_[A-Za-z0-9]{30,}",
        r"|github_pat_[A-Za-z0-9_]{30,}|AKIA[0-9A-Z]{16}|xox[abpr]-[A-Za-z0-9-]{10,}",
        r"|sk_live_[A-Za-z0-9]{20,}|glpat-[A-Za-z0-9_-]{20,}|-----BEGIN [A-Z ]*PRIVATE KEY-----",
    ))
    .ok()
});

/// Kinds of tokens found in `text` (e.g. "GitHub token"), deduplicated; never the tokens.
pub(super) fn token_kinds(text: &str) -> Vec<&'static str> {
    let Some(token) = TOKEN.as_ref() else {
        return Vec::new();
    };
    let mut kinds: Vec<&'static str> = token.find_iter(text).map(|m| kind(m.as_str())).collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

fn kind(token: &str) -> &'static str {
    match token {
        t if t.starts_with("sk-ant-") => "Anthropic API key",
        t if t.starts_with("sk-") => "OpenAI API key",
        t if t.starts_with("gh") || t.starts_with("github_pat_") => "GitHub token",
        t if t.starts_with("AKIA") => "AWS access key",
        t if t.starts_with("xox") => "Slack token",
        t if t.starts_with("sk_live_") => "Stripe key",
        t if t.starts_with("glpat-") => "GitLab token",
        _ => "private key",
    }
}

/// A variable that holds a secret as a literal, not a `${VAR}` reference or an empty value.
pub(super) fn is_secret_assignment(name: &str, value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || value.starts_with('$') {
        return false;
    }
    let name = name.to_ascii_uppercase();
    let secret_name = [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
    ]
    .iter()
    .any(|word| name.contains(word))
        || name.ends_with("_KEY");
    secret_name || !token_kinds(value).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_token_kinds_only() {
        let text = "key: sk-ant-api03-abcdefghijklmnopqrstuvwxyz and ghp_abcdefghijklmnopqrstuvwxyz0123456789 \
                    and ghp_abcdefghijklmnopqrstuvwxyz0123456780";
        assert_eq!(token_kinds(text), ["Anthropic API key", "GitHub token"]);
        assert!(token_kinds("Use `sk-` keys and ghp_ tokens; see AKIA docs.").is_empty());
        assert_eq!(
            token_kinds("-----BEGIN OPENSSH PRIVATE KEY-----"),
            ["private key"]
        );
    }

    #[test]
    fn recognizes_secret_assignments() {
        assert!(is_secret_assignment("GITHUB_TOKEN", "abc"));
        assert!(is_secret_assignment("db_password", "hunter2"));
        assert!(is_secret_assignment("SOME_VAR", "AKIAABCDEFGHIJKLMNOP")); // gitleaks:allow (fake key)
        assert!(!is_secret_assignment("GITHUB_TOKEN", "${GITHUB_TOKEN}"));
        assert!(!is_secret_assignment("API_KEY", " "));
        assert!(!is_secret_assignment("DEBUG", "1"));
    }
}
