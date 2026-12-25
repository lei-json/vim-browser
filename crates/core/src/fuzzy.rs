#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Mark(char),
    Jump(usize),
    Account,
    Bookmark,
    History,
    Tab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerSource {
    All,
    Bookmarks,
    History,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerItem {
    pub kind: PickerKind,
    pub title: String,
    pub url: String,
    pub tab_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerMatch {
    pub index: usize,
    pub score: i64,
}

/// Case-insensitive subsequence match rewarding prefix, word-boundary, and
/// contiguous runs. Empty or whitespace-only queries match with score `0`.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some(0);
    }
    let c: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    if q.len() > c.len() {
        return None;
    }

    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut score: i64 = 0;

    for (ci, &ch) in c.iter().enumerate() {
        if qi == q.len() {
            break;
        }
        if ch != q[qi] {
            continue;
        }
        score += 10;
        if ci == 0 {
            score += 20;
        } else if is_boundary(c[ci - 1]) {
            score += 12;
        }
        if let Some(prev) = prev_match {
            if ci == prev + 1 {
                score += 15;
            } else {
                score -= (ci - prev - 1).min(20) as i64;
            }
        } else if ci > 0 {
            score -= ci.min(20) as i64;
        }
        prev_match = Some(ci);
        qi += 1;
    }

    if qi == q.len() {
        if c.len() >= q.len() && c[..q.len()] == q[..] {
            score += 25;
        }
        score -= (c.len() - q.len()).min(40) as i64;
        Some(score)
    } else {
        None
    }
}

/// Ranks picker items across `title` and `url`, preserving input order on an
/// empty query and slightly favoring bookmarks over open tabs over history on
/// score ties.
pub fn rank_picker_items(query: &str, items: &[PickerItem]) -> Vec<PickerMatch> {
    if query.trim().is_empty() {
        return (0..items.len())
            .map(|index| PickerMatch { index, score: 0 })
            .collect();
    }

    let trimmed = query.trim();
    let mut matches = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let mark_score = match item.kind {
            PickerKind::Mark(name) => {
                if trimmed.len() == 1 && trimmed.starts_with(name) {
                    Some(100)
                } else {
                    fuzzy_score(trimmed, &format!("mark {name}"))
                }
            }
            _ => None,
        };
        let title_score = fuzzy_score(trimmed, &item.title).map(|s| s + 4);
        let url_score = fuzzy_score(trimmed, &item.url);
        let best = [mark_score, title_score, url_score].into_iter().flatten().max();
        if let Some(raw_score) = best {
            let kind_bonus = match item.kind {
                PickerKind::Bookmark => 2,
                PickerKind::Tab => 1,
                PickerKind::Mark(_) | PickerKind::Jump(_) | PickerKind::Account | PickerKind::History => 0,
            };
            matches.push(PickerMatch {
                index,
                score: raw_score + kind_bonus,
            });
        }
    }

    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.index.cmp(&b.index)));
    matches
}

fn is_boundary(ch: char) -> bool {
    matches!(ch, '/' | '.' | '-' | '_' | ' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: PickerKind, title: &str, url: &str) -> PickerItem {
        PickerItem {
            kind,
            title: title.to_string(),
            url: url.to_string(),
            tab_id: None,
        }
    }

    #[test]
    fn scores_subsequences_case_insensitively_and_prefers_prefix_and_boundaries() {
        assert_eq!(fuzzy_score("", "anything"), Some(0));
        assert_eq!(fuzzy_score("   ", "anything"), Some(0));
        assert_eq!(fuzzy_score("xyz", "rust-lang.org"), None);

        let prefix = fuzzy_score("RUST", "rust-lang.org").unwrap();
        let boundary = fuzzy_score("lang", "rust-lang.org").unwrap();
        let scattered = fuzzy_score("rlo", "rust-lang.org").unwrap();
        assert!(prefix > scattered);
        assert!(boundary > scattered);

        let exact_prefix = fuzzy_score("doc", "docs.rs").unwrap();
        let mid_word = fuzzy_score("doc", "mydocument.example").unwrap();
        assert!(exact_prefix > mid_word);
    }

    #[test]
    fn ranks_items_with_empty_order_and_kind_tiebreak() {
        let items = vec![
            item(PickerKind::History, "Docs", "https://docs.rs"),
            item(PickerKind::Tab, "Docs", "https://docs.rs"),
            item(PickerKind::Bookmark, "Docs", "https://docs.rs"),
            item(PickerKind::History, "Other", "https://example.org"),
        ];

        let empty = rank_picker_items("", &items);
        assert_eq!(
            empty.iter().map(|m| m.index).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );

        let ranked = rank_picker_items("docs", &items);
        assert_eq!(
            ranked.iter().map(|m| m.index).collect::<Vec<_>>(),
            vec![2, 1, 0]
        );
    }

    #[test]
    fn ranks_marks_by_exact_case_letter() {
        let items = vec![
            item(PickerKind::Mark('A'), "[default] y=600", "https://a.example"),
            item(PickerKind::Mark('B'), "[default] y=10", "https://b.example"),
            item(PickerKind::Mark('a'), "local y=5", "https://a.example"),
        ];
        assert_eq!(rank_picker_items("B", &items)[0].index, 1);
        assert_eq!(rank_picker_items("A", &items)[0].index, 0);
        assert_eq!(rank_picker_items("a", &items)[0].index, 2);
    }
}
