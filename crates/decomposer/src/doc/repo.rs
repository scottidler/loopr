//! The repos that a `Repo:` line names.

/// The repos in `value` other than `target`. Both can be a full name, an address,
/// a path below `repos/`, or only the last part of the name.
pub(super) fn others(value: &str, target: &str) -> Vec<String> {
    let target = name_of(target);
    let mut names = Vec::new();
    // "acme/shop (files in `src/api`) and acme/till": brackets hold no name.
    let mut depth = 0_usize;
    let outside = |c: &char| {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => return depth == 0,
        }
        false
    };
    let value: String = value.chars().filter(outside).collect();
    for part in value.replace(" and ", ",").split([',', '+', ';']) {
        let words = part.split_whitespace();
        let words = words.map(|word| word.trim_matches(|c: char| !c.is_alphanumeric() && c != '~'));
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        // "loopr, the daemon only": after the first part, a name without a "/" stands
        // alone. "this one" is the target.
        // "`~/.config/{a,b}.yml`" is a path.
        let is_plain = |word: &str| !word.contains(['{', '}', '*', '<', '>']);
        match words[..] {
            [first, ..] if !is_plain(first) => {}
            [first, ..] if names.is_empty() && first.eq_ignore_ascii_case("this") => names.push(target.clone()),
            [first, ..] if names.is_empty() || first.contains('/') => names.push(name_of(first)),
            [only] => names.push(name_of(only)),
            _ => {}
        }
    }
    names.dedup();
    names.retain(|name| !is_same(name, &target));
    names
}

/// "org/name", or "name" alone.
fn name_of(repo: &str) -> String {
    let repo = repo.trim_end_matches('/').trim_end_matches(".git").to_lowercase();
    let mut parts = repo.rsplit(['/', ':']).filter(|p| !p.is_empty());
    match (parts.next(), parts.next()) {
        (Some(name), Some(org)) if org != "repos" => format!("{org}/{name}"),
        (Some(name), _) => name.to_string(),
        _ => repo,
    }
}

fn is_same(a: &str, b: &str) -> bool {
    let last = |name: &str| name.rsplit('/').next().unwrap_or_default().to_string();
    a == b || (last(a) == last(b) && !(a.contains('/') && b.contains('/')))
}

#[cfg(test)]
mod tests;
