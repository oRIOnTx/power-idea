//! How well a completion candidate matches the typed prefix, JetBrains style: prefix
//! matches first, then matches on word starts ("humps": `fn` → `full_name`, `gUN` → `getUserName`).

use std::collections::HashSet;

/// Longer labels are only checked for prefix matches: hump matching backtracks.
const MAX_HUMP_LEN: usize = 128;

/// Rank of `candidate` for `prefix`, lower is better, `None` when it doesn't match:
/// 0 — starts with `prefix`; 1 — the same ignoring case and leading `_`, `@`, `$`, `:`;
/// 2 — every piece of `prefix` starts a word of `candidate`, in order. Everything
/// matches an empty prefix.
pub fn completion_tier(prefix: &str, candidate: &str) -> Option<u8> {
    if candidate.starts_with(prefix) {
        return Some(0);
    }
    let lower = prefix.to_lowercase();
    let stripped = candidate.trim_start_matches(['_', '@', '$', ':']);
    if [candidate, stripped]
        .iter()
        .any(|text| text.to_lowercase().starts_with(&lower))
    {
        return Some(1);
    }
    (candidate.len() <= MAX_HUMP_LEN && hump_match(prefix, candidate)).then_some(2)
}

/// Sorts `items` by tier, then by `sort_key` (the server's `sortText`), keeping the order
/// of equal items; drops the ones that don't match. `key` gives (text to match, sort key).
pub fn rank_completions<T>(prefix: &str, items: Vec<T>, key: impl Fn(&T) -> (&str, &str)) -> Vec<T> {
    let mut ranked: Vec<(u8, T)> = items
        .into_iter()
        .filter_map(|item| Some((completion_tier(prefix, key(&item).0)?, item)))
        .collect();
    ranked.sort_by(|(a_tier, a), (b_tier, b)| a_tier.cmp(b_tier).then_with(|| key(a).1.cmp(key(b).1)));
    ranked.into_iter().map(|(_, item)| item).collect()
}

/// Whether `prefix` splits into pieces that each start a word of `candidate`, in order.
fn hump_match(prefix: &str, candidate: &str) -> bool {
    let query: Vec<char> = prefix.chars().collect();
    let text: Vec<char> = candidate.chars().collect();
    let starts: Vec<usize> = (0..text.len()).filter(|&ix| is_hump_start(&text, ix)).collect();
    let mut failed = HashSet::new();
    matches_from(&query, &text, &starts, 0, 0, &mut failed)
}

/// Matches `query[qi..]` against humps starting at or after `ti`.
fn matches_from(
    query: &[char],
    text: &[char],
    starts: &[usize],
    qi: usize,
    ti: usize,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    if qi == query.len() {
        return true;
    }
    if failed.contains(&(qi, ti)) {
        return false;
    }
    for &start in starts.iter().filter(|&&start| start >= ti) {
        let run = query
            .iter()
            .skip(qi)
            .zip(text.iter().skip(start))
            .take_while(|(q, t)| chars_eq_ignore_case(**q, **t))
            .count();
        // Prefer the longest piece, fall back to shorter ones so the rest can match.
        if (1..=run)
            .rev()
            .any(|len| matches_from(query, text, starts, qi + len, start + len, failed))
        {
            return true;
        }
    }
    failed.insert((qi, ti));
    false
}

fn is_hump_start(text: &[char], ix: usize) -> bool {
    let Some(&c) = text.get(ix) else {
        return false;
    };
    if !c.is_alphanumeric() {
        return false;
    }
    let Some(&prev) = ix.checked_sub(1).and_then(|p| text.get(p)) else {
        return true;
    };
    !prev.is_alphanumeric()
        || (c.is_uppercase() && !prev.is_uppercase())
        || (c.is_ascii_digit() && !prev.is_ascii_digit())
}

fn chars_eq_ignore_case(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::{completion_tier, rank_completions};

    #[test]
    fn prefix_matches_rank_above_hump_matches() {
        assert_eq!(completion_tier("ins", "insert"), Some(0));
        assert_eq!(completion_tier("Ins", "insert"), Some(1));
        assert_eq!(completion_tier("ini", "__init__"), Some(1));
        assert_eq!(completion_tier("nme", "@nme_list"), Some(1));
        assert_eq!(completion_tier("fn", "full_name"), Some(2));
        assert_eq!(completion_tier("gUN", "getUserName"), Some(2));
        assert_eq!(completion_tier("getna", "get_user_name"), Some(2));
        assert_eq!(completion_tier("", "anything"), Some(0));
    }

    #[test]
    fn scattered_letters_do_not_match() {
        assert_eq!(completion_tier("ins", "is_finite"), None);
        assert_eq!(completion_tier("ins", "index"), None);
        assert_eq!(completion_tier("ins", "isinstance"), None);
        assert_eq!(completion_tier("ap", "pop"), None);
        assert_eq!(completion_tier("xyz", "append"), None);
    }

    #[test]
    fn ranks_by_tier_then_sort_text() {
        let items = vec![
            ("index", "1"),
            ("isinstance", "3"),
            ("insert", "2"),
            ("Insert", "0"),
            ("is_new_set", "0"),
        ];
        let ranked = rank_completions("ins", items, |&(label, sort)| (label, sort));
        let labels: Vec<&str> = ranked.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["insert", "Insert", "is_new_set"]);
    }
}
