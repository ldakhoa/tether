//! Offline rehearsal for the update scheduler. This example has no live adapter.
//! See docs/fleet-operations.md for the scenarios and the read-only dashboard.

mod checkpoint;
mod engine;
mod report;
mod runner;
mod services;
#[cfg(test)]
mod tests;

use std::io::{self, Read};
use std::process::ExitCode;

use engine::{Case, Command, Simulation};
use report::State;

const USAGE: &str = "usage: rollout --simulate <case | resume | status> [--steps 0..500] [--pause] [--json | --checkpoint]";

fn run(args: &[String], input: impl Read) -> Result<String, &'static str> {
    let [flag, name, options @ ..] = args else {
        return Err(USAGE);
    };
    if flag != "--simulate" {
        return Err(USAGE);
    }
    let mut json = false;
    let mut checkpoint = false;
    let mut pause = false;
    let mut steps = None;
    let mut options = options.iter();
    while let Some(option) = options.next() {
        match option.as_str() {
            "--json" if !json && !checkpoint => json = true,
            "--checkpoint" if !json && !checkpoint => checkpoint = true,
            "--pause" if !pause => pause = true,
            "--steps" if steps.is_none() => {
                let value = options.next().ok_or(USAGE)?;
                let n = value.parse::<u16>().map_err(|_| USAGE)?;
                if n > 500 || *value != n.to_string() {
                    return Err(USAGE);
                }
                steps = Some(n);
            }
            _ => return Err(USAGE),
        }
    }
    let status = name == "status";
    if status && (pause || steps.is_some() || checkpoint) {
        return Err(USAGE);
    }
    let mut sim = if name == "resume" || status {
        let mut data = Vec::new();
        input
            .take(checkpoint::LIMIT as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| "cannot read checkpoint")?;
        let mut sim = Simulation::restore(&data)?;
        if status {
            steps = Some(0);
        } else {
            match sim.control.state {
                State::Paused => sim.resume()?,
                State::Running => {}
                _ => return Err("simulation already ended or disabled"),
            }
        }
        sim
    } else {
        let case: Case =
            serde_json::from_value(serde_json::Value::String(name.clone())).map_err(|_| USAGE)?;
        Simulation::new(case)
    };
    for _ in 0..steps.unwrap_or(500) {
        if sim.control.state != State::Running {
            break;
        }
        sim.advance()?;
    }
    if steps.is_none() && sim.control.state == State::Running {
        return Err("simulation did not settle");
    }
    // Report any receipt already available, without issuing another operation.
    if !checkpoint || pause {
        sim.confirm();
    }
    if pause {
        sim.pause();
        if sim.control.state != State::Paused && !sim.control.stopping {
            return Err("only a running batch can pause");
        }
    }
    if checkpoint {
        return sim.save();
    }
    if json {
        return serde_json::to_string_pretty(&sim.report()).map_err(|_| "cannot export simulation");
    }
    Ok(sim.report().to_string())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match run(&args, io::stdin().lock()) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(64)
        }
    }
}
