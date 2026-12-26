//! "What leaves your network" in the security guide, against the programs: what it says turns a
//! connection off is something they read, and they name no web host the guide knows nothing of.

#[path = "docs/sources.rs"]
mod sources;

/// The hosts written into the programs, and why each is there.
const HOSTS: &[(&str, &str)] = &[
    ("opencode.ai", "Jev tap routing, a row of the table"),
    (
        "github.com",
        "a link to where a tool comes from, not a request",
    ),
    (
        "json-schema.org",
        "the name of a schema dialect, not a request",
    ),
    (
        "www.apple.com",
        "the document type of a property list, not a request",
    ),
];

/// Hosts that stand for somebody's own in messages and examples.
const PLACEHOLDERS: &[&str] = &[
    "example.com",
    ".example.com",
    ".example.net",
    ".example.test",
    ".local",
    ".ts.net",
];

#[test]
fn what_the_guide_says_turns_a_connection_off_is_something_a_program_reads() {
    let named = sources::switches("docs/fleet-security.md", "What leaves your network");
    for expected in [
        "--tunnel",
        "--hub-updates",
        "alerts.json",
        "review-hooks.json",
    ] {
        assert!(named.iter().any(|name| name == expected), "{named:?}");
    }
    let unread = sources::unread(&sources::programs(), &named);
    assert!(
        unread.is_empty(),
        "the guide names what no program reads: {unread:?}"
    );
}

#[test]
fn the_programs_name_no_web_host_the_guide_does_not_account_for() {
    let mut unknown = Vec::new();
    for (file, text) in sources::programs() {
        // A crate's own tests close its files.
        let text = text.split("\n#[cfg(test)]\nmod ").next().unwrap();
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            for scheme in ["https://", "http://", "wss://", "ws://"] {
                for rest in line.split(scheme).skip(1) {
                    let host: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
                        .collect();
                    let host = host.trim_end_matches('.');
                    let public = host
                        .rsplit_once('.')
                        .is_some_and(|(_, end)| end.chars().all(|c| c.is_ascii_lowercase()));
                    let placeholder = PLACEHOLDERS.iter().any(|end| {
                        if end.starts_with('.') {
                            host.ends_with(end)
                        } else {
                            host == *end
                        }
                    });
                    if public && !placeholder && !HOSTS.iter().any(|(known, _)| *known == host) {
                        unknown.push(format!("{file}: {host}"));
                    }
                }
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "say in docs/fleet-security.md what is sent to these, then add them here:\n{}",
        unknown.join("\n")
    );
}
