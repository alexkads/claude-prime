//! What the user needs to see to approve a flow of a project: each file, and what changed in it since
//! the approved copy.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use serde_json::{Value, json};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};

/// Characters, in all the files of one request for approval.
const MAX_SHOWN: usize = 60_000;
const CONTEXT: usize = 3;

type Files = BTreeMap<Vec<u8>, Vec<u8>>;

/// `{files: [{name, change, diff}], hidden}`. `hidden` are the files that do not fit or cannot be
/// read: with any of them, the mod does not offer the button that approves.
pub fn compare(shown: Option<&Path>, saved: Option<&Path>) -> Value {
    let (new, old) = (contents(shown), contents(saved));
    let names: BTreeSet<&Vec<u8>> = new.keys().chain(old.keys()).collect();
    let (mut files, mut hidden) = (Vec::new(), Vec::new());
    let mut room = i64::try_from(MAX_SHOWN).unwrap_or(i64::MAX);
    for raw in names {
        let (before, after) = (old.get(raw), new.get(raw));
        let change = match (before, after) {
            (b, a) if b == a => "same",
            (None, _) => "new",
            (_, None) => "removed",
            _ => "changed",
        };
        let printable = std::str::from_utf8(raw).is_ok_and(is_printable);
        let name = if printable {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            ascii(raw)
        };
        let mut file = json!({ "name": name, "change": change, "diff": "" });
        let Some(after) = after.filter(|_| change != "same") else {
            files.push(file);
            continue;
        };
        let before = before.map_or(&[][..], Vec::as_slice);
        let lines = (readable(before), readable(after));
        let (old_lines, Some(new_lines)) = lines else {
            hidden.push(name);
            files.push(file);
            continue;
        };
        if before.len() + after.len() > MAX_SHOWN || !printable {
            hidden.push(name);
            files.push(file);
            continue;
        }
        // An approved file that cannot be read is compared with nothing: the new one appears whole.
        let text = unified_diff(&old_lines.unwrap_or_default(), &new_lines).join("\n");
        room -= i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
        if room < 0 {
            hidden.push(name);
        } else {
            file["diff"] = json!(text);
        }
        files.push(file);
    }
    json!({ "files": files, "hidden": hidden })
}

fn contents(folder: Option<&Path>) -> Files {
    let mut found = Files::new();
    if let Some(folder) = folder {
        collect(folder, &[], &mut found);
    }
    found
}

fn collect(dir: &Path, inside: &[u8], found: &mut Files) {
    let Ok(listing) = fs::read_dir(dir) else {
        return;
    };
    for entry in listing.filter_map(Result::ok) {
        let file_name = entry.file_name();
        if file_name == "__pycache__" {
            continue;
        }
        let mut name = inside.to_vec();
        if !name.is_empty() {
            name.push(b'/');
        }
        name.extend_from_slice(file_name.as_bytes());
        let path = entry.path();
        let is_link = entry.file_type().is_ok_and(|t| t.is_symlink());
        if path.is_dir() {
            if !is_link {
                collect(&path, &name, found);
            }
        } else if path.is_file()
            && let Ok(data) = fs::read(&path)
        {
            found.insert(name, data);
        }
    }
}

/// The lines of a file, or None when the screen could show something other than what it holds:
/// binary, control characters, or the invisible ones that reorder or hide text.
pub fn readable(data: &[u8]) -> Option<Vec<String>> {
    let text = std::str::from_utf8(data).ok()?.replace("\r\n", "\n");
    if !text.chars().all(|c| c == '\n' || c == '\t' || printable(c)) {
        return None;
    }
    if text.is_empty() {
        return Some(Vec::new());
    }
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Some(text.split('\n').map(str::to_string).collect())
}

/// Python's `str.isprintable`.
fn is_printable(text: &str) -> bool {
    text.chars().all(printable)
}

fn printable(c: char) -> bool {
    use GeneralCategory as G;
    c == ' '
        || !matches!(
            c.general_category(),
            G::Control
                | G::Format
                | G::Surrogate
                | G::PrivateUse
                | G::Unassigned
                | G::LineSeparator
                | G::ParagraphSeparator
                | G::SpaceSeparator
        )
}

/// Python's `ascii()` of a name, for a name the screen cannot show as it is.
fn ascii(raw: &[u8]) -> String {
    let mut chars = Vec::new();
    for chunk in raw.utf8_chunks() {
        chars.extend(chunk.valid().chars().map(u32::from));
        // As Python reads a name that is not UTF-8: each byte becomes a lone surrogate.
        chars.extend(chunk.invalid().iter().map(|b| 0xDC00 + u32::from(*b)));
    }
    let has = |c: char| chars.contains(&u32::from(c));
    let quote = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut text = String::from(quote);
    for code in chars {
        match char::from_u32(code) {
            Some(c) if c == quote || c == '\\' => {
                text.push('\\');
                text.push(c);
            }
            Some('\t') => text.push_str("\\t"),
            Some('\n') => text.push_str("\\n"),
            Some('\r') => text.push_str("\\r"),
            Some(c) if (' '..='~').contains(&c) => text.push(c),
            _ if code < 0x100 => text.push_str(&format!("\\x{code:02x}")),
            _ if code < 0x10000 => text.push_str(&format!("\\u{code:04x}")),
            _ => text.push_str(&format!("\\U{code:08x}")),
        }
    }
    text.push(quote);
    text
}

/// Python's `difflib.unified_diff(a, b, lineterm="")` without its two header lines.
pub fn unified_diff(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for group in grouped_opcodes(a, b, CONTEXT) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };
        out.push(format!(
            "@@ -{} +{} @@",
            range(first.1, last.2),
            range(first.3, last.4)
        ));
        for &(tag, i1, i2, j1, j2) in &group {
            if tag == Tag::Equal {
                out.extend(a[i1..i2].iter().map(|line| format!(" {line}")));
                continue;
            }
            if matches!(tag, Tag::Replace | Tag::Delete) {
                out.extend(a[i1..i2].iter().map(|line| format!("-{line}")));
            }
            if matches!(tag, Tag::Replace | Tag::Insert) {
                out.extend(b[j1..j2].iter().map(|line| format!("+{line}")));
            }
        }
    }
    out
}

fn range(start: usize, stop: usize) -> String {
    let length = stop - start;
    match length {
        1 => format!("{}", start + 1),
        0 => format!("{start},0"),
        _ => format!("{},{length}", start + 1),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Equal,
    Replace,
    Delete,
    Insert,
}

type Opcode = (Tag, usize, usize, usize, usize);

/// difflib's `SequenceMatcher`, with no junk and with its automatic heuristic for popular lines.
struct Matcher<'a> {
    a: &'a [String],
    b: &'a [String],
    b2j: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Matcher<'a> {
    fn new(a: &'a [String], b: &'a [String]) -> Self {
        let mut b2j: HashMap<&str, Vec<usize>> = HashMap::new();
        for (j, line) in b.iter().enumerate() {
            b2j.entry(line.as_str()).or_default().push(j);
        }
        if b.len() >= 200 {
            let most = b.len() / 100 + 1;
            b2j.retain(|_, places| places.len() <= most);
        }
        Self { a, b, b2j }
    }

    fn longest_match(
        &self,
        alo: usize,
        ahi: usize,
        blo: usize,
        bhi: usize,
    ) -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut next: HashMap<usize, usize> = HashMap::new();
            if let Some(places) = self.b2j.get(self.a[i].as_str()) {
                for &j in places {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j
                        .checked_sub(1)
                        .and_then(|before| j2len.get(&before))
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    next.insert(j, k);
                    if k > bestsize {
                        (besti, bestj, bestsize) = (i + 1 - k, j + 1 - k, k);
                    }
                }
            }
            j2len = next;
        }
        while besti > alo && bestj > blo && self.a[besti - 1] == self.b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi
            && bestj + bestsize < bhi
            && self.a[besti + bestsize] == self.b[bestj + bestsize]
        {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    }

    fn matching_blocks(&self) -> Vec<(usize, usize, usize)> {
        let (la, lb) = (self.a.len(), self.b.len());
        let mut queue = vec![(0, la, 0, lb)];
        let mut blocks = Vec::new();
        while let Some((alo, ahi, blo, bhi)) = queue.pop() {
            let (i, j, k) = self.longest_match(alo, ahi, blo, bhi);
            if k > 0 {
                blocks.push((i, j, k));
                if alo < i && blo < j {
                    queue.push((alo, i, blo, j));
                }
                if i + k < ahi && j + k < bhi {
                    queue.push((i + k, ahi, j + k, bhi));
                }
            }
        }
        blocks.sort_unstable();
        let mut joined = Vec::new();
        let (mut i1, mut j1, mut k1) = (0, 0, 0);
        for (i2, j2, k2) in blocks {
            if i1 + k1 == i2 && j1 + k1 == j2 {
                k1 += k2;
            } else {
                if k1 > 0 {
                    joined.push((i1, j1, k1));
                }
                (i1, j1, k1) = (i2, j2, k2);
            }
        }
        if k1 > 0 {
            joined.push((i1, j1, k1));
        }
        joined.push((la, lb, 0));
        joined
    }

    fn opcodes(&self) -> Vec<Opcode> {
        let (mut i, mut j) = (0, 0);
        let mut found = Vec::new();
        for (ai, bj, size) in self.matching_blocks() {
            let tag = match (i < ai, j < bj) {
                (true, true) => Some(Tag::Replace),
                (true, false) => Some(Tag::Delete),
                (false, true) => Some(Tag::Insert),
                (false, false) => None,
            };
            if let Some(tag) = tag {
                found.push((tag, i, ai, j, bj));
            }
            (i, j) = (ai + size, bj + size);
            if size > 0 {
                found.push((Tag::Equal, ai, i, bj, j));
            }
        }
        found
    }
}

fn grouped_opcodes(a: &[String], b: &[String], n: usize) -> Vec<Vec<Opcode>> {
    let mut codes = Matcher::new(a, b).opcodes();
    if codes.is_empty() {
        codes.push((Tag::Equal, 0, 1, 0, 1));
    }
    if let Some(first) = codes.first_mut()
        && first.0 == Tag::Equal
    {
        let (tag, i1, i2, j1, j2) = *first;
        *first = (
            tag,
            i1.max(i2.saturating_sub(n)),
            i2,
            j1.max(j2.saturating_sub(n)),
            j2,
        );
    }
    if let Some(last) = codes.last_mut()
        && last.0 == Tag::Equal
    {
        let (tag, i1, i2, j1, j2) = *last;
        *last = (tag, i1, i2.min(i1 + n), j1, j2.min(j1 + n));
    }
    let mut groups = Vec::new();
    let mut group = Vec::new();
    for (tag, mut i1, i2, mut j1, j2) in codes {
        if tag == Tag::Equal && i2 - i1 > n + n {
            group.push((tag, i1, i2.min(i1 + n), j1, j2.min(j1 + n)));
            groups.push(std::mem::take(&mut group));
            (i1, j1) = (i1.max(i2 - n), j1.max(j2.saturating_sub(n)));
        }
        group.push((tag, i1, i2, j1, j2));
    }
    if !group.is_empty() && !(group.len() == 1 && group[0].0 == Tag::Equal) {
        groups.push(group);
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare_files(
        shown: &[(&str, &[u8])],
        saved: Option<&[(&str, &[u8])]>,
    ) -> (BTreeMap<String, (String, String)>, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, files: &[(&str, &[u8])]| {
            let root = dir.path().join(name);
            fs::create_dir_all(&root).unwrap();
            for (file, data) in files {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, data).unwrap();
            }
            root
        };
        let shown = write("shown", shown);
        let saved = saved.map(|files| write("saved", files));
        let r = compare(Some(&shown), saved.as_deref());
        let files = r["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["name"].as_str().unwrap().to_string(),
                    (
                        f["change"].as_str().unwrap().to_string(),
                        f["diff"].as_str().unwrap().to_string(),
                    ),
                )
            })
            .collect();
        let hidden = r["hidden"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h.as_str().unwrap().to_string())
            .collect();
        (files, hidden)
    }

    fn pair(change: &str, diff: &str) -> (String, String) {
        (change.to_string(), diff.to_string())
    }

    #[test]
    fn says_what_changed_in_each_file() {
        let (files, hidden) = compare_files(
            &[
                ("a.py", b"x = 1\ny = 3\n"),
                ("b.md", b"same\n"),
                ("steps/c.py", b"new\n"),
            ],
            Some(&[
                ("a.py", b"x = 1\ny = 2\n"),
                ("b.md", b"same\n"),
                ("d.py", b"old\n"),
            ]),
        );
        let expected: BTreeMap<String, (String, String)> = [
            (
                "a.py",
                pair("changed", "@@ -1,2 +1,2 @@\n x = 1\n-y = 2\n+y = 3"),
            ),
            ("b.md", pair("same", "")),
            ("d.py", pair("removed", "")),
            ("steps/c.py", pair("new", "@@ -0,0 +1 @@\n+new")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(files, expected);
        assert!(hidden.is_empty());
    }

    #[test]
    fn without_an_approval_everything_is_new() {
        let (files, hidden) = compare_files(&[("a.py", b"x\n"), ("empty.py", b"")], None);
        let changes: Vec<&str> = files.values().map(|(c, _)| c.as_str()).collect();
        assert_eq!(changes, ["new", "new"]);
        assert!(hidden.is_empty());
    }

    #[test]
    fn names_what_the_screen_cannot_show() {
        let (_, hidden) = compare_files(
            &[
                ("binary", b"\xff\x00"),
                ("clears.py", b"a\x1b[2J\n"),
                ("reordered.py", "a\u{202e}b\n".as_bytes()),
                ("returns.py", b"evil()\rgood()\n"),
                ("good.py", "café\n".as_bytes()),
            ],
            None,
        );
        assert_eq!(
            hidden,
            ["binary", "clears.py", "reordered.py", "returns.py"]
        );
    }

    #[test]
    fn names_what_is_too_big() {
        let (files, hidden) = compare_files(
            &[
                ("a.py", "x\n".repeat(12000).as_bytes()),
                ("b.py", "y\n".repeat(12000).as_bytes()),
                ("c.py", "z".repeat(70000).as_bytes()),
            ],
            None,
        );
        assert_eq!(hidden, ["b.py", "c.py"]);
        assert_eq!(files["b.py"].1, "");
    }

    #[test]
    fn a_name_that_is_not_printable_is_written_as_python_does() {
        assert_eq!(ascii(b"a\nb"), "'a\\nb'");
        assert_eq!(ascii("it's é".as_bytes()), "\"it's \\xe9\"");
        assert_eq!(ascii(b"x\xff"), "'x\\udcff'");
        assert_eq!(ascii("\u{202e}".as_bytes()), "'\\u202e'");
    }

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    /// Each expected text comes from Python's difflib.
    #[test]
    fn the_diff_is_the_one_of_difflib() {
        let diff = |a: &str, b: &str| unified_diff(&lines(a), &lines(b)).join("\n");
        assert_eq!(diff("a", "a"), "");
        assert_eq!(diff("a", "b"), "@@ -1 +1 @@\n-a\n+b");
        assert_eq!(
            diff(
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12",
                "1\n2\nX\n4\n5\n6\n7\n8\n9\n10\nY\n12"
            ),
            "@@ -1,6 +1,6 @@\n 1\n 2\n-3\n+X\n 4\n 5\n 6\n@@ -8,5 +8,5 @@\n 8\n 9\n 10\n-11\n+Y\n 12"
        );
        assert_eq!(
            diff("1\n2\n3\n4\n5\n6\n7\n8", "1\n2\nX\n4\n5\n6\nY\n8"),
            "@@ -1,8 +1,8 @@\n 1\n 2\n-3\n+X\n 4\n 5\n 6\n-7\n+Y\n 8"
        );
        assert_eq!(
            diff("a\nb\nc\nd", "a\nd"),
            "@@ -1,4 +1,2 @@\n a\n-b\n-c\n d"
        );
        assert_eq!(
            diff("a\nb", "a\nb\nc\nd"),
            "@@ -1,2 +1,4 @@\n a\n b\n+c\n+d"
        );
    }
}
