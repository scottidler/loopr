//! Cutting the middle out of a tool result that is too long for a prompt, and
//! sharing a limit between several results. All sizes are characters.

/// How to see the missing part of a `read` that shows more than one line.
const LINES_ARE_NUMBERED: &str =
    "The line numbers before and after this marker show which lines: read them with `offset` and `limit`";

/// How to see the missing part of a single long line.
const PART_OF_A_LINE: &str = "`read` cannot show part of a line: use a command such as `cut -c`";

/// What the marker in a cut `read` of `lines` lines says about the rest.
pub fn how_to_read(lines: usize) -> &'static str {
    if lines > 1 { LINES_ARE_NUMBERED } else { PART_OF_A_LINE }
}

/// At most `keep` characters of `text`: the start and the end, with a marker
/// between them when anything is missing. `how` says how to see that part and
/// may be empty.
pub fn cut(text: &str, keep: usize, how: &str) -> String {
    let chars = text.chars().count();
    if chars <= keep {
        return text.to_string();
    }
    let (head, tail) = keep_ends(text, chars, keep);
    join(head, tail, chars - keep, chars, how)
}

/// The two ends of a text of `chars` characters, `missing` of which are not in
/// them, with the marker between them.
pub(crate) fn join(head: &str, tail: &str, missing: usize, chars: usize, how: &str) -> String {
    let how = if how.is_empty() { String::new() } else { format!(". {how}") };
    format!("{head}\n[... {missing} of {chars} characters are missing here{how} ...]\n{tail}")
}

/// The first and last half of `keep` characters of `text`, which has `chars`
/// of them. The two halves are the whole text when it fits.
pub(crate) fn keep_ends(text: &str, chars: usize, keep: usize) -> (&str, &str) {
    let keep = keep.min(chars);
    let head = keep / 2;
    let tail = keep - head;
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(i, _)| i);
    (&text[..at(head)], &text[at(chars - tail)..])
}

/// Split `limit` over `sizes`. One that is smaller than an equal share keeps
/// its size, and what it leaves over goes to the bigger ones. `None` takes no
/// share.
pub fn fair_shares(sizes: &[Option<usize>], limit: usize) -> Vec<usize> {
    let mut by_size: Vec<(usize, usize)> = sizes.iter().enumerate().filter_map(|(i, s)| Some((i, (*s)?))).collect();
    by_size.sort_by_key(|(_, size)| *size);
    let mut shares = vec![0; sizes.len()];
    let mut left = limit;
    let mut waiting = by_size.len();
    for (i, size) in by_size {
        shares[i] = size.min(left / waiting);
        left -= shares[i];
        waiting -= 1;
    }
    shares
}

#[cfg(test)]
mod tests;
