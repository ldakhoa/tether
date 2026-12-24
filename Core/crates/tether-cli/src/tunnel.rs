//! Exposes the loopback MCP bridge through a quick tunnel or an existing reverse proxy.

use std::io::{self, Write};
use std::process::Stdio;
use std::time::Duration;

use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::http_bridge::Bridge;
use crate::remote_connect::{self, RemoteUrl};
use crate::render::print_json;
use crate::session::{self, Failure, Options, exit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub port: u16,
    pub public_origin: Option<RemoteUrl>,
}

pub fn run(request: &Request, options: &Options, json_output: bool) -> Result<(), Failure> {
    let context = session::context(options);
    let socket = context.socket_path.clone();
    if tether_mcp::try_connect(&socket).is_none() {
        if let Some(hub) = (context.local_use_off)() {
            return Err(session::unreachable(tether_mcp::failure::local_use_off(
                &hub,
            )));
        }
        return Err(Failure::new(
            exit::UNREACHABLE,
            "Tether is not running or its MCP server is off. Start Tether and enable its MCP server first.",
        ));
    }
    let token = match remote_connect::token(options.auth_token.as_deref()) {
        Some(token) => {
            remote_connect::authorization(&token)?;
            token
        }
        None => remote_connect::random_token()?,
    };
    runtime()?.block_on(async {
        let mut interrupt = interrupts()?;
        let bridge = Bridge::bind(socket, request.port, &token)
            .await
            .map_err(|error| failed(format!("could not bind the loopback MCP bridge: {error}")))?;
        let local = format!("http://{}", bridge.local_addr().map_err(failed)?);
        let serve = bridge.serve();
        tokio::pin!(serve);
        let mut tunnel = if request.public_origin.is_none() {
            tokio::select! {
                _ = interrupt.recv() => return Ok(()),
                result = &mut serve => return bridge_stopped(result),
                result = QuickTunnel::start(&local) => Some(result?),
            }
        } else {
            None
        };
        let public = request
            .public_origin
            .as_ref()
            .or_else(|| tunnel.as_ref().map(QuickTunnel::origin))
            .expect("a public origin")
            .url();
        show(&local, &public, &token, json_output)?;

        match tunnel.as_mut() {
            Some(tunnel) => tokio::select! {
                result = &mut serve => {
                    tunnel.stop().await?;
                    bridge_stopped(result)
                }
                result = tunnel.wait(&mut interrupt) => result,
            },
            None => tokio::select! {
                _ = interrupt.recv() => Ok(()),
                result = &mut serve => bridge_stopped(result),
            },
        }
    })
}

fn show(local: &str, public: &str, token: &str, json_output: bool) -> Result<(), Failure> {
    if json_output {
        print_json(&json!({"local_url": local, "public_url": public, "token": token}));
    } else {
        println!("Local URL:  {local}\nPublic URL: {public}\nToken:      {token}");
        println!("\nOn the client machine:");
        println!("  export TETHER_AUTH_TOKEN='{token}'");
        println!("  tether connect '{public}'");
    }
    io::stdout().flush().map_err(failed)
}

fn bridge_stopped(result: io::Result<()>) -> Result<(), Failure> {
    result.map_err(|error| failed(format!("the MCP bridge stopped: {error}")))
}

fn failed(error: impl std::fmt::Display) -> Failure {
    Failure::new(exit::FAILED, error.to_string())
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, Failure> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(failed)
}

pub(crate) fn interrupts() -> Result<Signal, Failure> {
    signal(SignalKind::interrupt()).map_err(failed)
}

pub(crate) struct QuickTunnel {
    child: Child,
    origin: RemoteUrl,
    stderr: tokio::task::JoinHandle<io::Result<u64>>,
}

impl QuickTunnel {
    pub(crate) async fn start(local: &str) -> Result<Self, Failure> {
        let mut child = Command::new("cloudflared")
            .args(["tunnel", "--url", local, "--no-autoupdate"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    failed("cloudflared is not installed. Run `brew install cloudflared` or pass --public-origin.")
                } else {
                    failed(format!("could not start cloudflared: {error}"))
                }
            })?;
        let mut stderr = BufReader::new(child.stderr.take().expect("piped stderr"));
        let origin = tokio::time::timeout(Duration::from_secs(30), async {
            let mut line = String::new();
            loop {
                line.clear();
                if stderr.read_line(&mut line).await.map_err(failed)? == 0 {
                    return Err(failed(
                        "cloudflared stopped before it reported a public URL.",
                    ));
                }
                if let Some(origin) = quick_origin(&line) {
                    return Ok(origin);
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            Err(failed(
                "cloudflared did not report a public URL within 30 seconds.",
            ))
        });
        let origin = match origin {
            Ok(origin) => origin,
            Err(error) => {
                let _ = child.kill().await;
                return Err(error);
            }
        };
        let stderr =
            tokio::spawn(async move { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await });
        Ok(Self {
            child,
            origin,
            stderr,
        })
    }

    pub(crate) fn origin(&self) -> &RemoteUrl {
        &self.origin
    }

    pub(crate) async fn wait(&mut self, interrupt: &mut Signal) -> Result<(), Failure> {
        tokio::select! {
            _ = interrupt.recv() => self.stop().await,
            failure = self.wait_exit() => Err(failure),
        }
    }

    pub(crate) async fn wait_exit(&mut self) -> Failure {
        match self.child.wait().await {
            Ok(status) => failed(format!("cloudflared stopped ({status}).")),
            Err(error) => failed(error),
        }
    }

    pub(crate) async fn stop(&mut self) -> Result<(), Failure> {
        self.child.kill().await.map_err(failed)
    }
}

impl Drop for QuickTunnel {
    fn drop(&mut self) {
        self.stderr.abort();
    }
}

fn quick_origin(line: &str) -> Option<RemoteUrl> {
    line.split_whitespace().find_map(|word| {
        let name = word
            .strip_prefix("https://")?
            .strip_suffix(".trycloudflare.com")?;
        if name.is_empty() || name.contains('.') {
            return None;
        }
        let origin = RemoteUrl::public_origin(word).ok()?;
        (origin.authority() == format!("{name}.trycloudflare.com")).then_some(origin)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_quick_url_from_cloudflareds_banner() {
        let origin = quick_origin("INF |  https://test-quick.trycloudflare.com  |").unwrap();
        assert_eq!(origin.authority(), "test-quick.trycloudflare.com");
        assert_eq!(origin.url(), "https://test-quick.trycloudflare.com");
        for line in [
            "https://trycloudflare.com",
            "http://test.trycloudflare.com",
            "https://test.trycloudflare.com.example.com",
            "https://a.b.trycloudflare.com",
            "https://test.trycloudflare.com?x=.trycloudflare.com",
            "https://test.trycloudflare.com/.trycloudflare.com",
            "https://name@fake.trycloudflare.com",
        ] {
            assert!(quick_origin(line).is_none(), "{line}");
        }
    }
}
