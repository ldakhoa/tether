//! `tether lab`: the operator's list of test phones on this Mac. Enrolling a phone is the only
//! way a fleet ever sees it (docs/fleet-lab-phones.md). These commands read and write the
//! enrollment file in the host's state folder directly, so they work whether or not
//! `tether serve` runs, and a running host picks the change up on its next check.
//!
//! Nothing else writes that file: no tool, hub route or browser action enrolls, tags or
//! unenrolls a phone.

use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tether_core::identity::AppIdentity;
use tether_core::lab::enroll::{self, Refusal};
use tether_core::lab::store::{Claims, LabStore, Phase};
use tether_core::lab::{Attached, Phone, PhoneProbe, Scope, fixture, parse_tags, probe};

use crate::render;
use crate::session::exit;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Attached,
    Enroll,
    List,
    Tag,
    Unenroll,
}

impl Verb {
    pub fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "attached" => Self::Attached,
            "enroll" => Self::Enroll,
            "list" => Self::List,
            "tag" => Self::Tag,
            "unenroll" => Self::Unenroll,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    /// The phone's ID (or, for tag and unenroll, its alias).
    pub id: Option<String>,
    /// `--tags` for enroll, or the second argument of tag.
    pub tags: Option<Vec<String>>,
    pub allow_network: bool,
    /// `--yes`: enroll without asking for the last four characters of the ID.
    pub yes: bool,
    /// `--keep-new-apps` (true) or `--remove-new-apps` (false): what enrolling again does with
    /// apps that were not on the phone when it was enrolled before.
    pub new_apps: Option<bool>,
    pub state_dir: Option<String>,
}

/// What `execute` asks the person at the terminal; tests answer for them.
pub struct Questions<'a> {
    /// Says what enrolling changes and checks the last four characters of the ID.
    pub confirm: &'a dyn Fn(&Attached) -> bool,
    /// Shows the apps that are new since the phone was enrolled before: keep them between
    /// holds (true), leave them for the next cleanup (false), or stop (none).
    pub new_apps: &'a dyn Fn(&[String]) -> Option<bool>,
}

/// Builds the request from `tether lab <verb> [<id>] [<tags>]`.
pub fn request(
    positionals: &[String],
    tags: Option<&str>,
    allow_network: bool,
    yes: bool,
    new_apps: Option<bool>,
    state_dir: Option<String>,
) -> Result<Request, String> {
    let word = positionals
        .first()
        .ok_or("missing action: attached, enroll, list, tag or unenroll")?;
    let verb = Verb::parse(word).ok_or_else(|| {
        format!("unknown action \"{word}\"; use attached, enroll, list, tag or unenroll")
    })?;
    let id = positionals.get(1).cloned();
    let needs_id = matches!(verb, Verb::Enroll | Verb::Tag | Verb::Unenroll);
    if needs_id && id.is_none() {
        return Err("missing the phone's ID (`tether lab attached` lists them)".into());
    }
    if !needs_id && id.is_some() {
        return Err(format!("{word} takes no phone ID"));
    }
    let max = if verb == Verb::Tag { 3 } else { 2 };
    if positionals.len() > max {
        return Err(format!("too many arguments for {word}"));
    }
    if tags.is_some() && verb != Verb::Enroll {
        return Err("--tags only applies to enroll; use `tether lab tag <id> a,b`".into());
    }
    if (allow_network || yes || new_apps.is_some()) && verb != Verb::Enroll {
        return Err(
            "--allow-network, --yes, --keep-new-apps and --remove-new-apps only apply to enroll"
                .into(),
        );
    }
    let tags = match verb {
        Verb::Tag => Some(parse_tags(positionals.get(2).map_or("", String::as_str))?),
        _ => tags.map(parse_tags).transpose()?,
    };
    Ok(Request {
        verb,
        id,
        tags,
        allow_network,
        yes,
        new_apps,
        state_dir,
    })
}

fn state_dir(request: &Request) -> Option<PathBuf> {
    request
        .state_dir
        .as_ref()
        .map(PathBuf::from)
        .or_else(enroll::default_state_dir)
}

fn phone_probe() -> Arc<dyn PhoneProbe> {
    match fixture::from_environment() {
        Some(probe) => Arc::new(probe),
        None => Arc::new(probe::SystemProbe::new()),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub fn run(request: &Request, json: bool) -> i32 {
    let Some(dir) = state_dir(request) else {
        eprintln!("tether: no state folder: give --state-dir");
        return exit::USAGE;
    };
    let store = LabStore::new(dir);
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("tether: {error}");
            return exit::FAILED;
        }
    };
    let identity = AppIdentity::for_helper(&std::env::current_exe().unwrap_or_default(), |key| {
        std::env::var(key).ok()
    });
    let claims = Claims::default_location(&identity);
    let questions = Questions {
        confirm: &ask,
        new_apps: &ask_new_apps,
    };
    let result = runtime.block_on(execute(
        request,
        &store,
        claims.as_ref(),
        &*phone_probe(),
        json,
        &questions,
    ));
    match result {
        Ok(()) => exit::OK,
        Err(refusal) => {
            let new_apps = match &refusal {
                Refusal::NewApps(apps) => apps.clone(),
                _ => Vec::new(),
            };
            if json {
                let mut answer = json!({"error": refusal.code(), "message": refusal.to_string()});
                if !new_apps.is_empty() {
                    answer["new_apps"] = json!(new_apps);
                }
                render::print_json(&answer);
            } else {
                eprintln!("tether: {refusal}");
                if !new_apps.is_empty() {
                    eprintln!("New apps: {}", new_apps.join(", "));
                }
            }
            exit::FAILED
        }
    }
}

/// The command, on any store, claims and probe; tests give fakes.
pub async fn execute(
    request: &Request,
    store: &LabStore,
    claims: Option<&Claims>,
    probe: &dyn PhoneProbe,
    json: bool,
    questions: &Questions<'_>,
) -> Result<(), Refusal> {
    match request.verb {
        Verb::Attached => {
            let file = store.read()?;
            let phones = probe
                .attached(Scope::All)
                .await
                .map_err(|_| Refusal::ProbeFailed)?
                .phones;
            // Only phones that are not enrolled, by ID and platform: nothing about the phone
            // or its owner.
            let rows: Vec<&Attached> = phones
                .iter()
                .filter(|phone| {
                    !phone.virtual_device
                        && file.phone(&phone.id).is_none()
                        && phone
                            .hardware
                            .as_deref()
                            .is_none_or(|hardware| file.by_hardware(hardware).is_none())
                })
                .collect();
            if json {
                let rows: Vec<Value> = rows
                    .iter()
                    .map(|phone| json!({"id": phone.id, "platform": phone.platform.as_str()}))
                    .collect();
                render::print_json(&json!({"attached": rows}));
            } else if rows.is_empty() {
                println!("No phone that is not enrolled is plugged into this Mac.");
            } else {
                for phone in rows {
                    println!("{:<8} {}", phone.platform.as_str(), phone.id);
                }
            }
            Ok(())
        }
        Verb::List => {
            let file = store.read()?;
            if json {
                let rows: Vec<Value> = file
                    .phones
                    .iter()
                    .map(|phone| row(phone, state(&file, phone), blocked_reason(&file, phone)))
                    .collect();
                render::print_json(&json!({"phones": rows}));
            } else if file.phones.is_empty() {
                println!(
                    "No lab phones are enrolled. `tether lab attached` lists the phones plugged in."
                );
            } else {
                for phone in &file.phones {
                    println!(
                        "{}  {}  {} {} ({})  {}{}{}{}",
                        phone.alias,
                        phone.id,
                        phone.model,
                        phone.os,
                        phone.form.as_str(),
                        state(&file, phone),
                        blocked_reason(&file, phone)
                            .map(|reason| format!(": {reason}"))
                            .unwrap_or_default(),
                        if phone.tags.is_empty() {
                            String::new()
                        } else {
                            format!("  tags: {}", phone.tags.join(","))
                        },
                        if phone.network { "  network" } else { "" },
                    );
                }
            }
            Ok(())
        }
        Verb::Enroll => {
            let id = request.id.as_deref().unwrap_or_default();
            let mut enroll_request = enroll::Request {
                id,
                tags: request.tags.clone(),
                allow_network: request.allow_network,
                automatic: false,
                keep_new_apps: request.new_apps,
            };
            let checked = enroll::check(store, claims, probe, &enroll_request).await?;
            if !request.yes && !(questions.confirm)(&checked) {
                return Err(Refusal::NotConfirmed);
            }
            let enrolled = match enroll::enroll(
                store,
                claims,
                probe,
                &enroll_request,
                &checked,
                now(),
            )
            .await
            {
                // Enrolling again found apps the phone did not have before: with --yes the
                // command names the choice, otherwise the person at the terminal makes it.
                Err(Refusal::NewApps(apps)) if !request.yes => {
                    let Some(keep) = (questions.new_apps)(&apps) else {
                        return Err(Refusal::NewApps(apps));
                    };
                    enroll_request.keep_new_apps = Some(keep);
                    enroll::enroll_with_review(
                        store,
                        claims,
                        probe,
                        &enroll_request,
                        &checked,
                        Some(&apps),
                        now(),
                    )
                    .await?
                }
                other => other?,
            };
            let phone = &enrolled.phone;
            let control = enroll::control_set_up(store.dir(), phone);
            if json {
                let mut answer = json!({"enrolled": row(phone, "enrolled", None)});
                answer["new_apps"] = json!(enrolled.new_apps);
                answer["new_apps_kept"] = json!(enroll_request.keep_new_apps == Some(true));
                if let Some(control) = control {
                    answer["control"] = json!(control);
                }
                render::print_json(&answer);
            } else {
                println!(
                    "Enrolled {} as {}, keeping {} apps between holds.",
                    phone.id,
                    phone.alias,
                    phone.apps.len()
                );
                if !enrolled.new_apps.is_empty() {
                    if enroll_request.keep_new_apps == Some(true) {
                        println!("Kept the new apps: {}.", enrolled.new_apps.join(", "));
                    } else {
                        println!(
                            "The next cleanup removes the new apps: {}.",
                            enrolled.new_apps.join(", ")
                        );
                    }
                }
                if enrolled.replaced_unfinished {
                    println!(
                        "Another phone was enrolled under this ID and its last cleanup had not finished: apps its last holder installed may remain on it."
                    );
                }
                match control {
                    Some(true) => println!("Control of the phone is set up: agents can use it."),
                    Some(false) => println!(
                        "Control of the phone is not set up, so agents get its picture only. Stop tether serve, run tether control on with the same --state-dir, and start it again (docs/fleet-lab-phones.md)."
                    ),
                    None => {}
                }
                if request.yes {
                    println!("{}", enroll::promise(phone.platform));
                }
            }
            Ok(())
        }
        Verb::Tag => {
            let id = request.id.as_deref().unwrap_or_default();
            let (phone, held) = enroll::tag(store, id, request.tags.clone().unwrap_or_default())?;
            if json {
                render::print_json(&json!({"phone": row(&phone, "enrolled", None), "held": held}));
            } else {
                if phone.tags.is_empty() {
                    println!("{} has no tags.", phone.alias);
                } else {
                    println!("{} is tagged {}.", phone.alias, phone.tags.join(", "));
                }
                if held {
                    println!(
                        "The phone is held now: the fleet sees the new tags when that hold ends."
                    );
                }
            }
            Ok(())
        }
        Verb::Unenroll => {
            let id = request.id.as_deref().unwrap_or_default();
            let enroll::Unenrolled { phone, unfinished } = enroll::unenroll(store, claims, id)?;
            if json {
                render::print_json(&json!({
                    "unenrolled": {"id": phone.id, "alias": phone.alias},
                    "cleanup_unfinished": unfinished,
                }));
            } else {
                println!(
                    "Unenrolled {} ({}). No fleet sees it any more, and --auto-enroll leaves it alone.",
                    phone.id, phone.alias
                );
                if unfinished {
                    println!(
                        "Its last cleanup had not finished: apps its last holder installed may remain on the phone. Check it before you use it for anything else."
                    );
                }
            }
            Ok(())
        }
    }
}

/// Says what enrolling changes and asks for the last four characters of the ID. Refuses when
/// nobody is at a terminal to answer.
fn ask(phone: &Attached) -> bool {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return false;
    }
    eprintln!(
        "{} {} ({}), {}.\n\n{}\n",
        phone.model,
        phone.os,
        phone.form.as_str(),
        phone.id,
        enroll::promise(phone.platform)
    );
    eprint!("Type the last four characters of the ID to enroll it: ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = stdin.lock().read_line(&mut answer);
    enroll::confirms(&phone.id, &answer)
}

/// Shows the apps that are new since the phone was enrolled before and asks whether to keep
/// them. Nobody at a terminal: no answer, and the command says which option to give.
fn ask_new_apps(apps: &[String]) -> Option<bool> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    eprintln!(
        "These apps were not on the phone when it was enrolled before, or were installed anew since:\n  {}\n",
        apps.join("\n  ")
    );
    eprint!("Keep them between holds (k), have the next cleanup remove them (r), or stop: ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = stdin.lock().read_line(&mut answer);
    match answer.trim() {
        "k" | "K" | "keep" => Some(true),
        "r" | "R" | "remove" => Some(false),
        _ => None,
    }
}

fn state(file: &tether_core::lab::store::LabFile, phone: &Phone) -> &'static str {
    match file.holds.get(&phone.alias).map(|hold| hold.phase) {
        None => "enrolled",
        Some(Phase::Held) => "held",
        Some(Phase::Cleaning) => "cleaning",
        Some(Phase::Blocked) => "blocked",
    }
}

/// Why the phone is blocked, as the Mac's log names it.
fn blocked_reason<'a>(
    file: &'a tether_core::lab::store::LabFile,
    phone: &Phone,
) -> Option<&'a str> {
    let hold = file.holds.get(&phone.alias)?;
    (hold.phase == Phase::Blocked)
        .then_some(hold.reason.as_deref())
        .flatten()
}

/// One phone of `tether lab list --json`. `reason` is there for a blocked phone only.
fn row(phone: &Phone, state: &str, reason: Option<&str>) -> Value {
    let mut row = json!({
        "id": phone.id,
        "alias": phone.alias,
        "platform": phone.platform.as_str(),
        "model": phone.model,
        "os": phone.os,
        "form": phone.form.as_str(),
        "tags": phone.tags,
        "network": phone.network,
        "automatic": phone.automatic,
        "apps_kept": phone.apps.len(),
        "state": state,
    });
    if let Some(reason) = reason {
        row["reason"] = json!(reason);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::lab::hold::fake::{FakeProbe, android, iphone};

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn requests_check_their_arguments() {
        assert!(request(&words("enroll"), None, false, false, None, None).is_err());
        assert!(request(&words("list X"), None, false, false, None, None).is_err());
        assert!(request(&words("list"), Some("a"), false, false, None, None).is_err());
        assert!(request(&words("tag X"), None, true, false, None, None).is_err());
        assert!(request(&words("wipe X"), None, false, false, None, None).is_err());
        let tag = request(&words("tag X ci,smoke"), None, false, false, None, None).unwrap();
        assert_eq!(tag.tags, Some(vec!["ci".into(), "smoke".into()]));
        let clear = request(&words("tag X"), None, false, false, None, None).unwrap();
        assert_eq!(clear.tags, Some(vec![]));
        let enroll = request(&words("enroll X"), Some("ci"), true, true, None, None).unwrap();
        assert!(enroll.allow_network && enroll.yes);
        assert!(
            request(
                &words("enroll X"),
                Some("Bad Tag"),
                false,
                false,
                None,
                None
            )
            .is_err()
        );
    }

    const NO: Questions<'static> = Questions {
        confirm: &|_| false,
        new_apps: &|_| None,
    };

    #[test]
    fn new_app_options_belong_to_enroll() {
        assert!(request(&words("tag X"), None, false, false, Some(true), None).is_err());
        let keep = request(&words("enroll X"), None, false, true, Some(true), None).unwrap();
        assert_eq!(keep.new_apps, Some(true));
    }

    #[tokio::test]
    async fn enrolling_again_names_the_new_apps_and_asks() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let probe = FakeProbe::with(vec![iphone("PHONE-A", "HW-A")]);
        let enroll = request(&words("enroll PHONE-A"), None, false, true, None, None).unwrap();
        execute(&enroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap();
        probe
            .state()
            .apps
            .entry("PHONE-A".into())
            .or_default()
            .push("com.example.new".into());
        // --yes without a choice: refused, naming the apps.
        let refusal = execute(&enroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap_err();
        assert!(matches!(&refusal, Refusal::NewApps(apps) if apps == &["com.example.new"]));
        // Asked at the terminal: the answer decides.
        let asked = request(&words("enroll PHONE-A"), None, false, false, None, None).unwrap();
        let shown = std::sync::Mutex::new(Vec::new());
        let new_apps = |apps: &[String]| {
            shown.lock().unwrap().extend_from_slice(apps);
            Some(true)
        };
        let questions = Questions {
            confirm: &|_| true,
            new_apps: &new_apps,
        };
        execute(&asked, &store, None, &*probe, true, &questions)
            .await
            .unwrap();
        assert_eq!(*shown.lock().unwrap(), ["com.example.new"]);
        assert!(
            store.read().unwrap().phones[0]
                .apps
                .contains(&"com.example.new".to_owned())
        );
    }

    #[tokio::test]
    async fn the_keep_or_remove_answer_applies_only_to_the_apps_shown() {
        for keep in [true, false] {
            for (phone, changed, same_apps) in [
                (
                    iphone("PHONE-A", "HW-A"),
                    "com.example.new com.example.other",
                    false,
                ),
                (iphone("PHONE-A", "HW-A"), "com.example.New", true),
                (android("PHONE-A"), "com.example.New", false),
                (android("PHONE-A"), "", false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let store = LabStore::new(dir.path());
                let probe = FakeProbe::with(vec![phone]);
                let mut enroll =
                    request(&words("enroll PHONE-A"), None, false, true, None, None).unwrap();
                execute(&enroll, &store, None, &*probe, true, &NO)
                    .await
                    .unwrap();
                let before = store.read().unwrap();
                let apps = |text: &str| {
                    probe.state().apps.insert("PHONE-A".into(), words(text));
                };
                apps("com.example.new");
                enroll.yes = false;
                let choose = |shown: &[String]| {
                    assert_eq!(shown, ["com.example.new"]);
                    apps(changed);
                    Some(keep)
                };
                let questions = Questions {
                    confirm: &|_| true,
                    new_apps: &choose,
                };
                let answer = execute(&enroll, &store, None, &*probe, true, &questions).await;
                if same_apps {
                    // A change of case alone is still the same bundle ID on iOS.
                    answer.unwrap();
                    let file = store.read().unwrap();
                    assert_eq!(file.phones[0].apps, words(if keep { changed } else { "" }));
                    assert_eq!(file.holds.is_empty(), keep);
                } else {
                    assert_eq!(answer, Err(Refusal::NewApps(words(changed))));
                    assert_eq!(store.read().unwrap(), before);
                }

                // An explicit flag covers the current list without a terminal question.
                apps("com.example.extra");
                enroll.yes = true;
                enroll.new_apps = Some(keep);
                execute(&enroll, &store, None, &*probe, true, &NO)
                    .await
                    .unwrap();
                let file = store.read().unwrap();
                assert_eq!(
                    file.phones[0].apps,
                    words(if keep { "com.example.extra" } else { "" })
                );
                assert_eq!(file.holds.is_empty(), keep);
            }
        }
    }

    #[tokio::test]
    async fn the_list_says_why_a_phone_is_blocked() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let probe = FakeProbe::with(vec![iphone("PHONE-A", "HW-A")]);
        let enroll = request(&words("enroll PHONE-A"), None, false, true, None, None).unwrap();
        execute(&enroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap();
        let mut file = store.read().unwrap();
        let phone = file.phones[0].clone();
        let listed = |file: &tether_core::lab::store::LabFile| {
            row(&phone, state(file, &phone), blocked_reason(file, &phone))
        };
        let mut hold = tether_core::lab::store::Hold::new(Phase::Cleaning, "", 1);
        hold.reason = Some("operation_unfinished".into());
        file.holds.insert(phone.alias.clone(), hold.clone());
        assert_eq!(listed(&file)["state"], "cleaning");
        assert!(listed(&file).get("reason").is_none());
        hold.phase = Phase::Blocked;
        file.holds.insert(phone.alias.clone(), hold);
        assert_eq!(listed(&file)["state"], "blocked");
        assert_eq!(listed(&file)["reason"], "operation_unfinished");
    }

    #[tokio::test]
    async fn enroll_list_tag_and_unenroll_on_a_fake_phone() {
        let dir = tempfile::tempdir().unwrap();
        let store = LabStore::new(dir.path());
        let probe = FakeProbe::with(vec![iphone("PHONE-A", "HW-A"), android("SERIAL-B")]);
        let enroll = request(
            &words("enroll PHONE-A"),
            Some("ci"),
            false,
            true,
            None,
            None,
        )
        .unwrap();
        execute(&enroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap();
        let file = store.read().unwrap();
        assert_eq!(file.phones[0].tags, ["ci"]);
        let tag = request(&words("tag PHONE-A smoke"), None, false, false, None, None).unwrap();
        execute(&tag, &store, None, &*probe, true, &NO)
            .await
            .unwrap();
        assert_eq!(store.read().unwrap().phones[0].tags, ["smoke"]);
        // Without --yes, an answer that does not match enrolls nothing.
        let unconfirmed =
            request(&words("enroll SERIAL-B"), None, false, false, None, None).unwrap();
        let refusal = execute(&unconfirmed, &store, None, &*probe, true, &NO)
            .await
            .unwrap_err();
        assert_eq!(refusal.code(), "not_confirmed");
        assert_eq!(store.read().unwrap().phones.len(), 1);
        let unenroll = request(&words("unenroll PHONE-A"), None, false, false, None, None).unwrap();
        execute(&unenroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap();
        assert!(store.read().unwrap().phones.is_empty());
        let again = execute(&unenroll, &store, None, &*probe, true, &NO)
            .await
            .unwrap_err();
        assert_eq!(again.code(), "not_enrolled");
    }
}
