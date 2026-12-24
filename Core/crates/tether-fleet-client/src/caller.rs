//! Who books and which run a booking belongs to: what a caller says beside the device it wants.
//!
//! A run groups bookings so that `bookings close-run` can end them together. In CI nobody has to
//! name it: every job of one CI run arrives at the same ID from the service's own variables, and
//! only a hash of them reaches the hub. The agent label tells two agents of one person apart.

use std::sync::{Arc, Once, OnceLock};

use ring::digest::{SHA256, digest};
use tether_hub_link::agent_label::{self, AgentLabel};
use tether_hub_link::dial::{CI_RUN_STAMP, booking_timestamp};

use crate::choosing;
use crate::http_client::HttpClient;
use crate::problem::Problem;
use crate::spec::{Opt, Parsed};

pub const RUN_VARIABLE: &str = "TETHER_FLEET_RUN";
pub const AGENT_VARIABLE: &str = "TETHER_FLEET_AGENT";
/// What a hub lists in its features when it takes a run ID made from a CI service's IDs.
pub const CI_RUN_FEATURE: &str = "ci-run";
/// The longest value of a CI service's variable that goes into a run ID.
const MAX_CI_VALUE: usize = 1024;

pub const AGENT_LABEL: Opt = Opt::value(
    "agent-label",
    "text",
    "Which agent or script this is, in 1 to 80 characters; else TETHER_FLEET_AGENT. Shown to you and to administrators.",
);
pub const NO_RUN: Opt = Opt::flag(
    "no-run",
    "Book without a run, also where TETHER_FLEET_RUN or CI would give one.",
);

/// Where the run of a booking came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Option,
    Variable,
    /// The CI service's name.
    Ci(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub id: String,
    pub source: Source,
}

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

/// The label of `--agent-label`, else of [`AGENT_VARIABLE`].
pub fn label(parsed: &Parsed) -> Result<Option<String>, String> {
    label_from(parsed.value(AGENT_LABEL.long), &variable)
}

fn label_from(option: Option<&str>, env: Env) -> Result<Option<String>, String> {
    let (name, label) = match option {
        Some(label) => ("--agent-label", label.to_owned()),
        None => match env(AGENT_VARIABLE) {
            Some(label) => (AGENT_VARIABLE, label),
            None => return Ok(None),
        },
    };
    match agent_label::fixed(&label) {
        Ok(_) => Ok(Some(label)),
        Err(rule) => Err(format!("{name}: {rule}")),
    }
}

/// [`label`] as a connection to the hub takes it.
pub fn agent(parsed: &Parsed) -> Result<AgentLabel, String> {
    Ok(shared(label(parsed)?))
}

pub(crate) fn shared(label: Option<String>) -> AgentLabel {
    match label {
        Some(label) => Arc::new(OnceLock::from(label)),
        None => AgentLabel::default(),
    }
}

/// What a server says with what it books, as its options and variables gave it.
#[derive(Debug, Default)]
pub struct Caller {
    /// Without one the server names itself after its client.
    pub label: Option<String>,
    pub run: Option<Run>,
    /// What its virtual devices start from when a tool names neither a baseline nor a device.
    pub baseline: Option<String>,
}

impl Caller {
    pub fn of(parsed: &Parsed) -> Result<Self, String> {
        Ok(Self {
            label: label(parsed)?,
            run: run(parsed)?,
            baseline: if parsed.has("physical") {
                None
            } else {
                choosing::baseline_or_default(None)?
            },
        })
    }
}

/// The run of what is booked now: `--run`, else [`RUN_VARIABLE`], else one made from the IDs of
/// the CI service this runs in. None with `--no-run`, and outside CI.
pub fn run(parsed: &Parsed) -> Result<Option<Run>, String> {
    run_from(parsed.value("run"), parsed.has(NO_RUN.long), &variable)
}

fn run_from(option: Option<&str>, off: bool, env: Env) -> Result<Option<Run>, String> {
    if let Some(id) = option {
        if off {
            return Err("Give --run or --no-run, not both.".into());
        }
        booking_timestamp(id).ok_or("Use a run ID from bookings new-id.")?;
        return Ok(Some(Run {
            id: id.to_owned(),
            source: Source::Option,
        }));
    }
    if off {
        return Ok(None);
    }
    if let Some(id) = env(RUN_VARIABLE) {
        if booking_timestamp(&id).is_none() {
            return Err(format!(
                "{RUN_VARIABLE} is not a run ID. Use one from bookings new-id."
            ));
        }
        return Ok(Some(Run {
            id,
            source: Source::Variable,
        }));
    }
    Ok(ci_run(env))
}

/// The run of the CI service this runs in, whatever else would give one.
pub fn from_ci() -> Option<Run> {
    ci_run(&variable)
}

/// The CI service's name and the values that are the same in every job of one of its runs, and
/// different in another run or another attempt.
fn ci(env: Env) -> Option<(&'static str, Vec<String>)> {
    let get = |name: &str| env(name).filter(|v| !v.is_empty() && v.len() <= MAX_CI_VALUE);
    let is = |name: &str| get(name).is_some_and(|value| value.eq_ignore_ascii_case("true"));
    let all = |names: &[&str]| {
        names
            .iter()
            .map(|name| get(name))
            .collect::<Option<Vec<_>>>()
    };
    if is("GITHUB_ACTIONS") {
        let ids = ["GITHUB_REPOSITORY", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"];
        return Some(("GitHub Actions", all(&ids)?));
    }
    if is("GITLAB_CI") {
        return Some(("GitLab CI", all(&["CI_PROJECT_ID", "CI_PIPELINE_ID"])?));
    }
    if is("TF_BUILD") {
        let mut values = all(&["SYSTEM_TEAMPROJECTID", "BUILD_BUILDID"])?;
        values.extend(get("SYSTEM_STAGEATTEMPT"));
        return Some(("Azure Pipelines", values));
    }
    if is("CIRCLECI") {
        return Some(("CircleCI", all(&["CIRCLE_WORKFLOW_ID"])?));
    }
    if is("BUILDKITE") {
        return Some(("Buildkite", all(&["BUILDKITE_BUILD_ID"])?));
    }
    if is("BITRISE_IO") {
        let build = get("BITRISEIO_PIPELINE_ID").or_else(|| get("BITRISE_BUILD_SLUG"))?;
        return Some(("Bitrise", vec![get("BITRISE_APP_SLUG")?, build]));
    }
    if get("TEAMCITY_VERSION").is_some() {
        let ids = [
            "TEAMCITY_PROJECT_NAME",
            "TEAMCITY_BUILDCONF_NAME",
            "BUILD_NUMBER",
        ];
        return Some(("TeamCity", all(&ids)?));
    }
    if get("JENKINS_URL").is_some() || get("JENKINS_HOME").is_some() {
        let mut values = all(&["BUILD_TAG"])?;
        values.extend(get("JENKINS_URL"));
        return Some(("Jenkins", values));
    }
    None
}

fn ci_run(env: Env) -> Option<Run> {
    let (name, values) = ci(env)?;
    let mut text = name.to_owned();
    for value in values {
        text.push('\0');
        text.push_str(&value);
    }
    let hex: String = digest(&SHA256, text.as_bytes()).as_ref()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(Run {
        id: format!(
            "{CI_RUN_STAMP:010}-{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ),
        source: Source::Ci(name),
    })
}

/// The run ID to put into a new booking. Says once where a run that no option gave came from. A
/// CI service's run goes only to a hub that takes it: an older one refuses its ID.
pub fn run_to_book(client: &HttpClient, run: Option<Run>) -> Result<Option<String>, Problem> {
    static TOLD: Once = Once::new();
    let Some(run) = run else {
        return Ok(None);
    };
    if matches!(run.source, Source::Ci(_)) && !choosing::offers(client, CI_RUN_FEATURE)? {
        TOLD.call_once(|| {
            diagnostic!(
                "This hub cannot take a run made from CI's IDs, so bookings have no run. Update the hub or give --run."
            )
        });
        return Ok(None);
    }
    let from = match run.source {
        Source::Option => return Ok(Some(run.id)),
        Source::Variable => RUN_VARIABLE.to_owned(),
        Source::Ci(name) => format!("the IDs of {name}"),
    };
    TOLD.call_once(|| diagnostic!("Run {} from {from}.", run.id));
    Ok(Some(run.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    /// A CI service's name, the variable that tells another run apart, and all it sets.
    type Service = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
    );

    const SERVICES: &[Service] = &[
        (
            "GitHub Actions",
            "GITHUB_RUN_ATTEMPT",
            &[
                ("GITHUB_ACTIONS", "true"),
                ("GITHUB_REPOSITORY", "example/notes"),
                ("GITHUB_RUN_ID", "1001"),
                ("GITHUB_RUN_ATTEMPT", "1"),
                // GitHub also sets this, as most services do.
                ("CI", "true"),
            ],
        ),
        (
            "GitLab CI",
            "CI_PIPELINE_ID",
            &[
                ("GITLAB_CI", "true"),
                ("CI_PROJECT_ID", "42"),
                ("CI_PIPELINE_ID", "1002"),
            ],
        ),
        (
            "Azure Pipelines",
            "SYSTEM_STAGEATTEMPT",
            &[
                ("TF_BUILD", "True"),
                (
                    "SYSTEM_TEAMPROJECTID",
                    "00000000-0000-0000-0000-00000000a001",
                ),
                ("BUILD_BUILDID", "1003"),
                ("SYSTEM_STAGEATTEMPT", "1"),
            ],
        ),
        (
            "CircleCI",
            "CIRCLE_WORKFLOW_ID",
            &[
                ("CIRCLECI", "true"),
                ("CIRCLE_WORKFLOW_ID", "workflow-1004"),
            ],
        ),
        (
            "Buildkite",
            "BUILDKITE_BUILD_ID",
            &[("BUILDKITE", "true"), ("BUILDKITE_BUILD_ID", "build-1005")],
        ),
        (
            "Bitrise",
            "BITRISE_BUILD_SLUG",
            &[
                ("BITRISE_IO", "true"),
                ("BITRISE_APP_SLUG", "app-1006"),
                ("BITRISE_BUILD_SLUG", "slug-1006"),
            ],
        ),
        (
            "TeamCity",
            "BUILD_NUMBER",
            &[
                ("TEAMCITY_VERSION", "2025.1"),
                ("TEAMCITY_PROJECT_NAME", "Notes"),
                ("TEAMCITY_BUILDCONF_NAME", "UI tests"),
                ("BUILD_NUMBER", "1007"),
            ],
        ),
        (
            "Jenkins",
            "BUILD_TAG",
            &[
                ("JENKINS_URL", "https://jenkins.example.com/"),
                ("BUILD_TAG", "jenkins-notes-1008"),
            ],
        ),
    ];

    #[test]
    fn every_ci_service_gives_one_run_for_its_run_and_another_for_the_next() {
        let mut ids = std::collections::BTreeSet::new();
        for (name, changes, pairs) in SERVICES {
            let run = run_from(None, false, &env(pairs)).unwrap().unwrap();
            assert_eq!(run.source, Source::Ci(name));
            assert_eq!(booking_timestamp(&run.id), Some(CI_RUN_STAMP), "{name}");
            // Another job of the same run arrives at the same ID.
            let mut other_job = pairs.to_vec();
            other_job.push(("HOSTNAME", "another-machine"));
            assert_eq!(ci_run(&env(&other_job)), Some(run.clone()), "{name}");
            let next: Vec<_> = pairs
                .iter()
                .map(|&(key, value)| (key, if key == *changes { "2000" } else { value }))
                .collect();
            assert_ne!(ci_run(&env(&next)).unwrap().id, run.id, "{name}");
            // Nothing of the repository's or the project's name is in the ID.
            assert!(!run.id.contains("notes"), "{name}");
            ids.insert(run.id);
        }
        assert_eq!(ids.len(), SERVICES.len());
    }

    #[test]
    fn outside_ci_and_with_no_run_there_is_no_run() {
        assert_eq!(run_from(None, false, &env(&[("CI", "true")])), Ok(None));
        assert_eq!(run_from(None, false, &env(&[])), Ok(None));
        // A service that did not set what an ID is made of gives none either.
        let partial = [("GITHUB_ACTIONS", "true"), ("GITHUB_RUN_ID", "1001")];
        assert_eq!(run_from(None, false, &env(&partial)), Ok(None));
        let long = "r".repeat(MAX_CI_VALUE + 1);
        let too_long = [("BUILDKITE", "true"), ("BUILDKITE_BUILD_ID", &long)];
        assert_eq!(run_from(None, false, &env(&too_long)), Ok(None));
        for (_, _, pairs) in SERVICES {
            assert_eq!(run_from(None, true, &env(pairs)), Ok(None));
        }
    }

    #[test]
    fn the_option_comes_before_the_variable_and_the_variable_before_ci() {
        let option = "1790000000-00000000-0000-4000-8000-00000000000a";
        let named = "1790000000-00000000-0000-4000-8000-00000000000b";
        let mut pairs = SERVICES[0].2.to_vec();
        pairs.push((RUN_VARIABLE, named));
        let run = |option, off, pairs: &[(&str, &str)]| run_from(option, off, &env(pairs));
        let chosen = run(Some(option), false, &pairs).unwrap().unwrap();
        assert_eq!(
            (chosen.id.as_str(), chosen.source),
            (option, Source::Option)
        );
        let chosen = run(None, false, &pairs).unwrap().unwrap();
        assert_eq!(
            (chosen.id.as_str(), chosen.source),
            (named, Source::Variable)
        );
        assert!(run(Some(option), true, &pairs).is_err());
        assert_eq!(run(None, true, &pairs), Ok(None));
        let bad = [(RUN_VARIABLE, "nightly")];
        assert!(run(None, false, &bad).unwrap_err().contains(RUN_VARIABLE));
        assert!(run(Some("nightly"), false, &[]).is_err());
    }

    #[test]
    fn a_label_comes_from_the_option_or_the_variable_and_is_checked() {
        let pairs = [(AGENT_VARIABLE, "nightly agent")];
        let label = |option, pairs: &[(&str, &str)]| label_from(option, &env(pairs));
        assert_eq!(label(Some("review"), &pairs), Ok(Some("review".into())));
        assert_eq!(label(None, &pairs), Ok(Some("nightly agent".into())));
        assert_eq!(label(None, &[]), Ok(None));
        let long = "a".repeat(81);
        assert!(
            label(Some(&long), &[])
                .unwrap_err()
                .starts_with("--agent-label:")
        );
        let bad = [(AGENT_VARIABLE, "two\nlines")];
        assert!(label(None, &bad).unwrap_err().starts_with(AGENT_VARIABLE));
    }
}
