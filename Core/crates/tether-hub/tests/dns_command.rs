//! `tether-hub access dns-check`, `issue` and `renew`, run as an operator runs them, against a
//! stand-in for the lego 5 program. Nothing here reaches a DNS provider or a certificate
//! authority: the stand-in records how it was called and ends.
//!
//! What the settings file puts where lego can read it is the whole interface: the account
//! address (`email`), the provider and its token files (`token_file`, `zone_token_file`,
//! `team_id`) and the terms the operator accepted.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

mod support;

const ORIGIN: &str = "https://lab.example.test";
const ACME_EMAIL: &str = "team@example.test";
/// A secret in a token file. No command may print it or hand it to lego as a value.
const SECRET: &str = "test-only-provider-secret";

/// A folder the operator owns: the hub's state folder, a stand-in for lego and the token files.
struct Operator {
    dir: PathBuf,
}

impl Operator {
    fn new(name: &str) -> Self {
        let scratch = support::scratch(name);
        fs::create_dir_all(&scratch).unwrap();
        // The state folder must be private, and lego is looked up by its real path.
        fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            dir: scratch.canonicalize().unwrap(),
        }
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>, mode: u32) -> PathBuf {
        let file = self.dir.join(name);
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        file
    }

    /// A lego that answers `--version` and, when asked to run, writes the arguments and the whole
    /// environment it was given to `seen`, prints something private, and fails.
    fn lego(&self) -> PathBuf {
        let lego = self.dir.join("lego");
        support::write_program(
            &lego,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo 'lego version 5.10.3 test'
    exit 0
fi
root=$(dirname "$0")
{ echo "args: $*"; env | sort; } > "$root/seen"
echo 'private diagnostic from the provider' >&2
exit 1
"#,
            0o700,
        );
        lego
    }

    /// A settings file. `change` edits the default fields.
    fn settings(&self, provider: &str, change: impl FnOnce(&mut Value)) -> PathBuf {
        let token = self.write("token", SECRET, 0o600);
        let mut settings = json!({
            "lego": self.lego(),
            "email": ACME_EMAIL,
            "provider": provider,
            "token_file": token,
            "accept_terms": true,
        });
        if provider == "cloudflare" {
            settings["zone_token_file"] = json!(self.write("zone-token", SECRET, 0o600));
        } else {
            settings["team_id"] = json!("team_example");
        }
        change(&mut settings);
        self.write("dns.json", serde_json::to_vec(&settings).unwrap(), 0o600)
    }

    fn access(&self, operation: &str, settings: &Path, origin: &str) -> Ended {
        let output = Command::new(env!("CARGO_BIN_EXE_tether-hub"))
            .env_clear()
            .env("HOME", &self.dir)
            .args(["access", operation])
            .arg(settings)
            .args(["--public-origin", origin, "--json", "--state-dir"])
            .arg(&self.dir)
            .output()
            .unwrap();
        let ended = Ended {
            code: output.status.code(),
            stdout: String::from_utf8(output.stdout).unwrap(),
            stderr: String::from_utf8(output.stderr).unwrap(),
        };
        for text in [&ended.stdout, &ended.stderr] {
            assert!(
                !text.contains(SECRET) && !text.contains("private diagnostic"),
                "{text}"
            );
        }
        ended
    }

    fn seen(&self) -> Option<String> {
        fs::read_to_string(self.dir.join("seen")).ok()
    }
}

struct Ended {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// The `NAME=value` lines of what lego saw, by name.
fn environment(seen: &str) -> Vec<(&str, &str)> {
    seen.lines()
        .skip(1)
        .filter_map(|line| line.split_once('='))
        .collect()
}

#[test]
fn dns_check_reads_the_settings_without_asking_a_provider_or_the_authority() {
    for provider in ["cloudflare", "vercel"] {
        let operator = Operator::new("dns-check");
        let settings = operator.settings(provider, |_| {});
        let ended = operator.access("dns-check", &settings, ORIGIN);
        assert_eq!(ended.code, Some(0), "{}", ended.stderr);
        assert_eq!(
            serde_json::from_str::<Value>(&ended.stdout).unwrap(),
            json!({"provider": provider, "ready": true, "offline": true})
        );
        // lego was only asked for its version.
        assert_eq!(operator.seen(), None);
    }
}

#[test]
fn issue_hands_lego_the_account_address_and_the_provider_token_files_and_nothing_else() {
    let operator = Operator::new("dns-cloudflare");
    let settings = operator.settings("cloudflare", |_| {});
    let ended = operator.access("issue", &settings, ORIGIN);
    // The stand-in fails, which is all the hub is told: no provider output, no secret.
    assert_eq!(ended.code, Some(1));
    assert_eq!(
        ended.stderr.trim(),
        "DNS issuance failed. Check the provider permissions and DNS propagation before retrying."
    );
    let seen = operator.seen().unwrap();
    assert_eq!(
        seen.lines().next().unwrap(),
        format!(
            "args: run --server letsencrypt --dns cloudflare --domains lab.example.test --accept-tos --path {}/acme",
            operator.dir.display()
        )
    );
    let environment = environment(&seen);
    let get = |name: &str| {
        environment
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    };
    assert_eq!(get("LEGO_EMAIL"), Some(ACME_EMAIL));
    assert_eq!(
        get("CF_DNS_API_TOKEN_FILE"),
        Some(operator.dir.join("token").to_str().unwrap())
    );
    assert_eq!(
        get("CF_ZONE_API_TOKEN_FILE"),
        Some(operator.dir.join("zone-token").to_str().unwrap())
    );
    // The environment is built, not inherited: nothing but these, and never a token's value.
    for (name, value) in &environment {
        assert!(
            [
                "LEGO_EMAIL",
                "CF_DNS_API_TOKEN_FILE",
                "CF_ZONE_API_TOKEN_FILE",
                "HOME",
                "PATH",
                "PWD",
                "SHLVL",
                "_",
                "OLDPWD",
            ]
            .contains(name),
            "{name}={value}"
        );
        assert!(!value.contains(SECRET), "{name}");
    }
    assert_eq!(get("PATH"), Some("/usr/bin:/bin"));
    // Renewing needs an earlier certificate, and there is none after a failed issue.
    let renewed = operator.access("renew", &settings, ORIGIN);
    assert_eq!(renewed.code, Some(1));
    assert_eq!(
        renewed.stderr.trim(),
        "Use access issue to obtain the first certificate."
    );
}

#[test]
fn a_vercel_team_and_token_travel_as_vercels_own_variables() {
    let operator = Operator::new("dns-vercel");
    let settings = operator.settings("vercel", |_| {});
    let ended = operator.access("issue", &settings, ORIGIN);
    assert_eq!(ended.code, Some(1));
    let seen = operator.seen().unwrap();
    assert!(
        seen.lines().next().unwrap().contains(" --dns vercel "),
        "{seen}"
    );
    let environment = environment(&seen);
    let get = |name: &str| {
        environment
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    };
    assert_eq!(get("LEGO_EMAIL"), Some(ACME_EMAIL));
    assert_eq!(
        get("VERCEL_API_TOKEN_FILE"),
        Some(operator.dir.join("token").to_str().unwrap())
    );
    assert_eq!(get("VERCEL_TEAM_ID"), Some("team_example"));
    assert_eq!(get("CF_DNS_API_TOKEN_FILE"), None);
    assert_eq!(get("CF_ZONE_API_TOKEN_FILE"), None);

    // Without a team the variable is not set at all.
    let operator = Operator::new("dns-vercel-no-team");
    let settings = operator.settings("vercel", |settings| {
        settings.as_object_mut().unwrap().remove("team_id");
    });
    assert_eq!(operator.access("issue", &settings, ORIGIN).code, Some(1));
    assert!(!operator.seen().unwrap().contains("VERCEL_TEAM_ID"));
}

#[test]
fn settings_the_hub_cannot_trust_are_refused_before_lego_is_asked() {
    const CONFIG: &str = "Check the private DNS settings file. See docs/fleet-access.md.";
    const PROVIDER: &str = "Use a private token file for the selected DNS provider.";
    const CLIENT: &str = "Choose the absolute path to a trusted, executable lego 5 binary.";
    const TERMS: &str =
        "Review the certificate authority terms before enabling accept_terms in the DNS file.";
    const DIRECT: &str = "DNS enrollment requires a fully qualified host name in --public-origin.";

    let refusal =
        |provider: &str, origin: &str, change: &dyn Fn(&Operator, &mut Value), says: &str| {
            let operator = Operator::new("dns-refused");
            let settings = operator.settings(provider, |settings| change(&operator, settings));
            for operation in ["dns-check", "issue"] {
                let ended = operator.access(operation, &settings, origin);
                assert_eq!(ended.code, Some(1), "{operation}: {}", ended.stdout);
                assert_eq!(ended.stderr.trim(), says, "{operation}");
                assert_eq!(operator.seen(), None, "{operation} asked lego");
            }
        };
    let nothing = |_: &Operator, _: &mut Value| {};
    // An origin that no certificate authority would sign for, or that is not https.
    for origin in ["https://127.0.0.1", "https://localhost", "https://[::1]"] {
        refusal("cloudflare", origin, &nothing, DIRECT);
    }
    // A settings file with the secret itself, an unknown provider, another provider's field, a
    // bad account address.
    refusal(
        "cloudflare",
        ORIGIN,
        &|_, s| s["token"] = json!(SECRET),
        CONFIG,
    );
    refusal(
        "cloudflare",
        ORIGIN,
        &|_, s| s["provider"] = json!("route53"),
        CONFIG,
    );
    refusal(
        "cloudflare",
        ORIGIN,
        &|_, s| s["team_id"] = json!("team_example"),
        CONFIG,
    );
    refusal(
        "vercel",
        ORIGIN,
        &|_, s| s["team_id"] = json!("not-a-team"),
        CONFIG,
    );
    refusal(
        "vercel",
        ORIGIN,
        &|_, s| s["zone_token_file"] = json!("/etc/zone"),
        CONFIG,
    );
    refusal(
        "cloudflare",
        ORIGIN,
        &|_, s| s["email"] = json!("not an address"),
        CONFIG,
    );
    // A token file anyone else can read, and a lego anyone could have replaced.
    refusal(
        "cloudflare",
        ORIGIN,
        &|operator, _| {
            fs::set_permissions(
                operator.dir.join("token"),
                fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        },
        PROVIDER,
    );
    refusal(
        "cloudflare",
        ORIGIN,
        &|_, s| s["lego"] = json!("lego"),
        CLIENT,
    );
    refusal(
        "cloudflare",
        ORIGIN,
        &|operator, _| {
            fs::set_permissions(operator.dir.join("lego"), fs::Permissions::from_mode(0o770))
                .unwrap();
        },
        CLIENT,
    );
    // A lego of another major version is not the program the settings were written for.
    refusal(
        "cloudflare",
        ORIGIN,
        &|operator, _| {
            support::write_program(
                &operator.dir.join("lego"),
                "#!/bin/sh\necho 'lego version 4.0.0'\n",
                0o700,
            );
        },
        CLIENT,
    );

    // Terms that were not accepted stop `issue`, though they do not matter to a check.
    let operator = Operator::new("dns-terms");
    let settings = operator.settings("cloudflare", |s| s["accept_terms"] = json!(false));
    assert_eq!(
        operator.access("dns-check", &settings, ORIGIN).code,
        Some(0)
    );
    let ended = operator.access("issue", &settings, ORIGIN);
    assert_eq!((ended.code, ended.stderr.trim()), (Some(1), TERMS));
    assert_eq!(operator.seen(), None);
}
