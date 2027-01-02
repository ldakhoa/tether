//! A Mac polls outward for a specific project. The caller can ask for a commit,
//! but only the person starting the builder can choose what Xcode builds.
mod mac;

use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::library;
use tether_fleet_client::problem::Problem;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{Opt, Parsed};
use tether_hub_link::builder::{
    Action, Availability, BUILD_SECONDS, Failure, Job, QUEUE_SECONDS, State,
};
use tether_hub_link::refusal::Code;

use uuid::Uuid;

pub const OPTIONS: &[Opt] = &[
    Opt::value(
        "commit",
        "sha",
        "Full Git commit. On the Mac approve only this revision, then stop.",
    ),
    Opt::value(
        "id",
        "id",
        "A fresh 32-digit lowercase hex request ID. Reuse only with identical inputs.",
    ),
    Opt::value(
        "wait",
        "seconds",
        "Wait up to 2400 s. Defaults to 900 for request and 0 for status. Use 0 with --json to submit only.",
    ),
    Opt::value(
        "repo",
        "url",
        "Trusted HTTPS or SSH repository or absolute Git path on the Mac.",
    ),
    Opt::value(
        "branch",
        "name",
        "Fetch only the tip of this trusted branch.",
    ),
    Opt::value(
        "workspace",
        "file",
        "Relative .xcworkspace path, or use --project.",
    ),
    Opt::value(
        "project",
        "file",
        "Relative .xcodeproj path, or use --workspace.",
    ),
    Opt::value(
        "scheme",
        "name",
        "Shared scheme for a Debug iOS Simulator build.",
    ),
    Opt::value(
        "product",
        "name.app",
        "Simulator product. Defaults to the scheme name plus .app.",
    ),
    Opt::value(
        "allow-agent",
        "id",
        "Serve this one agent’s public token ID from builder check.",
    ),
    Opt::flag(
        "trust-branch",
        "Serve future tips until interrupted. Trust every writer to run code as this Mac user.",
    ),
    Opt::flag(
        "share-errors",
        "Let the requester read up to five compiler errors. These may include source text.",
    ),
    Opt::value(
        "output",
        "dir",
        "Local only. Create a new directory with the simulator application and receipt.",
    ),
    Opt::value(
        "make",
        "target",
        "Local only. Run one approved make target instead of Xcode.",
    ),
];

pub fn run(
    parsed: &Parsed,
    words: &[&str],
    connect: impl FnOnce() -> Result<HttpClient, Problem>,
) -> Result<i32, Problem> {
    let json = parsed.has("json");
    let used = |key| parsed.has(key) || parsed.value(key).is_some();
    if let ["setup", name] = words {
        if !tether_hub_link::builder::valid_name(name) || OPTIONS.iter().any(|o| used(o.long)) {
            return Err("Use builder setup NAME with a short project name. It only reads the Mac token's public ID.".into());
        }
        let project = format!("{name}@{}", library::builder_identity(&connect()?, true)?);
        if json {
            print_json(&json!({"project":project,
                "mcp":{"command":"tether-fleet","args":["mcp","--build-project",project]},
                "requires":["TETHER_HUB_URL","TETHER_HUB_API_TOKEN"]}));
        } else {
            println!("Project address: {project}");
            println!("Give the agent this address and the hub URL. Keep this Mac's token here.");
            println!("With its own Device control token the agent can run:");
            println!("  tether-fleet builder check {project}");
            println!("  tether-fleet mcp --build-project {project}");
            println!(
                "Use the agent's public ID with builder serve {name} --allow-agent ID and your approved build settings."
            );
            println!(
                "No settings were changed. For the steps, run tether-fleet instructions cloud."
            );
        }
        return Ok(exit::OK);
    }
    if let ["check", project] = words {
        if OPTIONS.iter().any(|o| o.long != "commit" && used(o.long)) {
            return Err("Use builder check PROJECT@ID with an optional --commit SHA.".into());
        }
        let access = library::builder_access(
            &connect()?,
            project,
            parsed.value("commit").map(str::to_owned),
        )?;
        if json {
            let mut value = json!(access);
            value["canRequest"] = json!(true);
            print_json(&value);
        } else {
            println!("Agent {} for {}", access.agent_id, access.project);
            println!(
                "{}",
                match access.availability {
                    Availability::NotSeen =>
                        "No recent Mac poll for this agent. Check that the Mac is awake and builder serve is running for this project.",
                    Availability::Ready => "The Mac recently checked in. No build was requested.",
                    Availability::Busy =>
                        "The Mac reported a busy build slot. Check again or queue one request.",
                    Availability::OtherRevision =>
                        "The Mac approved a different commit. Verify the revision with the Mac owner.",
                }
            );
        }
        return Ok(exit::OK);
    }
    if words == ["check"] {
        if OPTIONS.iter().any(|o| used(o.long)) {
            return Err("Leave build options out of builder check.".into());
        }
        let id = library::builder_identity(&connect()?, false)?;
        if json {
            print_json(&json!({"canRequest":true,"agentId":id}));
        } else {
            println!("The hub accepts requests. Give this public agent ID to the Mac owner: {id}");
            println!("The Mac checks its project and approval when it picks up a request.");
        }
        return Ok(exit::OK);
    }
    if matches!(words, ["local"] | ["serve", _]) {
        if used("id") || used("wait") {
            return Err("Leave --id and --wait out of local and serve.".into());
        }
        if words == ["local"] {
            if [
                "hub",
                "token-file",
                "allow-agent",
                "trust-branch",
                "share-errors",
            ]
            .into_iter()
            .any(used)
            {
                return Err("Local builds use no hub, agent or standing approval.".into());
            }
            return mac::local(parsed);
        }
        if json || used("output") || used("make") {
            return Err("Leave --json, --make and --output out of builder serve.".into());
        }
        return mac::serve(words[1], parsed, connect);
    }
    let [verb, name] = words else {
        return Err("Use builder setup PROJECT, check, local, serve PROJECT, request PROJECT@ID --commit SHA, status ID or cancel ID. See builder --help.".into());
    };
    for opt in OPTIONS {
        if used(opt.long)
            && !matches!(
                (*verb, opt.long),
                ("request", "commit" | "id" | "wait") | ("status", "wait")
            )
        {
            return Err(format!("--{} is not a builder {verb} option.", opt.long).into());
        }
    }
    let action = match *verb {
        "request" => Action::Request {
            project: name.to_string(),
            id: parsed
                .value("id")
                .map_or_else(|| Uuid::new_v4().simple().to_string(), str::to_owned),
            commit: parsed
                .value("commit")
                .ok_or("Give the full commit with --commit.")?
                .into(),
        },
        "status" => Action::Status {
            id: name.to_string(),
            project: None,
        },
        "cancel" => Action::Cancel {
            id: name.to_string(),
            project: None,
        },
        _ => return Err("Use builder request, status, cancel, check, local or serve.".into()),
    };
    action.validate()?;
    let seconds = parsed
        .value("wait")
        .unwrap_or(if *verb == "request" { "900" } else { "0" })
        .parse::<u64>()
        .ok()
        .filter(|s| *s <= BUILD_SECONDS + QUEUE_SECONDS)
        .ok_or("Use --wait 0–2400.")?;
    if *verb == "request" && seconds == 0 && !json {
        return Err("Use --json to submit without waiting for a build ID.".into());
    }
    let client = connect()?;
    let until = Instant::now() + Duration::from_secs(seconds);
    if !json && let Action::Request { id, .. } = &action {
        eprintln!("Follow this request with tether-fleet builder status {id}.");
    }
    let mut job = match ask(&client, &action) {
        Ok(job) => job,
        Err(error) => {
            let Action::Request { id, .. } = &action else {
                return Err(error);
            };
            let message = format!(
                "{} Check the original request with tether-fleet builder status {id}.",
                error.message()
            );
            let error = error.with_message(message);
            if !json {
                return Err(error);
            }
            let mut value = error.json();
            value["requestId"] = json!(id);
            eprintln!("{value}");
            return Ok(error.exit_status());
        }
    };
    if *verb == "cancel" {
        if json {
            print_json(&json!(job))
        } else {
            println!("Cancelled request {}.", job.id);
        }
        return Ok(exit::OK);
    }
    let mut misses = 0;
    while job.state.pending() && Instant::now() < until {
        thread::sleep(
            (until.saturating_duration_since(Instant::now())).min(Duration::from_secs(2)),
        );
        // Reading an existing request is safe to repeat. Never resubmit a
        // request or an upload whose outcome is unknown.
        let result = match ask(
            &client,
            &Action::Status {
                id: job.id.clone(),
                project: Some(job.project.clone()),
            },
        ) {
            Ok(result) => result,
            Err(error) if transient(&error) && misses < 3 && Instant::now() < until => {
                misses += 1;
                continue;
            }
            Err(error) => return report(&job, json, error),
        };
        misses = 0;
        if result.commit != job.commit {
            return Err("The hub returned a different commit. No build was selected.".into());
        }
        if result.state == State::Building && job.state == State::Queued && !json {
            eprintln!("The Mac picked up the request.");
        }
        job = result;
    }
    show(job, json, seconds != 0)
}

fn ask(client: &HttpClient, action: &Action) -> Result<Job, Problem> {
    library::builder(client, action)?.ok_or_else(|| "The hub did not send a build request.".into())
}

fn transient(error: &Problem) -> bool {
    matches!(error.status, Some(408 | 429 | 500 | 502..=504))
        || matches!(
            error.code(),
            Some(Code::HubUnreachable | Code::ConnectionLost)
        )
}

fn report(job: &Job, json: bool, error: Problem) -> Result<i32, Problem> {
    if !json {
        return Err(error);
    }
    let mut value = error.json();
    value["job"] = json!(job);
    eprintln!("{value}");
    Ok(error.exit_status())
}

fn show(job: Job, json: bool, waited: bool) -> Result<i32, Problem> {
    match &job.state {
        State::Failed { reason, errors } => {
            let message = format!("Request {}. {}", job.id, reason.message());
            if !json {
                for line in errors {
                    eprintln!("{line}");
                }
            }
            return report(&job, json, problem(*reason, message));
        }
        State::Queued | State::Building if waited => {
            let message = format!(
                "Still waiting. Resume with tether-fleet builder status {} --wait 900.",
                job.id
            );
            return report(&job, json, Problem::new(Code::RequestTimeout, message));
        }
        _ if json => print_json(&json!(job)),
        State::Ready { build, .. } => println!("{build}"),
        State::Queued | State::Building => {
            let phase = if job.state == State::Queued {
                "queued"
            } else {
                "building"
            };
            println!("{} {phase} {}", job.id, job.commit);
        }
    }
    Ok(exit::OK)
}

fn problem(reason: Failure, message: String) -> Problem {
    let code = match reason {
        Failure::Compile => Code::ActionFailed,
        Failure::Offline | Failure::Timeout => Code::RequestTimeout,
        Failure::Cancelled => Code::Cancelled,
        Failure::Revoked => Code::TokenRevoked,
        Failure::Revision => Code::Conflict,
        _ => Code::ActionFailed,
    };
    Problem::new(code, message).with_exit(if reason == Failure::Compile {
        exit::FAILED
    } else {
        exit::USAGE
    })
}
