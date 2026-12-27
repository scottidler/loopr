//! The repos that a `Repo:` line names.

/// The repos in `value` other than `target`. Both can be a full name, an address,
/// a path below `repos/`, or only the last part of the name.
pub(super) fn others(value: &str, target: &str) -> Vec<String> {
    let target = name_of(target);
    let mut names = Vec::new();
    for word in value.split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '+')) {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '~');
        match word.to_lowercase().as_str() {
            "" | "and" => {}
            "this" if names.is_empty() => break,
            _ if word.contains('/') => names.push(name_of(word)),
            // "loopr, the daemon only": without a "/" only the first word is a name.
            // What follows a full name says something about it.
            _ => {
                if names.is_empty() {
                    names.push(name_of(word));
                }
                break;
            }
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
