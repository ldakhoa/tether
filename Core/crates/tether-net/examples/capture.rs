//! Runs one device's proxy and prints every finished request until Ctrl-C.
//!
//! ```sh
//! cargo run -p tether-net --example capture -- --device demo --port 9090 [--lan] [--password TEXT] [--data-dir DIR]
//! curl -x http://127.0.0.1:9090 --cacert <printed CA path> https://example.com/
//! ```

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use tether_net::{Bind, Engine, EngineConfig, Event, ProxyCredentials, Request, RequestState};

struct Args {
    device: String,
    port: Option<u16>,
    lan: bool,
    /// Asked of every client, with the user name `tether`.
    password: Option<String>,
    data_dir: PathBuf,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        device: "demo".into(),
        port: None,
        lan: false,
        password: None,
        data_dir: std::env::temp_dir().join("tether-net-capture"),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--device" => args.device = it.next().ok_or("--device needs a value")?,
            "--port" => {
                let value = it.next().ok_or("--port needs a value")?;
                args.port = Some(value.parse().map_err(|_| format!("bad port {value}"))?);
            }
            "--lan" => args.lan = true,
            "--password" => args.password = Some(it.next().ok_or("--password needs a value")?),
            "--data-dir" => args.data_dir = it.next().ok_or("--data-dir needs a value")?.into(),
            "-h" | "--help" => {
                return Err(
                    "usage: capture [--device ID] [--port N] [--lan] [--password TEXT] [--data-dir DIR]"
                        .into(),
                );
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(args)
}

fn line(r: &Request) -> String {
    let duration = r
        .finished_at
        .and_then(|f| f.duration_since(r.started_at).ok())
        .map(|d| format!("{}ms", d.as_millis()))
        .unwrap_or_else(|| "-".into());
    let status = match &r.state {
        RequestState::Failed(reason) => format!("FAILED ({reason})"),
        _ => r
            .status
            .map(|s| s.to_string())
            .unwrap_or_else(|| r.kind.as_str().to_owned()),
    };
    format!(
        "#{:<4} {:<7} {:<6} {} {} {}B {}",
        r.id,
        r.method,
        status,
        r.url,
        duration,
        r.response_body_size,
        r.http_version.as_deref().unwrap_or(""),
    )
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::FAILURE;
        }
    };
    let engine = match Engine::new(EngineConfig::new(&args.data_dir)) {
        Ok(engine) => engine,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let bind = if args.lan { Bind::Lan } else { Bind::Loopback };
    let credentials = match args.password.map(|p| ProxyCredentials::new("tether", p)) {
        Some(Err(problem)) => {
            eprintln!("{problem}");
            return ExitCode::FAILURE;
        }
        Some(Ok(credentials)) => Some(credentials),
        None => None,
    };
    let started = match credentials {
        Some(credentials) => {
            engine
                .start_protected(&args.device, bind, args.port, credentials)
                .await
        }
        None => engine.start_with_port(&args.device, bind, args.port).await,
    };
    let port = match started {
        Ok(port) => port,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let ca = engine
        .root_certificate_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| e.to_string());
    println!("device {}  port {port}  bind {bind:?}", args.device);
    println!("CA {ca}");
    println!("setup page http://127.0.0.1:{port}/");

    let mut events = engine.subscribe(&args.device);
    let mut status = engine.status_updates(&args.device);
    let started = SystemTime::now();
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            Some(s) = status.next() => {
                println!("status: capturing={} seen-traffic={} trust={}",
                    s.is_capturing, s.has_seen_traffic, s.certificate_trust.as_str());
            }
            event = events.next() => match event {
                Some(Event::Request(r)) if r.state.is_finished() && r.started_at >= started => {
                    println!("{}", line(&r));
                }
                Some(_) => {}
                None => break,
            }
        }
    }
    engine.stop(&args.device).await;
    println!("stopped");
    ExitCode::SUCCESS
}
