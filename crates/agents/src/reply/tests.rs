use super::script::role_and_text;
use super::*;

fn cut() -> Reply {
    Reply::CutOff {
        text: "[{\"half".to_string(),
        limit: 9,
    }
}

fn after(mut messages: Vec<Message>, reply: Reply) -> Vec<(&'static str, String)> {
    ask_again(&mut messages, reply, "again".to_string());
    messages.iter().map(role_and_text).collect()
}

#[test]
fn whole_reply_goes_back_with_the_request() {
    let asked = after(vec![Message::user("go")], Reply::Whole("junk".to_string()));
    let expected = [("user", "go"), ("assistant", "junk"), ("user", "again")];
    assert_eq!(asked, expected.map(|(role, text)| (role, text.to_string())));
}

#[test]
fn cut_off_reply_adds_the_request_to_the_last_user_message() {
    let asked = after(vec![Message::user("go")], cut());
    assert_eq!(asked, [("user", "go\n\nagain".to_string())]);

    let asked = after(vec![Message::user("go"), Message::assistant("junk")], cut());
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[2], ("user", "again".to_string()));
}
