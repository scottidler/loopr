//! Which environment variables the validation commands do not get. They are
//! started by the integrator and not by the `LaneRouter`, which strips them
//! from the commands of the agents.

/// The names among `vars` that hold secrets by the rule of `tools`, and
/// `api_key_env`, the configured variable of the model's API key.
pub(crate) fn removed_from_validation(vars: impl Iterator<Item = String>, api_key_env: &str) -> Vec<String> {
    vars.filter(|name| tools::env::is_denied(name))
        .chain(std::iter::once(api_key_env.to_string()))
        .collect()
}

#[cfg(test)]
mod tests;
