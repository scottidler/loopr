#![allow(clippy::unwrap_used)]

use tempfile::TempDir;

use super::*;

const NOW: i64 = 1_800_000_000;

fn token(name: &str, ends: i64) -> String {
    let claims = json!({ "exp": ends, "for": name }).to_string();
    let part = |text: &str| URL_SAFE_NO_PAD.encode(text);
    [
        part("{\"alg\":\"none\"}"),
        part(&claims),
        part(&format!("signature of {name}")),
    ]
    .join(".")
}

/// An invented login that ends `seconds` after `NOW`.
fn login(seconds: i64) -> Value {
    json!({
        "auth_mode": "chatgpt",
        "OPENAI_API_KEY": "sk-an-invented-key",
        "last_refresh": "2026-01-01T00:00:00Z",
        "another_field": "something-else",
        "tokens": {
            "id_token": token("id", NOW + seconds),
            "access_token": token("access", NOW + seconds),
            "refresh_token": "an-invented-refresh-token",
            "account_id": "an-invented-account",
            "new_field": "something-new",
        },
    })
}

fn read(text: &str) -> Result<Login, String> {
    let home = TempDir::new().unwrap();
    std::fs::write(home.path().join("auth.json"), text).unwrap();
    let now = DateTime::from_timestamp(NOW, 0).unwrap();
    let read = Login::read(home.path(), Duration::from_secs(1200), now);
    assert_eq!(std::fs::read_to_string(home.path().join("auth.json")).unwrap(), text);
    read
}

#[test]
fn the_jail_gets_a_login_that_cannot_be_refreshed() {
    let user = login(1200);
    let file = read(&user.to_string()).ok().unwrap().file;
    let seen: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(seen["tokens"]["access_token"], user["tokens"]["access_token"]);
    assert_eq!(seen["tokens"]["id_token"], user["tokens"]["id_token"]);
    assert_eq!(seen["tokens"]["account_id"], "an-invented-account");
    assert_eq!(
        (&seen["auth_mode"], &seen["OPENAI_API_KEY"]),
        (&json!("chatgpt"), &Value::Null)
    );
    // An old date would make Codex refresh it at once.
    assert_eq!(seen["last_refresh"], "2027-01-15T08:00:00Z");
    let text = String::from_utf8(file).unwrap();
    for left_out in ["an-invented-refresh-token", "sk-an-invented-key", "something-"] {
        assert!(!text.contains(left_out), "{left_out}");
    }
}

#[test]
fn no_part_of_the_login_is_left_in_a_text() {
    let user = login(9999);
    let read = read(&user.to_string()).ok().unwrap();
    let text = String::from_utf8(read.file.clone()).unwrap();
    let hidden = read.hide(&format!(
        "{text} an-invented-refresh-token sk-an-invented-key, and a word"
    ));
    let tokens = user["tokens"].as_object().unwrap().values();
    let parts = tokens.flat_map(|t| t.as_str().unwrap().split('.'));
    for part in parts.filter(|p| *p != "something-new").chain(["sk-an-invented-key"]) {
        assert!(!hidden.contains(part), "{part}: {hidden}");
    }
    assert!(hidden.ends_with(" [login] [login], and a word"), "{hidden}");

    // A short part would take pieces out of every word.
    let mut short = login(9999);
    short["tokens"]["account_id"] = json!("a");
    let read = self::read(&short.to_string()).ok().unwrap();
    assert_eq!(read.hide("all that was said"), "all that was said");
}

#[test]
fn a_login_that_is_no_use_says_why_and_never_what_it_has() {
    let ends_early = login(1199).to_string();
    let mut api_key = login(9999);
    api_key["tokens"] = Value::Null;
    let mut no_end = login(9999);
    no_end["tokens"]["access_token"] = json!("an-invented-access-token");
    let cases = [
        (
            ends_early.clone(),
            "lasts 19 more minutes, and an audit can need it for 20. Run `codex login`",
        ),
        (login(-5).to_string(), "lasts 0 more minutes"),
        (api_key.to_string(), "has no ChatGPT login"),
        (no_end.to_string(), "does not say when its login ends"),
        (ends_early[..ends_early.len() - 9].to_string(), "cannot be read"),
        ("\"an-invented-refresh-token\"".to_string(), "has no ChatGPT login"),
        (String::new(), "cannot be read"),
    ];
    for (text, words) in cases {
        let why = read(&text).err().unwrap();
        assert!(why.contains(words), "{words}: {why}");
        assert!(!why.contains("invented"), "{why}");
    }
    let empty = TempDir::new().unwrap();
    let missing = Login::read(empty.path(), Duration::ZERO, Utc::now()).err().unwrap();
    assert!(
        missing.contains("auth.json") && missing.contains("Run `codex login`"),
        "{missing}"
    );
}
