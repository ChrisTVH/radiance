/// Seed a fresh offline subscription snapshot in an isolated native test profile.
pub(super) fn fresh_filter_cache(profile: &std::path::Path) {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };
    let cache = profile.join("browser-filters");
    fs::DirBuilder::new().mode(0o700).create(&cache).unwrap();
    let checked_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let entries = [
        "EasyList",
        "EasyPrivacy",
        "EasyList Spanish",
        "uBlock filters",
        "uBlock filters – Badware risks",
        "uBlock filters – Privacy",
        "uBlock filters – Unbreak",
        "uBlock filters – Quick fixes",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, title)| {
        let mut body = if i < 3 {
            "[Adblock Plus 2.0]\\n".into()
        } else {
            String::new()
        };
        body.push_str(&format!("! Title: {title}\\n! Expires: 1 day\\n"));
        for n in 0..110 {
            body.push_str(&format!("||blocked-{i}-{n}.fixture.test^\\n"));
        }
        format!(r#"{{"body":"{body}","etag":null,"modified":null,"checked_at":{checked_at}}}"#)
    })
    .collect::<Vec<_>>();
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(cache.join("subscriptions-v1.json"))
        .unwrap();
    write!(file, "[{}]", entries.join(",")).unwrap();
}
