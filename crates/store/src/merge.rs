//! Three-way text merge for concurrent artifact edits.
//!
//! Collaborative canvas clients send their full text with the version they
//! started from. When another client has edited the artifact in between, the
//! server merges both changes character by character: edits in disjoint
//! ranges both survive, and an overlapping edit from the incoming request wins
//! (last writer wins only inside the overlapping range).

/// Result of a three-way merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeResult {
    /// The merged text.
    pub text: String,
    /// Number of existing edits the incoming edit replaced on overlap.
    pub overlapping: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Hunk {
    start: usize,
    end: usize,
    replacement: Vec<char>,
}

/// Merges `incoming` (based on `base`) into `current` (also based on `base`).
pub fn merge_text(base: &str, current: &str, incoming: &str) -> MergeResult {
    if current == incoming {
        return MergeResult {
            text: current.to_owned(),
            overlapping: 0,
        };
    }
    if incoming == base {
        return MergeResult {
            text: current.to_owned(),
            overlapping: 0,
        };
    }
    if current == base {
        return MergeResult {
            text: incoming.to_owned(),
            overlapping: 0,
        };
    }
    let base_chars: Vec<char> = base.chars().collect();
    let current_chars: Vec<char> = current.chars().collect();
    let incoming_chars: Vec<char> = incoming.chars().collect();
    let existing = diff_hunks(&base_chars, &current_chars);
    let incoming_hunks = diff_hunks(&base_chars, &incoming_chars);
    if incoming_hunks.is_empty() {
        return MergeResult {
            text: current.to_owned(),
            overlapping: 0,
        };
    }
    if existing.is_empty() {
        return MergeResult {
            text: incoming.to_owned(),
            overlapping: 0,
        };
    }
    let mut overlapping = 0;
    let mut edits: Vec<Hunk> = Vec::new();
    for hunk in &existing {
        if incoming_hunks.iter().any(|other| overlaps(hunk, other)) {
            overlapping += 1;
        } else {
            edits.push(hunk.clone());
        }
    }
    edits.extend(incoming_hunks);
    edits.sort_by_key(|hunk| (hunk.start, hunk.end));

    let mut out: Vec<char> = Vec::with_capacity(base_chars.len());
    let mut cursor = 0usize;
    for hunk in edits {
        if hunk.start < cursor {
            continue;
        }
        out.extend_from_slice(&base_chars[cursor..hunk.start]);
        out.extend_from_slice(&hunk.replacement);
        cursor = hunk.end;
    }
    out.extend_from_slice(&base_chars[cursor..]);
    MergeResult {
        text: out.into_iter().collect(),
        overlapping,
    }
}

fn diff_hunks(base: &[char], other: &[char]) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut matches = lcs_matches(base, other);
    matches.push((base.len(), other.len()));
    let mut a_pos = 0usize;
    let mut b_pos = 0usize;
    for (a_match, b_match) in matches {
        if a_pos < a_match || b_pos < b_match {
            hunks.push(Hunk {
                start: a_pos,
                end: a_match,
                replacement: other[b_pos..b_match].to_vec(),
            });
        }
        a_pos = a_match + 1;
        b_pos = b_match + 1;
    }
    hunks
}

/// Myers O(ND) diff returning the matched `(base, other)` character indices.
fn lcs_matches(a: &[char], b: &[char]) -> Vec<(usize, usize)> {
    let n = a.len() as isize;
    let m = b.len() as isize;
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let max = (n + m) as usize;
    let offset = max as isize;
    let mut v = vec![0isize; 2 * max + 1];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut final_d = 0usize;
    'search: for d in 0..=max {
        trace.push(v.clone());
        let d_i = d as isize;
        let mut k = -d_i;
        while k <= d_i {
            let mut x = if k == -d_i
                || (k != d_i && v[(k - 1 + offset) as usize] < v[(k + 1 + offset) as usize])
            {
                v[(k + 1 + offset) as usize]
            } else {
                v[(k - 1 + offset) as usize] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(k + offset) as usize] = x;
            if x >= n && y >= m {
                final_d = d;
                break 'search;
            }
            k += 2;
        }
    }

    let mut x = n;
    let mut y = m;
    let mut matches = Vec::new();
    for d in (0..=final_d).rev() {
        if d == 0 {
            while x > 0 && y > 0 {
                x -= 1;
                y -= 1;
                matches.push((x as usize, y as usize));
            }
            break;
        }
        let v = &trace[d];
        let k = x - y;
        let d_i = d as isize;
        let prev_k = if k == -d_i
            || (k != d_i && v[(k - 1 + offset) as usize] < v[(k + 1 + offset) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            matches.push((x as usize, y as usize));
        }
        if x == prev_x {
            y -= 1;
        } else {
            x -= 1;
        }
    }
    matches.reverse();
    matches
}

fn overlaps(a: &Hunk, b: &Hunk) -> bool {
    let a_empty = a.start == a.end;
    let b_empty = b.start == b.end;
    match (a_empty, b_empty) {
        (true, true) => a.start == b.start,
        (true, false) => b.start < a.start && a.start < b.end,
        (false, true) => a.start < b.start && b.start < a.end,
        (false, false) => a.start < b.end && b.start < a.end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disjoint_edits_both_survive() {
        let merged = merge_text("hello world", "hello brave world", "hello world!");
        assert_eq!(merged.text, "hello brave world!");
        assert_eq!(merged.overlapping, 0);

        let merged = merge_text("abcdef", "abXdef", "abcdeY");
        assert_eq!(merged.text, "abXdeY");
        assert_eq!(merged.overlapping, 0);
    }

    #[test]
    fn overlapping_edit_prefers_the_incoming_change() {
        let merged = merge_text("hello world", "hello brave world", "hello there");
        assert_eq!(merged.text, "hello brave there");
        assert_eq!(merged.overlapping, 0);

        let merged = merge_text("abcdef", "abXYZef", "abcQdef");
        assert_eq!(merged.text, "abcQdef");
        assert_eq!(merged.overlapping, 1);
    }

    #[test]
    fn insertions_at_different_or_same_positions_merge() {
        let merged = merge_text("abc", "aXbc", "abcY");
        assert_eq!(merged.text, "aXbcY");
        assert_eq!(merged.overlapping, 0);

        let merged = merge_text("abc", "aXbc", "aYbc");
        assert_eq!(merged.text, "aYbc");
        assert_eq!(merged.overlapping, 1);
    }

    #[test]
    fn unchanged_sides_pass_through() {
        assert_eq!(merge_text("base", "base", "new").text, "new");
        assert_eq!(merge_text("base", "current", "base").text, "current");
        assert_eq!(merge_text("base", "same", "same").text, "same");
    }
}
