//! `tether remote browser`: opens browser pairing on the running Tether and prints the links, so
//! a script on a Mac nobody sits at (a build machine, `tether headless`) can hand them to a person
//! elsewhere.
//!
//! It is the `start_browser_pairing` tool with a result made for people: the links and the code on
//! short lines, and an SSH forward for the page on this Mac. `--json` prints the same data as one
//! object. The tool asks the person at the Mac first, every time, unless `tether headless` was
//! started with `--allow start_browser_pairing`. It never starts Tether: a stopped Tether has no
//! remote control to open.

use std::io::{self, Write};
use std::net::Ipv4Addr;

use chrono::{DateTime, Local};
use serde_json::{Map, Value, json};
use tether_core::tools::browser::{NAME, is_plausible_host};
use tokio::net::{TcpListener, TcpStream};

use crate::remote_connect::RemoteUrl;
use crate::render;
use crate::session::{Failure, Session, exit};
use crate::tunnel::{self, QuickTunnel};

/// What `tether remote browser` was asked, besides the common options.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Request {
    /// `--network`: also serve the page over HTTPS on the local network.
    pub network: bool,
    /// `--tailscale`: also let machines on this Mac's Tailscale tailnet connect.
    pub tailscale: bool,
    /// `--allow-host`, each name once.
    pub allow_hosts: Vec<String>,
    /// `--tunnel`: expose the browser page through a cloudflared quick tunnel until Control-C.
    pub tunnel: bool,
    /// `--public-origin`: existing HTTPS reverse proxy origin; adds its host to `allow_hosts` and
    /// prints its pairing link.
    pub public_origin: Option<RemoteUrl>,
}

impl Request {
    /// Reads `--allow-host` values, each one name or several separated by commas.
    pub fn new(network: bool, hosts: &[String]) -> Result<Self, String> {
        let mut allow_hosts: Vec<String> = Vec::new();
        for name in hosts
            .iter()
            .flat_map(|value| value.split(','))
            .map(str::trim)
        {
            if name.is_empty() {
                continue;
            }
            if !is_plausible_host(name) {
                return Err(format!(
                    "--allow-host: \"{name}\" is not a host name; give the proxy's name, such as mac.example.ts.net, without a scheme or path"
                ));
            }
            push_unique_host(&mut allow_hosts, name);
        }
        Ok(Self {
            network,
            tailscale: false,
            allow_hosts,
            tunnel: false,
            public_origin: None,
        })
    }

    /// The same request, letting the Mac's tailnet in when `tailscale` is set (`--tailscale`).
    pub fn with_tailscale(mut self, tailscale: bool) -> Self {
        self.tailscale = tailscale;
        self
    }

    /// Reads options for `tether remote browser`, including `--tunnel` and `--public-origin`.
    pub fn for_command(
        network: bool,
        hosts: &[String],
        tunnel: bool,
        public_origin: Option<&str>,
    ) -> Result<Self, String> {
        let mut request = Self::new(network, hosts)?;
        if tunnel && public_origin.is_some() {
            return Err("use --tunnel or --public-origin, not both".into());
        }
        request.tunnel = tunnel;
        if let Some(raw) = public_origin {
            let origin = RemoteUrl::public_origin(raw)?;
            if !origin.tls() && !is_loopback_host(origin.host()) {
                return Err(
                    "--public-origin: use https:// for a non-loopback proxy (browsers require HTTPS outside localhost)"
                        .into(),
                );
            }
            if !is_loopback_host(origin.host()) {
                push_unique_host(&mut request.allow_hosts, origin.authority());
            }
            request.public_origin = Some(origin);
        }
        Ok(request)
    }

    /// The tool's arguments.
    pub fn arguments(&self) -> Map<String, Value> {
        self.arguments_with_extra_host(None)
    }

    /// The tool's arguments with an additional host name (such as a quick tunnel host).
    pub fn arguments_with_extra_host(&self, extra_host: Option<&str>) -> Map<String, Value> {
        let mut args = Map::new();
        if self.network {
            args.insert("network".into(), json!(true));
        }
        if self.tailscale {
            args.insert("tailscale".into(), json!(true));
        }
        let mut allow_hosts = self.allow_hosts.clone();
        if let Some(host) = extra_host {
            push_unique_host(&mut allow_hosts, host);
        }
        if !allow_hosts.is_empty() {
            args.insert("allow_hosts".into(), json!(allow_hosts));
        }
        args
    }
}

fn push_unique_host(hosts: &mut Vec<String>, name: &str) {
    if !hosts.iter().any(|known| known.eq_ignore_ascii_case(name)) {
        hosts.push(name.to_owned());
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Said after "Tether is not reachable" so the person knows what to start.
pub const START_HINT: &str = "Start Tether first: `tether headless --remote-browser --allow start_browser_pairing` on a Mac nobody sits at, or `tether app open --hidden`.";

/// Opens pairing on `session` and prints the result. Returns the exit status.
pub fn run(request: &Request, mut session: Session, json: bool) -> i32 {
    if request.tunnel {
        return run_tunnel(request, session, json);
    }
    if let Err(failure) = session.require(NAME) {
        eprintln!("tether: {}", failure.message);
        return failure.code;
    }
    let result = match session.call(NAME, request.arguments()) {
        Ok(result) => result,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            return failure.code;
        }
    };
    show_with_origin(&result, request.public_origin.as_ref(), false, json)
}

fn run_tunnel(request: &Request, mut session: Session, json: bool) -> i32 {
    if session.is_remote() {
        eprintln!("tether: --tunnel must be run on the Mac where Tether is running.");
        return exit::USAGE;
    }
    if let Err(failure) = session.require(NAME) {
        eprintln!("tether: {}", failure.message);
        return failure.code;
    }
    let runtime = match tunnel::runtime() {
        Ok(runtime) => runtime,
        Err(failure) => {
            eprintln!("tether: {}", failure.message);
            return failure.code;
        }
    };
    runtime.block_on(async move {
        let mut interrupt = match tunnel::interrupts() {
            Ok(signal) => signal,
            Err(failure) => {
                eprintln!("tether: {}", failure.message);
                return failure.code;
            }
        };
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("tether: could not bind the loopback tunnel forwarder: {error}");
                return exit::FAILED;
            }
        };
        let proxy_addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(error) => {
                eprintln!("tether: could not read the loopback tunnel port: {error}");
                return exit::FAILED;
            }
        };
        let local_proxy = format!("http://{proxy_addr}");
        let mut quick_tunnel = tokio::select! {
            _ = interrupt.recv() => return exit::OK,
            result = QuickTunnel::start(&local_proxy) => match result {
                Ok(tunnel) => tunnel,
                Err(failure) => {
                    eprintln!("tether: {}", failure.message);
                    return failure.code;
                }
            },
        };
        let origin = quick_tunnel.origin().clone();
        let args = request.arguments_with_extra_host(Some(origin.authority()));
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = done_tx.send(session.call(NAME, args));
        });
        let call_result = tokio::select! {
            _ = interrupt.recv() => {
                let _ = quick_tunnel.stop().await;
                return exit::OK;
            }
            failure = quick_tunnel.wait_exit() => {
                eprintln!("tether: {}", failure.message);
                return failure.code;
            }
            result = done_rx => match result {
                Ok(result) => result,
                Err(_) => {
                    let _ = quick_tunnel.stop().await;
                    eprintln!("tether: pairing request ended unexpectedly.");
                    return exit::FAILED;
                }
            },
        };
        let result = match call_result {
            Ok(result) => result,
            Err(failure) => {
                let _ = quick_tunnel.stop().await;
                eprintln!("tether: {}", failure.message);
                return failure.code;
            }
        };
        let Some(mut pairing) = parse_pairing(&result) else {
            let _ = quick_tunnel.stop().await;
            return show(&result, json);
        };
        let Some(port) = pairing
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port != 0)
        else {
            let _ = quick_tunnel.stop().await;
            eprintln!("tether: Tether did not report a browser port for the tunnel.");
            return exit::FAILED;
        };
        attach_public_url(&mut pairing, &origin);
        print_pairing(&pairing, true, json);
        if let Err(error) = io::stdout().flush() {
            let _ = quick_tunnel.stop().await;
            eprintln!("tether: {error}");
            return exit::FAILED;
        }
        let forwarder = tokio::spawn(forward_tcp(listener, port));
        let wait_result = quick_tunnel.wait(&mut interrupt).await;
        forwarder.abort();
        match wait_result {
            Ok(()) => exit::OK,
            Err(failure) => {
                eprintln!("tether: {}", failure.message);
                failure.code
            }
        }
    })
}

async fn forward_tcp(listener: TcpListener, upstream_port: u16) {
    while let Ok((mut inbound, _)) = listener.accept().await {
        tokio::spawn(async move {
            if let Ok(mut outbound) = TcpStream::connect((Ipv4Addr::LOCALHOST, upstream_port)).await
            {
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            }
        });
    }
}

/// The text to print on stderr when the session could not open. Tether out of reach gets one
/// plain sentence: the session's own message speaks of starting Tether automatically, which this
/// command never does.
pub fn unreachable_message(failure: &Failure) -> String {
    if failure.code == exit::UNREACHABLE {
        format!("Tether is not running, or its MCP server is off. {START_HINT}")
    } else {
        failure.message.clone()
    }
}

/// Prints a `start_browser_pairing` result: the pairing as lines, or with `json` as one object.
/// An error or a result that is not the expected JSON is printed as any tool result is.
pub fn show(result: &Value, json: bool) -> i32 {
    show_with_origin(result, None, false, json)
}

fn show_with_origin(
    result: &Value,
    public_origin: Option<&RemoteUrl>,
    tunnel_running: bool,
    json: bool,
) -> i32 {
    let Some(mut pairing) = parse_pairing(result) else {
        return render::show(
            result,
            &render::Output {
                tool: NAME,
                json,
                save_to: None,
                path_only: false,
            },
        );
    };
    if let Some(origin) = public_origin {
        attach_public_url(&mut pairing, origin);
    }
    print_pairing(&pairing, tunnel_running, json);
    exit::OK
}

fn parse_pairing(result: &Value) -> Option<Value> {
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    if is_error {
        return None;
    }
    render::texts(result)
        .first()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(|value| value.get("code").is_some())
}

fn attach_public_url(pairing: &mut Value, origin: &RemoteUrl) {
    let Some(code) = text(pairing, "code").map(str::to_owned) else {
        return;
    };
    if let Some(object) = pairing.as_object_mut() {
        object.insert(
            "public_url".into(),
            json!(format!("{}/#pair={code}", origin.url())),
        );
    }
}

fn print_pairing(pairing: &Value, tunnel_running: bool, json: bool) {
    if json {
        render::print_json(pairing);
    } else {
        for line in lines(pairing, &|stamp| {
            DateTime::parse_from_rfc3339(stamp)
                .map(|time| time.with_timezone(&Local).format("%H:%M").to_string())
                .ok()
        }) {
            println!("{line}");
        }
        if tunnel_running {
            println!("Tunnel is running; press Control-C to stop it.");
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn strings(value: Option<&Value>) -> Vec<&str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// "5 minutes", "1 minute", "40 seconds".
fn duration(seconds: u64) -> String {
    match seconds {
        0 => "now".into(),
        1 => "1 second".into(),
        2..=59 => format!("{seconds} seconds"),
        _ => {
            let minutes = seconds.div_ceil(60);
            if minutes == 1 {
                "1 minute".into()
            } else {
                format!("{minutes} minutes")
            }
        }
    }
}

/// The pairing as short lines a person copies from. `clock` turns the expiry into a local time.
pub fn lines(pairing: &Value, clock: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let code = text(pairing, "code").unwrap_or("?");
    let links = pairing.get("links");
    let local = links
        .and_then(|l| l.get("local"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let network = strings(links.and_then(|l| l.get("network")));
    let mut out = vec![format!("Link:      {local}")];
    if let Some(public_url) = text(pairing, "public_url") {
        out.push(format!("Public:    {public_url}"));
    }
    if let Some(forward) = text(pairing, "ssh_forward") {
        out.push(format!(
            "Forward:   {forward}   (then open the link on that machine)"
        ));
    }
    for (index, link) in network.iter().enumerate() {
        let label = if index == 0 { "Network:" } else { "" };
        out.push(format!("{label:<10} {link}"));
    }
    if let Some(problem) = text(pairing, "network_problem") {
        out.push(format!("Network:   not available: {problem}"));
    }
    let tailnet = strings(links.and_then(|l| l.get("tailnet")));
    for (index, link) in tailnet.iter().enumerate() {
        let label = if index == 0 { "Tailscale:" } else { "" };
        out.push(format!("{label:<10} {link}"));
    }
    if let Some(problem) = text(pairing, "tailnet_problem") {
        out.push(format!("Tailscale: not available: {problem}"));
    }
    if let Some(fingerprint) = text(pairing, "certificate_fingerprint") {
        out.push(format!(
            "Certificate SHA-256: {fingerprint}   (compare it with the browser's warning page)"
        ));
    }
    let hosts = strings(pairing.get("allowed_hosts"));
    if !hosts.is_empty() {
        out.push(format!(
            "Proxy:     {}   (add #pair={code} to the proxy's address)",
            hosts.join(", ")
        ));
    }
    let seconds = pairing
        .get("expires_in_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let when = text(pairing, "expires_at")
        .and_then(clock)
        .map(|time| format!(", at {time}"))
        .unwrap_or_default();
    let tries = match pairing.get("attempts_left").and_then(Value::as_u64) {
        Some(1) => "; 1 try".to_owned(),
        Some(n) => format!("; {n} tries"),
        None => String::new(),
    };
    if pairing.get("expires_at").is_some_and(Value::is_null) {
        out.push(format!(
            "Session token: {code} (until the server stops{tries})"
        ));
        return out;
    }
    out.push(format!(
        "Code:      {code}   (expires in {}{when}{tries})",
        duration(seconds)
    ));
    if pairing.get("turned_on_remote").and_then(Value::as_bool) == Some(true) {
        out.push("Remote control is on until Tether quits.".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairing(network: bool) -> Value {
        let mut value = json!({
            "code": "428913",
            "expires_at": "2026-12-06T10:05:00Z",
            "expires_in_seconds": 300,
            "attempts_left": 5,
            "links": {"local": "http://localhost:48632/#pair=428913", "network": []},
            "port": 48632,
            "ssh_forward": "ssh -L 48632:localhost:48632 <this Mac>",
            "allowed_hosts": [],
            "turned_on_remote": true,
            "note": "…"
        });
        if network {
            value["links"]["network"] = json!([
                "https://test-mac.local:48634/#pair=428913",
                "https://192.0.2.4:48634/#pair=428913"
            ]);
            value["certificate_fingerprint"] = json!("AB CD EF 01");
            value["allowed_hosts"] = json!(["mac.example.ts.net"]);
        }
        value
    }

    fn fixed_clock(_: &str) -> Option<String> {
        Some("11:05".into())
    }

    #[test]
    fn hosts_are_split_checked_and_deduplicated() {
        let request = Request::new(
            true,
            &[
                "mac.example.ts.net,proxy.example.com:8443".into(),
                " MAC.example.ts.net ".into(),
            ],
        )
        .unwrap();
        assert_eq!(
            request.allow_hosts,
            ["mac.example.ts.net", "proxy.example.com:8443"]
        );
        assert_eq!(
            Value::Object(request.arguments()),
            json!({"network": true, "allow_hosts": ["mac.example.ts.net", "proxy.example.com:8443"]})
        );
        assert!(Request::new(false, &[]).unwrap().arguments().is_empty());
        let bad = Request::new(false, &["https://mac.example.ts.net".into()]).unwrap_err();
        assert!(bad.contains("is not a host name"), "{bad}");
    }

    #[test]
    fn session_links_have_no_countdown() {
        let mut value = pairing(false);
        value["expires_at"] = Value::Null;
        value["expires_in_seconds"] = Value::Null;
        assert_eq!(
            lines(&value, &fixed_clock).last().unwrap(),
            "Session token: 428913 (until the server stops; 5 tries)"
        );
    }

    #[test]
    fn the_lines_on_this_mac_carry_the_link_the_forward_and_the_code() {
        assert_eq!(
            lines(&pairing(false), &fixed_clock),
            [
                "Link:      http://localhost:48632/#pair=428913",
                "Forward:   ssh -L 48632:localhost:48632 <this Mac>   (then open the link on that machine)",
                "Code:      428913   (expires in 5 minutes, at 11:05; 5 tries)",
                "Remote control is on until Tether quits.",
            ]
        );
    }

    #[test]
    fn the_lines_on_the_network_add_each_address_the_fingerprint_and_the_proxy() {
        let mut value = pairing(true);
        value["turned_on_remote"] = json!(false);
        value["expires_in_seconds"] = json!(45);
        value["attempts_left"] = json!(1);
        assert_eq!(
            lines(&value, &|_| None),
            [
                "Link:      http://localhost:48632/#pair=428913",
                "Forward:   ssh -L 48632:localhost:48632 <this Mac>   (then open the link on that machine)",
                "Network:   https://test-mac.local:48634/#pair=428913",
                "           https://192.0.2.4:48634/#pair=428913",
                "Certificate SHA-256: AB CD EF 01   (compare it with the browser's warning page)",
                "Proxy:     mac.example.ts.net   (add #pair=428913 to the proxy's address)",
                "Code:      428913   (expires in 45 seconds; 1 try)",
            ]
        );
    }

    #[test]
    fn the_lines_over_tailscale_add_each_tailnet_address_and_the_fingerprint() {
        let mut value = pairing(false);
        value["links"]["tailnet"] = json!([
            "https://test-mac.example-tailnet.ts.net:48634/#pair=428913",
            "https://100.64.0.5:48634/#pair=428913"
        ]);
        value["certificate_fingerprint"] = json!("AB CD EF 01");
        assert_eq!(
            lines(&value, &fixed_clock)[2..5],
            [
                "Tailscale: https://test-mac.example-tailnet.ts.net:48634/#pair=428913",
                "           https://100.64.0.5:48634/#pair=428913",
                "Certificate SHA-256: AB CD EF 01   (compare it with the browser's warning page)",
            ]
        );
        let request = Request::new(false, &[]).unwrap().with_tailscale(true);
        assert_eq!(
            Value::Object(request.arguments()),
            json!({"tailscale": true})
        );

        let mut lonely = pairing(false);
        lonely["tailnet_problem"] = json!("Tailscale is not connected on this Mac");
        let printed = lines(&lonely, &fixed_clock);
        assert!(
            printed.contains(
                &"Tailscale: not available: Tailscale is not connected on this Mac".into()
            ),
            "{printed:?}"
        );
    }

    #[test]
    fn a_network_problem_is_said_beside_the_links_that_work() {
        let mut value = pairing(false);
        value["network_problem"] = json!("the certificate could not be made");
        let printed = lines(&value, &fixed_clock);
        assert!(
            printed.contains(&"Network:   not available: the certificate could not be made".into()),
            "{printed:?}"
        );
    }

    #[test]
    fn a_declined_or_failed_call_exits_as_any_tool_does() {
        let declined = json!({"isError": true, "content": [{"type": "text", "text": "The user declined to open browser pairing."}]});
        assert_eq!(show(&declined, true), exit::DECLINED);
        let failed = json!({"isError": true, "content": [{"type": "text", "text": "The page's port 48632 is in use by another program."}]});
        assert_eq!(show(&failed, true), exit::FAILED);
        let ok = json!({"content": [{"type": "text", "text": pairing(false).to_string()}]});
        assert_eq!(show(&ok, true), exit::OK);
    }

    #[test]
    fn durations_read_as_a_person_says_them() {
        assert_eq!(duration(300), "5 minutes");
        assert_eq!(duration(299), "5 minutes");
        assert_eq!(duration(61), "2 minutes");
        assert_eq!(duration(60), "1 minute");
        assert_eq!(duration(59), "59 seconds");
        assert_eq!(duration(0), "now");
    }

    #[test]
    fn a_stopped_tether_gets_the_command_to_start_it() {
        let message = unreachable_message(&Failure {
            code: exit::UNREACHABLE,
            message: "Tether is not accepting connections and starting it automatically is disabled (TETHER_MCP_NO_LAUNCH is set).".into(),
        });
        assert!(
            message
                .starts_with("Tether is not running, or its MCP server is off. Start Tether first")
        );
        assert!(!message.contains("TETHER_MCP_NO_LAUNCH"));
        assert!(message.contains("--remote-browser"));
        let other = unreachable_message(&Failure {
            code: exit::FAILED,
            message: "Something else.".into(),
        });
        assert_eq!(other, "Something else.");
    }

    #[test]
    fn public_origin_adds_host_and_rejects_invalid_combinations() {
        let req = Request::for_command(
            false,
            &["mac.example.ts.net".into()],
            false,
            Some("https://SIM.EXAMPLE.COM:8443/"),
        )
        .unwrap();
        assert!(!req.tunnel);
        assert_eq!(
            req.public_origin.as_ref().map(RemoteUrl::url).as_deref(),
            Some("https://sim.example.com:8443")
        );
        assert_eq!(
            req.allow_hosts,
            ["mac.example.ts.net", "sim.example.com:8443"]
        );

        let local = Request::for_command(false, &[], false, Some("http://localhost:8080")).unwrap();
        assert!(local.allow_hosts.is_empty());

        let err =
            Request::for_command(false, &[], false, Some("http://sim.example.com")).unwrap_err();
        assert!(err.contains("https://"), "{err}");

        let both =
            Request::for_command(false, &[], true, Some("https://sim.example.com")).unwrap_err();
        assert!(both.contains("not both"), "{both}");
    }

    #[test]
    fn public_url_appears_in_printed_lines() {
        let mut value = pairing(false);
        attach_public_url(
            &mut value,
            &RemoteUrl::public_origin("https://sim.example.com").unwrap(),
        );
        let printed = lines(&value, &fixed_clock);
        assert_eq!(printed[0], "Link:      http://localhost:48632/#pair=428913");
        assert_eq!(
            printed[1],
            "Public:    https://sim.example.com/#pair=428913"
        );
    }

    #[test]
    fn loopback_forwarder_proxies_tcp_bytes_to_upstream() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let runtime = tunnel::runtime().unwrap();
        runtime.block_on(async {
            let upstream = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let upstream_port = upstream.local_addr().unwrap().port();
            let echo = tokio::spawn(async move {
                let (mut stream, _) = upstream.accept().await.unwrap();
                let mut buf = [0u8; 5];
                stream.read_exact(&mut buf).await.unwrap();
                stream.write_all(&buf).await.unwrap();
            });

            let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let proxy_addr = proxy.local_addr().unwrap();
            let forwarder = tokio::spawn(forward_tcp(proxy, upstream_port));

            let mut client = TcpStream::connect(proxy_addr).await.unwrap();
            client.write_all(b"hello").await.unwrap();
            let mut reply = [0u8; 5];
            client.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"hello");

            echo.await.unwrap();
            forwarder.abort();
        });
    }
}
