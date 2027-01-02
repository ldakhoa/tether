//! The one table of routes the contract test calls. To add a route:
//!
//! 1. Add a `Route` to [`table`], after the routes whose data it needs. Its id is the guide's
//!    heading: `"GET /api/v1/builds/:id"`, or `"POST /api/account action=invite"`. Entries with
//!    the same id are one route; their calls run in table order.
//! 2. Give it calls that show what it does: success, each refusal other than a missing sign-in
//!    or the wrong kind of caller (the test probes those itself), a repeated call. Placeholders
//!    like `{build}` take ids saved by earlier calls (`.save("build", "/id")`).
//! 3. Add a section with the same heading to `docs/fleet-api.md`. Run the test with
//!    `TETHER_API_CONTRACT_DUMP=<file>` to write a draft of the section from the replies, then
//!    write the meanings and the `**Callers:**` line.
//! 4. A route with a path parameter other than `:id`, or whose empty call would do something,
//!    names its own probe with `.probe(path, body)`.
//!
//! The test fails with the file to edit when the table, the guide or the code disagree.

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Who {
    /// No cookie and no token.
    Nobody,
    Admin,
    Developer,
    Qa,
    Viewer,
    /// An API token that may read builds, runs and recordings.
    ViewToken,
    /// An API token that may also upload builds, comments and runs.
    WriteToken,
    /// An API token for device control.
    DeviceToken,
    /// The token of a Mac.
    HostToken,
    /// A token for `tether-fleet admin`, made by an administrator.
    AdminToken,
    /// A well-formed API token the hub never made, or has revoked.
    UnknownToken,
}

impl Who {
    /// The name the guide uses.
    pub fn name(self) -> &'static str {
        match self {
            Who::Nobody => "no sign-in",
            Who::Admin => "admin",
            Who::Developer => "developer",
            Who::Qa => "qa",
            Who::Viewer => "viewer",
            Who::ViewToken => "view token",
            Who::WriteToken => "write token",
            Who::DeviceToken => "device token",
            Who::HostToken => "host token",
            Who::AdminToken => "administrator token",
            Who::UnknownToken => "unknown token",
        }
    }

    /// The row of the guide's refusal table for this caller.
    pub fn group(self) -> &'static str {
        match self {
            Who::Nobody => "no sign-in",
            Who::Admin | Who::Developer | Who::Qa | Who::Viewer => "signed-in member",
            Who::ViewToken | Who::WriteToken | Who::DeviceToken => "view, write or device token",
            Who::HostToken => "host token",
            Who::AdminToken => "administrator token",
            Who::UnknownToken => "unknown or revoked token",
        }
    }

    /// Every kind of caller, in the order the guide lists them.
    pub const ALL: [Who; 11] = [
        Who::Nobody,
        Who::Admin,
        Who::Developer,
        Who::Qa,
        Who::Viewer,
        Who::ViewToken,
        Who::WriteToken,
        Who::DeviceToken,
        Who::HostToken,
        Who::AdminToken,
        Who::UnknownToken,
    ];

    /// The callers a name in a `**Callers:**` line stands for: one caller or a group. An
    /// operations token is no caller of its own here: everywhere but the operational history it
    /// is an unknown token, and the calls to the history show it. The secret of one booking is
    /// none either; `tests/library/devices/choices.rs` holds it against every other route.
    pub fn named(name: &str) -> Option<Vec<Who>> {
        let one = Who::ALL.iter().find(|who| who.name() == name);
        Some(match (one, name) {
            (Some(who), _) => vec![*who],
            (_, "anyone") => Who::ALL.to_vec(),
            (_, "members") => vec![Who::Admin, Who::Developer, Who::Qa, Who::Viewer],
            (_, "operations token" | "booking secret") => Vec::new(),
            _ => return None,
        })
    }

    pub fn is_cookie(self) -> bool {
        matches!(self, Who::Admin | Who::Developer | Who::Qa | Who::Viewer)
    }
}

/// The headers that ask for a WebSocket.
pub const UPGRADE: [(&str, &str); 4] = [
    ("connection", "Upgrade"),
    ("upgrade", "websocket"),
    ("sec-websocket-version", "13"),
    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
];

pub enum Body {
    None,
    Json(Value),
    /// A multipart form: file name, file bytes, other fields.
    Form(&'static str, Vec<u8>, Vec<(&'static str, String)>),
    /// Bytes with their own content type.
    Raw(&'static str, Vec<u8>),
}

pub struct Call {
    pub who: Who,
    pub path: String,
    pub body: Body,
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    /// `(name, JSON pointer)` pairs saved from the reply for later placeholders. A pointer
    /// ending in `#` takes the text after the `#` of the string it names.
    pub save: Vec<(&'static str, &'static str)>,
    /// Keep the session cookie the reply sets as this caller's.
    pub keep_cookie: Option<Who>,
    /// Keep the token at the pointer as this caller's.
    pub keep_token: Option<(Who, &'static str)>,
    /// A probe with a made-up field or part: its request is not compared with the guide.
    pub loose: bool,
    /// The status this call answers instead when the disk has no room (see [`Route::disk`]).
    pub full: Option<u16>,
    /// Save the cookie the reply sets under this name, for a `cookie` header of a later call.
    pub save_cookie: Option<&'static str>,
    /// Open a WebSocket and keep it open until the test ends; with `true`, the first message
    /// the hub sends is the reply.
    pub hold: Option<bool>,
    /// Take a hold on the simulator, ask for its lease channel and open it.
    pub channel: bool,
    /// Repeat the call until the reply holds this text at the JSON pointer.
    pub until: Option<(&'static str, &'static str)>,
    /// The answer goes on for as long as somebody listens: only its beginning is read.
    pub stream: bool,
}

pub struct Route {
    pub id: String,
    pub calls: Vec<Call>,
    /// What each caller is asked in the test of who may call: a path with unknown ids, and a body.
    pub probe: Option<(String, Value)>,
    /// For a route anyone may call whose probe cannot succeed (a wrong secret): the status every
    /// caller gets. The guide's Callers line is then `anyone`.
    pub open: Option<u16>,
    /// Whether the route's answers depend on room on the hub's disk (video). When the disk is
    /// short, calls with an [`Call::full`] status answer that instead and what only a stored
    /// chunk shows is not required.
    pub disk: bool,
    /// Its calls need a connected Mac, which the world starts before the first of them.
    pub mac: bool,
    /// Before its calls the scripted Mac leaves for good.
    pub mac_leaves: bool,
    /// Its probe signs the caller out, so it is probed after every other route.
    pub ends_session: bool,
    /// Its probe asks for a WebSocket, without which the route answers before it looks at the
    /// caller.
    pub probe_upgrade: bool,
    /// The status a signed-in member who is not on the Callers line gets, where it is not the
    /// refusal table's.
    pub member_refusal: Option<u16>,
    /// A status that takes a hub this test does not start, such as one that sends mail. The
    /// comment beside the route names the test that shows it.
    pub elsewhere: Option<u16>,
}

impl Route {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            calls: Vec::new(),
            probe: None,
            open: None,
            disk: false,
            mac: false,
            mac_leaves: false,
            ends_session: false,
            probe_upgrade: false,
            member_refusal: None,
            elsewhere: None,
        }
    }

    pub fn elsewhere(mut self, status: u16) -> Self {
        self.elsewhere = Some(status);
        self
    }

    pub fn probe_upgrade(mut self) -> Self {
        self.probe_upgrade = true;
        self
    }

    pub fn member_refusal(mut self, status: u16) -> Self {
        self.member_refusal = Some(status);
        self
    }

    /// Asks for a WebSocket with a plain request, which shows the status and nothing more.
    pub fn upgrade(mut self) -> Self {
        for (name, value) in UPGRADE {
            self = self.header(name, value);
        }
        self
    }

    /// The call is a hold's whole lease channel: see [`Call::channel`].
    pub fn channel(mut self) -> Self {
        self.last().channel = true;
        self
    }

    pub fn hold(mut self, read_first: bool) -> Self {
        self.last().hold = Some(read_first);
        self
    }

    pub fn until(mut self, pointer: &'static str, value: &'static str) -> Self {
        self.last().until = Some((pointer, value));
        self
    }

    /// The last call is answered with a stream that goes on: see [`Call::stream`].
    pub fn stream(mut self) -> Self {
        self.last().stream = true;
        self
    }

    pub fn with_mac(mut self) -> Self {
        self.mac = true;
        self
    }

    pub fn mac_leaves(mut self) -> Self {
        self.mac_leaves = true;
        self
    }

    pub fn ends_session(mut self) -> Self {
        self.ends_session = true;
        self
    }

    pub fn save_cookie(mut self, name: &'static str) -> Self {
        self.last().save_cookie = Some(name);
        self
    }

    /// The path (unknown ids) and JSON body every caller is probed with, for a route whose
    /// default probe (`:id` becomes 999999, body `{}`) would find the wrong thing or do harm.
    pub fn probe(mut self, path: &str, body: Value) -> Self {
        self.probe = Some((path.to_owned(), body));
        self
    }

    /// Every caller is told `status` by the probe, and the guide lists `anyone`.
    pub fn open(mut self, status: u16) -> Self {
        self.open = Some(status);
        self
    }

    /// The route answers differently when the hub's disk has no room, which depends on the
    /// machine running the test.
    pub fn disk(mut self) -> Self {
        self.disk = true;
        self
    }

    /// The last call answers `status` instead when the disk has no room.
    pub fn full(mut self, status: u16) -> Self {
        self.last().full = Some(status);
        self
    }

    pub fn method(&self) -> &str {
        self.id.split(' ').next().unwrap()
    }

    /// A call by `who` to `path` that must answer `status`.
    pub fn call(mut self, who: Who, path: &str, status: u16) -> Self {
        self.calls.push(Call {
            who,
            path: path.to_owned(),
            body: Body::None,
            status,
            headers: Vec::new(),
            save: Vec::new(),
            keep_cookie: None,
            keep_token: None,
            loose: false,
            full: None,
            save_cookie: None,
            hold: None,
            channel: false,
            until: None,
            stream: false,
        });
        self
    }

    /// The same call by each of `who`.
    pub fn calls(mut self, who: &[Who], path: &str, status: u16) -> Self {
        for who in who {
            self = self.call(*who, path, status);
        }
        self
    }

    fn last(&mut self) -> &mut Call {
        self.calls.last_mut().expect("a call first")
    }

    pub fn json(mut self, body: Value) -> Self {
        self.last().body = Body::Json(body);
        self
    }

    pub fn form(
        mut self,
        name: &'static str,
        bytes: Vec<u8>,
        fields: &[(&'static str, &str)],
    ) -> Self {
        self.last().body = Body::Form(
            name,
            bytes,
            fields.iter().map(|(k, v)| (*k, (*v).to_owned())).collect(),
        );
        self
    }

    pub fn raw(mut self, content_type: &'static str, bytes: Vec<u8>) -> Self {
        self.last().body = Body::Raw(content_type, bytes);
        self
    }

    pub fn header(mut self, name: &'static str, value: &str) -> Self {
        self.last().headers.push((name, value.to_owned()));
        self
    }

    pub fn save(mut self, name: &'static str, pointer: &'static str) -> Self {
        self.last().save.push((name, pointer));
        self
    }

    pub fn loose(mut self) -> Self {
        self.last().loose = true;
        self
    }

    pub fn cookie(mut self, who: Who) -> Self {
        self.last().keep_cookie = Some(who);
        self
    }

    pub fn token(mut self, who: Who, pointer: &'static str) -> Self {
        self.last().keep_token = Some((who, pointer));
        self
    }
}

use super::archives;
use super::fixtures::{apk, jpeg, mp4, png, webp};
use Who::*;

const PEOPLE: [Who; 4] = [Admin, Developer, Qa, Viewer];

fn account(action: &str) -> Route {
    Route::new(&format!("POST /api/account action={action}"))
}

/// Every route, in the order the calls run. Early entries create the people, tokens and data
/// that later entries use.
pub fn table() -> Vec<Route> {
    let mut routes = Vec::new();
    routes.extend(accounts());
    routes.extend(library());
    routes.extend(builders());
    routes.extend(runs());
    routes.extend(team_settings());
    routes.extend(fleet_status());
    routes.extend(components());
    routes.extend(devices());
    routes.extend(bookings());
    routes.extend(operations());
    routes.extend(administration());
    routes.extend(page_administration());
    routes.extend(watch());
    routes.extend(team());
    routes.extend(sign_in_proxy());
    routes.extend(away());
    routes
}

fn builders() -> Vec<Route> {
    let path = "/api/v1/builders";
    let revision = "a".repeat(40);
    let project = "notes@{builder_token}";
    let id = "1".repeat(32);
    let claim = "c".repeat(32);
    let unknown = "0".repeat(32);
    let request =
        |id: &str| json!({"action":"request","id":id,"project":project,"commit":revision});
    let next = |claim: &str| json!({"action":"next","project":"notes","agent":"{devtoken_admin}","claim":claim});
    let status = |id: &str| json!({"action":"status","id":id});
    let cancel = |id: &str| json!({"action":"cancel","id":id,"project":project});
    let pulse = |id: &str| json!({"action":"pulse","id":id,"claim":claim});
    let upload =
        json!({"id":id,"claim":claim,"commit":revision,"scheme":"Notes","xcode":"Xcode 27"});
    let api = |action: &str, probe| {
        Route::new(&format!("POST {path} action={action}"))
            .probe(path, probe)
            .member_refusal(401)
    };
    let second = "2".repeat(32);
    let third = "3".repeat(32);
    let fail = |id: &str| json!({"action":"fail","id":id,"claim":second,"reason":"compile","errors":["View.swift:2: error: missing value"]});
    vec![
        api("check", json!({"action":"check","project":project}))
            .call(DeviceToken, path, 200)
            .json(json!({"action":"check","project":project}))
            .call(DeviceToken, path, 200)
            .json(json!({"action":"check","project":project,"commit":revision})),
        api("request", request(&unknown))
            .call(DeviceToken, path, 400)
            .json(json!({"action":"request","id":id,"project":project,"commit":"HEAD"}))
            .call(DeviceToken, path, 200)
            .json(request(&id))
            .call(DeviceToken, path, 200)
            .json(request(&id))
            .call(DeviceToken, path, 409)
            .json(json!({"action":"request","id":id,"project":project,"commit":"b".repeat(40)}))
            .elsewhere(429),
        api("status", status(&unknown))
            .call(DeviceToken, path, 404)
            .json(status(&unknown))
            .call(DeviceToken, path, 200)
            .json(status(&id)),
        api("next", next(&unknown))
            .call(WriteToken, path, 200)
            .json(json!({"action":"next","project":"notes","agent":"{devtoken_admin}","claim":claim,"recover":true}))
            .call(WriteToken, path, 200)
            .json(
                json!({"action":"next","project":"notes","agent":"{devtoken_admin}",
                "claim":claim,"busy":true,"commit":revision}),
            )
            .call(WriteToken, path, 200)
            .json(next(&claim))
            .call(WriteToken, path, 200)
            .json(next(&second)),
        api("pulse", pulse(&unknown))
            .call(WriteToken, path, 404)
            .json(pulse(&unknown))
            .call(WriteToken, path, 200)
            .json(pulse(&id)),
        Route::new("POST /api/v1/builds")
            .call(WriteToken, "/api/v1/builds", 201)
            .form(
                "Notes.app.zip",
                archives::simulator_bundle(),
                &[("label", &revision), ("builder", &upload.to_string())],
            ),
        api("next", next(&unknown))
            .call(WriteToken, path, 409)
            .json(next(&claim)),
        api("status", status(&unknown))
            .call(DeviceToken, path, 200)
            .json(json!({"action":"status","id":id,"project":project})),
        api("pulse", pulse(&unknown))
            .call(WriteToken, path, 200)
            .json(pulse(&id)),
        api("request", request(&unknown))
            .call(DeviceToken, path, 200)
            .json(request(&id))
            .call(DeviceToken, path, 200)
            .json(request(&second))
            .call(DeviceToken, path, 200)
            .json(request(&third)),
        api("next", next(&unknown))
            .call(WriteToken, path, 200)
            .json(next(&second)),
        api("fail", fail(&unknown))
            .call(WriteToken, path, 404)
            .json(fail(&unknown))
            .call(WriteToken, path, 200)
            .json(fail(&second))
            .call(WriteToken, path, 409)
            .json(json!({"action":"fail","id":second,"claim":second,"reason":"revision"})),
        api("status", status(&unknown))
            .call(DeviceToken, path, 200)
            .json(status(&second)),
        api("cancel", cancel(&unknown))
            .call(DeviceToken, path, 404)
            .json(cancel(&unknown))
            .call(DeviceToken, path, 409)
            .json(cancel(&id))
            .call(DeviceToken, path, 200)
            .json(cancel(&third))
            .call(DeviceToken, path, 200)
            .json(json!({"action":"cancel","id":third})),
        api("pulse", pulse(&unknown))
            .call(WriteToken, path, 200)
            .json(json!({"action":"pulse","id":second,"claim":second})),
        api("request", request(&unknown))
            .call(DeviceToken, path, 200)
            .json(request(&second)),
    ]
}

// MARK: Accounts

const PASSWORD: &str = "correct horse passing";

/// The simulator and emulator of the scripted Mac.
const SIMULATOR: &str = "00000000-0000-0000-0000-00000000A001";
const EMULATOR: &str = "test-emulator";

fn accounts() -> Vec<Route> {
    let password = PASSWORD;
    let get = |route: Route, who| route.call(who, "/api/account", 200);
    let mut routes = vec![
        get(Route::new("GET /api/account"), Nobody),
        Route::new("POST /api/join")
            .probe("/api/join", json!({}))
            .open(403)
            .call(Nobody, "/api/join", 403)
            .json(json!({"secret":"wrong"}))
            .call(Nobody, "/api/join", 200)
            .json(json!({"secret":"{invite}"}))
            .save_cookie("join"),
        Route::new("POST /api/leave")
            .ends_session()
            .call(Nobody, "/api/leave", 200)
            .header("cookie", "{join}"),
        account("setup")
            .probe("/api/account", json!({"action":"setup","name":"Probe","email":"probe@example.com","password":"short"}))
            .call(Nobody, "/api/account", 403)
            .json(json!({"action":"setup","name":"Admin","email":"admin@example.com","password":password}))
            .header("x-forwarded-for", "192.0.2.4")
            .call(Nobody, "/api/account", 400)
            .json(json!({"action":"setup","name":"Admin","email":"admin@example.com","password":"short"}))
            .call(Nobody, "/api/account", 200)
            .json(json!({"action":"setup","name":"Admin","email":"admin@example.com","password":password}))
            .cookie(Admin)
            .call(Nobody, "/api/account", 409)
            .json(json!({"action":"setup","name":"Again","email":"again@example.com","password":password})),
        Route::new("POST /api/join")
            .call(Nobody, "/api/join", 403)
            .json(json!({"secret":"{invite}"})),
    ];
    let mut invite = account("invite").probe(
        "/api/account",
        json!({"action":"invite","role":"viewer","email":"not an address"}),
    );
    let mut accept = account("accept")
        .probe(
            "/api/account",
            json!({"action":"accept","name":"Probe","secret":"wrong","password":"short"}),
        )
        .open(403)
        .call(Nobody, "/api/account", 403)
        .json(json!({"action":"accept","name":"Nobody","secret":"wrong","password":password}));
    for (who, role, secret) in [
        (Developer, "developer", "developer_secret"),
        (Qa, "qa", "qa_secret"),
        (Viewer, "viewer", "viewer_secret"),
    ] {
        invite = invite
            .call(Admin, "/api/account", 200)
            .json(json!({"action":"invite","role":role,"email":format!("{role}@example.com")}))
            .save(secret, "/link#");
        accept = accept
            .call(Nobody, "/api/account", 200)
            .json(json!({"action":"accept","name":role,"secret":format!("{{{secret}}}"),"password":password}))
            .cookie(who);
    }
    routes.push(invite);
    routes.push(
        Route::new("GET /api/v1/invitations/verify")
            .probe("/api/v1/invitations/verify?token=wrong", json!({}))
            .open(404)
            .call(Nobody, "/api/v1/invitations/verify?token=wrong", 404)
            .call(
                Nobody,
                "/api/v1/invitations/verify?token={developer_secret}",
                200,
            ),
    );
    let check = "/api/account/check-link";
    routes.push(
        Route::new("POST /api/account/check-link")
            .probe(check, json!({"secret":"wrong","reset":false}))
            .open(403)
            .call(Nobody, check, 400)
            .json(json!({}))
            .call(Nobody, check, 403)
            .json(json!({"secret":"{developer_secret}","reset":true}))
            .call(Nobody, check, 200)
            .json(json!({"secret":"{developer_secret}","reset":false})),
    );
    routes.push(accept);
    let mut token = account("token").probe(
        "/api/account",
        json!({"action":"token","name":"","host":false,"write":false,"devices":false}),
    );
    for (who, name, host, write, devices) in [
        (ViewToken, "Reader", false, false, false),
        (WriteToken, "Writer", false, true, false),
        (DeviceToken, "Devices", false, false, true),
        (HostToken, "Mac", true, false, false),
    ] {
        token = token
            .call(Admin, "/api/account", 200)
            .json(json!({"action":"token","name":name,"host":host,"write":write,"devices":devices}))
            .token(who, "/token");
    }
    // A Mac that never connects.
    token = token
        .call(Admin, "/api/account", 200)
        .json(json!({"action":"token","name":"Spare Mac","host":true,"write":false}));
    token = token
        .call(Admin, "/api/account", 200)
        .json(json!({"action":"token","name":"Lab Mac","host":true,"write":false}))
        .save("lab_token", "/token")
        .call(Admin, "/api/account", 200)
        .json(json!({"action":"token","name":"Linux worker","host":true,"write":false}))
        .save("worker_token", "/token")
        .call(Admin, "/api/account", 200)
        .json(json!({"action":"token","name":"History","host":false,"write":false,"devices":false,"operations":true}))
        .save("opstoken", "/token")
        .call(Admin, "/api/account", 403)
        .json(json!({"action":"token","name":"Both","host":false,"write":true,"devices":false,"operations":true}))
        .call(Developer, "/api/account", 403)
        .json(json!({"action":"token","name":"History","host":false,"write":false,"devices":false,"operations":true}));
    for who in [Developer, Qa] {
        token = token.call(who, "/api/account", 200).json(
            json!({"action":"token","name":"My devices","host":false,"write":false,"devices":true}),
        );
    }
    routes.push(token);
    routes.push(
        Route::new("POST /api/v1/admin/tokens")
            .call(Admin, "/api/v1/admin/tokens", 200)
            .json(json!({"name":"Night shift","days":30}))
            .token(AdminToken, "/token"),
    );
    let mut read = get(Route::new("GET /api/account"), Nobody);
    for (who, name, id) in [
        (Admin, "member_admin", "id_admin"),
        (Developer, "member_developer", "id_developer"),
        (Qa, "member_qa", "id_qa"),
        (Viewer, "member_viewer", "id_viewer"),
    ] {
        read = get(read, who)
            .save(name, "/member_id")
            .save(id, "/profile/id");
        read = match who {
            Admin => read
                .save("builder_token", "/tokens/1/id")
                .save("devtoken_admin", "/tokens/2/id")
                .save("mac_token", "/tokens/3/id"),
            Developer => read.save("devtoken_developer", "/tokens/0/id"),
            Qa => read.save("devtoken_qa", "/tokens/0/id"),
            _ => read,
        };
    }
    routes.push(read);
    routes
}

// MARK: Team settings

/// What the fleet status routes then show.
fn team_settings() -> Vec<Route> {
    let view = json!({"words":"Phone","version":"26","factor":"phone","favorites":true,"availability":"free","group":"mac"});
    let post =
        |route: Route, who, status, body: Value| route.call(who, "/api/account", status).json(body);
    let manual = |member: &str, enabled: bool| json!({"action":"manual_capture","member":member,"enabled":enabled});
    let save = |member: &str| json!({"action":"save_device_view","member":member,"name":"Free phones","filters":view});
    let favorite =
        |host: &str| json!({"action":"favorite","host":host,"device":SIMULATOR,"enabled":true});
    let many = |member: &str, devices: Value| json!({"action":"set_favorites","member":member,"devices":devices,"enabled":true});
    let hide = |member: &str, devices: Value, hidden: bool| json!({"action":"set_visibility","member":member,"devices":devices,"hidden":hidden});
    let emulator = json!({"mac":[EMULATOR]});
    let mut routes = Vec::new();

    let probe =
        |body: Value| account(body["action"].as_str().unwrap()).probe("/api/account", body.clone());
    let route = probe(manual("{me}", false));
    let route = post(route, Admin, 200, manual("{member_admin}", true));
    let route = post(route, Admin, 200, manual("{member_admin}", false));
    routes.push(post(route, Admin, 403, manual("{member_viewer}", true)));

    // Probed without `member`, so that a token is asked about its own owner's.
    let route =
        probe(json!({"action":"save_device_view","name":"","filters":{"words":"","version":""}}));
    let route = post(route, Admin, 200, save("{member_admin}"));
    let route = post(route, Admin, 400, save("{member_admin}"));
    routes.push(post(route, Admin, 403, save("{member_viewer}")));

    let route = probe(json!({"action":"favorite","host":"none","device":"d","enabled":true}));
    let route = post(route, Admin, 200, favorite("mac"));
    routes.push(post(route, Admin, 400, favorite("none")));

    let route = probe(json!({"action":"set_favorites","devices":{},"enabled":true}));
    let route = post(route, Admin, 200, many("{member_admin}", emulator.clone()));
    let route = post(route, Admin, 400, many("{member_admin}", json!({})));
    routes.push(post(
        route,
        Admin,
        403,
        many("{member_viewer}", emulator.clone()),
    ));

    let route =
        probe(json!({"action":"set_visibility","member":"{me}","devices":{},"hidden":true}));
    let route = post(
        route,
        Admin,
        200,
        hide("{member_admin}", emulator.clone(), true),
    );
    let route = post(
        route,
        Admin,
        200,
        hide("{member_admin}", emulator.clone(), false),
    );
    let route = post(route, Admin, 400, hide("{member_admin}", json!({}), true));
    routes.push(post(
        route,
        Admin,
        403,
        hide("{member_viewer}", emulator, true),
    ));

    let route = probe(json!({"action":"device","host":"none","device":"d"}));
    let route = post(
        route,
        Admin,
        200,
        json!({"action":"device","host":"mac","device":SIMULATOR,"name":"Front desk phone","hidden":false,"form_factor":"phone"}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"device","host":"none","device":SIMULATOR}),
    ));

    let route = probe(json!({"action":"workspace","name":""}));
    let route = post(
        route,
        Admin,
        200,
        json!({"action":"workspace","name":"Test team"}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"workspace","name":""}),
    ));

    routes.push(
        Route::new("POST /api/account/logo")
            .call(Admin, "/api/account/logo", 400)
            .raw("text/plain", b"not a picture".to_vec())
            .call(Admin, "/api/account/logo", 413)
            .raw("image/png", vec![0; 2 * 1024 * 1024 + 1])
            .call(Admin, "/api/account/logo", 200)
            .raw("image/png", png())
            .save("logo", "/logo"),
    );
    let picture = "/api/v1/profile/picture";
    routes.push(
        Route::new("PUT /api/v1/profile/picture")
            .call(Viewer, picture, 400)
            .raw("text/plain", b"not a picture".to_vec())
            .call(Viewer, picture, 413)
            .raw("image/png", vec![0; 2 * 1024 * 1024 + 1])
            .call(Viewer, picture, 200)
            .raw("image/png", png())
            .save("picture", "/picture"),
    );
    routes.push(
        Route::new("GET /api/v1/people/:id/picture/:version")
            .probe("/api/v1/people/none/picture/none", json!({}))
            .calls(&PEOPLE, "{picture}", 200)
            .call(Admin, "/api/v1/people/none/picture/none", 404),
    );
    routes.push(Route::new("GET /api/v1/people/pictures").calls(
        &PEOPLE,
        "/api/v1/people/pictures",
        200,
    ));
    routes.push(Route::new("GET /api/account").call(Viewer, "/api/account", 200));
    routes.push(
        Route::new("DELETE /api/v1/profile/picture")
            .call(Viewer, picture, 200)
            .call(Viewer, picture, 200),
    );
    routes.push(
        Route::new("GET /api/account/logo/:version")
            .probe("/api/account/logo/none", json!({}))
            .calls(&[Admin, Viewer], "{logo}", 200)
            .call(Admin, "/api/account/logo/none", 404),
    );

    let route = probe(json!({"action":"disconnect_grace","seconds":1}));
    let route = post(
        route,
        Admin,
        200,
        json!({"action":"disconnect_grace","seconds":120}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"disconnect_grace","seconds":5}),
    ));
    routes
}

// MARK: Fleet status

fn fleet_status() -> Vec<Route> {
    vec![
        Route::new("GET /api/v1/fleet").with_mac().calls(
            &[ViewToken, WriteToken, DeviceToken],
            "/api/v1/fleet",
            200,
        ),
        // A recording of a device session needs a Mac that says who holds the device.
        Route::new("POST /api/v1/recordings/upload")
            .call(
                Qa,
                "/api/v1/recordings/upload?buildId={build}&sessionId=session-1",
                201,
            )
            .form("review.webm", b"\x1a\x45\xdf\xa3recording".to_vec(), &[]),
        Route::new("GET /api/v1/recordings").call(Qa, "/api/v1/recordings", 200),
        Route::new("GET /api/fleet")
            .calls(&PEOPLE, "/api/fleet", 200)
            .call(Admin, "/api/fleet", 200)
            .save("view", "/device_views/0/id")
            .save("host_id", "/hosts/0/id")
            .save("lab_host_id", "/hosts/2/id")
            .save("preview_device", "/hosts/0/devices/0/id"),
        Route::new("GET /api/hosts/:host/devices/:device/preview")
            .probe("/api/hosts/none/devices/none/preview", json!({}))
            .calls(
                &PEOPLE,
                "/api/hosts/{host_id}/devices/{preview_device}/preview",
                200,
            )
            .call(
                Admin,
                "/api/hosts/{host_id}/devices/{preview_device}/preview",
                304,
            )
            .header("if-none-match", "*")
            .call(Admin, "/api/hosts/{host_id}/devices/none/preview", 404)
            .call(Admin, "/api/hosts/{host_id}/devices/test-held/preview", 409)
            .call(
                Admin,
                "/api/hosts/{lab_host_id}/devices/lab-ios-0123abcd/preview",
                403,
            ),
        Route::new("POST /api/hosts/:host/drain")
            .probe("/api/hosts/none/drain", json!({}))
            .call(Admin, "/api/hosts/{lab_host_id}/drain", 200)
            .call(Admin, "/api/hosts/none/drain", 404),
        // With a Mac that is paused and a device that is out of use.
        Route::new("GET /api/operations/attention")
            .call(Admin, "/api/operations/attention", 200)
            .call(Nobody, "/api/operations/attention", 200)
            .header("authorization", "Bearer {opstoken}"),
        Route::new("POST /api/hosts/:host/resume")
            .probe("/api/hosts/none/resume", json!({}))
            .call(Admin, "/api/hosts/{lab_host_id}/resume", 200)
            .call(Admin, "/api/hosts/none/resume", 404),
        Route::new("POST /api/hosts/:host/remove")
            .probe("/api/hosts/none/remove", json!({}))
            .call(Admin, "/api/hosts/spare-mac/remove", 400)
            .json(json!({"confirm": "Another Mac"}))
            .call(Admin, "/api/hosts/spare-mac/remove", 200)
            .json(json!({"confirm": "Spare Mac"}))
            .call(Admin, "/api/hosts/spare-mac/remove", 404)
            .json(json!({"confirm": "Spare Mac"})),
        Route::new("GET /api/resources")
            .calls(&[Admin, Viewer], "/api/resources", 200)
            .call(Admin, "/api/resources?range=1h", 200)
            .call(Admin, "/api/resources?range=2d", 400)
            .loose(),
    ]
}

fn components() -> Vec<Route> {
    let route = "/api/components";
    let ask = Route::new("POST /api/components")
        .with_mac()
        .member_refusal(403)
        .call(Admin, route, 202)
        .json(
            json!({"action": "install", "platform": "ios", "version": "26.0", "all_hosts": true,
                     "seconds": 1200}),
        )
        .save("components", "/id")
        .call(Admin, route, 202)
        .json(
            json!({"action": "remove", "platform": "android", "version": "35",
                     "tag": "default", "hosts": ["Mac"], "dry_run": true}),
        )
        .call(Admin, route, 202)
        .json(json!({"action": "list", "all_hosts": true}))
        .call(Admin, route, 400)
        .json(
            json!({"action": "install", "platform": "ios", "version": "../26.0",
                     "all_hosts": true}),
        )
        .call(Admin, route, 404)
        .json(json!({"action": "list", "hosts": ["Nobody"]}));
    let one = Route::new("GET /api/components/:id")
        .member_refusal(403)
        .call(Admin, "/api/components/{components}", 200)
        .call(Admin, "/api/components/999999", 404);
    let all = Route::new("GET /api/components")
        .member_refusal(403)
        .call(Admin, route, 200);
    vec![ask, one, all]
}

// MARK: Devices

const ANY_REVISION: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

fn devices() -> Vec<Route> {
    let list = |route: Route, query: &str| {
        route.call(DeviceToken, &format!("/api/v1/devices{query}"), 200)
    };
    let read = |route: Route, path: &str, status| {
        route.call(DeviceToken, &format!("/api/v1/sessions/{path}"), status)
    };
    let frame = json!({"x":10,"y":10,"width":40,"height":40});
    let targets = json!({"targets":[
        {"role":"button","label":"Save","frame":frame},
        {"role":"textField","identifier":"name","rawRole":"AXTextField","centreOnly":true,"frame":frame},
        {"role":"button","label":"Covered","frame":frame},
        {"role":"button","label":"Away","frame":frame},
        {"role":"button","label":"Odd","frame":frame},
    ]});

    let route = list(Route::new("GET /api/v1/devices"), "?platform=android");
    let route = list(route, "?platform=android&pool=mobile")
        .save("emulator", "/items/0/sessionId")
        .save("emulator_rev", "/items/0/revision");
    let route = list(route, "?model=Phone")
        .save("sim", "/items/0/sessionId")
        .save("sim_rev", "/items/0/revision");
    let route = list(route, "");
    let route = list(
        route,
        "?kind=simulator&minOs=18&maxOs=99&capabilities=ui_tree&tag=ci&serviceTier=lean&pool=mobile&form=phone&imageTag=google_apis&baseline=shop",
    )
    .call(DeviceToken, "/api/v1/devices?platform=windows", 400)
    .loose()
    // A good token is refused when the request looks like a browser's.
    .call(DeviceToken, "/api/v1/devices", 401)
    .header("origin", "https://hub.example.com");
    let mut routes = vec![route];

    routes.push(
        Route::new("GET /api/v1/baselines")
            .call(DeviceToken, "/api/v1/baselines", 200)
            .call(DeviceToken, "/api/v1/baselines", 401)
            .header("origin", "https://hub.example.com"),
    );
    let everything = "?platform=ios&kind=simulator&model=Phone&minOs=18&maxOs=99&capabilities=ui_tree&tag=ci&serviceTier=lean&pool=mobile&form=phone&imageTag=google_apis&baseline=shop";
    routes.push(
        Route::new("GET /api/v1/catalog")
            .call(DeviceToken, "/api/v1/catalog", 200)
            .call(DeviceToken, &format!("/api/v1/catalog{everything}"), 200)
            .call(
                DeviceToken,
                "/api/v1/catalog?require=device_location=eu",
                200,
            )
            .call(DeviceToken, "/api/v1/catalog?platform=windows", 400)
            .loose()
            .call(DeviceToken, "/api/v1/catalog", 401)
            .header("origin", "https://hub.example.com"),
    );
    routes.push(
        Route::new("GET /api/v1/launch-defaults")
            .call(DeviceToken, "/api/v1/launch-defaults", 200)
            .call(DeviceToken, "/api/v1/launch-defaults", 401)
            .header("origin", "https://hub.example.com"),
    );

    let explain = |route: Route, query: &str, status| {
        route.call(
            DeviceToken,
            &format!("/api/v1/devices/explain{query}"),
            status,
        )
    };
    let route = explain(
        Route::new("GET /api/v1/devices/explain"),
        "?sessionId={sim}&revision={sim_rev}",
        200,
    );
    let route = explain(route, "", 200);
    let route = explain(route, "?require=isolation=host,form=phone", 200);
    let route = explain(route, "?require=tag=ci", 200);
    let route = explain(
        route,
        "?require=modelKey=apple/iphone-17-pro,retention=kept,isolation=vm",
        200,
    );
    let route = explain(
        route,
        "?sessionId={sim}&revision=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        200,
    );
    let route = explain(route, everything, 200);
    let route = explain(route, "?buildId={build}", 200);
    let route = explain(route, "?buildId=999999999", 404);
    // Nothing has this system.
    let route = explain(route, "?platform=ios&minOs=98", 200);
    routes.push(explain(route, "?sessionId=short", 400).loose());

    let own = "/api/v1/token";
    routes.push(Route::new("GET /api/v1/token").calls(
        &[DeviceToken, WriteToken, ViewToken],
        own,
        200,
    ));
    routes.push(Route::new("GET /api/v1/status").call(DeviceToken, "/api/v1/status", 200));
    routes.extend(cli_logins());

    routes.push(
        Route::new("GET /api/account/readiness")
            .probe("/api/account/readiness?tokenId={devtoken}", json!({}))
            .member_refusal(403)
            .call(
                Admin,
                "/api/account/readiness?tokenId={devtoken_admin}",
                200,
            )
            .call(
                Developer,
                "/api/account/readiness?tokenId={devtoken_developer}",
                200,
            )
            .call(Qa, "/api/account/readiness?tokenId={devtoken_qa}", 200)
            .call(
                Admin,
                "/api/account/readiness?tokenId={devtoken_admin}&platform=ios&minOs=98",
                200,
            )
            .loose()
            .call(Admin, "/api/account/readiness?tokenId=none", 403)
            .call(Admin, "/api/account/readiness?tokenId=a&tokenId=b", 400)
            .loose(),
    );
    // The same reads for a person, who gets what a new device token of theirs would.
    let own = |name: &str| {
        let path = format!("/api/account/{name}");
        Route::new(&format!("GET {path}"))
            .member_refusal(403)
            .calls(&[Admin, Developer, Qa], &path, 200)
    };
    routes.push(
        own("devices/explain")
            .call(
                Admin,
                "/api/account/devices/explain?platform=ios&minOs=98",
                200,
            )
            .loose()
            .call(Admin, "/api/account/devices/explain?sessionId=short", 400)
            .loose()
            .call(Admin, "/api/account/devices/explain?buildId=999999999", 404)
            .loose()
            .call(Admin, "/api/account/devices/explain?tokenId=missing", 404)
            .loose(),
    );
    routes.push(
        own("catalog")
            .call(Admin, &format!("/api/account/catalog{everything}"), 200)
            .loose()
            .call(Admin, "/api/account/catalog?platform=windows", 400)
            .loose(),
    );
    routes.push(own("baselines"));

    let path = "/api/v1/sessions/none/screenshot";
    let route = Route::new("GET /api/v1/sessions/:sessionId/screenshot").probe(path, json!({}));
    let route = read(route, "{sim}/screenshot?format=png", 200);
    let route = read(route, "{sim}/screenshot?format=jpeg", 200);
    let route = read(route, "{sim}/screenshot?format=gif", 400).loose();
    let route = read(route, "none/screenshot", 404);
    routes.push(read(route, "{emulator}/screenshot", 409));

    let route = Route::new("GET /api/v1/sessions/:sessionId/ui-tree")
        .probe("/api/v1/sessions/none/ui-tree", json!({}));
    let route = read(route, "{sim}/ui-tree", 200);
    let route = read(route, "none/ui-tree", 404);
    routes.push(read(route, "{emulator}/ui-tree", 409));

    let reach = Route::new("POST /api/v1/sessions/:sessionId/reach")
        .probe("/api/v1/sessions/none/reach", targets.clone());
    let route = read(reach, "{sim}/reach", 200).json(targets.clone());
    let route = read(route, "{sim}/reach", 400).json(json!({"targets":[]}));
    let route = read(route, "{sim}/reach", 413).raw("application/json", vec![b' '; 65 * 1024]);
    let route = read(route, "none/reach", 404).json(targets.clone());
    let route = read(route, "{emulator}/reach", 409).json(targets);
    let broken = json!({"targets":[{"role":"broken","label":"Broken","frame":frame}]});
    routes.push(read(route, "{sim}/reach", 502).json(broken));

    routes.push(
        Route::new("GET /api/v1/devices/:sessionId")
            .probe("/api/v1/devices/none", json!({}))
            .call(DeviceToken, "/api/v1/devices/{sim}?revision={sim_rev}", 400)
            .call(
                DeviceToken,
                &format!("/api/v1/devices/{{sim}}?revision={ANY_REVISION}"),
                409,
            )
            .upgrade()
            .loose()
            .call(DeviceToken, "/api/v1/devices/none", 404)
            .upgrade()
            .call(
                DeviceToken,
                "/api/v1/devices/{sim}?revision={sim_rev}&filters=1&tag=ci&pool=mobile&form=phone&imageTag=google_apis&capabilities=screen&model=apple/iphone-17-pro&baseline=shop@3",
                404,
            )
            .upgrade()
            .call(
                DeviceToken,
                "/api/v1/devices/{sim}?revision={sim_rev}&wait=1",
                101,
            )
            .upgrade(),
    );
    routes.push(
        Route::new("GET /api/v1/devices/any")
            .call(
                DeviceToken,
                "/api/v1/devices/any?wait=1&candidate={sim}.{sim_rev}",
                400,
            )
            .call(
                DeviceToken,
                "/api/v1/devices/any?wait=0&candidate={sim}.{sim_rev}",
                409,
            )
            .upgrade()
            .loose()
            .call(
                DeviceToken,
                "/api/v1/devices/any?wait=1&candidate={sim}.{sim_rev}&filters=1&tag=ci&pool=mobile&form=phone&imageTag=google_apis&capabilities=screen&model=apple/iphone-17-pro&baseline=shop@3",
                409,
            )
            .upgrade()
            .call(
                DeviceToken,
                "/api/v1/devices/any?wait=1&candidate={sim}.{sim_rev}",
                101,
            )
            .upgrade(),
    );
    let both = "candidate={sim}.{sim_rev}&candidate={emulator}.{emulator_rev}";
    routes.push(
        Route::new("GET /api/v1/devices/pool")
            .call(
                DeviceToken,
                &format!("/api/v1/devices/pool?wait=1&{both}"),
                400,
            )
            .call(
                DeviceToken,
                "/api/v1/devices/pool?wait=1&routing=warm&candidate={sim}.{sim_rev}",
                409,
            )
            .upgrade()
            .loose()
            .call(
                DeviceToken,
                &format!("/api/v1/devices/pool?wait=1&{both}&filters=1&tag=ci&pool=mobile&form=phone&imageTag=google_apis&capabilities=screen&model=apple/iphone-17-pro&baseline=shop@3"),
                409,
            )
            .upgrade()
            .call(
                DeviceToken,
                &format!("/api/v1/devices/pool?wait=1&routing=warm&{both}"),
                101,
            )
            .upgrade(),
    );
    // Only enrolled lab phones, which the header asks for.
    routes.push(
        Route::new("GET /api/v1/devices")
            .call(DeviceToken, "/api/v1/devices", 200)
            .header("x-tether-real-devices", "1")
            .call(DeviceToken, "/api/v1/devices", 400)
            .header("x-tether-real-devices", "2"),
    );
    let channel = "/api/v1/lease/channel";
    routes.push(
        Route::new("GET /api/v1/lease/channel")
            .call(DeviceToken, channel, 400)
            .call(DeviceToken, channel, 400)
            .upgrade()
            .call(DeviceToken, channel, 403)
            .upgrade()
            .header("tether-lease-key", &"A".repeat(43))
            .call(DeviceToken, channel, 101)
            .channel(),
    );
    routes
}

// MARK: Bookings

fn bookings() -> Vec<Route> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let id = |n: u32| format!("{now}-00000000-0000-4000-8000-{n:012}");
    let (first, second, run, third, unknown) = (id(1), id(2), id(3), id(4), id(9));
    let (unfit, unread, any) = (id(13), id(14), id(15));
    let path = |id: &str, action: &str| {
        let action = if action.is_empty() {
            String::new()
        } else {
            format!("/{action}")
        };
        format!("/api/v1/bookings/{id}{action}")
    };
    let choose = |lease: u64| json!({"sessionId":"{sim}","revision":"{sim_rev}","label":"Nightly","meta":{"ticket":"QA-1"},"leaseSeconds":lease,"maxLeaseSeconds":1200,"waitSeconds":30});
    let waiting = json!({"sessionId":"{sim}","revision":"{sim_rev}","leaseSeconds":60,"waitSeconds":300,"runId":run,"preloadBuildId":"#{sim_build}"});
    let missing = json!({"sessionId":"{sim}","revision":ANY_REVISION,"leaseSeconds":60});
    let post = |route: Route, id: &str, action: &str, status, body: Value| {
        route
            .call(DeviceToken, &path(id, action), status)
            .json(body)
    };
    let get = |route: Route, path: &str, status| route.call(DeviceToken, path, status);
    let attach = format!(
        "{}?sessionId={{sim}}&revision={{sim_rev}}",
        path(&first, "attach")
    );
    let stale = format!(
        "{}?sessionId={{sim}}&revision={ANY_REVISION}",
        path(&first, "attach")
    );
    let mut routes = Vec::new();

    routes.push(
        Route::new("POST /api/v1/builds")
            .call(Admin, "/api/v1/builds", 201)
            .form("Notes.app.zip", archives::simulator_bundle(), &[])
            .save("sim_build", "/id"),
    );
    let make = Route::new("POST /api/v1/bookings/:id");
    let route = post(make, &first, "", 200, choose(600))
        .header("tether-agent-label", "\"contract-agent 1a2b\"");
    let route = post(route, &first, "", 200, choose(600));
    let route = post(route, &first, "", 409, choose(300));
    let route = post(route, &id(7), "", 400, choose(0));
    // Longer than `lease-max`, and no length at all, which `lease-default` gives.
    let long =
        json!({"sessionId":"{sim}","revision":"{sim_rev}","leaseSeconds":7201,"waitSeconds":30});
    let route = post(route, &id(5), "", 400, long);
    let route = post(
        route,
        &id(6),
        "",
        404,
        json!({"sessionId":"{sim}","revision":ANY_REVISION}),
    );
    let route = post(route, &third, "", 404, missing);
    let requiring = |require: &str| {
        let mut body = choose(600);
        body["require"] = json!(require);
        body
    };
    let route = post(route, &unfit, "", 409, requiring("tag=nightly"));
    let mut filtered = choose(600);
    filtered["filters"] = json!({"tag":"ci","pool":"mobile","form":"phone","imageTag":"google_apis","capabilities":"screen","model":"apple/iphone-17-pro","baseline":"shop@3"});
    let route = post(route, &id(41), "", 409, filtered);
    let route = post(route, &unread, "", 400, requiring("tag=Not a tag"));
    let job = |name: &str| {
        let mut body = choose(600);
        body["metadata"] = json!({ "job": name });
        body
    };
    let (denied, undecided, release) = (id(10), id(11), id(12));
    let route = post(route, &denied, "", 403, job("nightly"));
    let route = post(route, &undecided, "", 503, job("broken"));
    // Names no wait, so the receipt says the one `queue-wait` gave it.
    let mut unnamed = job("release");
    unnamed.as_object_mut().unwrap().remove("waitSeconds");
    let route = post(route, &release, "", 200, unnamed);
    let route = post(route, &second, "", 200, waiting.clone())
        .header("tether-agent-label", "\"contract-agent 3c4d\"");
    // The hub chooses: any device that is what the request says, or one of a few.
    let asked = json!({
        "match": {"platform": "ios", "kind": "simulator", "model": "Phone", "require": "tag=ci"},
        "serviceTier": {"name": "lean", "except": ["photos"]}, "label": "Checkout, PR 42",
        "leaseSeconds": 60, "waitSeconds": 300,
    });
    let route = post(route, &any, "", 200, asked.clone());
    let route = post(route, &any, "", 409, choose(600));
    let mut both = asked.clone();
    both["candidates"] = json!([{"sessionId": "{sim}", "revision": "{sim_rev}"}]);
    let route = post(route, &id(16), "", 400, both);
    let gone = json!({"candidates": [{"sessionId": "{sim}", "revision": ANY_REVISION}],
        "serviceTier": {"name": "lean", "keep": ["push"]}, "leaseSeconds": 60});
    let route = post(route, &id(17), "", 404, gone);
    let every = json!({"match": {
        "platform": "ios", "kind": "simulator", "model": "Phone", "minOs": "18", "maxOs": "98",
        "capabilities": "logs", "form": "phone", "image": "ios-26", "imageTag": "google_apis",
        "baseline": "shop@1", "pool": "mobile",
    }, "retention": "none", "leaseSeconds": 60});
    let route = post(route, &id(18), "", 409, every);
    let version = json!({"match": {"platform": "ios", "osVersion": "98", "create": true,
        "allowDownload": true},
        "leaseSeconds": 60});
    let route = post(route, &id(19), "", 409, version);
    let nobody_has = json!({"match": {"device": "iPhone 71"}, "leaseSeconds": 60});
    routes.push(post(route, &id(20), "", 409, nobody_has));

    let status = Route::new("GET /api/v1/bookings/:id");
    let route = get(status, &path(&first, ""), 200).until("/status", "reserved");
    let route = get(route, &format!("{}?wait=1", path(&second, "")), 200);
    let route = get(route, &path(&unknown, ""), 404);
    routes.push(get(route, &path("bad", ""), 400));

    // While one booking holds the simulator and another waits for it.
    routes.push(
        Route::new("GET /api/operations/bookings")
            .call(Admin, "/api/operations/bookings", 200)
            .save("booking_token", "/held/items/0/token")
            .call(Nobody, "/api/operations/bookings", 200)
            .header("authorization", "Bearer {opstoken}")
            .call(Admin, "/api/operations/bookings?format=csv", 200)
            .call(Admin, "/api/operations/bookings?format=text", 200)
            .call(Admin, "/api/operations/bookings?format=xml", 400)
            .loose(),
    );
    routes.push(
        Route::new("GET /api/account/delivery")
            .member_refusal(403)
            .call(Admin, "/api/account/delivery", 200),
    );
    routes.push(Route::new("GET /api/account/overview").calls(
        &PEOPLE,
        "/api/account/overview",
        200,
    ));

    let route = Route::new("GET /api/v1/bookings/:id/attach");
    let route = get(route, &attach, 400);
    let route = get(route, &stale, 409).upgrade().loose();
    routes.push(get(route, &attach, 101).hold(false));
    routes.push(
        Route::new("GET /api/v1/bookings/:id")
            .call(DeviceToken, &path(&first, ""), 200)
            .until("/status", "attached"),
    );
    let screen = |id: &str, query: &str| format!("{}{query}", path(id, "screen"));
    let route = Route::new("GET /api/v1/bookings/:id/screen");
    let route = get(route, &screen(&first, "?codec=jpeg&fps=5"), 426);
    let route = get(route, &screen(&first, "?codec=jpeg&fps=5"), 101).upgrade();
    let route = get(route, &screen(&first, "?fps=60"), 400)
        .upgrade()
        .loose();
    let route = get(route, &screen(&any, ""), 409).upgrade();
    routes.push(get(route, &screen(&unknown, ""), 404).upgrade());
    // While that booking runs and a member holds a device in the browser.
    routes.push(
        Route::new("GET /api/account/sessions")
            .calls(&PEOPLE, "/api/account/sessions", 200)
            .call(Admin, "/api/account/sessions?state=live&limit=1", 200),
    );

    // Handing over a booking that nobody attached yet, and one that somebody did.
    let route = Route::new("POST /api/v1/bookings/:id/handover");
    let route = post(
        route,
        &any,
        "handover",
        200,
        json!({"allow": ["files", "screen"]}),
    );
    let route = post(
        route,
        &any,
        "handover",
        400,
        json!({"allow": ["everything"]}),
    );
    let route = post(route, &first, "handover", 409, json!({}));
    routes.push(post(route, &unknown, "handover", 404, json!({})));
    let route = Route::new("GET /api/v1/bookings/:id");
    routes.push(get(route, &path(&any, ""), 200).until("/handover", "open"));
    let route = Route::new("POST /api/v1/bookings/:id/handover/revoke");
    let route = get(route, &path(&any, "handover/revoke"), 200);
    routes.push(get(route, &path(&unknown, "handover/revoke"), 404));
    let administered = |id: &str, action: &str| format!("/api/operations/bookings/{id}/{action}");
    let of = json!({"tokenId": "{booking_token}"});
    for (action, attached) in [("handover", 409), ("handover/revoke", 200)] {
        routes.push(
            Route::new(&format!("POST /api/operations/bookings/:id/{action}"))
                .call(Admin, &administered(&any, action), 200)
                .json(of.clone())
                .call(Admin, &administered(&first, action), attached)
                .json(of.clone())
                .call(Admin, &administered(&any, action), 400)
                .json(json!({}))
                .call(Admin, &administered(&unknown, action), 404)
                .json(of.clone()),
        );
    }

    let renew = |seconds: u64| json!({"leaseSeconds":seconds});
    let route = post(
        Route::new("POST /api/v1/bookings/:id/renew"),
        &first,
        "renew",
        200,
        renew(900),
    );
    let route = post(route, &first, "renew", 409, renew(3600));
    let route = post(route, &first, "renew", 400, renew(0));
    routes.push(post(route, &unknown, "renew", 404, renew(900)));
    // The administrator owns the token, so they renew and end its bookings on the page. To anybody
    // else such a booking does not exist.
    let mine = |id: &str, action: &str| format!("/api/account/bookings/{id}/{action}");
    for (action, attached) in [("handover", 409), ("handover/revoke", 200)] {
        routes.push(
            Route::new(&format!("POST /api/account/bookings/:id/{action}"))
                .call(Admin, &mine(&any, action), 200)
                .json(json!({"tokenId": "{devtoken_admin}"}))
                .call(Admin, &mine(&first, action), attached)
                .json(json!({"tokenId": "{devtoken_admin}"}))
                .call(Admin, &mine(&any, action), 400)
                .json(json!({}))
                .call(Developer, &mine(&any, action), 404)
                .json(json!({"tokenId": "{devtoken_admin}"})),
        );
    }
    routes.push(
        Route::new("POST /api/account/bookings/:id/renew")
            .call(Admin, &mine(&first, "renew"), 200)
            .json(json!({"leaseSeconds": 900, "tokenId": "{devtoken_admin}"}))
            .call(Admin, &mine(&first, "renew"), 409)
            .json(renew(3600))
            .call(Admin, &mine(&first, "renew"), 400)
            .json(renew(0))
            .call(Developer, &mine(&first, "renew"), 404)
            .json(renew(900)),
    );

    // One that stands in line for a device by its name, for as long as somebody asks.
    let borrowed = id(21);
    let by_name = json!({"match": {"device": "iPhone 17 Pro", "os": "newest"},
        "untilMyTurn": true, "follows": id(22), "leaseSeconds": 60});
    let route = Route::new("POST /api/v1/bookings/:id");
    routes.push(post(route, &borrowed, "", 200, by_name));
    let route = get(
        Route::new("GET /api/v1/bookings/active"),
        "/api/v1/bookings/active",
        200,
    );
    let route = get(route, &format!("/api/v1/bookings/active?runId={run}"), 200);
    routes.push(get(route, "/api/v1/bookings/active?runId=none", 400).loose());
    let page_id = id(26);
    let page = format!("/api/account/bookings/{page_id}");
    let ask = |wait| {
        json!({
            "tokenId":"{devtoken_admin}", "platform":"ios", "device":"iPhone 17 Pro",
            "os":"newest", "pool":"mobile", "leaseSeconds":60, "maxLeaseSeconds":1200, "waitSeconds":wait,
            "create":true, "allowDownload":false, "label":"Page request"
        })
    };
    let mut invalid = ask(30);
    invalid["leaseSeconds"] = json!(0);
    let saved = json!({
        "tokenId":"{devtoken_admin}", "platform":"android", "baseline":"shop@1",
        "imageTag":"google_apis", "capabilities":"touch,keyboard", "require":"tag=nightly",
        "serviceTier":{"name":"lean"}, "retention":"none",
        "leaseSeconds":60, "waitSeconds":0, "create":false, "allowDownload":false
    });
    let mut keep = ask(30);
    keep["serviceTier"] = json!({"name":"lean", "keep":["push"]});
    let mut turn_off = ask(30);
    turn_off["serviceTier"] = json!({"name":"lean", "except":["photos"]});
    routes.push(
        Route::new("POST /api/account/bookings/:id")
            .call(Developer, &page, 404)
            .json(ask(30))
            .call(Admin, &page, 400)
            .json(invalid)
            .call(Admin, &format!("/api/account/bookings/{}", id(27)), 403)
            .json(ask(141))
            .call(Admin, &format!("/api/account/bookings/{}", id(28)), 503)
            .json(ask(142))
            .call(Admin, &page, 200)
            .json(ask(30))
            .call(Admin, &page, 200)
            .json(ask(30))
            .call(Admin, &page, 409)
            .json(saved)
            .call(Admin, &page, 409)
            .json(keep)
            .call(Admin, &page, 409)
            .json(turn_off)
            .call(Admin, &page, 409)
            .json(ask(60)),
    );
    let receipt = format!("{page}?tokenId={{devtoken_admin}}");
    routes.push(
        Route::new("GET /api/account/bookings/:id")
            .call(Admin, &receipt, 200)
            .call(Admin, &page, 400)
            .call(Developer, &receipt, 404),
    );
    // The Linux worker in library/lease/screen.rs exercises the successful upgrade.
    let screen = format!("{page}/{{devtoken_admin}}/screen?sessionId=one&revision=old");
    routes.push(
        Route::new("GET /api/account/bookings/:id/:tokenId/screen")
            .probe(
                "/api/account/bookings/absent/{devtoken}/screen?sessionId=one&revision=old",
                json!({}),
            )
            .probe_upgrade()
            .elsewhere(101)
            .call(Admin, &screen, 426)
            .call(Admin, &screen, 409)
            .upgrade()
            .call(Developer, &screen, 404)
            .upgrade(),
    );
    let figures = "/api/account/booking-stats?tokenId={devtoken_admin}";
    routes.push(
        Route::new("GET /api/account/booking-stats")
            .call(Admin, figures, 200)
            .call(Admin, "/api/account/booking-stats", 400)
            .call(Developer, figures, 404),
    );
    routes.push(
        Route::new("POST /api/account/bookings/:id/cancel")
            .call(Admin, &mine(&page_id, "cancel"), 200)
            .json(json!({"tokenId":"{devtoken_admin}"})),
    );
    let own = "/api/account/bookings";
    routes.push(Route::new("GET /api/account/bookings").calls(&PEOPLE, own, 200));
    let route = Route::new("POST /api/v1/bookings/:id/cancel");
    routes.push(get(route, &path(&borrowed, "cancel"), 200));
    let route = get(
        Route::new("GET /api/v1/bookings/stats"),
        "/api/v1/bookings/stats",
        200,
    );
    routes.push(get(route, "/api/v1/bookings/stats", 401).header("cookie", "unrelated=1"));

    let close = mine(&second, "close-run");
    let confirm = json!({"tokenId":"{devtoken_admin}", "confirmRunId":run});
    routes.push(
        Route::new("POST /api/account/bookings/:id/close-run")
            // page_administration simulates a failed write of the closure marker.
            .elsewhere(503)
            .call(Developer, &close, 404)
            .json(confirm.clone())
            .call(Admin, &close, 400)
            .json(json!({"tokenId":"{devtoken_admin}"}))
            .call(Admin, &close, 200)
            .json(confirm),
    );
    let route = Route::new("POST /api/v1/bookings/:id/close-run");
    let route = get(route, &path(&run, "close-run"), 200);
    let route = get(route, &path(&run, "close-run"), 200);
    routes.push(get(route, &path("bad", "close-run"), 400));
    routes.push(post(
        Route::new("POST /api/v1/bookings/:id"),
        &third,
        "",
        409,
        waiting,
    ));

    let route = Route::new("POST /api/v1/bookings/:id/cancel");
    let route = get(route, &path(&release, "cancel"), 200);
    let route = get(route, &path(&first, "cancel"), 200);
    let route = get(route, &path(&first, "cancel"), 200);
    routes.push(get(route, &path(&unknown, "cancel"), 404));
    // The hold is over, and the receipt says whether the Mac let the device go.
    routes.push(
        Route::new("GET /api/v1/bookings/:id")
            .call(DeviceToken, &path(&first, ""), 200)
            .until("/status", "cancelled")
            // It is the turn of the one that let the hub choose.
            .call(DeviceToken, &path(&any, ""), 200)
            .until("/status", "reserved")
            .call(DeviceToken, &path(&release, ""), 200)
            .until("/status", "cancelled"),
    );
    // The stream of a booking that is over ends by itself.
    let events = path(&release, "events");
    let route = get(Route::new("GET /api/v1/bookings/:id/events"), &events, 200);
    let route = get(route, &events, 204).header("last-event-id", "{last_event}");
    let route = get(route, &events, 400).header("last-event-id", "999");
    routes.push(get(route, &path(&unknown, "events"), 404));
    // The one of all bookings goes on for as long as somebody listens.
    let all = "/api/v1/bookings/events";
    let route = Route::new(&format!("GET {all}")).probe(&format!("{all}?none=1"), json!({}));
    let route = get(route, all, 200).stream();
    let route = (get(route, all, 200).stream()).header("last-event-id", "{last_event}");
    let route = get(route, all, 400).header("last-event-id", "999");
    routes.push(get(route, all, 410).header("last-event-id", "AAAAAAAAAAAAAAAA:1"));
    routes.push(
        Route::new("POST /api/account/bookings/:id/cancel")
            .call(Developer, &mine(&any, "cancel"), 404)
            .json(json!({}))
            .call(Admin, &mine(&any, "cancel"), 400)
            .json(json!({"leaseSeconds": 60}))
            .loose()
            .call(Admin, &mine(&any, "cancel"), 200)
            .json(json!({"tokenId": "{devtoken_admin}"})),
    );
    let route = Route::new("POST /api/v1/bookings/:id/cancel");
    routes.push(get(route, &path(&any, "cancel"), 200));
    routes.push(
        Route::new("GET /api/v1/bookings/:id")
            .call(DeviceToken, &path(&any, ""), 200)
            .until("/status", "cancelled"),
    );
    // A device taken without a booking is listed with the bookings.
    routes.push(
        Route::new("GET /api/v1/devices/:sessionId")
            .call(
                DeviceToken,
                "/api/v1/devices/{sim}?revision={sim_rev}&wait=1",
                101,
            )
            .header("tether-agent-label", "\"contract-agent 5e6f\"")
            .hold(false),
    );
    let route = Route::new("GET /api/v1/bookings/active");
    routes.push(get(route, "/api/v1/bookings/active", 200).until("/direct/0/kind", "direct"));
    routes.push(Route::new("GET /api/account/bookings").call(Admin, own, 200));
    routes
}

/// What a client hears of a device it listed before its Mac left.
fn away() -> Vec<Route> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let id = format!("{now}-00000000-0000-4000-8000-000000000050");
    vec![
        Route::new("GET /api/v1/devices/explain")
            .mac_leaves()
            .call(
                DeviceToken,
                "/api/v1/devices/explain?sessionId={sim}&revision={sim_rev}",
                200,
            )
            .until("/items/0/reason", "host_offline"),
        Route::new("POST /api/v1/bookings/:id")
            .call(DeviceToken, &format!("/api/v1/bookings/{id}"), 503)
            // A booking that may not wait, which is what a refusal for an absent Mac takes.
            .json(json!({"sessionId":"{sim}","revision":"{sim_rev}","leaseSeconds":60,"waitSeconds":0})),
    ]
}

// MARK: Operational history

/// What the bookings above left behind. An administrator reads it, or a token made for it.
fn operations() -> Vec<Route> {
    let events = "/api/operations/events";
    let usage = "/api/operations/usage";
    let ops = "Bearer {opstoken}";
    let history = Route::new("GET /api/operations/events")
        // Events and usage are saved together, a moment after they happen.
        .call(Admin, &format!("{events}?event=booking.released"), 200)
        .until("/entries/0/event", "booking.released")
        .call(Admin, events, 200)
        .call(Admin, &format!("{events}?lines=5&host=Mac&since=0"), 200)
        .save("cursor", "/cursor")
        .call(Admin, &format!("{events}?after={{cursor}}"), 200)
        .call(Admin, &format!("{events}?format=csv"), 200)
        .call(Admin, &format!("{events}?format=json"), 200)
        .call(Nobody, events, 200)
        .header("authorization", ops)
        .call(Admin, &format!("{events}?lines=0"), 400)
        .loose()
        .call(Admin, &format!("{events}?after=AAAAAAAAAAAAAAAA:1"), 410);
    let live = follow(events, &[Admin])
        .call(Nobody, &format!("{events}/stream"), 200)
        .stream()
        .header("authorization", ops);
    let figures = Route::new("GET /api/operations/usage")
        .call(Admin, usage, 200)
        .call(
            Admin,
            &format!("{usage}?since=1d&by=token&format=json"),
            200,
        )
        .call(Admin, &format!("{usage}?by=member"), 200)
        .call(Admin, &format!("{usage}?by=model&format=csv"), 200)
        .call(Admin, &format!("{usage}?by=pool"), 200)
        .call(Admin, &format!("{usage}?by=platform&format=text"), 200)
        .call(Admin, &format!("{usage}?by=outcome"), 200)
        .call(Nobody, usage, 200)
        .header("authorization", ops)
        .call(Admin, &format!("{usage}?since=soon"), 400)
        .loose();
    let stats = "/api/v1/bookings/stats";
    let own = Route::new("GET /api/v1/bookings/stats")
        .call(DeviceToken, &format!("{stats}?since=1d"), 200)
        .call(DeviceToken, &format!("{stats}?since=soon"), 400)
        .loose();
    let list = "/api/account/sessions?state=ended";
    let sessions = Route::new("GET /api/account/sessions")
        .call(Admin, list, 200)
        .until("/items/0/state", "ended")
        .call(Viewer, &format!("{list}&limit=5&cursor=999999"), 200)
        .call(Admin, &format!("{list}&cursor=none"), 400)
        .loose();
    vec![history, live, figures, own, sessions]
}

/// The history below `events` as a stream, which each of `who` may follow.
fn follow(events: &str, who: &[Who]) -> Route {
    let path = format!("{events}/stream");
    let mut route = Route::new(&format!("GET {path}")).probe(&format!("{path}?lines=0"), json!({}));
    for who in who {
        route = route
            .call(*who, &path, 200)
            .stream()
            .call(*who, &format!("{path}?after={{last_event}}&host=Mac"), 200)
            .stream();
    }
    let who = who[0];
    route
        .call(
            who,
            &format!("{path}?lines=5&since=0&event=hub.started&format=text"),
            200,
        )
        .stream()
        .call(who, &path, 200)
        .stream()
        .header("last-event-id", "{last_event}")
        .call(who, &format!("{path}?lines=0"), 400)
        .loose()
        .call(who, &path, 410)
        .header("last-event-id", "AAAAAAAAAAAAAAAA:1")
}

// MARK: Hub administration

/// Every route an administrator token may use. The contract test compares this list with what the
/// hub answers, so a new route is refused to such a token until someone adds it here.
pub const FOR_ADMINISTRATOR_TOKENS: [&str; 20] = [
    "GET /api/operations/events",
    "GET /api/operations/usage",
    "GET /api/v1/admin/baselines",
    "GET /api/v1/admin/devices",
    "GET /api/v1/admin/devices/:device/tags",
    "GET /api/v1/admin/events/stream",
    "GET /api/v1/admin/holds",
    "GET /api/v1/admin/hosts",
    "GET /api/v1/admin/logs",
    "GET /api/v1/admin/pools",
    "GET /api/v1/admin/releases/:id",
    "GET /api/v1/admin/settings",
    "GET /api/v1/admin/status",
    "GET /api/v1/admin/tokens",
    "POST /api/v1/admin/holds/release",
    "POST /api/v1/admin/hosts/:host/baselines/remove",
    "POST /api/v1/admin/hosts/:host/drain",
    "POST /api/v1/admin/hosts/:host/resume",
    "POST /api/v1/admin/tokens/revoke",
    "PUT /api/v1/admin/devices/:device/tags",
];

/// What an administrator does without the fleet page, on the page and with a token for it.
fn administration() -> Vec<Route> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let booking = format!("/api/v1/bookings/{now}-00000000-0000-4000-8000-000000000060");
    let at = |path: &str| format!("/api/v1/admin/{path}");
    let read = |name: &str| {
        let path = at(name);
        Route::new(&format!("GET {path}"))
            .calls(&[Admin, AdminToken], &path, 200)
            .call(AdminToken, &format!("{path}?format=text"), 200)
    };
    let mut routes = vec![
        read("status"),
        read("settings"),
        read("hosts"),
        read("pools"),
    ];

    // This Mac's workers file lets nobody remove a version from here.
    routes.push(read("baselines"));
    let path = at("hosts/{host_id}/baselines/remove");
    let unknown = at("hosts/none/baselines/remove");
    let version = || json!({"baseline": "shop@1"});
    let applied = || json!({"baseline": "shop@1", "apply": true});
    routes.push(
        Route::new("POST /api/v1/admin/hosts/:host/baselines/remove")
            .probe(&unknown, version())
            .call(Admin, &path, 200)
            .json(version())
            .call(AdminToken, &format!("{path}?format=text"), 200)
            .json(applied())
            .call(AdminToken, &path, 400)
            .json(json!({"baseline": "shop"}))
            .call(AdminToken, &unknown, 404)
            .json(applied()),
    );

    // Tags from the hub, one of them the Mac's as well, and every reply that shows them.
    let path = at("devices/{sim}/tags");
    let unknown = at("devices/none/tags");
    let tags = |route: Route, path: &str, status, tags: Value| {
        route
            .call(AdminToken, path, status)
            .json(json!({"tags": tags}))
    };
    let route = Route::new("PUT /api/v1/admin/devices/:device/tags")
        .probe(&unknown, json!({}))
        .call(Admin, &path, 200)
        .json(json!({"tags": ["ci", "demo"]}));
    let route = tags(route, &path, 400, json!(["Not a tag"]));
    routes.push(tags(route, &unknown, 404, json!(["demo"])));
    routes.push(
        Route::new("GET /api/v1/admin/devices/:device/tags")
            .probe(&unknown, json!({}))
            .calls(&[Admin, AdminToken], &path, 200)
            .call(AdminToken, &format!("{path}?format=text"), 200)
            .call(AdminToken, &unknown, 404),
    );
    routes.push(read("devices"));
    routes.push(Route::new("GET /api/fleet").call(Admin, "/api/fleet", 200));
    let shown = [
        ("GET /api/v1/devices", "/api/v1/devices?tag=ci,demo"),
        (
            "GET /api/v1/devices/explain",
            "/api/v1/devices/explain?sessionId={sim}&revision={sim_rev}&require=tag=demo",
        ),
    ];
    for (id, path) in shown {
        routes.push(
            Route::new(id)
                .call(DeviceToken, path, 200)
                .until("/items/0/tagSources/demo/0", "hub"),
        );
    }
    routes.push(tags(
        Route::new("PUT /api/v1/admin/devices/:device/tags"),
        &format!("{path}?format=text"),
        200,
        json!([]),
    ));

    // A booking to end. A member holds the Mac's iPad as well.
    routes.push(
        Route::new("POST /api/v1/bookings/:id")
            .call(DeviceToken, &booking, 200)
            .json(json!({"sessionId":"{sim}","revision":"{sim_rev}","leaseSeconds":600,"waitSeconds":30})),
    );
    routes.push(read("holds"));
    let path = at("holds/release");
    let post = |route: Route, status, body: Value| route.call(AdminToken, &path, status).json(body);
    let route = Route::new("POST /api/v1/admin/holds/release")
        .call(Admin, &path, 400)
        .json(json!({"token":"none","run":"none"}));
    let route = post(route, 404, json!({"holds":["none"]}));
    let route = post(route, 404, json!({"host":"none"}));
    let route = post(route, 409, json!({"all":true}));
    let route = route
        .call(AdminToken, &format!("{path}?format=text"), 202)
        .json(json!({"token":"{devtoken_admin}","yes":true,"reason":"Needed for a demonstration."}))
        .save("release", "/id");
    routes.push(route);
    let progress = at("releases/{release}");
    routes.push(
        Route::new("GET /api/v1/admin/releases/:id")
            .calls(&[Admin, AdminToken], &progress, 200)
            .call(AdminToken, &format!("{progress}?format=text"), 200)
            .call(AdminToken, &at("releases/none"), 404),
    );
    routes.push(
        Route::new("GET /api/v1/bookings/:id")
            .call(DeviceToken, &booking, 200)
            .until("/code", "ended_by_operator"),
    );

    for action in ["drain", "resume"] {
        let path = at(&format!("hosts/{{host_id}}/{action}"));
        routes.push(
            Route::new(&format!("POST /api/v1/admin/hosts/:host/{action}"))
                .probe(&at(&format!("hosts/none/{action}")), json!({}))
                .calls(&[Admin, AdminToken], &path, 200)
                .call(AdminToken, &format!("{path}?format=text"), 200)
                .call(AdminToken, &at(&format!("hosts/none/{action}")), 404),
        );
    }

    let path = at("tokens");
    routes.push(
        Route::new("POST /api/v1/admin/tokens")
            .call(Admin, &path, 400)
            .json(json!({"name":"Too long","days":91}))
            .call(Admin, &format!("{path}?format=text"), 200)
            .json(json!({"name":"Spare","days":1,"person":"{id_admin}"}))
            .save("spare_token", "/id"),
    );
    routes.push(read("tokens"));
    let path = at("tokens/revoke");
    let post = |route: Route, status, body: Value| route.call(AdminToken, &path, status).json(body);
    let route = Route::new("POST /api/v1/admin/tokens/revoke")
        .call(Admin, &path, 400)
        .json(json!({"tokens":["none"],"person":"none"}));
    let route = post(route, 404, json!({"tokens":["none"]}));
    // Without its token a Mac is out of the fleet.
    let route = post(route, 403, json!({"tokens":["{mac_token}"]}));
    let route = post(route, 409, json!({"person":"{id_admin}"}));
    let route = post(route, 200, json!({"unused_for":"90d","yes":true}));
    routes.push(
        route
            .call(AdminToken, &format!("{path}?format=text"), 200)
            .json(json!({"tokens":["{spare_token}"]})),
    );
    routes.push(Route::new("GET /api/v1/admin/tokens").call(Admin, &at("tokens"), 200));

    // The history says who did it, by the token's id.
    let events = "/api/operations/events";
    routes.push(
        Route::new("GET /api/operations/events")
            .call(
                AdminToken,
                &format!("{events}?event=admin.hold-released"),
                200,
            )
            .until("/entries/0/event", "admin.hold-released")
            .call(AdminToken, &format!("{events}?format=text"), 200),
    );
    routes.push(Route::new("GET /api/operations/usage").call(
        AdminToken,
        "/api/operations/usage?format=text",
        200,
    ));
    routes.push(follow(&at("events"), &[AdminToken, Admin]));
    let logs = at("logs");
    routes.push(
        Route::new("GET /api/v1/admin/logs")
            .call(AdminToken, &logs, 200)
            .call(
                AdminToken,
                &format!("{logs}?since=1d&level=info&limit=5&format=text"),
                200,
            )
            .call(AdminToken, &format!("{logs}?level=loud"), 400)
            .loose()
            // Not for the page, whoever is signed in there.
            .call(Admin, &logs, 403),
    );
    routes
}

/// What an administrator changes on the page that the hub's own computer keeps. None of it is for
/// an administrator token. Changes put back what they changed, for the calls that follow.
fn page_administration() -> Vec<Route> {
    let at = |path: &str| format!("/api/v1/admin/{path}");
    let read = |name: &str| {
        let path = at(name);
        Route::new(&format!("GET {path}"))
            .call(Admin, &format!("{path}?format=text"), 200)
            .call(Admin, &path, 200)
    };
    let send = |route: Route, path: &str, status, body: Value| {
        route.call(Admin, &at(path), status).json(body)
    };
    let mut routes = Vec::new();

    routes.push(
        Route::new("GET /api/v1/admin/settings")
            .call(Admin, &at("settings"), 200)
            .save("version", "/version"),
    );
    let set = |version: &str, set: Value| json!({"version": version, "set": set});
    let now = "{version}";
    let route = Route::new("PATCH /api/v1/admin/settings");
    let route = send(route, "settings", 400, set(now, json!({})));
    let route = send(
        route,
        "settings",
        400,
        set(now, json!({"lease-max": "soon"})),
    );
    let local = json!({"public-origin": "https://hub.example.com"});
    let route = send(route, "settings", 403, set(now, local));
    let route = send(route, "settings", 409, set(now, json!({"event-days": 30})));
    let shorter = json!({"lease-default": "9m"});
    let route = send(route, "settings", 409, set("old", shorter.clone()));
    let mut off = set(now, json!({"admin-tokens": "off"}));
    let route = send(route, "settings", 409, off.clone());
    off["dry_run"] = json!(true);
    let route = send(route, "settings", 200, off);
    let mut sure = set(now, shorter);
    sure["yes"] = json!(true);
    routes.push(send(route, "settings", 200, sure));

    // A Mac that never connects, so that an update has one to leave out.
    let attic = json!({"name": "Attic Mac", "confirm": "Attic Mac"});
    let route = Route::new("POST /api/v1/admin/hosts");
    let route = send(route, "hosts", 400, json!({"confirm": "Attic Mac"}));
    let route = send(route, "hosts", 409, json!({"name": "Attic Mac"}));
    let route = send(route, "hosts", 200, attic.clone());
    routes.push(send(route, "hosts", 409, attic));
    // `tests/mac_join.rs` uses a link and shows the 400 and the 409; the 429 is that of every stranger's request.
    routes.push(
        Route::new("POST /api/v1/hosts/join")
            .probe("/api/v1/hosts/join", json!({"secret": "wrong"}))
            .open(403)
            .call(Nobody, "/api/v1/hosts/join", 403)
            .json(json!({"secret": "wrong"})),
    );
    for status in [200, 400, 409, 429] {
        routes.push(Route::new("POST /api/v1/hosts/join").elsewhere(status));
    }
    // `page_administration.rs` in `tests/library/devices` and the unit tests of the
    // administration show what comes after ten in an hour, and a second update beside a first.
    routes.push(Route::new("POST /api/v1/admin/hosts").elsewhere(429));
    let update = "hosts/update";
    let route = Route::new("POST /api/v1/admin/hosts/update");
    let route = send(route, update, 200, json!({"all": true, "dry_run": true}));
    let newer = json!({"hosts": ["{host_id}"], "version": "99.0.0"});
    let route = send(route, update, 400, newer);
    let route = send(route, update, 404, json!({"hosts": ["none"]}));
    let both = json!({"hosts": ["{host_id}", "attic-mac"], "now": true});
    routes.push(send(route, update, 202, both).save("update", "/id"));
    routes.push(Route::new("POST /api/v1/admin/hosts/update").elsewhere(409));
    routes.push(
        Route::new("GET /api/v1/admin/hosts/updates/:id")
            .call(Admin, &at("hosts/updates/{update}"), 200)
            .call(Admin, &at("hosts/updates/latest?format=text"), 200)
            .call(Admin, &at("hosts/updates/none"), 404),
    );
    routes.push(
        Route::new("POST /api/hosts/:host/remove")
            .call(Admin, "/api/hosts/attic-mac/remove", 200)
            .json(json!({"confirm": "Attic Mac"})),
    );

    routes.push(read("invites"));
    let route = Route::new("POST /api/v1/admin/invites");
    let route = send(route, "invites", 400, json!({}));
    routes.push(send(route, "invites", 409, json!({"name": "Guests"})));
    routes.push(
        Route::new("DELETE /api/v1/admin/invites/:name")
            .probe(&at("invites/none"), json!({}))
            .call(Admin, &at("invites/none"), 404)
            .call(Admin, &at("invites/test-team"), 200),
    );

    // The world's one destination is on a private address and gets an alert that never comes.
    routes.push(read("alerts").save("version", "/version"));
    let ops = |version: &str| json!({"version": version, "type": "webhook", "events": ["device.foreign"]});
    let with = |field: &str, value: Value| {
        let mut body = ops(now);
        body[field] = value;
        body
    };
    let route = Route::new("PUT /api/v1/admin/alerts/:name").probe(&at("alerts/none"), json!({}));
    let plain = with("url", json!("http://alerts.example.com/ops"));
    let route = send(route, "alerts/another", 400, plain);
    let route = send(route, "alerts/ops", 409, ops("old"));
    let private = with("private", json!(true));
    let route = send(route, "alerts/ops", 409, private).loose();
    let secret = with("secret", json!("made up for this test"));
    routes.push(send(route, "alerts/ops", 200, secret).save("version", "/version"));
    // What a delivered test and one too many answer is in the unit tests of the administration,
    // whose hub has a network of its own.
    let route = Route::new("POST /api/v1/admin/alerts/:name/test")
        .probe(&at("alerts/none/test"), json!({}))
        .call(Admin, &at("alerts/none/test"), 404);
    routes.push(route.elsewhere(200));
    routes.push(Route::new("POST /api/v1/admin/alerts/:name/test").elsewhere(429));
    let versioned = |version: &str| json!({ "version": version });
    let route =
        Route::new("DELETE /api/v1/admin/alerts/:name").probe(&at("alerts/none"), json!({}));
    let route = send(route, "alerts/ops", 400, json!({}));
    let route = send(route, "alerts/none", 404, versioned(now));
    let route = send(route, "alerts/ops", 409, versioned("old"));
    routes.push(send(route, "alerts/ops", 200, versioned(now)));

    routes.push(read("launch-defaults").save("version", "/version"));
    let app = "launch-defaults/com.example.contract";
    let none = "launch-defaults/com.example.none";
    let demo = |version: &str| {
        json!({"version": version, "arguments": {"mode": "demo"},
            "variables": {"APP_SERVER": "https://staging.example.com"}})
    };
    let route = Route::new("PUT /api/v1/admin/launch-defaults/:app").probe(&at(none), json!({}));
    let route = send(route, app, 400, versioned(now));
    let route = send(route, app, 409, demo("old"));
    routes.push(send(route, app, 200, demo(now)).save("version", "/version"));
    let route = Route::new("DELETE /api/v1/admin/launch-defaults/:app").probe(&at(none), json!({}));
    let route = send(route, app, 400, json!({}));
    let route = send(route, none, 404, versioned(now));
    let route = send(route, app, 409, versioned("old"));
    routes.push(send(route, app, 200, versioned(now)));

    routes.push(
        read("device-pools")
            .save("version", "/version")
            .save("lab_mac", "/pools/1/mac"),
    );
    let rules = |version: &str, lab: Value| {
        json!({
            "version": version,
            "pools": [
                {"mac": "{mac_token}", "mode": "shared",
                    "tokens": ["{devtoken_admin}", "{devtoken_developer}", "{devtoken_qa}"]},
                {"mac": "{lab_mac}", "mode": "agents_only", "tokens": lab,
                    "lab_phones": ["tag:demo"]},
            ],
            "names": {"mobile": ["{mac_token}"]},
        })
    };
    let all = json!(["{devtoken_admin}", "{devtoken_developer}", "{devtoken_qa}"]);
    let fewer = rules(now, json!(["{devtoken_admin}"]));
    let route = Route::new("PUT /api/v1/admin/device-pools");
    let unread = json!({"version": now, "pools": [{"mac": "{lab_mac}", "mode": "open"}]});
    let route = send(route, "device-pools", 400, unread);
    let route = send(route, "device-pools", 409, rules("old", all.clone()));
    let route = send(route, "device-pools", 409, fewer.clone());
    let mut tried = fewer;
    tried["dry_run"] = json!(true);
    let route = send(route, "device-pools", 200, tried);
    let mut same = rules(now, all);
    same["yes"] = json!(true);
    routes.push(send(route, "device-pools", 200, same));

    routes.push(read("sign-in-links").save("version", "/version"));
    let link = |version: &str, email: &str| json!({"version": version, "email": email, "subject": "made-up-subject"});
    let developer = "developer@example.com";
    let route = Route::new("POST /api/v1/admin/sign-in-links");
    let route = send(route, "sign-in-links", 400, link(now, "nobody@example.com"));
    let route = send(route, "sign-in-links", 409, link("old", developer));
    let route = send(route, "sign-in-links", 409, link(now, "admin@example.com"));
    routes
        .push(send(route, "sign-in-links", 200, link(now, developer)).save("version", "/version"));
    routes.push(read("sign-in-links"));
    let unlink = |version: &str, email: &str| json!({"version": version, "email": email});
    let route = Route::new("DELETE /api/v1/admin/sign-in-links");
    let route = send(route, "sign-in-links", 400, json!({}));
    let route = send(route, "sign-in-links", 409, unlink("old", developer));
    routes.push(send(route, "sign-in-links", 200, unlink(now, developer)));

    routes.push(read("access"));
    routes
}

// MARK: Watch

fn watch() -> Vec<Route> {
    let nobody = "00000000-0000-4000-8000-000000000000";
    let publish = "/api/v1/runs/{run_w}/watch";
    let open = |route: Route, who, path: &str, status| route.call(who, path, status).upgrade();
    let mut routes = vec![
        Route::new("GET /api/v1/watch")
            .probe_upgrade()
            .call(WriteToken, "/api/v1/watch", 400)
            .call(WriteToken, "/api/v1/watch", 101)
            .hold(true)
            .save("feed_alone", "/id"),
        Route::new("POST /api/v1/runs")
            .call(WriteToken, "/api/v1/runs", 201)
            .json(json!({"client": "script", "flows": [{"name": "Watched"}]}))
            .save("run_w", "/id"),
    ];
    let route = Route::new("GET /api/v1/runs/:run/watch/:slot")
        .probe("/api/v1/runs/999999/watch/0", json!({}))
        .probe_upgrade()
        .call(WriteToken, &format!("{publish}/0"), 400)
        .call(WriteToken, &format!("{publish}/0"), 101)
        .hold(true)
        .save("feed", "/id");
    let route = open(route, WriteToken, &format!("{publish}/0"), 409);
    let route = open(route, WriteToken, &format!("{publish}/9"), 400);
    routes.push(open(route, WriteToken, "/api/v1/runs/999999/watch/0", 404));
    routes.push(Route::new("GET /api/v1/runs/:id").call(Admin, "/api/v1/runs/{run_w}", 200));
    routes.push(Route::new("GET /api/account/live").calls(&PEOPLE, "/api/account/live", 200));
    let route = Route::new("GET /api/watch/:id")
        .probe(&format!("/api/watch/{nobody}"), json!({}))
        .call(Admin, "/api/watch/{feed}", 400)
        .call(Admin, "/api/watch/{feed}", 101)
        .hold(true)
        .call(Viewer, &format!("/api/watch/{nobody}"), 101)
        .hold(true);
    routes.push(open(route, Admin, "/api/watch/none", 400));
    let standing = "/api/watch/device";
    let route = Route::new("GET /api/watch/device/:host/:device")
        .probe(&format!("{standing}/{nobody}/{nobody}"), json!({}))
        .call(Admin, &format!("{standing}/{nobody}/{nobody}"), 400);
    let route = open(route, Admin, &format!("{standing}/{nobody}/{nobody}"), 404);
    let shared = format!("{standing}/{{host_id}}/{nobody}");
    routes.push(open(route, Viewer, &shared, 101).hold(true));
    let route = Route::new("GET /api/grid/:id")
        .probe(&format!("/api/grid/{nobody}"), json!({}))
        .call(Admin, &format!("/api/grid/{nobody}"), 101)
        .hold(true);
    routes.push(open(route, Admin, "/api/grid/none", 400));
    routes
}

// MARK: The team

/// Invitations, roles, passwords and tokens. These change who is signed in, so they run late.
fn team() -> Vec<Route> {
    let password = PASSWORD;
    let other = "another horse passing";
    let post =
        |route: Route, who, status, body: Value| route.call(who, "/api/account", status).json(body);
    let probe =
        |body: Value| account(body["action"].as_str().unwrap()).probe("/api/account", body.clone());
    let get = |who| Route::new("GET /api/account").call(who, "/api/account", 200);
    let none = |action: &str| probe(json!({"action":action,"id":"none"}));
    let mut routes = Vec::new();

    let replace = |member: &str| json!({"action":"save_device_view","member":member,"name":"Phones","filters":{"words":"","version":""},"replace":"{view}"});
    routes.push(post(
        account("save_device_view"),
        Admin,
        200,
        replace("{member_admin}"),
    ));
    routes.push(
        Route::new("GET /api/fleet")
            .call(Admin, "/api/fleet", 200)
            .save("view", "/device_views/0/id"),
    );
    let delete =
        |member: &str| json!({"action":"delete_device_view","member":member,"id":"{view}"});
    let route = probe(json!({"action":"delete_device_view","id":"x"}));
    let route = post(route, Admin, 403, delete("{member_viewer}"));
    let route = post(route, Admin, 200, delete("{member_admin}"));
    routes.push(post(route, Admin, 400, delete("{member_admin}")));

    let route = probe(json!({"action":"remove_logo"}));
    routes.push(post(route, Admin, 200, json!({"action":"remove_logo"})));
    let route = probe(json!({"action":"reset_disconnect_grace"}));
    routes.push(post(
        route,
        Admin,
        200,
        json!({"action":"reset_disconnect_grace"}),
    ));

    // An invitation that is withdrawn.
    let invite = |email: &str| json!({"action":"invite","role":"viewer","email":email});
    let route = post(account("invite"), Admin, 400, invite("admin@example.com"));
    let route = post(
        route,
        Admin,
        400,
        json!({"action":"invite","role":"viewer","email":"mail@example.com","email_link":true}),
    );
    routes.push(post(route, Admin, 200, invite("pending@example.com")));
    routes.push(get(Admin).save("invitation", "/invitations/0/id"));
    let route = post(
        none("revoke_invitation"),
        Admin,
        200,
        json!({"action":"revoke_invitation","id":"{invitation}"}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"revoke_invitation","id":"{invitation}"}),
    ));

    // Someone who joins, forgets their password, changes role and leaves.
    routes.push(
        post(account("invite"), Admin, 200, invite("temp@example.com"))
            .save("temp_secret", "/link#"),
    );
    let join = |password: &str| json!({"action":"accept","secret":"{temp_secret}","name":"Temp","password":password});
    let route = post(account("accept"), Nobody, 400, join("short"));
    routes.push(post(route, Nobody, 200, join(password)));
    routes.push(get(Admin).save("temp_id", "/members/4/id"));
    let reset = json!({"action":"reset","id":"{temp_id}"});
    let route = post(none("reset"), Admin, 200, reset.clone());
    let route = post(
        route,
        Admin,
        400,
        json!({"action":"reset","id":"{temp_id}","email_link":true}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"reset","id":"none"}),
    ));
    routes.push(get(Admin).save("reset_id", "/password_resets/0/id"));
    let route = post(
        none("revoke_reset"),
        Admin,
        200,
        json!({"action":"revoke_reset","id":"{reset_id}"}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"revoke_reset","id":"{reset_id}"}),
    ));
    routes.push(post(account("reset"), Admin, 200, reset).save("reset_secret", "/link#"));
    routes.push(post(
        account("accept"),
        Nobody,
        200,
        json!({"action":"accept","secret":"{reset_secret}","name":"Temp","password":other}),
    ));
    let role = |id: &str| json!({"action":"role","id":id,"role":"qa"});
    let route = probe(json!({"action":"role","id":"none","role":"viewer"}));
    let route = post(route, Admin, 200, role("{temp_id}"));
    routes.push(post(route, Admin, 400, role("{id_admin}")));
    let route = post(
        none("remove"),
        Admin,
        200,
        json!({"action":"remove","id":"{temp_id}"}),
    );
    routes.push(post(
        route,
        Admin,
        400,
        json!({"action":"remove","id":"{id_admin}"}),
    ));

    // Signing in and passwords.
    let sign_in =
        |email: &str, password: &str| json!({"action":"sign_in","email":email,"password":password});
    let mut route = probe(sign_in("not an address", "x"));
    route = post(
        route,
        Nobody,
        200,
        sign_in("developer@example.com", password),
    )
    .cookie(Developer);
    route = post(route, Nobody, 400, sign_in("not an address", password));
    route = post(route, Nobody, 401, sign_in("developer@example.com", other));
    for _ in 0..5 {
        route = post(route, Nobody, 401, sign_in("nobody@example.com", other));
    }
    routes.push(post(
        route,
        Nobody,
        429,
        sign_in("nobody@example.com", other),
    ));
    let change =
        |current: &str, new: &str| json!({"action":"password","current":current,"password":new});
    let route = probe(change(password, "short"));
    let route = post(route, Developer, 401, change(other, password));
    let route = post(route, Developer, 400, change(password, "short"));
    let route = post(route, Developer, 200, change(password, other)).cookie(Developer);
    routes.push(post(route, Developer, 200, change(other, password)).cookie(Developer));
    routes.push(get(Developer).save("member_developer", "/member_id"));
    routes.push(post(
        account("sign_in"),
        Nobody,
        200,
        sign_in("developer@example.com", password),
    ));
    let others = |current: &str| json!({"action":"sign_out_others","current":current});
    let route = probe(others(password));
    let route = post(route, Developer, 401, others(other));
    routes.push(post(route, Developer, 200, others(password)));
    // Another address, which an administrator agrees to: this hub sends no mail.
    let ask = |current: &str, email: &str| json!({"action":"change_email","current":current,"email":email});
    let route = probe(ask(password, "not an address"));
    let route = post(route, Qa, 400, ask(password, "not an address"));
    let route = post(route, Qa, 401, ask(other, "reviewer@example.com"));
    routes.push(post(route, Qa, 200, ask(password, "first@example.com")));
    routes.push(get(Qa));
    let cancel = json!({"action":"cancel_email_change"});
    let route = post(probe(cancel.clone()), Qa, 200, cancel.clone());
    routes.push(post(route, Qa, 400, cancel));
    let again = || {
        post(
            account("change_email"),
            Qa,
            200,
            ask(password, "reviewer@example.com"),
        )
    };
    for action in ["refuse_email_change", "approve_email_change"] {
        routes.push(again());
        routes.push(get(Admin).save("email_change", "/email_changes/0/id"));
        let settle = json!({"action":action,"id":"{email_change}"});
        let route = post(none(action), Admin, 200, settle.clone());
        routes.push(post(route, Admin, 400, settle));
    }
    routes.push(post(
        account("change_email"),
        Qa,
        429,
        ask(password, "third@example.com"),
    ));
    // `accounts/mail.rs` shows the 200, with a relay that takes the mail.
    let confirm = json!({"action":"confirm_email","secret":"wrong"});
    let route = probe(confirm.clone()).elsewhere(200);
    routes.push(post(route, Qa, 400, confirm));
    let route = probe(json!({"action":"profile","name":""}));
    let route = post(
        route,
        Developer,
        200,
        json!({"action":"profile","name":"Developer"}),
    );
    routes.push(post(
        route,
        Developer,
        400,
        json!({"action":"profile","name":""}),
    ));

    // Tokens of other roles, and revoking.
    let token = |days: Option<u32>, host: bool, write: bool| {
        let mut body =
            json!({"action":"token","name":"Script","host":host,"write":write,"devices":false});
        if let Some(days) = days {
            body["days"] = json!(days);
        }
        body
    };
    let route = post(
        account("token"),
        Developer,
        200,
        token(Some(30), false, false),
    );
    let route = post(route, Developer, 400, token(Some(9999), false, false));
    let route = post(route, Developer, 403, token(None, true, false));
    routes.push(post(route, Viewer, 403, token(None, false, true)));
    routes.push(get(Developer).save("script_token", "/tokens/1/id"));
    let route = post(
        none("revoke"),
        Developer,
        200,
        json!({"action":"revoke","id":"{script_token}"}),
    );
    routes.push(post(
        route,
        Developer,
        400,
        json!({"action":"revoke","id":"{script_token}"}),
    ));
    routes
}

/// Signing in a command line through the browser. The hub knows this computer as one address, so
/// the calls that use up what an address may do come last.
fn cli_logins() -> Vec<Route> {
    const START: &str = "/api/v1/cli/logins";
    const TOKEN: &str = "/api/v1/cli/logins/token";
    const PAGE: &str = "/api/account/cli-logins";
    let start = |route: Route, status: u16| {
        let route = route.call(Nobody, START, status);
        route.json(json!({"client":"tether-fleet on Linux"}))
    };
    let collect = |code: &str, status: u16| {
        let route = Route::new("POST /api/v1/cli/logins/token").call(Nobody, TOKEN, status);
        route.json(json!({"device_code":code}))
    };
    let decide = || Route::new("POST /api/account/cli-logins");
    let grant = |code: &str, kind: &str| json!({"action":"approve", "user_code":code, "kind":kind, "days":30, "name":"Laptop"});
    // `accounts/cli_logins.rs` shows the 409 of all three, with the setting off.
    let mut route = Route::new("POST /api/v1/cli/logins")
        .probe(START, json!({"client":5}))
        .open(400)
        .elsewhere(409)
        .call(Nobody, START, 400)
        .json(json!({"client":"two\nlines"}));
    route = start(route, 200)
        .save("cli_device", "/device_code")
        .save("cli_user", "/user_code");
    route = start(route, 200)
        .save("cli_device_refused", "/device_code")
        .save("cli_user_refused", "/user_code");
    let mut routes = vec![route];
    routes.push(
        collect("{cli_device}", 202)
            .probe(TOKEN, json!({"device_code":"unknown"}))
            .open(410)
            .elsewhere(409)
            .call(Nobody, TOKEN, 400)
            .json(json!({"device_code":"x".repeat(200)})),
    );
    routes.push(Route::new("GET /api/account/cli-logins").calls(
        &[Admin, Developer, Qa, Viewer],
        PAGE,
        200,
    ));
    let mut pooled = grant("{cli_user}", "device");
    pooled["pool"] = json!("mobile");
    let mut long = grant("{cli_user}", "view");
    long["days"] = json!(366);
    routes.push(
        decide()
            .elsewhere(409)
            .call(Viewer, PAGE, 200)
            .json(json!({"action":"look", "user_code":"{cli_user}"}))
            .call(Viewer, PAGE, 403)
            .json(grant("{cli_user}", "device"))
            .call(Qa, PAGE, 403)
            .json(pooled.clone())
            .call(Admin, PAGE, 400)
            .json(long)
            .call(Admin, PAGE, 200)
            .json(pooled)
            .call(Admin, PAGE, 404)
            .json(json!({"action":"look", "user_code":"{cli_user}"}))
            .call(Qa, PAGE, 200)
            .json(json!({"action":"deny", "user_code":"{cli_user_refused}"})),
    );
    routes.push(collect("{cli_device}", 200));
    routes.push(collect("{cli_device}", 410));
    routes.push(collect("{cli_device_refused}", 403));
    // The one above was the first wrong code of this minute from this address.
    let wrong = json!({"action":"look", "user_code":"BCDF-GHJK"});
    let mut route = decide();
    for who in [Admin, Developer, Qa, Viewer] {
        route = route.call(who, PAGE, 404).json(wrong.clone());
    }
    routes.push(route.call(Admin, PAGE, 429).json(wrong));
    // Both pairings of before are over, so eight more are open at once.
    let mut route = Route::new("POST /api/v1/cli/logins");
    for _ in 0..8 {
        route = start(route, 200);
    }
    routes.push(start(route, 429));
    routes
}

// MARK: Library

const READERS: [Who; 6] = [Admin, Developer, Qa, Viewer, ViewToken, WriteToken];

fn library() -> Vec<Route> {
    let app = |name: &str, key: &str, platform: &str| json!({"name":name,"bundle_id_key":key,"platform":platform});
    vec![
        Route::new("POST /api/v1/builds")
            .call(Admin, "/api/v1/builds", 400)
            .form("empty.txt", b"not an app".to_vec(), &[])
            // A link takes the place of a file; it never comes with one.
            .call(Admin, "/api/v1/builds", 400)
            .form("sample.apk", apk(), &[("url", "https://files.example.com/sample.apk")])
            .call(Admin, "/api/v1/builds", 201)
            .form(
                "sample.apk",
                apk(),
                &[("label", "Review me"), ("comment", "From CI"), ("version_name", "1.2"), ("build_number", "9"), ("status", "Backlog")],
            )
            .save("build", "/id")
            .save("app", "/app_id")
            .call(WriteToken, "/api/v1/builds", 201)
            .form("sample.apk", apk(), &[("app_id", "{app}")])
            .save("build_b", "/id"),
        Route::new("GET /api/v1/builds")
            .calls(&READERS, "/api/v1/builds", 200)
            .call(Admin, "/api/v1/builds?limit=1&page=1&app_id={app}&q=sample&platform=android&target=device&status=Backlog&sort=version_name&dir=asc", 200),
        Route::new("GET /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/999999", 404)
            .calls(&READERS, "/api/v1/builds/{build}", 200),
        // So that the comments below have an author with a picture.
        Route::new("PUT /api/v1/profile/picture")
            .call(Admin, "/api/v1/profile/picture", 200)
            .raw("image/png", png()),
        Route::new("POST /api/v1/comments")
            .call(Admin, "/api/v1/comments", 400)
            .json(json!({"build_id":"#{build}","body":""}))
            .call(Admin, "/api/v1/comments", 404)
            .json(json!({"build_id":999999,"body":"Nobody home"}))
            .call(Viewer, "/api/v1/comments", 201)
            .json(json!({"build_id":"#{build}","body":"Looks right to me"}))
            .save("comment", "/id")
            .call(WriteToken, "/api/v1/comments", 201)
            .json(json!({"build_id":"#{build}","body":"From the pipeline"}))
            .call(Admin, "/api/v1/comments", 201)
            .form("note.png", png(), &[("build_id", "{build}"), ("body", "Needs a look")])
            .save("comment_image", "/id")
            .call(Admin, "/api/v1/comments", 201)
            .form("note.jpg", jpeg(), &[("build_id", "{build}"), ("body", "A photo")])
            .save("comment_jpeg", "/id")
            .call(Admin, "/api/v1/comments", 201)
            .form("note.webp", webp(), &[("build_id", "{build}"), ("body", "A picture")])
            .save("comment_webp", "/id"),
        Route::new("GET /api/v1/comments")
            .call(Admin, "/api/v1/comments", 400)
            .calls(&READERS, "/api/v1/comments?build_id={build}", 200),
        Route::new("GET /api/v1/comments/:id/image")
            .call(Admin, "/api/v1/comments/999999/image", 404)
            .calls(&[Viewer, ViewToken], "/api/v1/comments/{comment_image}/image", 200)
            .call(Admin, "/api/v1/comments/{comment_jpeg}/image", 200)
            .call(Admin, "/api/v1/comments/{comment_webp}/image", 200),
        Route::new("POST /api/v1/recordings/upload")
            .call(Admin, "/api/v1/recordings/upload?buildId={build}", 400)
            .form("notes.txt", b"not a movie".to_vec(), &[])
            .call(Admin, "/api/v1/recordings/upload?buildId=999999", 404)
            .form("review.webm", b"\x1a\x45\xdf\xa3recording".to_vec(), &[])
            .call(Admin, "/api/v1/recordings/upload?buildId={build}&sessionId=none", 403)
            .form("review.webm", b"\x1a\x45\xdf\xa3recording".to_vec(), &[])
            .call(Qa, "/api/v1/recordings/upload?buildId={build}", 201)
            .form("review.webm", b"\x1a\x45\xdf\xa3recording".to_vec(), &[])
            .save("recording", "/id")
            .call(Qa, "/api/v1/recordings/upload?buildId={build}", 201)
            .form("review.mp4", mp4(), &[])
            .save("recording_mp4", "/id"),
        Route::new("GET /api/v1/recordings")
            .calls(&READERS, "/api/v1/recordings", 200)
            .call(Admin, "/api/v1/recordings?buildId={build}", 200),
        Route::new("GET /api/v1/recordings/:id")
            .call(Admin, "/api/v1/recordings/999999", 404)
            .calls(&[Viewer, ViewToken], "/api/v1/recordings/{recording}", 200)
            .call(Admin, "/api/v1/recordings/{recording_mp4}", 200),
        Route::new("GET /api/v1/builds/:id/preview")
            .call(Admin, "/api/v1/builds/999999/preview", 404)
            .calls(&[Viewer, ViewToken, Admin], "/api/v1/builds/{build}/preview", 200),
        Route::new("GET /api/v1/builds/:id/deletion-preview")
            .call(Admin, "/api/v1/builds/0/deletion-preview", 400)
            .call(Admin, "/api/v1/builds/999999/deletion-preview", 404)
            .calls(&[Admin, Developer, Qa], "/api/v1/builds/{build}/deletion-preview", 200),
        Route::new("PATCH /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/999999", 404)
            .json(json!({}))
            .call(Admin, "/api/v1/builds/{build}", 400)
            .json(json!({"status_label":"Almost"}))
            .call(Developer, "/api/v1/builds/{build}", 200)
            .json(json!({"version_name":"1.3","build_number":"10","version_label":"Candidate","status_label":"In Progress"})),
        Route::new("POST /api/v1/builds/:id/schedule-deletion")
            .call(Admin, "/api/v1/builds/999999/schedule-deletion", 404)
            .call(Admin, "/api/v1/builds/{build_b}/schedule-deletion", 200),
        Route::new("DELETE /api/v1/builds/:id/schedule-deletion")
            .call(Admin, "/api/v1/builds/999999/schedule-deletion", 404)
            .call(Admin, "/api/v1/builds/{build_b}/schedule-deletion", 200),
        Route::new("GET /api/v1/builds/:id/file")
            .call(Admin, "/api/v1/builds/999999/file", 404)
            .calls(&[Viewer, ViewToken, Admin], "/api/v1/builds/{build}/file", 200),
        Route::new("PATCH /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/{build}", 200)
            .json(json!({"status_label":"Done"})),
        Route::new("GET /api/v1/builds/:id/file")
            .call(Admin, "/api/v1/builds/{build}/file", 409),
        Route::new("PATCH /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/{build}", 200)
            .json(json!({"status_label":"In Progress","version_name":null}))
            .call(Admin, "/api/v1/builds/{build}", 200)
            .json(json!({"build_number":null,"version_label":null,"status_label":null})),
        Route::new("POST /api/v1/apps")
            .call(Admin, "/api/v1/apps", 400)
            .json(app("", "com.example.empty", "ios"))
            .call(Admin, "/api/v1/apps", 201)
            .json(app("Notes for iOS", "com.example.ios", "ios"))
            .save("ios_app", "/id")
            .call(Admin, "/api/v1/apps", 409)
            .json(app("Notes for iOS", "com.example.ios", "ios"))
            .call(Developer, "/api/v1/apps", 201)
            .json(app("Scratch", "com.example.scratch", "both"))
            .save("scratch_app", "/id")
            .call(WriteToken, "/api/v1/apps", 201)
            .json(app("From CI", "com.example.ci", "android")),
        Route::new("GET /api/v1/apps")
            .calls(&READERS, "/api/v1/apps", 200),
        Route::new("PATCH /api/v1/apps/:id")
            .call(Admin, "/api/v1/apps/999999", 404)
            .json(json!({"name":"Renamed"}))
            .call(Admin, "/api/v1/apps/{scratch_app}", 200)
            .json(json!({"name":"Scratch pad"})),
        Route::new("POST /api/v1/apps/:id/merge")
            .call(Admin, "/api/v1/apps/{ios_app}/merge", 400)
            .json(json!({"platform":"windows","fromAppId":"#{app}"}))
            .call(Admin, "/api/v1/apps/999999/merge", 404)
            .json(json!({"platform":"android","fromAppId":"#{app}"}))
            .call(Admin, "/api/v1/apps/{ios_app}/merge", 200)
            .json(json!({"platform":"android","fromAppId":"#{app}"})),
        Route::new("POST /api/v1/apps/:id/split")
            .call(Admin, "/api/v1/apps/{ios_app}/split", 400)
            .json(json!({"name":"Notes for Android","platform":"windows"}))
            .call(Admin, "/api/v1/apps/{ios_app}/split", 200)
            .json(json!({"name":"Notes for Android","platform":"android"}))
            .save("app", "/appId"),
        Route::new("POST /api/v1/apps")
            .call(Admin, "/api/v1/apps", 201)
            .json(app("Two platforms", "com.example.two", "ios"))
            .save("two_app", "/id")
            .call(Admin, "/api/v1/apps", 201)
            .json(app("Android half", "com.example.half", "android"))
            .save("half_app", "/id")
            .call(Admin, "/api/v1/apps", 201)
            .json(app("Receiver", "com.example.receiver", "ios"))
            .save("receiver_app", "/id"),
        Route::new("POST /api/v1/apps/:id/merge")
            .call(Admin, "/api/v1/apps/{two_app}/merge", 200)
            .json(json!({"platform":"android","fromAppId":"#{half_app}"}))
            .call(Admin, "/api/v1/apps/{receiver_app}/merge", 200)
            .json(json!({"platform":"android","fromAppId":"#{two_app}"}))
            .call(Admin, "/api/v1/apps/{receiver_app}/merge", 409)
            .json(json!({"platform":"ios","fromAppId":"#{two_app}"})),
        Route::new("DELETE /api/v1/apps/:id")
            .call(Admin, "/api/v1/apps/999999", 404)
            .call(Admin, "/api/v1/apps/{scratch_app}", 200)
            .call(Admin, "/api/v1/apps/{scratch_app}", 404),
        Route::new("DELETE /api/v1/comments/:id")
            .call(Qa, "/api/v1/comments/{comment}", 403)
            .call(Admin, "/api/v1/comments/999999", 404)
            .call(Viewer, "/api/v1/comments/{comment}", 200)
            .call(Viewer, "/api/v1/comments/{comment}", 404),
        Route::new("DELETE /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/999999", 404)
            .call(Admin, "/api/v1/builds/{build_b}", 200)
            .call(Admin, "/api/v1/builds/{build_b}", 404),
        Route::new("POST /api/v1/webhooks")
            .call(Admin, "/api/v1/webhooks", 400)
            .json(json!({"url":"https://hooks.example.com/unlisted"}))
            .call(Admin, "/api/v1/webhooks", 201)
            .json(json!({"url":"https://hooks.example.com/reviews","secret":"test-signing-key","enabled":true}))
            .save("hook", "/id")
            .call(Admin, "/api/v1/webhooks", 409)
            .json(json!({"url":"https://hooks.example.com/reviews"})),
        Route::new("GET /api/v1/webhooks")
            .calls(&[Admin, WriteToken], "/api/v1/webhooks", 200),
        Route::new("PATCH /api/v1/webhooks/:id")
            .call(Admin, "/api/v1/webhooks/999999", 404)
            .json(json!({"enabled":false}))
            .call(Admin, "/api/v1/webhooks/{hook}", 400)
            .json(json!({"url":"https://hooks.example.com/unlisted"}))
            .call(Admin, "/api/v1/webhooks/{hook}", 200)
            .json(json!({"url":"https://hooks.example.com/another","secret":null,"enabled":false})),
        Route::new("DELETE /api/v1/webhooks/:id")
            .call(Admin, "/api/v1/webhooks/999999", 404)
            .call(Admin, "/api/v1/webhooks/{hook}", 200)
            .call(Admin, "/api/v1/webhooks/{hook}", 404),
        Route::new("GET /api/v1/settings")
            .calls(&PEOPLE, "/api/v1/settings", 200),
        Route::new("PATCH /api/v1/settings")
            .call(Admin, "/api/v1/settings", 400)
            .json(json!({"video_pass_retention_days":9999}))
            .call(Admin, "/api/v1/settings", 400)
            .json(json!({"mystery":1}))
            .loose()
            .call(Admin, "/api/v1/settings", 200)
            .json(json!({"video_pass_retention_days":3,"video_storage_cap_mb":2048})),
    ]
}

// MARK: Runs

fn runs() -> Vec<Route> {
    let flow = |status: &str| {
        json!({
            "status": status, "durationMs": 1200, "sessionId": "session-a", "deviceId": "device-a",
            "deviceName": "Test iPhone", "platform": "ios",
            "steps": [
                {"index": 0, "name": "tap", "status": status, "durationMs": 80, "message": "Tapped Save", "reach": "hit", "reachNote": "Found by label", "effect": "changed"},
                {"index": 1, "name": "turn_off", "status": "passed", "durationMs": 500, "stateChange": "changed", "reach": "verified", "effect": "confirmed"}
            ]
        })
    };
    vec![
        Route::new("POST /api/v1/runs")
            .call(Admin, "/api/v1/runs", 400)
            .json(json!({"client": "ci", "flows": []}))
            .call(Admin, "/api/v1/runs", 400)
            .json(json!({"client": "ci", "flows": [{"name": "Login"}], "ci": {"jobUrl": "javascript:alert()"}}))
            .call(Admin, "/api/v1/runs", 404)
            .json(json!({"client": "ci", "flows": [{"name": "Login"}], "buildId": 999999}))
            .call(Admin, "/api/v1/runs", 400)
            .json(json!({"client": "ci", "flows": [{"name": "Login"}], "serviceTier": "slim"}))
            .call(Admin, "/api/v1/runs", 201)
            .json(json!({
                "client": "ci", "buildId": "#{build}", "heartbeat": true, "resetRequested": true,
                "ci": {"provider": "example-ci", "branch": "main", "commit": "0123abc", "jobUrl": "https://ci.example.com/jobs/7"},
                "serviceTier": {"name": "slim", "keep": ["siri", "push"]},
                "flows": [{"name": "Login", "file": "login.yaml"}, {"name": "Checkout"}, {"name": "Search"}, {"name": "Suite"}]
            }))
            .save("run", "/id")
            .call(WriteToken, "/api/v1/runs", 201)
            .json(json!({"client": "script", "deferredCases": true, "flows": [{"name": "External command"}]}))
            .save("run_b", "/id")
            .call(Qa, "/api/v1/runs", 201)
            .json(json!({"client": "other", "flows": [{"name": "Smoke"}, {"name": "Slow", "result": {"status": "skipped", "skipReason": "tag-filter", "durationMs": 0, "steps": []}}]}))
            .save("run_c", "/id"),
        Route::new("DELETE /api/v1/builds/:id")
            .call(Admin, "/api/v1/builds/{build}", 409),
        Route::new("POST /api/v1/runs/:id/heartbeat")
            .probe("/api/v1/runs/999999/heartbeat", json!({}))
            .call(Admin, "/api/v1/runs/{run}/heartbeat", 200)
            .call(Admin, "/api/v1/runs/{run}/heartbeat", 200)
            .call(Qa, "/api/v1/runs/{run_c}/heartbeat", 404),
        Route::new("POST /api/v1/runs/:id/device")
            .call(Admin, "/api/v1/runs/{run}/device", 200)
            .json(json!({"sessionId": "session-a", "deviceId": "device-a", "deviceName": "Test iPhone", "platform": "ios", "cold": true,
                "runReset": {"done": ["Cleared app data"], "failed": ["Reset keychain"]}}))
            .call(Admin, "/api/v1/runs/{run}/device", 200)
            .json(json!({"sessionId": "session-a", "watchId": "00000000-0000-0000-0000-000000000000"}))
            .call(WriteToken, "/api/v1/runs/{run_b}/device", 200)
            .json(json!({"sessionId": "session-a", "watchId": "00000000-0000-0000-0000-000000000000"})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/start")
            .probe("/api/v1/runs/999999/flows/0/start", json!({"sessionId": "probe"}))
            .call(Admin, "/api/v1/runs/{run}/flows/0/start", 400)
            .json(json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/9/start", 404)
            .json(json!({"sessionId": "session-a"}))
            .call(Admin, "/api/v1/runs/{run}/flows/0/start", 200)
            .json(json!({"sessionId": "session-a", "deviceId": "device-a", "deviceName": "Test iPhone", "platform": "ios"}))
            .call(Admin, "/api/v1/runs/{run}/flows/0/start", 200)
            .json(json!({"sessionId": "session-a"}))
            .call(WriteToken, "/api/v1/runs/{run_b}/flows/0/start", 200)
            .json(json!({"sessionId": "session-b", "deviceId": "device-b", "deviceName": "Test Pixel", "platform": "android"})),
        Route::new("POST /api/v1/runs/:id/flows/:idx")
            .probe("/api/v1/runs/999999/flows/0", json!({"status": "passed", "durationMs": 1, "steps": []}))
            .call(Admin, "/api/v1/runs/{run}/flows/0", 400)
            .json(json!({"status": "maybe", "durationMs": 1, "steps": []}))
            .loose()
            .call(Admin, "/api/v1/runs/{run}/flows/0", 200)
            .json(flow("passed"))
            .call(Admin, "/api/v1/runs/{run}/flows/1", 200)
            .json(json!({
                "status": "failed", "durationMs": 1200, "failureKind": "product", "failureMessage": "The Save button did not respond",
                "screenshotMissed": "not-taken", "videoPending": true,
                "sessionId": "session-a", "deviceId": "device-a", "deviceName": "Test iPhone", "platform": "ios",
                "attempts": [{"outcome": "product", "durationMs": 600, "steps": 1}, {"outcome": "passed", "durationMs": 600, "steps": 1}],
                "steps": [{
                    "index": 0, "name": "tap", "status": "failed", "durationMs": 80, "message": "Tapped Save", "reach": "hit",
                    "reachNote": "Found by label", "effect": "failed", "selectorPath": "/steps/0/tap",
                    "sourceSha256": "ab".repeat(32),
                    "suggestions": [{"yaml": "{\"id\":\"save\"}", "element": {"id": "save", "label": "Save", "role": "Button"}}],
                    "expectations": [{"group": "appear", "entry": 1, "before": false, "numeric": false, "line": 4, "expected": {"id": "state", "text": "Saved", "role": "text"}}],
                    "removeLines": [[4, 4]]
                }]
            }))
            .call(Admin, "/api/v1/runs/{run}/flows/2", 200)
            .json(json!({"status": "skipped", "skipReason": "dependency failed", "durationMs": 0, "steps": []}))
            .call(Admin, "/api/v1/runs/{run}/flows/3", 200)
            .json(json!({"status": "passed", "durationMs": 5000, "steps": [], "videoPending": true, "suiteRecording": true}))
            .call(Admin, "/api/v1/runs/{run}/flows/0", 200)
            .json(flow("passed"))
            .call(Admin, "/api/v1/runs/{run}/flows/0", 409)
            .json(json!({"status": "skipped", "durationMs": 0, "steps": []})),
        Route::new("POST /api/v1/runs/:id/cases")
            .probe("/api/v1/runs/999999/cases", json!({"flows": [{"name": "Case"}]}))
            .call(WriteToken, "/api/v1/runs/{run_b}/cases", 400)
            .json(json!({"flows": []}))
            .call(WriteToken, "/api/v1/runs/{run_b}/cases", 200)
            .json(json!({"flows": [{"name": "Open the app"}, {"name": "Sign in", "result": {"status": "passed", "durationMs": 900, "steps": []}}]}))
            .call(WriteToken, "/api/v1/runs/{run_b}/cases", 409)
            .json(json!({"flows": [{"name": "Open the app"}, {"name": "Sign in"}]})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/screenshot")
            .probe("/api/v1/runs/999999/flows/0/screenshot", json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/2/screenshot", 409)
            .raw("image/png", png())
            .call(Admin, "/api/v1/runs/{run}/flows/0/screenshot", 415)
            .raw("image/png", b"not an image".to_vec())
            .call(Admin, "/api/v1/runs/{run}/flows/0/screenshot", 200)
            .raw("image/png", png())
            .call(Admin, "/api/v1/runs/{run}/flows/0/screenshot", 200)
            .raw("image/png", png()),
        Route::new("GET /api/v1/runs/:id/flows/:idx/screenshot")
            .probe("/api/v1/runs/999999/flows/0/screenshot", json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/screenshot", 404)
            .calls(&READERS, "/api/v1/runs/{run}/flows/0/screenshot", 200),
        Route::new("POST /api/v1/runs/:id/flows/:idx/screenshot")
            .call(Admin, "/api/v1/runs/{run}/flows/1/screenshot", 200)
            .raw("image/jpeg", jpeg()),
        Route::new("GET /api/v1/runs/:id/flows/:idx/screenshot")
            .call(Admin, "/api/v1/runs/{run}/flows/1/screenshot", 200),
        Route::new("GET /api/v1/runs")
            .calls(&READERS, "/api/v1/runs", 200)
            .call(Admin, "/api/v1/runs?limit=1&ci=1&build={build}&status=running&flow=Log&failureKind=product&flowFailureKind=environment&flaky=0&hasSelectorPatch=0&context=ci", 200)
            .call(Admin, "/api/v1/runs?hasSelectorPatch=1", 200)
            .call(Admin, "/api/v1/runs?flaky=yes", 400)
            .loose()
            .call(Admin, "/api/v1/runs?before=3&after=1", 400),
        Route::new("GET /api/v1/runs/:id")
            .call(Admin, "/api/v1/runs/999999", 404)
            .calls(&READERS, "/api/v1/runs/{run}", 200),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/open")
            .probe("/api/v1/runs/999999/flows/0/video/open", json!({"formatVersion": 1}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/open", 400)
            .json(json!({"formatVersion": 2}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/open", 201)
            .json(json!({"formatVersion": 1, "notRecorded": null}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/open", 200)
            .json(json!({"formatVersion": 1})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq")
            .probe("/api/v1/runs/999999/flows/0/video/chunks/0", json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/chunks/0", 400)
            .raw("application/octet-stream", b"frame".to_vec())
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/chunks/0", 200)
            .full(507)
            .raw("application/octet-stream", b"frame".to_vec())
            .header("x-start-ms", "0")
            .header("x-keyframe", "1")
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/chunks/0", 200)
            .full(409)
            .raw("application/octet-stream", b"frame".to_vec())
            .header("x-start-ms", "0")
            .header("x-keyframe", "1")
            .disk(),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq")
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/chunks/1", 413)
            .raw("application/octet-stream", vec![0; 8 * 1024 * 1024 + 1])
            .header("x-start-ms", "40"),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/open")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video/open", 201)
            .json(json!({"formatVersion": 1})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/end")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video/end", 200)
            .json(json!({"reason": "done", "lastSeq": -1})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/open")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video/open", 409)
            .json(json!({"formatVersion": 1})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/end")
            .probe("/api/v1/runs/999999/flows/0/video/end", json!({"reason": "done", "lastSeq": 0}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/end", 400)
            .json(json!({"reason": "unknown", "lastSeq": 0}))
            .loose()
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/end", 200)
            .json(json!({"reason": "done", "lastSeq": 0}))
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/end", 200)
            .json(json!({"reason": "done", "lastSeq": 0})),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq")
            .call(Admin, "/api/v1/runs/{run}/flows/1/video/chunks/1", 409)
            .raw("application/octet-stream", b"frame".to_vec())
            .header("x-start-ms", "40"),
        Route::new("GET /api/v1/runs/:id/flows/:idx/video/index")
            .probe("/api/v1/runs/999999/flows/0/video/index", json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/0/video/index", 404)
            .calls(&READERS, "/api/v1/runs/{run}/flows/1/video/index", 200)
            .disk(),
        Route::new("GET /api/v1/runs/:id/flows/:idx/video")
            .probe("/api/v1/runs/999999/flows/0/video", json!({}))
            .call(Admin, "/api/v1/runs/{run}/flows/0/video", 404)
            .calls(&READERS, "/api/v1/runs/{run}/flows/1/video", 200)
            .call(Admin, "/api/v1/runs/{run}/flows/1/video", 206)
            .full(416)
            .header("range", "bytes=1-3")
            .call(Admin, "/api/v1/runs/{run}/flows/1/video", 416)
            .header("range", "bytes=99-120")
            .disk(),
        Route::new("POST /api/v1/runs/:id/finish")
            .probe("/api/v1/runs/999999/finish", json!({"status": "passed", "exitCode": 0}))
            .call(Admin, "/api/v1/runs/{run}/finish", 400)
            .json(json!({"status": "passed"}))
            .call(Admin, "/api/v1/runs/{run}/finish", 400)
            .json(json!({"status": "passed", "exitCode": 1}))
            .call(Admin, "/api/v1/runs/{run}/finish", 200)
            .json(json!({"status": "failed", "exitCode": 1, "failureKind": "product", "errorMessage": "One flow failed"}))
            .call(Admin, "/api/v1/runs/{run}/finish", 409)
            .json(json!({"status": "failed", "exitCode": 1}))
            .call(WriteToken, "/api/v1/runs/{run_b}/finish", 200)
            .json(json!({"status": "aborted", "exitCode": 130})),
        // No days of retention removes the video of a passed flow.
        Route::new("PATCH /api/v1/settings")
            .call(Admin, "/api/v1/settings", 200)
            .json(json!({"video_pass_retention_days": 0})),
        Route::new("GET /api/v1/runs/:id/flows/:idx/video")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video", 410),
        Route::new("GET /api/v1/runs/:id/flows/:idx/video/index")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video/index", 200),
        Route::new("POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq")
            .call(Admin, "/api/v1/runs/{run}/flows/3/video/chunks/0", 410)
            .raw("application/octet-stream", b"frame".to_vec())
            .header("x-start-ms", "0"),
    ]
}

// MARK: The sign-in proxy

fn sign_in_proxy() -> Vec<Route> {
    let path = "/api/account/sign-in-proxy";
    let header = super::proxy::HEADER;
    let password = PASSWORD;
    let link = |password: &str| json!({"action":"link","password":password});
    let change = Route::new("POST /api/account/sign-in-proxy")
        .probe(path, json!({"action":"sign_in"}))
        .call(Nobody, path, 200)
        .json(json!({"action":"sign_in"}))
        .call(Nobody, path, 200)
        .json(json!({"action":"sign_in"}))
        .header(header, "{proxy_expired}")
        .call(Nobody, path, 401)
        .json(link(password))
        .call(Admin, path, 400)
        .json(json!({"action":"link"}))
        .call(Admin, path, 400)
        .json(link(password))
        .call(Admin, path, 403)
        .json(link(password))
        .header(header, "{proxy_expired}")
        .call(Admin, path, 401)
        .json(link("not the password"))
        .header(header, "{proxy_token}");
    // Before the link, the administrator's own token needs one.
    let before = Route::new("GET /api/account")
        .call(Nobody, "/api/account?path=/dashboard", 200)
        .call(Nobody, "/api/account", 200)
        .header(header, "{proxy_token}");
    let linked = Route::new("POST /api/account/sign-in-proxy")
        .call(Admin, path, 200)
        .json(link(password))
        .header(header, "{proxy_token}")
        .call(Nobody, path, 200)
        .json(json!({"action":"sign_in"}))
        .header(header, "{proxy_token}");
    let through = Route::new("GET /api/account")
        .call(Nobody, "/api/account", 200)
        .header(header, "{proxy_token}")
        .call(Admin, "/api/account", 200);
    let unlinked = Route::new("POST /api/account/sign-in-proxy")
        .call(Admin, path, 200)
        .json(json!({"action":"unlink","password":password}));
    vec![change, before, linked, through, unlinked]
}
