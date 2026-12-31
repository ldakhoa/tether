//! `tether-fleet worker` end to end, with a scripted fake in place of `tether serve`. The fake
//! reserves a pool slot the way the real worker does (an occupancy marker tagged with its state,
//! slot and marker identities), writes JSON events and answers SIGUSR1 and SIGTERM.
#![cfg(target_os = "macos")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const SIMULATOR: &str =
    "com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3";
/// What the tests say is installed, so that they do not depend on the Mac that runs them.
const RUNTIMES: &str = r#"{"runtimes":[{"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-3",
    "isAvailable":true,"version":"26.3","buildversion":"23D1","supportedDeviceTypes":[
    {"name":"iPhone 17","identifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17"}]}]}"#;
const OCCUPIED: &str = ".tether-occupied";

const FAKE: &str = r#"#!/usr/bin/perl
use strict; use warnings; use Fcntl qw(:flock); use File::Basename qw(dirname);
$| = 1;
my $me = dirname($0);
my %o; my @a = @ARGV;
for (my $i = 0; $i < @a; $i++) {
  if ($a[$i] =~ /^--(state-dir|fleet-worker-pool|fleet-baseline|fleet-create|socket|hub|fleet-worker-idle|allow)$/) { $o{$1} = $a[++$i]; }
  elsif ($a[$i] eq '--fleet-worker-warm') { $o{warm} = 1; }
}
my ($slot) = $o{'state-dir'} =~ m{/slots/(\d+)/daemon$};
open(my $seen, '>', "$me/seen/$slot-$$") or die;
print $seen join("\n", @ARGV), "\n";
print $seen "token=", ($ENV{TETHER_HUB_TOKEN} // ''), "\n";
print $seen "env=", join(",", sort keys %ENV), "\n";
print $seen "machine=", ($ENV{TETHER_FLEET_WORKER_MACHINE} // ''), "\n";
print $seen "past=", ($ENV{TETHER_FLEET_WORKER_PAST} // ''), "\n";
print $seen "save=", ($ENV{TETHER_FLEET_WORKER_SAVE} // ''), "\n";
close $seen;
my $b = 'normal';
if (open(my $f, '<', "$me/behavior/$slot")) { $b = <$f>; chomp $b; }
exit 2 if $b eq 'fail';
open(my $st, '<', $o{'state-dir'}) or die;
flock($st, LOCK_EX | LOCK_NB) or exit 6;
my ($usr1, $term) = (0, 0);
sub signalled { open(my $s, '>>', "$me/signals/$slot-$$"); print $s "$_[0]\n"; close $s; }
$SIG{USR1} = sub { $usr1++; signalled('USR1') };
$SIG{TERM} = sub { $term++; signalled('TERM') };
sub emit { my ($e, %f) = @_; print STDERR "partial " if $b eq 'stderr'; my $s = qq({"event":"$e","message":"fake"); $s .= qq(,"$_":"$f{$_}") for sort keys %f; print "$s}\n"; }
emit('supervision', version => '1');
if ($b eq 'garbage') { print "not json\n"; print "x" x 70000, "\n"; print "[1,2]\n"; }
my $gen = sprintf("%08X-0000-4000-8000-%012X", $$, time);
if ($b eq 'linked_log') {
  my $folder = dirname($o{'state-dir'});
  link("$folder/current.log", "$folder/other.log") or die;
  emit('pool_reserved', worker_generation => $gen, pool_slot => 1);
  exit 0;
}
my ($n, $lock);
# A worker without a device goes as far with one as its order file says, and waits there.
my $order = "$me/order/$slot";
my %far = (reserve => 1, provision => 2, boot => 3, claim => 4, done => 5, cancel => 1, die => 2);
sub order { open(my $f, '<', $order) or return ''; my $w = <$f> // ''; chomp $w; return $w; }
if ($o{'fleet-create'}) {
  emit('started');
  emit('hub_connected');
  until (order()) {
    exit 0 unless -d $me;
    if ($usr1 || $term) { emit('slot_closed'); emit('stopped'); exit 0; }
    select(undef, undef, undef, 0.05);
  }
}
for my $i (1 .. 16) {
  my $p = "$o{'fleet-worker-pool'}/$i";
  next unless -d $p;
  next if -e "$p/.tether-on-demand" && $o{warm};
  my $android = ($o{'fleet-baseline'} // '') =~ /^pixel/;
  next if -e "$p/.tether-ios-only" && $android;
  next if -e "$p/.tether-android-only" && !$android;
  open(my $fh, '<', $p) or next;
  next unless flock($fh, LOCK_EX | LOCK_NB);
  next if -e "$p/.tether-occupied";
  ($n, $lock) = ($i, $fh); last;
}
exit 7 unless $n;
my $ps = "$o{'fleet-worker-pool'}/$n";
my $prep = "$ps/.tether-preparing-$gen";
mkdir($prep, 0700) or die;
my @s = stat($o{'state-dir'}); my @p = stat($ps); my @m = stat($prep);
system('/usr/bin/xattr', '-w', 'dev.tether.fleet.worker.v1', "$gen:$n:$s[0]:$s[1]:$p[0]:$p[1]:$m[0]:$m[1]", $prep) == 0 or die;
rename($prep, "$ps/.tether-occupied") or die;
emit('pool_reserved', worker_generation => $gen, pool_slot => $n);
exit 1 if $b eq 'exit_early';
my $dev = sprintf("00000000-0000-4000-8000-%012d", $$);
if ($o{'fleet-create'}) {
  my $at = 1;
  while (1) {
    exit 0 unless -d $me;
    my $w = order(); my $to = $far{$w} // 1;
    if ($at < 2 && $to >= 2) { $at = 2; emit('provisioned', worker_generation => $gen, pool_slot => $n, device => $dev); }
    if ($at < 3 && $to >= 3) { $at = 3; emit('warmed', worker_generation => $gen); }
    if ($at < 4 && $to >= 4) { $at = 4; emit('claimed', worker_generation => $gen); }
    if ($w eq 'die') { unlink $order; kill 'KILL', $$; }
    if ($w eq 'done' || $term) {
      unlink $order;
      emit('retiring', worker_generation => $gen);
      rmdir("$ps/.tether-occupied") or die;
      emit('retired', worker_generation => $gen); emit('stopped'); exit 0;
    }
    if ($w eq 'cancel') {
      unlink $order;
      emit('creation_failed', reason => 'cancelled');
      rmdir("$ps/.tether-occupied") or die;
      emit('slot_closed'); emit('stopped'); exit 0;
    }
    select(undef, undef, undef, 0.05);
  }
}
emit('provisioned', worker_generation => $gen, pool_slot => $n, device => $dev);
emit('started');
emit($b eq 'refused' ? 'hub_refused' : 'hub_connected');
# A process the worker started keeps the worker's locks open after the worker itself is gone.
if ($b eq 'orphan' && !fork()) {
  open(my $c, '>', "$me/seen/$slot-$$"); close $c;
  select(undef, undef, undef, 0.1) while -e "$me/hold";
  exit 0;
}
my $claimed = 0;
# The holder saves the device: the worker leaves its request once, and goes as far as told.
if ($b =~ /^save-(ready|accepted|failed)$/) {
  my $stage = $1; my $next = "$o{'state-dir'}/next";
  emit('claimed', worker_generation => $gen); $claimed = 1;
  my $why = $stage eq 'failed' ? ',"reason":"not_quiet"' : '';
  open(my $f, '>', $next) or die; chmod 0600, $next;
  print $f qq({"version":1,"name":"shop\@1","save":"5f2a","device":"$dev","generation":"$gen","stage":"$stage"$why});
  close $f; unlink "$me/behavior/$slot";
  rename($next, "$o{'state-dir'}/FleetSave.json") or die;
  exit 0 if $stage eq 'ready';
  kill 'KILL', $$ if $stage eq 'accepted';
  $term = 1;
}
if ($b eq 'claim') { select(undef, undef, undef, 0.5); emit('claimed', worker_generation => $gen); $claimed = 1; }
my $t0 = time;
while (1) {
  last if $term;
  exit 0 unless -d $me;
  if ($usr1 && !$claimed) { emit('worker_released', worker_generation => $gen); last; }
  if ($b eq 'sandbox' && order()) {
    my ($result, $when) = split /:/, order(); unlink $order;
    my @time = defined $when ? (reported_uptime_ns => $when) : ();
    if ($result eq 'fail') { emit('simulator_sandbox_failed', problem => 'sandbox_test_not_run', @time); }
    if ($result eq 'pass') { emit('simulator_sandbox_passed', device => $dev, @time); }
  }
  if ($b eq 'crash' && time - $t0 >= 1) { emit('worker_crashed', worker_generation => $gen); last; }
  select(undef, undef, undef, 0.1);
}
emit('retiring', worker_generation => $gen);
rmdir("$ps/.tether-occupied") or die;
emit('retired', worker_generation => $gen);
emit('stopped');
exit 0;
"#;

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    file: PathBuf,
    fake: PathBuf,
    supervisors: Vec<Child>,
}

fn private(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn tether_fleet(args: &[&str], file: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tether-fleet"));
    command
        .env_clear()
        .env("HOME", file.parent().unwrap())
        .env("TETHER_FLEET_TEST_PRESSURE", "1")
        .env(
            "TETHER_FLEET_TEST_RUNTIMES",
            file.with_file_name("runtimes.json"),
        )
        .arg("worker")
        .arg(args[0])
        .arg(file)
        .args(&args[1..]);
    command
}

impl World {
    fn new(total: u8, limits: Value, targets: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        private(&root);
        let fake = root.join("fake");
        for sub in ["seen", "behavior", "signals", "order"] {
            private(&fake.join(sub));
        }
        fs::write(fake.join("tether"), FAKE).unwrap();
        fs::set_permissions(fake.join("tether"), fs::Permissions::from_mode(0o700)).unwrap();
        let mut limits_all = json!({"total": total, "reserve_gb": 0, "ios_gb": 0.5, "android_gb": 0.5,
            "free_disk_gb": 4, "fill_delay": "0s", "drain_grace": "0s"});
        limits_all
            .as_object_mut()
            .unwrap()
            .extend(limits.as_object().unwrap().clone());
        let file = root.join("workers.json");
        let body = json!({"version": 1, "hub": "http://127.0.0.1:9", "pool": root.join("pool"),
            "state": root.join("state"), "tokens": root.join("tokens"), "daemon": fake.join("tether"),
            "limits": limits_all, "targets": targets});
        fs::write(&file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(root.join("runtimes.json"), RUNTIMES).unwrap();
        let world = Self {
            _dir: dir,
            root,
            file,
            fake,
            supervisors: Vec::new(),
        };
        let out = world.cli(&["setup"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let baseline = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
            .env_clear()
            .args(["baseline", "create"])
            .arg(world.root.join("pool"))
            .args(["phone@1", "--ios", SIMULATOR])
            .output()
            .unwrap();
        assert!(
            baseline.status.success(),
            "{}",
            String::from_utf8_lossy(&baseline.stderr)
        );
        for slot in 1..=total {
            let token = world.root.join("tokens").join(slot.to_string());
            fs::write(&token, format!("secret-token-{slot}\n")).unwrap();
            fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        }
        world
    }

    fn cli(&self, args: &[&str]) -> Command {
        tether_fleet(args, &self.file)
    }

    fn behave(&self, slot: u8, behavior: &str) {
        fs::write(self.fake.join("behavior").join(slot.to_string()), behavior).unwrap();
    }

    /// How far the worker on this slot goes with the device it was asked to make.
    fn order(&self, slot: u8, step: &str) {
        // Whole at once: the worker reads it at any moment.
        let next = self.fake.join("order.next");
        fs::write(&next, step).unwrap();
        fs::rename(next, self.fake.join("order").join(slot.to_string())).unwrap();
    }

    fn start(&mut self) -> usize {
        self.start_with(&[])
    }

    fn start_with(&mut self, env: &[(&str, &str)]) -> usize {
        let log = fs::File::create(
            self.root
                .join(format!("supervisor-{}.log", self.supervisors.len())),
        )
        .unwrap();
        let child = self
            .cli(&["run", "--json"])
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.supervisors.push(child);
        self.supervisors.len() - 1
    }

    fn signal(&self, index: usize, signal: &str) {
        let pid = self.supervisors[index].id().to_string();
        assert!(
            Command::new("/bin/kill")
                .args([signal, &pid])
                .status()
                .unwrap()
                .success()
        );
    }

    fn wait_exit(&mut self, index: usize, limit: Duration) -> Option<i32> {
        let began = Instant::now();
        while began.elapsed() < limit {
            if let Some(status) = self.supervisors[index].try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the supervisor did not exit");
    }

    fn status(&self) -> Value {
        let out = self.cli(&["status", "--json"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn wait(&self, what: &str, mut done: impl FnMut(&Value) -> bool) -> Value {
        let began = Instant::now();
        loop {
            let status = self.status();
            if done(&status) {
                return status;
            }
            assert!(
                began.elapsed() < Duration::from_secs(30),
                "waiting for {what}: {status:#}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Waits for something `status` does not show.
    fn wait_until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let began = Instant::now();
        while !done() {
            assert!(
                began.elapsed() < Duration::from_secs(30),
                "waiting for {what}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn states(status: &Value) -> Vec<String> {
        status["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["state"].as_str().unwrap().to_owned())
            .collect()
    }

    fn seen(&self) -> Vec<String> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.fake.join("seen")).unwrap() {
            all.push(fs::read_to_string(entry.unwrap().path()).unwrap());
        }
        all
    }

    fn markers(&self) -> usize {
        (1..=16)
            .filter(|n| {
                self.root
                    .join("pool")
                    .join(n.to_string())
                    .join(OCCUPIED)
                    .exists()
            })
            .count()
    }

    /// The events that wait in the pool for a worker with a link; no fake worker takes them.
    fn told(&self) -> Vec<Value> {
        let path = self.root.join("pool/.tether-events/events.json");
        let stored: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        stored["events"].as_array().unwrap().clone()
    }

    /// Every file the supervisor wrote: its own output, status, records and learned counts.
    fn supervisor_files(&self) -> String {
        let mut text = String::new();
        let mut stack = vec![self.root.join("state")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "json") {
                    text.push_str(&fs::read_to_string(&path).unwrap());
                }
            }
        }
        for index in 0..self.supervisors.len() {
            text.push_str(
                &fs::read_to_string(self.root.join(format!("supervisor-{index}.log")))
                    .unwrap_or_default(),
            );
        }
        text
    }
}

impl World {
    /// The process ids of the fake workers this test started, by slot, from the files they wrote.
    fn fakes(&self) -> Vec<(u8, i32)> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.fake.join("seen")).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if let Some((slot, pid)) = name.split_once('-') {
                all.push((slot.parse().unwrap(), pid.parse().unwrap()));
            }
        }
        all
    }

    /// True while that process number still runs this test's fake: an ended fake's number may
    /// belong to another process on this Mac by now.
    fn runs(&self, pid: i32) -> bool {
        let out = Command::new("/bin/ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let fake = self.fake.join("tether");
        String::from_utf8_lossy(&out.stdout).contains(fake.to_str().unwrap())
    }

    /// The signals the fake with this process number received, one per line.
    fn signals(&self, slot: u8, pid: i32) -> String {
        fs::read_to_string(self.fake.join("signals").join(format!("{slot}-{pid}")))
            .unwrap_or_default()
    }

    fn kill(&self, pid: i32, signal: &str) {
        if !self.runs(pid) {
            return;
        }
        let _ = Command::new("/bin/kill")
            .args([signal, &pid.to_string()])
            .stderr(Stdio::null())
            .status();
    }

    fn slot_record(&self, slot: u8) -> PathBuf {
        self.root
            .join("state")
            .join("slots")
            .join(slot.to_string())
            .join("slot.json")
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for child in &mut self.supervisors {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Stop the fake workers this test started, by their own process ids.
        for (_, pid) in self.fakes() {
            self.kill(pid, "-KILL");
        }
    }
}

#[test]
fn check_refuses_loose_unknown_and_oversized_files_and_never_prints_tokens() {
    let world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let out = world.cli(&["check"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Pin phone@1 as phone@1#"), "{text}");
    assert!(text.contains("Nothing was started"));
    assert!(!text.contains("secret-token"));
    assert!(world.seen().is_empty(), "check starts nothing");

    let missing = world.root.join("tokens").join("2");
    fs::remove_file(&missing).unwrap();
    let out = world.cli(&["check", "--json"]).output().unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(report["tokens"], 1);

    let original = fs::read(&world.file).unwrap();
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o644)).unwrap();
    let out = world.cli(&["check"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("mode 0600"));
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o600)).unwrap();

    let mut extra: Value = serde_json::from_slice(&original).unwrap();
    extra["surprise"] = json!(true);
    fs::write(&world.file, serde_json::to_vec(&extra).unwrap()).unwrap();
    let out = world.cli(&["check"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not valid"));

    fs::write(&world.file, vec![b' '; 65 * 1024]).unwrap();
    let out = world.cli(&["check"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("64 KiB"));
}

#[test]
fn setup_is_repeatable_and_keeps_existing_slot_restrictions() {
    let world = World::new(
        3,
        json!({"on_demand": 1}),
        json!([{"baseline": "phone@1", "ready": 1}]),
    );
    let pool = world.root.join("pool");
    assert!(pool.join("3").join(".tether-on-demand").is_dir());
    assert!(!pool.join("2").join(".tether-on-demand").exists());
    assert!(pool.join(".tether-warm-boots").join("1").is_dir());
    private(&pool.join("1").join(".tether-ios-only"));
    let out = world.cli(&["setup"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Nothing changed"));
    assert!(pool.join("1").join(".tether-ios-only").is_dir());
    // The pool's own boot limit wins over the file; check says when they differ.
    let out = world.cli(&["check"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("boot(s) at once"));
    private(&pool.join(".tether-warm-boots").join("2"));
    let out = world.cli(&["check"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("Warning: The pool allows 2 boot(s) at once, but limits.boots is 1.")
    );
}

#[test]
fn supervisor_fills_within_limits_and_drains_without_tokens_in_arguments_files_or_status() {
    let mut world = World::new(
        3,
        json!({"ios": 2}),
        json!([{"baseline": "phone@1", "ready": 3, "started": 1}]),
    );
    world.start();
    let status = world.wait("two devices", |s| {
        W::states(s).iter().filter(|s| *s == "ready").count() == 2
    });
    // The iOS limit holds the third back.
    assert_eq!(status["fill"]["waiting_for"], "limit_ios");
    assert_eq!(status["in_use"]["ios"], 2);
    let started = status["slots"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["started"] == true)
        .count();
    assert_eq!(started, 1, "one started device, the other ready on demand");

    for seen in world.seen() {
        let (args, rest) = seen.split_once("token=").unwrap();
        assert!(!args.contains("secret-token"), "token in arguments: {args}");
        assert!(
            rest.starts_with("secret-token-"),
            "token travels in the environment"
        );
        let env = rest.lines().find_map(|l| l.strip_prefix("env=")).unwrap();
        for name in env.split(',') {
            assert!(
                [
                    "HOME",
                    "PATH",
                    "TETHER_HUB_TOKEN",
                    "TMPDIR",
                    "USER",
                    "LOGNAME",
                    "LANG",
                    "DEVELOPER_DIR",
                    "ANDROID_HOME",
                    "ANDROID_SDK_ROOT",
                    "ANDROID_SDK_HOME",
                    "ANDROID_ADB_SERVER_PORT",
                    "SSL_CERT_FILE",
                    "SSL_CERT_DIR",
                    "TETHER_FLEET_WORKER_MACHINE"
                ]
                .contains(&name),
                "unexpected variable {name}"
            );
        }
    }

    // A loose workers file stops filling; making it private again resumes.
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o644)).unwrap();
    let log = world.root.join("supervisor-0.log");
    world.wait_until("the loose file reported", || {
        fs::read_to_string(&log).unwrap().contains("file_invalid")
    });
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o600)).unwrap();

    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let status = world.status();
    assert!(W::states(&status).iter().all(|s| s == "free"), "{status:#}");
    assert_eq!(world.markers(), 0);
    let files = world.supervisor_files();
    assert!(!files.contains("secret-token"));
    assert!(
        !files.contains(world.root.to_str().unwrap()),
        "no paths in supervisor files"
    );
}

type W = World;

#[test]
fn retiring_a_failed_worker_does_not_undo_another_slots_checked_boot() {
    let mut world = World::new(
        3,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 3, "started": 3}]),
    );
    world.behave(1, "sandbox");
    world.behave(2, "sandbox");
    world.behave(3, "sandbox");
    world.start();
    world.wait("three workers", |s| {
        W::states(s) == ["ready", "ready", "ready"]
    });
    world.order(1, "fail:10");
    world.wait("a warning before the worker exits", |s| {
        s["targets"][0]["sandbox_problem"] == "sandbox_test_not_run"
    });
    world.order(2, "pass:30");
    world.wait("a checked boot on the second slot", |s| {
        s["targets"][0]["sandbox_problem"] == Value::Null
            && s["slots"][0]["sandbox_problem"] == "sandbox_test_not_run"
    });
    // The third worker reported before the pass, but its line was read last.
    world.order(3, "fail:20");
    let status = world.wait("the late report on the third slot", |s| {
        s["slots"][2]["sandbox_problem"] == "sandbox_test_not_run"
    });
    assert_eq!(status["targets"][0]["sandbox_problem"], Value::Null);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let events = world.told();
    let notices: Vec<_> = events
        .iter()
        .filter_map(|event| event["event"].as_str())
        .filter(|kind| kind.starts_with("simulator_"))
        .collect();
    assert_eq!(notices, ["simulator_problem", "simulator_recovered"]);
}

#[test]
fn a_drain_lets_a_held_device_finish_first_and_a_second_signal_skips_nothing() {
    let mut world = World::new(
        2,
        json!({"drain_grace": "8s"}),
        json!([{"baseline": "phone@1", "ready": 2, "started": 2}]),
    );
    world.behave(1, "claim");
    world.start();
    world.wait("one held and one ready", |s| {
        let states = W::states(s);
        states.contains(&"held".to_owned()) && states.contains(&"ready".to_owned())
    });
    world.signal(0, "-TERM");
    std::thread::sleep(Duration::from_millis(1500));
    world.signal(0, "-TERM");
    // The unused device is given back while the holder keeps its own for the grace time.
    world.wait("the unused device given back", |s| {
        W::states(s) == ["held", "free"]
    });
    assert_eq!(world.wait_exit(0, Duration::from_secs(60)), Some(0));
    assert!(W::states(&world.status()).iter().all(|s| s == "free"));
    assert_eq!(world.markers(), 0);
    let log = fs::read_to_string(world.root.join("supervisor-0.log")).unwrap();
    assert!(log.contains("Already draining"));
}

#[test]
fn a_restarted_supervisor_follows_a_worker_that_holds_a_device() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.start();
    world.wait("held", |s| W::states(s) == ["held"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    assert_eq!(
        W::states(&world.status()),
        ["unknown"],
        "nobody watches it now"
    );
    world.start();
    let status = world.wait("followed", |s| {
        s["running"] == true && W::states(s) == ["held"]
    });
    assert_eq!(status["targets"][0]["held"], 1);
    assert_eq!(status["targets"][0]["free"], 0);
    world.wait_until("the event", || {
        fs::read_to_string(world.root.join("supervisor-1.log"))
            .unwrap()
            .contains("following")
    });
    world.signal(1, "-TERM");
    assert_eq!(world.wait_exit(1, Duration::from_secs(30)), Some(0));
    assert_eq!(W::states(&world.status()), ["free"]);
    assert_eq!(world.markers(), 0);
}

#[test]
fn a_request_to_save_a_device_ends_once_however_its_worker_ended() {
    // The fake makes no device, so nothing can be sealed: what is checked is that the end is told
    // once and that the slot is free again without a person.
    for (behavior, reason) in [
        ("save-ready", "mismatch"),
        ("save-accepted", "interrupted"),
        ("save-failed", "not_quiet"),
    ] {
        let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
        let mut file: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
        file["save"] = json!(["shop", "qa-*"]);
        fs::write(&world.file, serde_json::to_vec(&file).unwrap()).unwrap();
        world.behave(1, behavior);
        world.start();
        // The first worker saves; the second one waits for a booking.
        world.wait("the next worker", |s| {
            world.seen().len() == 2 && W::states(s) == ["ready"]
        });
        assert!(world.seen()[0].contains("save=shop,qa-*"));
        let told = world
            .told()
            .into_iter()
            .filter(|event| event["event"] == "baseline_save_ended")
            .collect::<Vec<_>>();
        assert_eq!(told.len(), 1, "{behavior}");
        assert_eq!(told[0]["reason"], reason, "{behavior}");
        assert_eq!(told[0]["more"]["save"], "5f2a");
        assert_eq!(told[0]["more"]["baseline"], "shop@1");
        assert!(told[0]["more"].get("digest").is_none());
        let state = world.root.join("state/slots/1/daemon");
        for name in ["FleetSave.json", "FleetSave.taken.json"] {
            assert!(!state.join(name).exists(), "{behavior}: {name}");
        }
        assert!(!world.root.join("pool/.tether-images/shop@1").exists());
        assert_eq!(world.markers(), 1, "the one of the second worker");
        world.signal(0, "-TERM");
        assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    }
}

#[test]
fn a_request_that_empty_left_behind_is_never_carried_out_later() {
    let mut world = World::new(
        1,
        json!({"drain_grace": "10m"}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.start();
    world.wait("held", |s| W::states(s) == ["held"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    // An `empty --apply` that ended before any supervisor read its request.
    private(&world.root.join("pool").join(".tether-drain"));
    let request = world.root.join("state").join("empty-request.json");
    let write = |body: String| {
        fs::write(&request, body).unwrap();
        fs::set_permissions(&request, fs::Permissions::from_mode(0o600)).unwrap();
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
    };
    write(format!(
        r#"{{"version":1,"platform":null,"written":{}}}"#,
        now()
    ));
    world.start();
    world.wait("followed", |s| {
        s["running"] == true && W::states(s) == ["held"]
    });
    assert!(!request.exists(), "the new supervisor removes it at start");
    // An old request, and one that cannot be read, are reported and ignored.
    write(r#"{"version":1,"platform":null,"written":1}"#.into());
    world.wait("old request read", |_| !request.exists());
    write("not json".into());
    world.wait("bad request read", |_| !request.exists());
    let log = || fs::read_to_string(world.root.join("supervisor-1.log")).unwrap();
    world.wait_until("both requests reported", || {
        ["empty_request_ignored", "empty_request_unreadable"]
            .iter()
            .all(|event| log().contains(event))
    });
    std::thread::sleep(Duration::from_millis(1500));
    let status = world.status();
    assert_eq!(W::states(&status), ["held"], "the lease goes on");
    let log = log();
    assert!(!log.contains("\"emptying\""), "{log}");
}

#[test]
fn two_supervisors_cannot_share_a_pool() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.start();
    world.wait("ready", |s| W::states(s) == ["ready"]);
    let out = world.cli(&["run"]).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Another supervisor"));
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
}

/// One target whose workers wait without a device, on `slots` slots.
fn phones(slots: u8) -> Value {
    json!([{"create": {"platform": "ios", "models": ["apple/iphone-17*"], "os": ["26.*"]},
        "slots": slots}])
}

#[test]
fn an_open_slot_makes_one_device_for_one_booking_and_opens_again() {
    let mut world = World::new(2, json!({}), phones(1));
    let check = world.cli(&["check", "--json"]).output().unwrap();
    let check: Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(check["valid"], true, "{check:#}");
    assert_eq!(check["warnings"], json!([]), "{check:#}");
    world.start();
    let status = world.wait("an open slot", |s| {
        W::states(s).contains(&"open".to_owned()) && s["targets"][0]["bookable"] == 1
    });
    let slot = W::states(&status).iter().position(|s| s == "open").unwrap() as u8 + 1;
    let state = |status: &Value| W::states(status)[usize::from(slot) - 1].clone();
    assert_eq!(world.markers(), 0, "nothing is made before a booking");
    let started = world.seen();
    assert_eq!(started.len(), 1);
    assert!(started[0].contains("--fleet-create\n{\"platform\":\"ios\""));
    assert!(
        !started[0].contains("--fleet-baseline") && !started[0].contains("--fleet-worker-warm")
    );
    for (step, shown) in [
        ("reserve", "provisioning"),
        ("provision", "starting"),
        ("boot", "starting"),
        ("claim", "held"),
    ] {
        world.order(slot, step);
        let status = world.wait(step, |s| state(s) == shown);
        assert_eq!(status["targets"][0]["open"], 0, "{step}");
        assert_eq!(status["targets"][0]["bookable"], 0, "{step}");
        assert_eq!(world.markers(), 1, "{step}");
    }
    // The target has one slot, so its use makes no second worker.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(world.seen().len(), 1);
    world.order(slot, "done");
    world.wait("a new worker", |s| {
        s["targets"][0]["open"] == 1 && world.seen().len() == 2
    });
    assert_eq!(world.markers(), 0);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    assert!(W::states(&world.status()).iter().all(|s| s == "free"));
}

#[test]
fn a_cancelled_creation_gives_its_place_back_and_a_killed_one_is_parked() {
    let mut world = World::new(1, json!({}), phones(1));
    world.start();
    world.wait("open", |s| W::states(s) == ["open"]);
    world.order(1, "reserve");
    world.wait("reserved", |s| W::states(s) == ["provisioning"]);
    world.order(1, "cancel");
    let status = world.wait("open again", |s| {
        W::states(s) == ["open"] && world.seen().len() == 2
    });
    assert_eq!(status["targets"][0]["failures"], 0);
    assert_eq!(world.markers(), 0);
    // The daemon dies while its device exists: nobody may use the slot until that is settled.
    world.order(1, "die");
    let status = world.wait("parked", |s| W::states(s) == ["parked"]);
    assert_eq!(status["slots"][0]["reason"], "occupancy_record_left");
    assert_eq!(world.markers(), 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(world.seen().len(), 2);
}

#[test]
fn a_restarted_supervisor_follows_an_open_slot_and_the_device_it_makes() {
    let mut world = World::new(1, json!({}), phones(1));
    world.start();
    world.wait("open", |s| W::states(s) == ["open"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    world.order(1, "boot");
    world.start();
    world.wait("followed", |s| {
        s["running"] == true && W::states(s) == ["starting"]
    });
    world.order(1, "claim");
    world.wait("held", |s| W::states(s) == ["held"]);
    world.order(1, "done");
    world.wait("open again", |s| {
        W::states(s) == ["open"] && world.seen().len() == 2
    });
    assert_eq!(world.markers(), 0);
}

#[test]
fn an_untrusted_final_log_cannot_turn_a_clean_exit_into_a_free_slot() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.behave(1, "linked_log");
    world.start();
    let result = world.wait("worker exit", |status| {
        world.root.join("state/slots/1/other.log").exists()
            && matches!(
                status["slots"][0]["reason"].as_str(),
                Some("cleanup_unconfirmed" | "stopped_before_reserving" | "start_failed")
            )
    });
    assert_eq!(W::states(&result), ["parked"]);
    assert_eq!(result["slots"][0]["reason"], "cleanup_unconfirmed");
    assert_eq!(world.markers(), 0);
    assert_eq!(world.seen().len(), 1);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(13));
}

#[test]
fn a_worker_that_exits_without_retiring_parks_its_slot_until_recover_frees_it() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.behave(1, "exit_early");
    world.start();
    let status = world.wait("parked", |s| W::states(s) == ["parked"]);
    assert_eq!(status["slots"][0]["reason"], "occupancy_record_left");
    assert_eq!(status["targets"][0]["failures"], 1);
    // A parked slot is never reused: the supervisor has no slot to fill.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(world.seen().len(), 1);
    world.signal(0, "-TERM");
    assert_eq!(
        world.wait_exit(0, Duration::from_secs(30)),
        Some(13),
        "drained with a parked slot"
    );

    let report = world.cli(&["recover", "1"]).output().unwrap();
    let text = String::from_utf8_lossy(&report.stdout);
    assert!(
        text.contains("pool slot 1") && text.contains("--apply"),
        "{text}"
    );
    assert_eq!(world.markers(), 1, "a report changes nothing");
    let applied = world.cli(&["recover", "1", "--apply"]).output().unwrap();
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert_eq!(world.markers(), 0);
    assert_eq!(W::states(&world.status()), ["free"]);
    let again = world.cli(&["recover", "1", "--apply"]).output().unwrap();
    assert!(String::from_utf8_lossy(&again.stderr).contains("not parked"));
}

/// `doctor workers --json`: the exit status and each check's name and message.
fn doctor(world: &World) -> (Option<i32>, Vec<(String, String, String)>) {
    let out = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .args(["doctor", "workers", "--json"])
        .arg(&world.file)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
        panic!("{}", String::from_utf8_lossy(&out.stderr));
    });
    assert_eq!(report["ok"], out.status.success(), "{report:#}");
    let text = |check: &Value, key: &str| check[key].as_str().unwrap().to_owned();
    let checks = report["common"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| {
            (
                text(check, "id"),
                text(check, "status"),
                text(check, "message"),
            )
        })
        .collect();
    (out.status.code(), checks)
}

#[test]
fn doctor_workers_names_the_command_that_recovers_a_parked_slot_beside_the_supervisor() {
    let mut world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 2}]));
    let (code, checks) = doctor(&world);
    assert_eq!(code, Some(0), "a pool that was only set up: {checks:?}");
    world.behave(2, "exit_early");
    world.start();
    world.wait("one ready and one parked", |s| {
        W::states(s) == ["ready", "parked"]
    });
    // The fake makes no simulator, so its record names a device that is not there.
    let (code, checks) = doctor(&world);
    assert_eq!(code, Some(1));
    let of = |checks: &[(String, String, String)], id: &str| {
        checks
            .iter()
            .filter(|check| check.0 == id)
            .map(|check| check.2.clone())
            .collect::<Vec<_>>()
    };
    let missing = of(&checks, "slot_without_device");
    assert!(
        missing.len() == 1 && missing[0].contains("Slot 1 is ready"),
        "{checks:?}"
    );
    let parked = of(&checks, "slot_parked");
    let command = format!("worker recover {} 2", world.file.display());
    assert!(
        parked.len() == 1
            && parked[0].contains("(occupancy_record_left)")
            && parked[0].ends_with(&command),
        "{checks:?}"
    );
    assert_eq!(world.markers(), 2, "a check changes nothing");

    // With the device where its worker makes it, the busy slot fits its record.
    let device = record(&world, 1)["device"].as_str().unwrap().to_owned();
    let set = world.root.join("state/slots/1/daemon/FleetDevices");
    private(&set);
    private(&set.join(device));
    let (_, checks) = doctor(&world);
    assert!(of(&checks, "slot_without_device").is_empty(), "{checks:?}");
    assert_eq!(of(&checks, "slot_parked").len(), 1);
}

#[test]
fn garbage_and_oversized_lines_are_counted_and_ignored() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.behave(1, "garbage");
    world.start();
    let status = world.wait("ready", |s| W::states(s) == ["ready"]);
    assert_eq!(status["slots"][0]["garbage_lines"], 3);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
}

#[test]
fn a_device_whose_worker_the_hub_refused_is_shown_as_not_bookable() {
    let mut world = World::new(
        2,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 2, "started": 2}]),
    );
    world.behave(1, "refused");
    world.start();
    let status = world.wait("both started and heard from the hub", |s| {
        W::states(s) == ["ready", "ready"]
            && s["slots"][0]["hub"].is_string()
            && s["slots"][1]["hub"].is_string()
    });
    assert_eq!(status["slots"][0]["hub"], "refused", "{status:#}");
    assert_eq!(status["slots"][0]["bookable"], false);
    assert_eq!(status["slots"][1]["hub"], "connected");
    assert_eq!(status["slots"][1]["bookable"], true);
    assert_eq!(status["targets"][0]["bookable"], 1);
    let text = world.cli(&["status"]).output().unwrap();
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(
        text.contains("not bookable: the hub refused its worker"),
        "{text}"
    );
    assert!(text.contains("(1 not bookable through the hub)"), "{text}");
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let log = world.supervisor_files();
    assert!(log.contains(r#""event":"hub_refused""#), "{log}");
}

#[test]
fn a_damaged_slot_record_parks_that_slot_alone() {
    let mut world = World::new(
        2,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    private(world.slot_record(2).parent().unwrap());
    fs::write(world.slot_record(2), b"{ damaged").unwrap();
    fs::set_permissions(world.slot_record(2), fs::Permissions::from_mode(0o600)).unwrap();
    let status = world.status();
    assert_eq!(status["slots"][1]["state"], "parked", "{status:#}");
    assert_eq!(status["slots"][1]["reason"], "record_damaged");
    let text = world.cli(&["status"]).output().unwrap();
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("Slot 2: parked (record_damaged)"), "{text}");
    world.start();
    world.wait("slot 1 ready beside the parked slot", |s| {
        W::states(s) == ["ready", "parked"]
    });
    assert_eq!(
        fs::read(world.slot_record(2)).unwrap(),
        b"{ damaged",
        "left for inspection"
    );
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(13));
    assert!(world.supervisor_files().contains("record is damaged"));
}

#[test]
fn a_slot_above_a_lowered_total_is_named_and_can_still_be_recovered() {
    let mut world = World::new(
        2,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 2, "started": 2}]),
    );
    world.behave(1, "claim");
    world.behave(2, "claim");
    world.start();
    world.wait("both held", |s| W::states(s) == ["held", "held"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    for (slot, pid) in world.fakes() {
        if slot == 2 {
            world.kill(pid, "-KILL");
        }
    }
    let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
    body["limits"]["total"] = json!(1);
    body["targets"][0]["ready"] = json!(1);
    body["targets"][0]["started"] = json!(1);
    fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();

    let check = world.cli(&["check"]).output().unwrap();
    let text = String::from_utf8_lossy(&check.stdout);
    assert!(text.contains("Slot(s) 2 are above limits.total"), "{text}");
    world.start();
    let began = Instant::now();
    while !world
        .supervisor_files()
        .contains(r#""event":"slots_beyond_total""#)
    {
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "no warning from run"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    world.signal(1, "-TERM");
    world.wait_exit(1, Duration::from_secs(30));

    let refused = world.cli(&["recover", "3"]).output().unwrap();
    assert!(!refused.status.success());
    let began = Instant::now();
    loop {
        let out = world.cli(&["recover", "2", "--apply"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            assert!(text.contains("Recovered slot 2"), "{text}");
            break;
        }
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let check = world.cli(&["check"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&check.stdout).contains("above limits.total"));
}

#[test]
fn a_started_device_that_crashes_is_replaced_only_after_a_delay() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "crash");
    world.start();
    let status = world.wait("crash noticed", |s| s["targets"][0]["failures"] == 1);
    assert!(status["targets"][0]["retry_after"].is_u64(), "{status:#}");
    assert_eq!(status["slots"][0]["reason"], "retired");
    let count = world.seen().len();
    world.wait("the delay holding the replacement back", |s| {
        s["fill"]["waiting_for"] == "backoff" && s["fill"]["next"] == s["targets"][0]["retry_after"]
    });
    assert_eq!(world.seen().len(), count, "no replacement during the delay");
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
}

#[test]
fn empty_ends_leases_of_workers_left_running_and_frees_their_slots() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.start();
    world.wait("held", |s| W::states(s) == ["held"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    let report = world.cli(&["empty"]).output().unwrap();
    let text = String::from_utf8_lossy(&report.stdout);
    assert!(text.contains("holds a device lease for phone@1"), "{text}");
    assert_eq!(world.markers(), 1);
    let applied = world.cli(&["empty", "--apply"]).output().unwrap();
    let text = String::from_utf8_lossy(&applied.stdout);
    assert!(applied.status.success(), "{text}");
    assert_eq!(world.markers(), 0);
    assert_eq!(W::states(&world.status()), ["free"]);
    assert!(world.root.join("pool").join(".tether-drain").is_dir());
}

#[test]
fn one_parked_slot_is_recovered_beside_the_running_supervisor_and_the_lease_goes_on() {
    let mut world = World::new(
        2,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.behave(2, "exit_early");
    world.start();
    world.wait("one held, one parked", |s| {
        W::states(s) == ["held", "parked"]
    });
    let holder = world
        .fakes()
        .into_iter()
        .find(|(slot, _)| *slot == 1)
        .unwrap()
        .1;
    world.behave(2, "normal");
    let applied = world.cli(&["recover", "2", "--apply"]).output().unwrap();
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    // The supervisor takes the slot back and fills it after the failure's delay.
    let status = world.wait("slot 2 filled again", |s| W::states(s) == ["held", "ready"]);
    assert_eq!(status["running"], true);
    assert!(
        world
            .fakes()
            .iter()
            .any(|(slot, pid)| *slot == 1 && *pid == holder),
        "the lease on slot 1 went on with the same worker"
    );
    assert_eq!(
        world.fakes().iter().filter(|(slot, _)| *slot == 1).count(),
        1
    );
    let log = fs::read_to_string(world.root.join("supervisor-0.log")).unwrap();
    assert!(log.contains("slot_returned"), "{log}");
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    assert_eq!(world.markers(), 0);
}

#[test]
fn empty_beside_the_running_supervisor_ends_leases_now_and_keeps_the_pool_closed() {
    let mut world = World::new(
        1,
        json!({"drain_grace": "10m"}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.start();
    world.wait("held", |s| W::states(s) == ["held"]);
    // The report works while the supervisor runs.
    let report = world.cli(&["empty"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&report.stdout).contains("holds a device lease"),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let applied = world.cli(&["empty", "--apply"]).output().unwrap();
    let text = String::from_utf8_lossy(&applied.stdout);
    assert!(applied.status.success(), "{text}");
    assert!(text.contains("Asked the running supervisor"), "{text}");
    assert_eq!(world.markers(), 0);
    // The pool stays closed: the supervisor runs on and offers nothing.
    std::thread::sleep(Duration::from_millis(1500));
    let status = world.status();
    assert_eq!(status["running"], true);
    assert_eq!(W::states(&status), ["free"]);
    assert_eq!(status["fill"]["waiting_for"], "pool_draining");
    // Opening the pool again fills it.
    let resume = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .args(["pool", "resume"])
        .arg(world.root.join("pool"))
        .output()
        .unwrap();
    assert!(
        resume.status.success(),
        "{}",
        String::from_utf8_lossy(&resume.stderr)
    );
    world.behave(1, "normal");
    world.wait("filled again", |s| W::states(s) == ["ready"]);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
}

/// A pool whose two devices, one of each platform, are both leased.
struct HeldPair {
    world: World,
    ios: u8,
    android: u8,
    /// The Android worker's process and its slot record while both leases ran.
    android_pid: i32,
    android_record: Value,
}

impl HeldPair {
    fn new() -> Self {
        let mut world = World::new(
            2,
            json!({"ios": 1, "android": 1, "drain_grace": "10m"}),
            json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
        );
        let baseline = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
            .env_clear()
            .args(["baseline", "create"])
            .arg(world.root.join("pool"))
            .args([
                "pixel@1",
                "--android",
                "phone@system-images/android-35/google_apis/arm64-v8a/",
            ])
            .output()
            .unwrap();
        assert!(
            baseline.status.success(),
            "{}",
            String::from_utf8_lossy(&baseline.stderr)
        );
        let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
        body["targets"] = json!([{"baseline": "phone@1", "ready": 1, "started": 1},
            {"baseline": "pixel@1", "ready": 1, "started": 1}]);
        fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
        world.behave(1, "claim");
        world.behave(2, "claim");
        world.start();
        let status = world.wait("both held", |s| W::states(s) == ["held", "held"]);
        let slot_of = |platform: &str| {
            let slots = status["slots"].as_array().unwrap();
            1 + slots
                .iter()
                .position(|s| s["platform"] == platform)
                .unwrap() as u8
        };
        let (ios, android) = (slot_of("ios"), slot_of("android"));
        let android_record = record(&world, android);
        assert_eq!(android_record["state"], "held");
        let android_pid = android_record["pid"].as_i64().unwrap() as i32;
        Self {
            world,
            ios,
            android,
            android_pid,
            android_record,
        }
    }

    /// Empties the iOS half and checks that the Android half never noticed.
    fn empty_ios(&self) -> String {
        let world = &self.world;
        let ios_pid = record(world, self.ios)["pid"].as_i64().unwrap() as i32;
        let report = world.cli(&["empty", "--platform", "ios"]).output().unwrap();
        let text = String::from_utf8_lossy(&report.stdout);
        assert!(text.contains("holds a device lease for phone@1"), "{text}");
        assert!(!text.contains("pixel@1"), "{text}");
        assert!(world.runs(ios_pid), "a report ends nothing");

        let applied = world
            .cli(&["empty", "--platform", "ios", "--apply"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&applied.stdout).into_owned();
        assert!(applied.status.success(), "{text}");
        assert!(
            text.contains(&format!("Slot {} retired its device.", self.ios)),
            "{text}"
        );
        assert!(!text.contains(&format!("Slot {} ", self.android)), "{text}");
        assert_eq!(record(world, self.ios)["state"], "free");
        assert!(world.signals(self.ios, ios_pid).contains("TERM"));
        assert!(!world.runs(ios_pid));

        // Long enough for a supervisor to act on the other slot, if it were going to.
        std::thread::sleep(Duration::from_millis(1500));
        assert!(world.runs(self.android_pid), "the Android lease goes on");
        assert_eq!(world.signals(self.android, self.android_pid), "");
        assert_eq!(record(world, self.android), self.android_record);
        assert_eq!(world.markers(), 1);
        assert_eq!(world.fakes().len(), 2, "nothing new started");
        assert!(world.root.join("pool").join(".tether-drain").is_dir());
        text
    }
}

fn record(world: &World, slot: u8) -> Value {
    serde_json::from_slice(&fs::read(world.slot_record(slot)).unwrap()).unwrap()
}

#[test]
fn emptying_one_platform_beside_the_running_supervisor_leaves_the_other_platforms_lease() {
    let pair = HeldPair::new();
    let text = pair.empty_ios();
    assert!(text.contains("Asked the running supervisor"), "{text}");
    let status = pair.world.status();
    assert_eq!(status["running"], true);
    assert_eq!(status["slots"][pair.android as usize - 1]["state"], "held");
    assert_eq!(status["fill"]["waiting_for"], "pool_draining");
}

#[test]
fn emptying_one_platform_without_a_supervisor_leaves_the_other_platforms_lease() {
    let mut pair = HeldPair::new();
    pair.world.signal(0, "-KILL");
    pair.world.wait_exit(0, Duration::from_secs(10));
    let text = pair.empty_ios();
    assert!(!text.contains("Asked the running supervisor"), "{text}");
}

#[test]
fn after_a_restart_the_supervisor_recovers_what_the_old_session_left_and_keeps_parked_slots() {
    let mut world = World::new(
        2,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.behave(1, "claim");
    world.behave(2, "exit_early");
    world.start();
    world.wait("held and parked", |s| W::states(s) == ["held", "parked"]);
    // The Mac "restarts": the supervisor and every worker are gone without cleaning up.
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    for (_, pid) in world.fakes() {
        world.kill(pid, "-KILL");
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        world.markers(),
        2,
        "both generations left their pool records"
    );
    for slot in [1, 2] {
        let path = world.slot_record(slot);
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        record["boot"] = json!("00000000-0000-0000-0000-0000000B0071");
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    }
    world.behave(1, "normal");
    world.start();
    let status = world.wait("recovered", |s| {
        s["running"] == true && W::states(s)[0] == "ready"
    });
    assert_eq!(
        W::states(&status)[1],
        "parked",
        "a slot parked before the restart stays parked"
    );
    assert_eq!(
        world.markers(),
        2,
        "slot 2's record stays; slot 1's old one went, a new one came"
    );
    let log = fs::read_to_string(world.root.join("supervisor-1.log")).unwrap();
    assert!(log.contains("recovered_after_restart"), "{log}");
    // The hub hears of it from whichever worker of the pool has a link: it waits in the pool.
    let told = world.told();
    let kinds: Vec<&str> = told
        .iter()
        .map(|event| event["event"].as_str().unwrap())
        .filter(|kind| !kind.starts_with("device_foreign"))
        .collect();
    assert_eq!(
        kinds,
        ["reconciled", "recovered", "cleanup_finished", "reconciled"],
        "one start with nothing to do, then the one after the restart: {told:?}"
    );
    let of = |kind: &str| {
        let event = told.iter().rfind(|event| event["event"] == kind).unwrap();
        (&event["reason"], &event["more"])
    };
    assert_eq!(of("recovered").1["slot"], 1);
    assert_eq!(of("recovered").1["baseline"], "phone@1");
    let (reason, more) = of("cleanup_finished");
    assert_eq!(reason, "start");
    assert_eq!(
        more["counts"],
        json!({"removed": 1, "failed": 0, "kept": 0})
    );
    let (reason, more) = of("reconciled");
    assert_eq!(reason, "start");
    assert_eq!(
        more["counts"],
        json!({"kept": 0, "retired": 0, "repaired": 1, "left": 1})
    );
    world.signal(1, "-TERM");
    assert_eq!(world.wait_exit(1, Duration::from_secs(30)), Some(13));
}

#[test]
fn standard_error_never_runs_into_an_event() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.behave(1, "stderr");
    world.start();
    let status = world.wait("ready", |s| W::states(s) == ["ready"]);
    assert_eq!(status["slots"][0]["garbage_lines"], 0);
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    assert_eq!(W::states(&world.status()), ["free"]);
}

/// Another process that holds a slot's worker state, as something started by hand would.
fn holder(state: &Path) -> Child {
    let mut holder = Command::new("/usr/bin/perl")
        .args([
            "-MFcntl=:flock",
            "-e",
            "$| = 1; open(my $d, '<', $ARGV[0]) or die; flock($d, LOCK_EX) or die; print qq(locked\n); sleep 60",
        ])
        .arg(state)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(holder.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    holder
}

#[test]
fn a_drain_counts_a_process_it_does_not_own_on_a_slot_as_still_running() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    // Someone else's process holds slot 1's worker state.
    let state = world.root.join("state/slots/1/daemon");
    let mut holder = holder(&state);
    world.start();
    let status = world.wait("unknown", |s| {
        s["running"] == true && W::states(s) == ["unknown"]
    });
    assert_eq!(status["slots"][0]["reason"], "state_in_use");
    assert!(world.seen().is_empty(), "no second worker on that state");
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(13));
    let log = fs::read_to_string(world.root.join("supervisor-0.log")).unwrap();
    assert!(log.contains("1 worker(s) still running"), "{log}");
    let _ = holder.kill();
    let _ = holder.wait();
}

#[test]
fn a_process_that_keeps_a_gone_workers_state_makes_the_slot_unknown_and_the_drain_still_ends() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    fs::write(world.fake.join("hold"), b"").unwrap();
    world.behave(1, "orphan");
    world.start();
    world.wait("ready", |s| W::states(s) == ["ready"]);
    world.wait("both processes", |_| world.fakes().len() == 2);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    world.start();
    world.wait("followed", |s| {
        s["running"] == true && s["pid"].is_u64() && W::states(s) == ["ready"]
    });
    // The worker wrote its arguments; the process it left behind wrote nothing.
    let worker = world
        .fakes()
        .into_iter()
        .find(|(slot, pid)| {
            let seen = world.fake.join("seen").join(format!("{slot}-{pid}"));
            !fs::read(seen).unwrap().is_empty()
        })
        .unwrap()
        .1;
    world.kill(worker, "-KILL");
    let status = world.wait("no longer shown as ready", |s| W::states(s) == ["unknown"]);
    assert_eq!(status["slots"][0]["reason"], "state_in_use");
    assert_eq!(status["targets"][0]["bookable"], 0);
    world.signal(1, "-TERM");
    assert_eq!(world.wait_exit(1, Duration::from_secs(30)), Some(13));
    let log = fs::read_to_string(world.root.join("supervisor-1.log")).unwrap();
    assert!(log.contains("1 worker(s) still running"), "{log}");
    fs::remove_file(world.fake.join("hold")).unwrap();
}

#[test]
fn a_process_number_that_belongs_to_something_else_now_is_not_followed_or_signalled() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    world.start();
    world.wait("ready", |s| W::states(s) == ["ready"]);
    world.signal(0, "-KILL");
    world.wait_exit(0, Duration::from_secs(10));
    for (_, pid) in world.fakes() {
        world.kill(pid, "-KILL");
    }
    let mut stranger = Command::new("/bin/sleep").arg("120").spawn().unwrap();
    let path = world.slot_record(1);
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["pid"] = json!(stranger.id());
    record["spawned_at"] = json!(1);
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    world.start();
    world.wait("parked", |s| {
        s["running"] == true && W::states(s) == ["parked"]
    });
    world.signal(1, "-TERM");
    let code = world.wait_exit(1, Duration::from_secs(30));
    let untouched = stranger.try_wait().unwrap().is_none();
    let _ = stranger.kill();
    let _ = stranger.wait();
    assert!(untouched, "another process was signalled");
    assert_eq!(code, Some(13));
    let log = fs::read_to_string(world.root.join("supervisor-1.log")).unwrap();
    assert!(!log.contains("\"following\""), "{log}");
}

#[test]
fn a_new_supervisor_removes_the_status_an_earlier_one_left() {
    let world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let status = world.root.join("state").join("status.json");
    fs::write(&status, br#"{"running": true, "slots": []}"#).unwrap();
    fs::set_permissions(&status, fs::Permissions::from_mode(0o600)).unwrap();
    // A slot folder that is not private stops this supervisor before its first pass.
    let slot = world.root.join("state/slots/1");
    fs::set_permissions(&slot, fs::Permissions::from_mode(0o755)).unwrap();
    let out = world.cli(&["run"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!status.exists(), "nobody can take it for the new one's");
}

/// What a worker does when the hub asks it for an update, against a real supervisor.
#[test]
fn a_supervisor_takes_an_update_for_the_hub_only_while_its_file_says_so() {
    use tether_update::supervised::Post;
    use tether_update::{Reason, Request, Version};
    let mut world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 2}]));
    let check = |world: &World| {
        let out = world.cli(&["check", "--json"]).output().unwrap();
        let said: Value = serde_json::from_slice(&out.stdout).unwrap();
        said["hub_updates"].clone()
    };
    assert_eq!(check(&world), false);
    let first = world.start();
    world.wait("two ready devices", |status| {
        World::states(status) == ["ready", "ready"]
    });
    let folders = (world.seen().iter())
        .map(|seen| seen.lines().find_map(|l| l.strip_prefix("machine=")))
        .map(|folder| folder.unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(folders.len(), 2);
    assert_eq!(folders[0], folders[1], "both speak for one machine");
    let post = Post::at(folders[0].clone().into());
    let machine = post.machine().unwrap();
    let ask = |id: &str| {
        post.ask(&Request {
            id: id.into(),
            version: Version::parse("99.0.0").unwrap(),
            now: false,
        })
    };
    assert_eq!(ask("a1"), Err(Reason::UpdatedByItsMachine));

    let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
    body["hub_updates"] = true.into();
    fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    assert_eq!(check(&world), true);
    world.wait_until("the supervisor reads the file", || post.allows());
    // It runs in a test and not as a service, so there is nothing an updater could restart.
    let refused = ask("a2").unwrap_err();
    assert!(
        matches!(refused, Reason::NoService | Reason::UnknownInstall),
        "{refused:?}"
    );
    let log = world.root.join("supervisor-0.log");
    world.wait_until("the log says so", || {
        fs::read_to_string(&log)
            .unwrap()
            .contains("\"update_refused\"")
    });
    assert_eq!(World::states(&world.status()), ["ready", "ready"]);

    // Killed with a request in the folder: the next supervisor does not carry it out.
    world.signal(first, "-KILL");
    world.wait_exit(first, Duration::from_secs(30));
    let left = post.path().join("a3.request");
    fs::write(&left, "{}").unwrap();
    world.start();
    world.wait_until("the next supervisor clears the folder", || !left.exists());
    assert_eq!(post.machine(), Some(machine));

    // A file that cannot be read allows nothing.
    world.wait_until("it allows updates again", || post.allows());
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o644)).unwrap();
    world.wait_until("the permission is gone", || !post.allows());
    fs::set_permissions(&world.file, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn check_says_when_simulators_have_left_no_slot_for_android() {
    let world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let baseline = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .args(["baseline", "create"])
        .arg(world.root.join("pool"))
        .args([
            "pixel@1",
            "--android",
            "phone@system-images/android-35/google_apis/arm64-v8a/",
            "--memory-mb",
            "2048",
        ])
        .output()
        .unwrap();
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
    let write = |total: u8| {
        let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
        body["limits"]["total"] = json!(total);
        body["targets"] =
            json!([{"baseline": "phone@1", "ready": 1}, {"baseline": "pixel@1", "ready": 1}]);
        fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
        let out = world.cli(&["check"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let storage = |slot: u8| {
        world
            .root
            .join(format!("state/slots/{slot}/daemon/FleetDevices"))
    };
    private(&storage(1));
    let text = write(2);
    assert!(!text.contains("Every slot has held a simulator"), "{text}");
    // This test counts 0.5 GB for an emulator, and the recipe gives it 2 GB.
    assert!(text.contains("Raise android_gb"), "{text}");
    private(&storage(2));
    let text = write(2);
    assert!(text.contains("Every slot has held a simulator"), "{text}");
    let text = write(1);
    assert!(text.contains("allow at least 2"), "{text}");
}

#[test]
fn a_drain_settles_a_slot_whose_other_process_has_just_ended() {
    for (left, code, state) in [(false, 0, "free"), (true, 13, "parked")] {
        let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
        let daemon = world.root.join("state/slots/1/daemon");
        let mut holder = holder(&daemon);
        world.start();
        world.wait("unknown", |s| {
            s["running"] == true && W::states(s) == ["unknown"]
        });
        if left {
            private(&daemon.join("FleetDevices/00000000-0000-4000-8000-00000000A001"));
        }
        let _ = holder.kill();
        let _ = holder.wait();
        world.signal(0, "-TERM");
        assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(code));
        let record: Value =
            serde_json::from_slice(&fs::read(world.slot_record(1)).unwrap()).unwrap();
        assert_eq!(record["state"], state, "{record:#}");
        let log = fs::read_to_string(world.root.join("supervisor-0.log")).unwrap();
        assert_eq!(
            log.contains("Every worker confirmed its retirement"),
            !left,
            "{log}"
        );
        assert!(world.seen().is_empty(), "nothing started on that state");
    }
}

#[test]
fn a_drain_waits_out_the_start_of_a_worker_nobody_recorded() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let path = world.slot_record(1);
    // Four seconds of the minute are left.
    let record = json!({"version": 1, "state": "unknown", "since": now - 56_000,
        "reason": "worker_unknown"});
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    world.start();
    world.wait("unknown", |s| {
        s["running"] == true && s["pid"].is_u64() && W::states(s) == ["unknown"]
    });
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let ended = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert!(ended >= now + 4_000, "the drain ended inside the minute");
    let record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(record["state"], "free", "{record:#}");
}

#[test]
fn a_refused_file_works_again_once_its_missing_baseline_exists() {
    let mut world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    // A refused file is read again sooner than it is on a real Mac.
    world.start_with(&[("TETHER_FLEET_TEST_FILE_AGAIN_MS", "300")]);
    world.wait("ready", |s| {
        s["running"] == true && W::states(s).iter().any(|state| state == "ready")
    });
    let count = |world: &World, event: &str| {
        fs::read_to_string(world.root.join("supervisor-0.log"))
            .unwrap()
            .matches(&format!(r#""event":"{event}""#))
            .count()
    };
    let write = |world: &World, change: &dyn Fn(&mut Value)| {
        let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
        change(&mut body);
        fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    };
    write(&world, &|body| {
        body["targets"] =
            json!([{"baseline": "phone@1", "ready": 1}, {"baseline": "phone@2", "ready": 1}]);
    });
    world.wait("refused", |_| count(&world, "file_invalid") == 1);
    // Long enough to be read again at least once, without a second message.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(count(&world, "file_invalid"), 1);
    assert_eq!(count(&world, "file_reloaded"), 0);
    let baseline = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .args(["baseline", "create"])
        .arg(world.root.join("pool"))
        .args(["phone@2", "--ios", SIMULATOR])
        .output()
        .unwrap();
    assert!(baseline.status.success());
    world.wait("filling again", |s| W::states(s) == ["ready", "ready"]);
    assert_eq!(count(&world, "file_reloaded"), 1);

    // A change that needs a restart stays refused, however long the file is left alone.
    write(&world, &|body| body["limits"]["total"] = json!(3));
    world.wait("needs a restart", |_| {
        count(&world, "file_needs_restart") == 1
    });
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(count(&world, "file_needs_restart"), 1);
    assert_eq!(count(&world, "file_reloaded"), 1);
    assert_eq!(count(&world, "file_invalid"), 1);
}

/// The pixel@1 baseline some tests add beside phone@1.
fn android_baseline(world: &World) {
    let baseline = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .args(["baseline", "create"])
        .arg(world.root.join("pool"))
        .args([
            "pixel@1",
            "--android",
            "phone@system-images/android-35/google_apis/arm64-v8a/",
            "--memory-mb",
            "512",
        ])
        .output()
        .unwrap();
    assert!(
        baseline.status.success(),
        "{}",
        String::from_utf8_lossy(&baseline.stderr)
    );
}

#[test]
fn a_started_ios_target_at_its_limit_leaves_the_android_on_demand_slot_to_a_booking() {
    let mut world = World::new(
        3,
        json!({"ios": 2, "android": 1, "boots": 3, "on_demand_android": 1}),
        json!([{"baseline": "phone@1", "ready": 3, "started": 3}]),
    );
    let pool = world.root.join("pool");
    for name in [".tether-on-demand", ".tether-android-only"] {
        assert!(pool.join("3").join(name).is_dir(), "{name}");
        assert!(!pool.join("2").join(name).exists(), "{name}");
    }
    android_baseline(&world);
    world.start();
    let status = world.wait("two iOS devices", |s| {
        W::states(s).iter().filter(|s| *s == "ready").count() == 2
    });
    assert_eq!(status["fill"]["waiting_for"], "limit_ios");
    assert!(!pool.join("3").join(OCCUPIED).exists());
    assert_eq!(status["limits"]["on_demand_android"], 1);
    assert_eq!(status["limits"]["on_demand_ios"], 0);
    let text = world.cli(&["status"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&text.stdout)
            .contains("0 iOS slot(s), 1 Android slot(s), 0 for either")
    );
    // The Android device that now takes the kept slot is claimed by a booking.
    world.behave(3, "claim");
    let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
    body["targets"] = json!([{"baseline": "phone@1", "ready": 3, "started": 3},
        {"baseline": "pixel@1", "ready": 1}]);
    fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    let status = world.wait("the booked Android device", |s| {
        W::states(s).iter().any(|state| state == "held")
    });
    assert_eq!(status["slots"][2]["state"], "held");
    assert_eq!(status["slots"][2]["platform"], "android");
    assert_eq!(status["slots"][2]["started"], false);
    assert!(pool.join("3").join(OCCUPIED).exists());
    assert_eq!(status["in_use"]["ios"], 2);
}

#[test]
fn a_value_out_of_range_is_refused_and_leaves_running_devices_alone() {
    let mut world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    world.start();
    let ready = |s: &Value| W::states(s).iter().filter(|s| *s == "ready").count() == 1;
    world.wait("ready", |s| s["running"] == true && ready(s));
    let workers = world.fakes();
    let original = fs::read(&world.file).unwrap();
    // In one step, so that the supervisor never reads half a file.
    let next = world.root.join("next.json");
    let replace = |bytes: &[u8]| {
        fs::write(&next, bytes).unwrap();
        fs::set_permissions(&next, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(&next, &world.file).unwrap();
    };
    // `status` reads the file too, so the supervisor's log says what it did with it.
    let count = |world: &World, event: &str| {
        fs::read_to_string(world.root.join("supervisor-0.log"))
            .unwrap()
            .matches(&format!(r#""event":"{event}""#))
            .count()
    };
    for (index, (field, value)) in [("learn_after", json!(0)), ("resume_after", json!("2h"))]
        .into_iter()
        .enumerate()
    {
        let mut body: Value = serde_json::from_slice(&original).unwrap();
        body["limits"][field] = value;
        replace(&serde_json::to_vec_pretty(&body).unwrap());
        world.wait_until(field, || count(&world, "file_invalid") == index + 1);
        assert_eq!(world.fakes(), workers, "{field}");
        assert!(workers.iter().all(|(_, pid)| world.runs(*pid)), "{field}");
        replace(&original);
        world.wait_until(field, || count(&world, "file_reloaded") == index + 1);
        assert!(ready(&world.status()), "{field}");
    }
}

#[test]
fn check_names_slots_that_are_not_marked_as_the_file_asks() {
    let world = World::new(2, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let check = || {
        let out = world.cli(&["check"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(!check().contains("markers"));
    let mut body: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
    body["limits"]["on_demand_ios"] = json!(1);
    fs::write(&world.file, serde_json::to_vec_pretty(&body).unwrap()).unwrap();
    // setup leaves slots that exist as they are, so check keeps saying it.
    assert!(world.cli(&["setup"]).output().unwrap().status.success());
    let pool = world.root.join("pool");
    assert!(!pool.join("2").join(".tether-on-demand").exists());
    let text = check();
    assert!(
        text.contains(
            "Pool slot 2 has the markers none, but the file asks for .tether-on-demand and \
             .tether-ios-only."
        ),
        "{text}"
    );
    // Which slot carries them does not matter.
    for name in [".tether-on-demand", ".tether-ios-only"] {
        private(&pool.join("1").join(name));
    }
    assert!(!check().contains("markers"), "{}", check());
}

fn baseline(world: &World, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
        .env_clear()
        .env("HOME", &world.root)
        .env(
            "TETHER_FLEET_TEST_RUNTIMES",
            world.root.join("runtimes.json"),
        )
        .arg("baseline")
        .arg(args[0])
        .arg(world.root.join("pool"))
        .args(&args[1..])
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8(text).unwrap())
}

#[test]
fn a_target_that_names_a_model_and_an_os_gets_its_recipe_from_what_is_installed() {
    let kind = json!({"platform": "ios", "model": "iPhone 17", "os": "26", "ready": 1});
    let mut world = World::new(1, json!({}), json!([kind]));
    let (_, text) = baseline(&world, &["list"]);
    assert!(text.contains("auto-iphone-17-26@1  iOS"), "{text}");
    let out = world.cli(&["setup"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Nothing changed"));
    let out = world.cli(&["check"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && !text.contains("Warning"), "{text}");
    world.start();
    let status = world.wait("a ready device", |s| W::states(s) == ["ready"]);
    assert_eq!(status["targets"][0]["baseline"], "auto-iphone-17-26@1");
    assert!(world.seen()[0].contains("auto-iphone-17-26@1#"));

    // Nothing is downloaded for a kind that is not installed.
    let mut file: Value = serde_json::from_slice(&fs::read(&world.file).unwrap()).unwrap();
    file["targets"][0]["os"] = json!("27");
    fs::write(&world.file, file.to_string()).unwrap();
    let out = world.cli(&["check"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("No installed runtime"), "{text}");
    world.wait_until("the refused file", || {
        fs::read_to_string(world.root.join("supervisor-0.log"))
            .unwrap()
            .contains("file_invalid")
    });
}

#[test]
fn a_kind_that_bookings_asked_for_gets_a_started_device_until_it_is_forgotten() {
    let mut world = World::new(
        3,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}, {"learn_kinds": ["ios"]}]),
    );
    let mut runtimes: Value = serde_json::from_str(RUNTIMES).unwrap();
    let types = &mut runtimes["runtimes"][0]["supportedDeviceTypes"];
    types
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "iPhone 17 Pro",
        "identifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"}));
    fs::write(world.root.join("runtimes.json"), runtimes.to_string()).unwrap();
    let out = world.cli(&["check"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Learned kinds (ios)"), "{text}");
    world.start();
    let folder = world.root.join("pool/.tether-kinds");
    world.wait_until("the folder for the hub's counts", || {
        folder.join("word").exists()
    });
    // What a worker leaves there: one kind that is installed and one that is not.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let kind = |key: &str| json!({"platform": "ios", "modelKey": key, "times": 3, "since": now});
    let asked = json!([kind("apple/iphone-17-pro"), kind("apple/iphone-16")]);
    let next = folder.join("next");
    fs::write(&next, asked.to_string()).unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(next, folder.join("asked")).unwrap();
    let status = world.wait("the learned device", |s| {
        W::states(s) == ["ready", "ready", "free"]
    });
    assert_eq!(
        status["targets"][1]["baseline"],
        "auto-iphone-17-pro-26-3@1"
    );
    assert_eq!(status["targets"][1]["learned"], true);
    assert_eq!(status["slots"][1]["started"], true);
    assert_eq!(status["kinds"][0]["state"], "kept");
    assert_eq!(status["kinds"][1]["state"], "not_installed");
    let out = world.cli(&["status"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("Learned apple/iphone-17-pro: one started device"),
        "{text}"
    );

    // Only a stopped supervisor forgets, and then the same bookings teach nothing again.
    assert!(!world.cli(&["forget"]).output().unwrap().status.success());
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let out = world
        .cli(&["forget", "auto-iphone-17-pro-26-3@1", "--json"])
        .output()
        .unwrap();
    let forgot: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(forgot["kinds"], 1);
    world.start();
    let status = world.wait("the other kind to be looked at", |s| {
        s["pid"].is_u64() && s["kinds"].as_array().is_some_and(|kinds| !kinds.is_empty())
    });
    assert_eq!(status["kinds"][0]["kind"], "apple/iphone-16");
    assert_eq!(status["targets"].as_array().unwrap().len(), 1);
}

#[test]
fn a_stale_baseline_is_reported_and_only_a_missing_runtime_is_a_problem() {
    let mut world = World::new(
        1,
        json!({}),
        json!([{"baseline": "phone@1", "ready": 1, "started": 1}]),
    );
    assert_eq!(baseline(&world, &["check"]).0, Some(0));
    fs::write(world.root.join("runtimes.json"), r#"{"runtimes":[]}"#).unwrap();
    let (code, text) = baseline(&world, &["check", "phone@1"]);
    assert_eq!(code, Some(1));
    assert!(text.contains("phone@1: Its runtime"), "{text}");
    let out = world.cli(&["check"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Problem: phone@1 is stale."), "{text}");
    world.start();
    // Until the supervisor has written its first status, the command looks for itself: the
    // process number says that this answer is the supervisor's own.
    let status = world.wait("the stale target", |s| {
        s["pid"].is_u64() && s["targets"][0]["stale"] == "runtime_missing"
    });
    assert_eq!(status["targets"][0]["baseline"], "phone@1");
    let out = world.cli(&["status"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("phone@1 is stale."));
    let log = fs::read_to_string(world.root.join("supervisor-0.log")).unwrap();
    assert_eq!(log.matches("baseline_stale").count(), 1, "{log}");
}

#[test]
fn a_baseline_is_removed_only_when_no_workers_file_and_no_supervisor_uses_it() {
    let mut world = World::new(1, json!({}), json!([{"baseline": "phone@1", "ready": 1}]));
    let (code, text) = baseline(&world, &["remove", "phone@1", "--apply"]);
    assert_eq!(code, Some(2));
    assert!(text.contains("workers file"), "{text}");
    world.start();
    world.wait("a ready device", |s| W::states(s) == ["ready"]);
    // Without the note, the supervisor itself still holds it.
    fs::remove_file(world.root.join("pool/.tether-workers")).unwrap();
    let (code, text) = baseline(&world, &["remove", "phone@1", "--apply"]);
    assert_eq!(code, Some(2));
    assert!(text.contains("uses this baseline"), "{text}");
    world.signal(0, "-TERM");
    assert_eq!(world.wait_exit(0, Duration::from_secs(30)), Some(0));
    let (code, text) = baseline(&world, &["remove", "phone@1"]);
    assert_eq!(code, Some(0));
    assert!(text.contains("Add --apply"), "{text}");
    assert!(baseline(&world, &["list"]).1.contains("phone@1"));
    assert_eq!(
        baseline(&world, &["remove", "phone@1", "--apply"]).0,
        Some(0)
    );
    assert!(!baseline(&world, &["list"]).1.contains("phone@1"));
}

#[test]
fn a_booking_that_found_no_started_device_is_counted_as_missed() {
    let mut world = World::new(
        2,
        json!({"on_demand": 1}),
        json!([{"baseline": "phone@1", "ready": 2, "started": 1}]),
    );
    // The first worker starts its device and waits. The second is kept for a device that starts
    // on demand, and is the one that gets the grant.
    world.behave(2, "claim");
    world.start();
    let status = world.wait("a grant", |s| W::states(s).contains(&"held".into()));
    assert_eq!(status["slots"][1]["state"], "held", "{status:#}");
    assert_eq!(status["targets"][0]["missed"], 1, "{status:#}");
    let text = String::from_utf8(world.cli(&["status"]).output().unwrap().stdout).unwrap();
    assert!(
        text.contains("1 grant(s) in 24 hours found no started device"),
        "{text}"
    );
}
