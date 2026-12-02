//! The name the author probably meant, for the errors about a name that does not exist.

use crate::say;

/// ` (did you mean "judge"?)`, or nothing when no name is close enough.
pub(crate) fn did_you_mean<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> String {
    nearest(word, names).map_or_else(String::new, |name| {
        say!(
            " (did you mean {name:?}?)",
            " (você quis dizer {name:?}?)",
            " (¿quisiste decir {name:?}?)"
        )
    })
}

/// `a, b, c`, or a word that says there is none.
pub(crate) fn listed<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    if names.is_empty() {
        say!("none", "nenhum", "ninguno")
    } else {
        names.join(", ")
    }
}

fn nearest<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let word: Vec<char> = word.to_lowercase().chars().collect();
    // One slip in a short name, up to three in a long one.
    let limit = (word.len() / 3).clamp(1, 3);
    names
        .into_iter()
        .map(|name| (distance(&word, &name.chars().collect::<Vec<_>>()), name))
        .filter(|(slips, name)| *slips <= limit && *slips < name.chars().count())
        .min_by_key(|(slips, _)| *slips)
        .map(|(_, name)| name)
}

/// How many letters to add, remove, change or swap with the next one to get from `a` to `b`.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let mut best = (last[j - 1] + usize::from(a[i - 1] != b[j - 1]))
                .min(last[j] + 1)
                .min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            row.push(best);
        }
        before = last;
        last = row;
    }
    last[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_only_what_is_close() {
        let names = ["judge", "review-a", "a", "text"];
        for (word, expected) in [
            ("jduge", Some("judge")),
            ("review_a", Some("review-a")),
            ("Text", Some("text")),
            ("txt", Some("text")),
            ("publish", None),
            ("b", None),
        ] {
            assert_eq!(nearest(word, names), expected, "{word}");
        }
    }
}
