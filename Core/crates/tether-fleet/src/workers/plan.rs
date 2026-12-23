//! One decision at a time: start a worker, give an unused device back, or wait and say why.
use serde::Serialize;
use tether_fleet_client::worker::Platform;

use super::config::{Started, WorkersFile};
use super::learn::Learned;
use super::slots::{SlotRecord, State};

pub const FIRST_BACKOFF_MS: u64 = 10_000;
pub const MAX_BACKOFF_MS: u64 = 600_000;
pub const FAILURES_TO_STOP: u8 = 3;
/// Under low readings, how long to wait for one device to go before asking the next.
pub const RELEASE_PATIENCE_MS: u64 = 120_000;

/// What this Mac reads now. `None` means the reading failed, which stops filling.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Readings {
    /// macOS memory pressure: 1 normal, 2 warning, 4 critical.
    pub pressure: Option<i32>,
    pub memory_gb: Option<f64>,
    pub free_disk_gb: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TargetState {
    pub failures: u8,
    pub not_before: u64,
    pub stopped: bool,
    /// Started devices that went unused until `idle`. Each makes the next replacement unstarted,
    /// until a grant on this target.
    pub idle_cooled: u8,
}

impl TargetState {
    /// A worker of this target failed: crashed, failed to start or parked its slot. Returns true
    /// when this failure stopped the target.
    pub fn failed(&mut self, now: u64) -> bool {
        self.failures = self.failures.saturating_add(1);
        let shift = u32::from(self.failures.saturating_sub(1)).min(8);
        self.not_before = now + (FIRST_BACKOFF_MS << shift).min(MAX_BACKOFF_MS);
        let stops = self.failures >= FAILURES_TO_STOP && !self.stopped;
        if stops {
            self.stopped = true;
        }
        stops
    }

    /// A grant, or a device that was ready and ended normally: the failures were not in a row.
    pub fn succeeded(&mut self) {
        self.failures = 0;
        self.not_before = 0;
    }

    /// The workers file changed: a stopped target gets a fresh start.
    pub fn resume(&mut self) {
        self.succeeded();
        self.stopped = false;
    }
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Spawn {
        slot: u8,
        target: usize,
        warm: bool,
    },
    Release {
        slot: u8,
        why: &'static str,
    },
    Wait {
        why: &'static str,
        until: Option<u64>,
    },
}

/// Pool slots no worker occupies or prepares, by kind of worker.
#[derive(Clone, Copy, Debug, Default)]
pub struct PoolRoom {
    /// For an unstarted worker: any free pool slot.
    pub any: usize,
    /// For a started worker: free pool slots that are not kept for on-demand use.
    pub started: usize,
}

/// A pool slot can be kept for one platform, so each has its own room.
#[derive(Clone, Copy, Debug, Default)]
pub struct PoolRooms {
    pub ios: PoolRoom,
    pub android: PoolRoom,
}

pub struct View<'a> {
    pub file: &'a WorkersFile,
    pub platforms: &'a [Platform],
    pub slots: &'a [SlotRecord],
    pub targets: &'a [TargetState],
    pub learned: &'a Learned,
    pub readings: Readings,
    pub now: u64,
    pub fill_delay_ms: u64,
    /// How long readings must have been normal before anything starts.
    pub resume_after_ms: u64,
    pub last_spawn: Option<u64>,
    /// Since when readings have been normal. `None` while they are low.
    pub normal_since: Option<u64>,
    pub draining: bool,
    pub pool_draining: bool,
    /// Slots that have a token file and may take a new worker.
    pub usable: &'a [bool],
    /// Why nothing new may start, such as an invalid workers file. Releasing still works.
    pub blocked: Option<&'static str>,
    pub pool_room: PoolRooms,
}

/// Why readings stop filling, or `None` when they are normal.
pub fn low(readings: &Readings, file: &WorkersFile) -> Option<&'static str> {
    match (readings.pressure, readings.free_disk_gb, readings.memory_gb) {
        (None, _, _) | (_, None, _) | (_, _, None) => Some("readings_unavailable"),
        (Some(level), _, _) if level >= 2 => Some("memory_pressure"),
        (_, Some(free), _) if free < file.limits.free_disk_gb => Some("low_disk"),
        _ => None,
    }
}

/// An unused device, or an open slot, that answers a release request.
fn unused(slot: &SlotRecord) -> bool {
    matches!(slot.state, State::Ready | State::Open)
        && slot.seen.supervision
        && slot.release_at.is_none()
}

impl View<'_> {
    pub fn estimate_gb(&self, platform: Platform) -> f64 {
        match platform {
            Platform::Ios => self.file.limits.ios_gb,
            Platform::Android => self.file.limits.android_gb,
        }
    }

    /// How many of a target's devices to keep started now.
    pub fn started_goal(&self, index: usize) -> u8 {
        let target = &self.file.targets[index];
        let goal = match target.started() {
            Started::Count(n) => n,
            Started::Learn { most } => {
                let after = self.file.limits.learn_after;
                self.learned
                    .estimate(target.id(), most, after, self.now)
                    .count
            }
        };
        goal.saturating_sub(self.targets[index].idle_cooled)
            .min(target.wanted())
    }

    /// How many started devices count against `started_goal`: free ones for a fixed count, and
    /// for a learned one, which estimates how many are held at once, held ones too.
    fn started_have(&self, index: usize) -> usize {
        let learn = matches!(self.file.targets[index].started(), Started::Learn { .. });
        self.mine(index)
            .filter(|slot| {
                (slot.state == State::Held && learn) || (slot.warm && slot.state != State::Held)
            })
            .count()
    }

    /// How many started devices of a target should be ready to book, and how many are. For a
    /// `create` target: how many slots it should have, and how many are open or were ordered from.
    pub fn started_level(&self, index: usize) -> (usize, usize) {
        let target = &self.file.targets[index];
        if target.create.is_some() {
            let there = self
                .mine(index)
                .filter(|slot| slot.state != State::Provisioning || slot.seen.reserved)
                .count();
            return (target.wanted().into(), there);
        }
        let learn = matches!(self.file.targets[index].started(), Started::Learn { .. });
        let ready = self
            .mine(index)
            .filter(|slot| match slot.state {
                State::Held => learn,
                State::Ready => slot.warm,
                _ => false,
            })
            .count();
        (self.started_goal(index).into(), ready)
    }

    /// Why a target has fewer started devices than it should: its own state first, then `last`,
    /// what the supervisor waits for.
    pub fn short_of(&self, index: usize, last: &'static str) -> &'static str {
        let state = &self.targets[index];
        let coming = self.mine(index).any(|slot| match slot.state {
            // What an open slot makes later is a booking's, and brings no other slot.
            State::Provisioning if slot.creates => !slot.seen.reserved,
            State::Provisioning | State::Starting => slot.warm,
            _ => false,
        });
        if state.stopped {
            "target_stopped"
        } else if state.not_before > self.now {
            "backoff"
        } else if coming {
            "starting"
        } else if last == "all_ready" {
            // Every place of the target is taken, by devices that are not started.
            "unstarted_ready"
        } else {
            last
        }
    }

    /// The target this slot's device belongs to: same baseline and, when recorded, same recipe.
    fn target_of(&self, slot: &SlotRecord) -> Option<usize> {
        self.file.targets.iter().position(|target| {
            slot.baseline.as_deref() == Some(target.id())
                && slot
                    .recipe
                    .as_deref()
                    .is_none_or(|recipe| recipe == target.recipe())
        })
    }

    fn mine(&self, index: usize) -> impl Iterator<Item = &SlotRecord> {
        self.slots.iter().filter(move |slot| {
            matches!(
                slot.state,
                State::Provisioning | State::Open | State::Starting | State::Ready | State::Held
            ) && self.target_of(slot) == Some(index)
        })
    }

    /// Free devices of a target: in existence and not held.
    fn free(&self, index: usize) -> usize {
        self.mine(index)
            .filter(|slot| slot.state != State::Held)
            .count()
    }

    /// An unused device that no target wants any more: its baseline or recipe left the file,
    /// or its target has more free devices or open slots than it wants.
    fn surplus(&self) -> Option<u8> {
        let pick = |index: usize| {
            let goal = self.started_goal(index) as usize;
            let warm_over = self.started_have(index) > goal;
            let candidates = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| unused(slot) && self.target_of(slot) == Some(index))
                .collect::<Vec<_>>();
            candidates
                .iter()
                .rev()
                .find(|(_, slot)| slot.warm == warm_over)
                .or(candidates.last())
                .map(|(i, _)| *i as u8 + 1)
        };
        if let Some((index, _)) = self
            .slots
            .iter()
            .enumerate()
            .rev()
            .find(|(_, slot)| unused(slot) && self.target_of(slot).is_none())
        {
            return Some(index as u8 + 1);
        }
        (0..self.file.targets.len())
            .filter(|&index| self.free(index) > usize::from(self.file.targets[index].wanted()))
            .find_map(pick)
    }

    /// How many slots without simulator storage iOS leaves alone. A slot that ever held a
    /// simulator can never hold an Android device, so without this iOS could take every slot
    /// for good.
    fn kept_for_android(&self) -> usize {
        let wanted = self
            .file
            .targets
            .iter()
            .zip(self.platforms)
            .filter(|(_, platform)| **platform == Platform::Android)
            .map(|(target, _)| usize::from(target.wanted()))
            .sum::<usize>();
        wanted
            .min(self.file.limits.android.into())
            .min(usize::from(self.file.limits.total) - 1)
    }

    pub fn decide(&self) -> Decision {
        if self.draining {
            return Decision::Wait {
                why: "draining",
                until: None,
            };
        }
        // One release at a time: wait until the device already asked for has gone.
        let releasing = self.slots.iter().any(|slot| {
            slot.release_at.is_some() && slot.state.busy() && slot.state != State::Parked
        });
        if let Some(why) = low(&self.readings, self.file) {
            // One that does not go must not keep the others from making room.
            let recent = self.slots.iter().any(|slot| {
                slot.state.busy()
                    && slot.state != State::Parked
                    && slot
                        .release_at
                        .is_some_and(|at| self.now.saturating_sub(at) < RELEASE_PATIENCE_MS)
            });
            if recent {
                return Decision::Wait { why, until: None };
            }
            let unused = self
                .slots
                .iter()
                .enumerate()
                .rev()
                .find(|(_, slot)| unused(slot) && slot.warm);
            return match unused {
                Some((index, _)) if why != "readings_unavailable" => Decision::Release {
                    slot: index as u8 + 1,
                    why,
                },
                _ => Decision::Wait { why, until: None },
            };
        }
        if !releasing && let Some(slot) = self.surplus() {
            return Decision::Release {
                slot,
                why: "surplus",
            };
        }
        if self.pool_draining {
            return Decision::Wait {
                why: "pool_draining",
                until: None,
            };
        }
        if let Some(why) = self.blocked {
            return Decision::Wait { why, until: None };
        }
        let quiet_until = self.normal_since.map(|since| since + self.resume_after_ms);
        if quiet_until.is_none_or(|until| until > self.now) {
            return Decision::Wait {
                why: "readings_settling",
                until: quiet_until,
            };
        }
        if let Some(last) = self.last_spawn {
            let next = last + self.fill_delay_ms;
            if next > self.now {
                return Decision::Wait {
                    why: "fill_delay",
                    until: Some(next),
                };
            }
        }
        let limits = &self.file.limits;
        let booting = self
            .slots
            .iter()
            .filter(|slot| matches!(slot.state, State::Provisioning | State::Starting))
            .count();
        if booting >= limits.boots as usize {
            return Decision::Wait {
                why: "boots",
                until: None,
            };
        }
        // First every target gets `ready` devices in existence, so that none starves; then,
        // within the limits, each fills until `ready` of them are free. Within a pass the
        // largest shortfall goes first, then the order in the file. A `create` target has its
        // slots and no more, whatever they do.
        let mut stopped = false;
        let mut wanted = Vec::new();
        for index in 0..self.file.targets.len() {
            let target = &self.file.targets[index];
            let ready = usize::from(target.wanted());
            let have = self.mine(index).count();
            let free = self.free(index);
            if have >= ready && (free >= ready || target.create.is_some()) {
                continue;
            }
            if self.targets[index].stopped {
                stopped = true;
            } else if have < ready {
                wanted.push((0, ready - have, index));
            } else {
                wanted.push((1, ready - free, index));
            }
        }
        if wanted.is_empty() {
            return Decision::Wait {
                why: if stopped {
                    "target_stopped"
                } else {
                    "all_ready"
                },
                until: None,
            };
        }
        wanted.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let occupied = self
            .slots
            .iter()
            .filter(|slot| slot.state.busy())
            .collect::<Vec<_>>();
        let platform_count = |platform: Platform| {
            occupied
                .iter()
                .filter(|slot| slot.platform == Some(platform))
                .count()
        };
        let memory_used = limits.reserve_gb
            + occupied
                .iter()
                .map(|slot| {
                    slot.platform
                        .map_or(limits.ios_gb.max(limits.android_gb), |p| {
                            self.estimate_gb(p)
                        })
                })
                .sum::<f64>();
        let warm_now = occupied.iter().filter(|slot| slot.warm).count();
        // Our workers that started but have not reserved their pool slot yet will take one. An
        // open slot does so once a booking asks for a device.
        let reserving = self
            .slots
            .iter()
            .filter(|slot| {
                matches!(slot.state, State::Provisioning | State::Open) && !slot.seen.reserved
            })
            .count();
        // The memory of what stays: the devices every target is owed, without extra ones or ones
        // about to go, and the slots only a person can free.
        let owed = limits.reserve_gb
            + (0..self.file.targets.len())
                .map(|index| {
                    let ready = usize::from(self.file.targets[index].wanted());
                    self.mine(index).count().min(ready) as f64
                        * self.estimate_gb(self.platforms[index])
                })
                .sum::<f64>()
            + occupied
                .iter()
                .filter(|slot| matches!(slot.state, State::Parked | State::Unknown))
                .map(|slot| {
                    slot.platform
                        .map_or(limits.ios_gb.max(limits.android_gb), |p| {
                            self.estimate_gb(p)
                        })
                })
                .sum::<f64>();
        let kept = self.kept_for_android();
        let without_storage = self.slots.iter().filter(|slot| !slot.ios_storage).count();
        let mut hold_extras = false;
        let mut why = "all_ready";
        let mut until = None;
        for (pass, _, index) in wanted {
            if pass == 1 && hold_extras {
                break;
            }
            let platform = self.platforms[index];
            let state = &self.targets[index];
            if state.not_before > self.now {
                why = "backoff";
                until = Some(until.map_or(state.not_before, |u: u64| u.min(state.not_before)));
                continue;
            }
            if occupied.len() >= limits.total as usize {
                why = "limit_total";
                continue;
            }
            let cap = match platform {
                Platform::Ios => limits.ios,
                Platform::Android => limits.android,
            };
            if platform_count(platform) >= cap as usize {
                why = if platform == Platform::Ios {
                    "limit_ios"
                } else {
                    "limit_android"
                };
                continue;
            }
            let (kept_here, kept_there) = match platform {
                Platform::Ios => (limits.on_demand_ios, limits.on_demand_android),
                Platform::Android => (limits.on_demand_android, limits.on_demand_ios),
            };
            // Slots kept for the other platform's on-demand devices are not for this one.
            if platform_count(platform) >= usize::from(limits.total - kept_there) {
                why = "kept_on_demand";
                continue;
            }
            let memory = self.readings.memory_gb.unwrap_or(0.0);
            if memory_used + self.estimate_gb(platform) > memory {
                why = "limit_memory";
                // This target would fit but for extra devices of others: no more of those, or
                // a smaller kind would take each bit of memory that comes free, for ever.
                hold_extras |= pass == 0 && owed + self.estimate_gb(platform) <= memory;
                continue;
            }
            let warm_here = occupied
                .iter()
                .filter(|slot| slot.warm && slot.platform == Some(platform))
                .count();
            let warm = self.started_have(index) < self.started_goal(index) as usize
                && warm_now < usize::from(limits.total) - limits.on_demand_total() as usize
                && warm_here < usize::from(cap - kept_here);
            // Another worker in this pool, such as one started by hand, may hold pool slots
            // this supervisor does not count. Wait instead of starting one that cannot reserve.
            let rooms = match platform {
                Platform::Ios => self.pool_room.ios,
                Platform::Android => self.pool_room.android,
            };
            let room = if warm { rooms.started } else { rooms.any };
            if room <= reserving {
                why = "pool_full";
                continue;
            }
            // Android cannot use a slot with simulator storage, so iOS prefers those and leaves
            // enough of the others.
            let free = (0..self.slots.len())
                .filter(|&i| self.slots[i].state == State::Free && self.usable[i])
                .collect::<Vec<_>>();
            let slot = free
                .iter()
                .copied()
                .filter(|&i| match platform {
                    Platform::Ios => self.slots[i].ios_storage || without_storage > kept,
                    Platform::Android => !self.slots[i].ios_storage,
                })
                .min_by_key(|&i| (platform == Platform::Ios && !self.slots[i].ios_storage, i));
            let Some(slot) = slot else {
                why = if platform == Platform::Ios && !free.is_empty() {
                    "kept_for_android"
                } else {
                    "no_free_slot"
                };
                continue;
            };
            return Decision::Spawn {
                slot: slot as u8 + 1,
                target: index,
                warm,
            };
        }
        Decision::Wait { why, until }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::slots::Start;
    use serde_json::json;

    fn put(slot: &mut SlotRecord, id: &str, platform: Platform, warm: bool, now: u64) {
        slot.spawn(
            Start {
                id,
                recipe: id,
                platform,
                warm,
                creates: id.starts_with("create-"),
                boot: None,
            },
            now,
        );
        slot.pid = Some(1);
    }

    fn file(limits: serde_json::Value, targets: serde_json::Value) -> WorkersFile {
        let file: WorkersFile = serde_json::from_value(json!({"version":1,"hub":"https://hub.example.com",
            "pool":"/Users/someone/pool","state":"/Users/someone/state","tokens":"/Users/someone/tokens",
            "limits":limits,"targets":targets})).unwrap();
        file.validate().unwrap();
        file
    }

    struct World {
        file: WorkersFile,
        platforms: Vec<Platform>,
        slots: Vec<SlotRecord>,
        targets: Vec<TargetState>,
        learned: Learned,
        readings: Readings,
        now: u64,
        usable: Vec<bool>,
        blocked: Option<&'static str>,
        pool_room: PoolRooms,
        normal_since: u64,
    }

    impl World {
        fn new(file: WorkersFile, platforms: Vec<Platform>) -> Self {
            let total = file.limits.total as usize;
            let targets = vec![TargetState::default(); file.targets.len()];
            Self {
                file,
                platforms,
                slots: vec![SlotRecord::default(); total],
                targets,
                learned: Learned::default(),
                readings: Readings {
                    pressure: Some(1),
                    memory_gb: Some(64.0),
                    free_disk_gb: Some(500.0),
                },
                now: 1_000_000,
                usable: vec![true; total],
                normal_since: 0,
                blocked: None,
                pool_room: PoolRooms {
                    ios: PoolRoom {
                        any: 16,
                        started: 16,
                    },
                    android: PoolRoom {
                        any: 16,
                        started: 16,
                    },
                },
            }
        }

        fn view(&self) -> View<'_> {
            View {
                file: &self.file,
                platforms: &self.platforms,
                slots: &self.slots,
                targets: &self.targets,
                learned: &self.learned,
                readings: self.readings,
                now: self.now,
                fill_delay_ms: 0,
                resume_after_ms: self.file.timing().unwrap().resume_after.as_millis() as u64,
                last_spawn: None,
                normal_since: Some(self.normal_since),
                draining: false,
                pool_draining: false,
                usable: &self.usable,
                blocked: self.blocked,
                pool_room: self.pool_room,
            }
        }

        fn decide(&self) -> Decision {
            self.view().decide()
        }

        /// Applies decisions until the planner waits, returning what it started.
        fn fill(&mut self) -> (Vec<(u8, usize, bool)>, Decision) {
            let mut started = Vec::new();
            loop {
                match self.decide() {
                    Decision::Spawn { slot, target, warm } => {
                        let id = self.file.targets[target].id().to_owned();
                        let rec = &mut self.slots[slot as usize - 1];
                        put(rec, &id, self.platforms[target], warm, self.now);
                        rec.seen.supervision = true;
                        rec.seen.reserved = !rec.creates;
                        let state = if rec.creates {
                            State::Open
                        } else {
                            State::Ready
                        };
                        rec.set(state, self.now, None);
                        started.push((slot, target, warm));
                    }
                    other => return (started, other),
                }
            }
        }
    }

    #[test]
    fn filling_never_passes_a_platform_or_total_limit() {
        let mut world = World::new(
            file(
                json!({"total":4,"ios":2,"android":2,"boots":4}),
                json!([{"baseline":"phone@1","ready":3,"started":3},{"baseline":"pixel@1","ready":3,"started":1}]),
            ),
            vec![Platform::Ios, Platform::Android],
        );
        let (started, wait) = world.fill();
        assert_eq!(started.iter().filter(|s| s.1 == 0).count(), 2);
        assert_eq!(started.iter().filter(|s| s.1 == 1).count(), 2);
        assert_eq!(started.iter().filter(|s| s.1 == 1 && s.2).count(), 1);
        assert_eq!(
            wait,
            Decision::Wait {
                why: "limit_total",
                until: None
            }
        );
        let mut world = World::new(
            file(
                json!({"total":4,"ios":1,"android":1,"boots":4}),
                json!([{"baseline":"phone@1","ready":3}]),
            ),
            vec![Platform::Ios],
        );
        let (started, wait) = world.fill();
        assert_eq!(started.len(), 1);
        assert_eq!(
            wait,
            Decision::Wait {
                why: "limit_ios",
                until: None
            }
        );
    }

    #[test]
    fn memory_and_disk_stop_filling_and_release_one_unused_device_at_a_time() {
        let mut world = World::new(
            file(
                json!({"total":4,"ios":4,"reserve_gb":6,"ios_gb":3,"boots":4}),
                json!([{"baseline":"phone@1","ready":4,"started":4}]),
            ),
            vec![Platform::Ios],
        );
        world.readings.memory_gb = Some(16.0);
        let (started, wait) = world.fill();
        // (16 - 6) / 3 leaves room for three.
        assert_eq!(started.len(), 3);
        assert_eq!(
            wait,
            Decision::Wait {
                why: "limit_memory",
                until: None
            }
        );
        for slot in &mut world.slots {
            slot.seen.supervision = true;
        }
        world.readings.free_disk_gb = Some(10.0);
        let Decision::Release {
            slot,
            why: "low_disk",
        } = world.decide()
        else {
            panic!()
        };
        world.slots[slot as usize - 1].release_at = Some(world.now);
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "low_disk",
                until: None
            }
        );
        world.readings.free_disk_gb = Some(100.0);
        world.readings.pressure = Some(2);
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "memory_pressure",
                until: None
            }
        );
        world.readings.pressure = None;
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "readings_unavailable",
                until: None
            }
        );
    }

    #[test]
    fn filling_resumes_only_after_a_minute_of_normal_readings() {
        let world = World::new(
            file(json!({}), json!([{"baseline":"phone@1","ready":1}])),
            vec![Platform::Ios],
        );
        let view = |normal_since| View {
            file: &world.file,
            platforms: &world.platforms,
            slots: &world.slots,
            targets: &world.targets,
            learned: &world.learned,
            readings: world.readings,
            now: world.now,
            fill_delay_ms: 10_000,
            resume_after_ms: 60_000,
            last_spawn: Some(world.now - 5_000),
            normal_since,
            draining: false,
            pool_draining: false,
            usable: &world.usable,
            blocked: None,
            pool_room: world.pool_room,
        };
        assert_eq!(
            view(Some(world.now - 30_000)).decide(),
            Decision::Wait {
                why: "readings_settling",
                until: Some(world.now + 30_000)
            }
        );
        assert_eq!(
            view(Some(0)).decide(),
            Decision::Wait {
                why: "fill_delay",
                until: Some(world.now + 5_000)
            }
        );
    }

    #[test]
    fn the_most_needed_target_goes_first_and_idle_devices_come_back_unstarted() {
        let mut world = World::new(
            file(
                json!({"total":3,"boots":1}),
                json!([{"baseline":"phone@1","ready":1,"started":1},{"baseline":"tab@1","ready":2,"started":2}]),
            ),
            vec![Platform::Ios, Platform::Ios],
        );
        assert_eq!(
            world.decide(),
            Decision::Spawn {
                slot: 1,
                target: 1,
                warm: true
            }
        );
        world.targets[1].idle_cooled = 2;
        assert_eq!(
            world.decide(),
            Decision::Spawn {
                slot: 1,
                target: 1,
                warm: false
            }
        );
        put(
            &mut world.slots[0],
            "tab@1",
            Platform::Ios,
            false,
            world.now,
        );
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "boots",
                until: None
            }
        );
    }

    #[test]
    fn crashes_back_off_doubling_and_three_in_a_row_stop_the_target() {
        let mut state = TargetState::default();
        state.failed(0);
        assert_eq!(state.not_before, 10_000);
        state.failed(0);
        assert_eq!(state.not_before, 20_000);
        assert!(!state.stopped);
        state.failed(0);
        assert!(state.stopped);
        let mut long = TargetState::default();
        for _ in 0..10 {
            long.failed(0);
        }
        assert_eq!(long.not_before, MAX_BACKOFF_MS);
        let mut world = World::new(
            file(json!({}), json!([{"baseline":"phone@1","ready":1}])),
            vec![Platform::Ios],
        );
        world.targets[0].failed(world.now);
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "backoff",
                until: Some(world.now + 10_000)
            }
        );
        world.targets[0].failed(world.now);
        assert!(
            world.targets[0].failed(world.now),
            "the third failure stops it"
        );
        assert!(!world.targets[0].failed(world.now), "and says so once");
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "target_stopped",
                until: None
            }
        );
        world.targets[0].resume();
        assert!(matches!(world.decide(), Decision::Spawn { .. }));
    }

    #[test]
    fn learned_counts_and_on_demand_slots_bound_started_devices() {
        let mut world = World::new(
            file(
                json!({"total":3,"on_demand":1,"boots":3}),
                json!([{"baseline":"phone@1","ready":3,"started":"learn","most":3}]),
            ),
            vec![Platform::Ios],
        );
        for (i, n) in [1, 3, 2].iter().enumerate() {
            world
                .learned
                .record_grant("phone@1", world.now - 1000 * i as u64, *n);
        }
        let (started, _) = world.fill();
        assert_eq!(started.iter().filter(|s| s.2).count(), 2, "{started:?}");
        assert_eq!(started.len(), 3);
        let mut empty = World::new(
            file(
                json!({}),
                json!([{"baseline":"phone@1","ready":1,"started":"learn","most":1}]),
            ),
            vec![Platform::Ios],
        );
        assert_eq!(empty.fill().0, vec![(1, 0, false)]);
    }

    #[test]
    fn android_never_takes_a_slot_that_holds_simulator_storage() {
        let mut world = World::new(
            file(
                json!({"total":2,"boots":2}),
                json!([{"baseline":"pixel@1","ready":2}]),
            ),
            vec![Platform::Android],
        );
        world.slots[0].ios_storage = true;
        assert_eq!(
            world.decide(),
            Decision::Spawn {
                slot: 2,
                target: 0,
                warm: false
            }
        );
        world.usable[1] = false;
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "no_free_slot",
                until: None
            }
        );
    }

    #[test]
    fn simulators_leave_slots_that_android_can_still_use() {
        let mut world = World::new(
            file(
                json!({"total":3,"ios":3,"android":2,"boots":3}),
                json!([{"baseline":"phone@1","ready":2},{"baseline":"pixel@1","ready":1}]),
            ),
            vec![Platform::Ios, Platform::Android],
        );
        // Every simulator is taken as soon as it is there, and Android cannot start for now.
        world.targets[1].stopped = true;
        loop {
            let (started, wait) = world.fill();
            for (slot, _, _) in &started {
                world.slots[*slot as usize - 1].set(State::Held, world.now, None);
            }
            if started.is_empty() {
                assert_eq!(
                    wait,
                    Decision::Wait {
                        why: "kept_for_android",
                        until: None
                    }
                );
                break;
            }
        }
        assert_eq!(world.slots.iter().filter(|s| s.ios_storage).count(), 2);
        world.targets[1].resume();
        assert!(matches!(world.decide(), Decision::Spawn { target: 1, .. }));
    }

    #[test]
    fn extra_devices_of_a_small_kind_do_not_keep_a_larger_one_out_of_memory_for_ever() {
        let mut world = World::new(
            file(
                json!({"total":4,"ios":3,"android":1,"boots":4,"reserve_gb":6,"ios_gb":3,"android_gb":5}),
                json!([{"baseline":"phone@1","ready":1},{"baseline":"pixel@1","ready":1}]),
            ),
            vec![Platform::Ios, Platform::Android],
        );
        world.readings.memory_gb = Some(16.0);
        // Two leases hold phones; one bit of memory is free, enough for a third phone only.
        for slot in world.slots.iter_mut().take(2) {
            put(slot, "phone@1", Platform::Ios, false, 1);
            slot.set(State::Held, 1, None);
        }
        let wait = Decision::Wait {
            why: "limit_memory",
            until: None,
        };
        assert_eq!(world.decide(), wait);
        // One lease ends: the emulator fits now.
        world.slots[1].set(State::Free, 2, None);
        assert!(matches!(world.decide(), Decision::Spawn { target: 1, .. }));
        // An emulator that could never fit holds nothing back.
        world.file.limits.android_gb = 9.0;
        assert!(matches!(world.decide(), Decision::Spawn { target: 0, .. }));
    }

    #[test]
    fn a_device_that_ignores_its_release_does_not_block_the_next_one_for_ever() {
        let mut world = World::new(
            file(
                json!({"total":2,"boots":2}),
                json!([{"baseline":"phone@1","ready":2,"started":2}]),
            ),
            vec![Platform::Ios],
        );
        world.fill();
        world.readings.pressure = Some(4);
        world.slots[1].release_at = Some(world.now);
        assert!(matches!(world.decide(), Decision::Wait { .. }));
        world.now += RELEASE_PATIENCE_MS;
        assert_eq!(
            world.decide(),
            Decision::Release {
                slot: 1,
                why: "memory_pressure"
            }
        );
    }

    #[test]
    fn ready_counts_free_devices_after_every_target_has_its_devices() {
        let mut world = World::new(
            file(
                json!({"total":4,"ios":4,"boots":4}),
                json!([{"baseline":"phone@1","ready":2,"started":1},{"baseline":"tab@1","ready":1}]),
            ),
            vec![Platform::Ios, Platform::Ios],
        );
        let (started, _) = world.fill();
        assert_eq!(started.len(), 3);
        // One phone is held: the phone target has 1 free of 2, and gets a third device.
        world.slots[0].set(State::Held, world.now, None);
        let (started, wait) = world.fill();
        assert_eq!(
            started,
            vec![(4, 0, true)],
            "the held one was the started one; {:?}",
            world.decide()
        );
        assert_eq!(
            wait,
            Decision::Wait {
                why: "all_ready",
                until: None
            }
        );
        // With no slot left, a target that has none yet goes before one that wants a free one.
        let mut tight = World::new(
            file(
                json!({"total":2,"boots":2}),
                json!([{"baseline":"phone@1","ready":1},{"baseline":"tab@1","ready":1}]),
            ),
            vec![Platform::Ios, Platform::Ios],
        );
        put(&mut tight.slots[0], "phone@1", Platform::Ios, false, 1);
        tight.slots[0].set(State::Held, 1, None);
        assert_eq!(
            tight.decide(),
            Decision::Spawn {
                slot: 2,
                target: 1,
                warm: false
            }
        );
    }

    #[test]
    fn surplus_unused_devices_are_given_back_one_at_a_time() {
        let mut world = World::new(
            file(
                json!({"total":3,"boots":3}),
                json!([{"baseline":"phone@1","ready":3}]),
            ),
            vec![Platform::Ios],
        );
        world.fill();
        // The file now asks for one phone and a new tablet.
        world.file = file(
            json!({"total":3,"boots":3}),
            json!([{"baseline":"phone@1","ready":1},{"baseline":"tab@1","ready":1}]),
        );
        world.platforms = vec![Platform::Ios, Platform::Ios];
        world.targets = vec![TargetState::default(); 2];
        let Decision::Release {
            slot,
            why: "surplus",
        } = world.decide()
        else {
            panic!("{:?}", world.decide())
        };
        world.slots[slot as usize - 1].release_at = Some(world.now);
        assert!(
            !matches!(world.decide(), Decision::Release { .. }),
            "one at a time"
        );
        world.slots[slot as usize - 1] = SlotRecord::default();
        assert!(matches!(
            world.decide(),
            Decision::Release { why: "surplus", .. }
        ));
        // A changed recipe makes the old devices surplus too, but never a held one.
        let mut pinned = World::new(
            file(
                json!({"total":2,"boots":2}),
                json!([{"baseline":"phone@1#aa","ready":1}]),
            ),
            vec![Platform::Ios],
        );
        pinned.fill();
        pinned.file = file(
            json!({"total":2,"boots":2}),
            json!([{"baseline":"phone@1#bb","ready":1}]),
        );
        pinned.slots[0].recipe = Some("phone@1#aa".into());
        pinned.slots[0].set(State::Held, 1, None);
        assert!(matches!(pinned.decide(), Decision::Spawn { slot: 2, .. }));
        pinned.slots[0].set(State::Ready, 1, None);
        assert_eq!(
            pinned.decide(),
            Decision::Release {
                slot: 1,
                why: "surplus"
            }
        );
    }

    fn phones(os: &str, slots: u8) -> serde_json::Value {
        json!({"create":{"platform":"ios","models":["*"],"os":[os]},"slots":slots})
    }

    #[test]
    fn a_create_target_keeps_its_slots_and_starts_no_more_while_they_are_used() {
        let mut world = World::new(
            file(
                json!({"total":4,"ios":4,"boots":1}),
                json!([phones("26.*", 2)]),
            ),
            vec![Platform::Ios],
        );
        let (started, wait) = world.fill();
        assert_eq!(started, vec![(1, 0, false), (2, 0, false)]);
        let done = Decision::Wait {
            why: "all_ready",
            until: None,
        };
        assert_eq!(wait, done);
        // One makes a device and another holds one: two slots are two slots.
        world.slots[0].seen.reserved = true;
        world.slots[0].set(State::Starting, 1, None);
        world.slots[1].set(State::Held, 1, None);
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "boots",
                until: None
            }
        );
        world.slots[0].set(State::Held, 1, None);
        assert_eq!(world.decide(), done);
        world.slots[0] = SlotRecord::default();
        assert!(matches!(world.decide(), Decision::Spawn { slot: 1, .. }));
    }

    #[test]
    fn a_create_target_is_below_its_number_while_a_slot_is_missing_and_not_while_one_is_used() {
        let mut world = World::new(
            file(
                json!({"total":3,"ios":3,"boots":3}),
                json!([phones("26.*", 3)]),
            ),
            vec![Platform::Ios],
        );
        assert_eq!(world.view().started_level(0), (3, 0));
        world.fill();
        assert_eq!(world.view().started_level(0), (3, 3));
        // One makes a device, one is held: both slots do what they are for.
        world.slots[0].seen.reserved = true;
        world.slots[0].set(State::Provisioning, 1, None);
        world.slots[1].set(State::Held, 1, None);
        assert_eq!(world.view().started_level(0), (3, 3));
        // Its device is being deleted, and then the next worker starts.
        world.slots[1].set(State::Retiring, 1, None);
        assert_eq!(world.view().started_level(0), (3, 2));
        assert_eq!(world.view().short_of(0, "limit_memory"), "limit_memory");
        let id = world.file.targets[0].id().to_owned();
        put(&mut world.slots[1], &id, Platform::Ios, false, 1);
        assert_eq!(world.view().started_level(0), (3, 2));
        assert_eq!(world.view().short_of(0, "boots"), "starting");
    }

    #[test]
    fn an_open_slot_counts_against_every_limit_before_it_holds_a_device() {
        let targets = json!([phones("26.*", 2), {"baseline":"phone@1","ready":1}]);
        for (limits, memory, why) in [
            (json!({"total":2,"boots":2}), 64.0, "limit_total"),
            (json!({"total":3,"ios":2,"boots":2}), 64.0, "limit_ios"),
            (json!({"total":3,"boots":2}), 12.0, "limit_memory"),
        ] {
            let mut world = World::new(
                file(limits, targets.clone()),
                vec![Platform::Ios, Platform::Ios],
            );
            world.readings.memory_gb = Some(memory);
            let (started, wait) = world.fill();
            assert_eq!(started.len(), 2, "{why}");
            assert_eq!(wait, Decision::Wait { why, until: None });
        }
        // Each open slot will take a place in the pool, which somebody else may use too.
        let mut world = World::new(
            file(json!({"total":3,"boots":2}), targets),
            vec![Platform::Ios, Platform::Ios],
        );
        world.pool_room = both(2, 2);
        let (started, wait) = world.fill();
        assert_eq!(started.len(), 2);
        assert_eq!(
            wait,
            Decision::Wait {
                why: "pool_full",
                until: None
            }
        );
    }

    #[test]
    fn an_open_slot_with_rules_the_file_no_longer_has_is_given_back() {
        let limits = json!({"total":2,"boots":2});
        let mut world = World::new(
            file(limits.clone(), json!([phones("26.*", 1)])),
            vec![Platform::Ios],
        );
        world.fill();
        world.file = file(limits, json!([phones("27.*", 1)]));
        assert_eq!(
            world.decide(),
            Decision::Release {
                slot: 1,
                why: "surplus"
            }
        );
        // One that makes or holds a device for a booking is left alone.
        world.slots[0].seen.reserved = true;
        world.slots[0].set(State::Held, 1, None);
        assert!(matches!(world.decide(), Decision::Spawn { slot: 2, .. }));
    }

    /// The same room for both platforms: no pool slot is kept for one of them.
    fn both(any: usize, started: usize) -> PoolRooms {
        let room = PoolRoom { any, started };
        PoolRooms {
            ios: room,
            android: room,
        }
    }

    #[test]
    fn an_invalid_file_stops_filling_but_not_releasing_and_a_full_pool_waits() {
        let mut world = World::new(
            file(
                json!({"total":2,"boots":2}),
                json!([{"baseline":"phone@1","ready":2,"started":2}]),
            ),
            vec![Platform::Ios],
        );
        world.pool_room = both(1, 0);
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "pool_full",
                until: None
            },
            "a worker started by hand holds the started pool slot"
        );
        world.pool_room = both(2, 2);
        world.fill();
        world.blocked = Some("file_invalid");
        world.slots[1] = SlotRecord::default();
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "file_invalid",
                until: None
            }
        );
        world.readings.pressure = Some(2);
        assert_eq!(
            world.decide(),
            Decision::Release {
                slot: 1,
                why: "memory_pressure"
            }
        );
    }

    #[test]
    fn a_target_below_its_started_count_says_what_it_waits_for() {
        let mut world = World::new(
            file(
                json!({"total":3,"boots":3}),
                json!([{"baseline":"phone@1","ready":2,"started":2}]),
            ),
            vec![Platform::Ios],
        );
        assert_eq!(world.view().started_level(0), (2, 0));
        assert_eq!(world.view().short_of(0, "limit_memory"), "limit_memory");
        // One is ready, one is on its way, and a lease has a third.
        let now = world.now;
        for (index, state) in [State::Ready, State::Starting, State::Held]
            .into_iter()
            .enumerate()
        {
            put(&mut world.slots[index], "phone@1", Platform::Ios, true, now);
            world.slots[index].set(state, now, None);
        }
        assert_eq!(world.view().started_level(0), (2, 1));
        assert_eq!(world.view().short_of(0, "no_free_slot"), "starting");
        // The other one is ready without being started: nothing more is on its way.
        world.slots[1].warm = false;
        world.slots[1].set(State::Ready, now, None);
        assert_eq!(world.view().started_level(0), (2, 1));
        assert_eq!(world.view().short_of(0, "all_ready"), "unstarted_ready");
        world.targets[0].not_before = now + 1;
        assert_eq!(world.view().short_of(0, "all_ready"), "backoff");
        world.targets[0].stopped = true;
        assert_eq!(world.view().short_of(0, "all_ready"), "target_stopped");
    }

    #[test]
    fn learn_after_says_how_many_grants_teach_a_started_count() {
        let goal = |limits: serde_json::Value| {
            let mut world = World::new(
                file(
                    limits,
                    json!([{"baseline":"phone@1","ready":2,"started":"learn","most":2}]),
                ),
                vec![Platform::Ios],
            );
            world.learned.record_grant("phone@1", world.now, 1);
            let (started, _) = world.fill();
            started.iter().filter(|s| s.2).count()
        };
        assert_eq!(goal(json!({"boots":4})), 0);
        assert_eq!(goal(json!({"boots":4,"learn_after":1})), 1);
    }

    #[test]
    fn a_platforms_on_demand_slots_are_never_filled_with_started_or_other_devices() {
        let targets = json!([{"baseline":"phone@1","ready":3,"started":3},
            {"baseline":"pixel@1","ready":3,"started":3}]);
        let platforms = vec![Platform::Ios, Platform::Android];
        let run = |limits| {
            let mut world = World::new(file(limits, targets.clone()), platforms.clone());
            let (started, wait) = world.fill();
            let count = |target: usize, warm: bool| {
                started
                    .iter()
                    .filter(|s| s.1 == target && s.2 == warm)
                    .count()
            };
            (
                [
                    count(0, true),
                    count(0, false),
                    count(1, true),
                    count(1, false),
                ],
                wait,
            )
        };
        // One of the two iOS places is for unstarted devices.
        let (counts, _) = run(json!({"total":4,"ios":2,"android":2,"boots":4,"on_demand_ios":1}));
        assert_eq!(counts, [1, 1, 2, 0]);
        let (counts, _) =
            run(json!({"total":4,"ios":2,"android":2,"boots":4,"on_demand_android":1}));
        assert_eq!(counts, [2, 0, 1, 1]);
        // With no Android target at all, iOS still leaves the Android slot.
        let mut world = World::new(
            file(
                json!({"total":3,"ios":3,"boots":4,"on_demand_android":1}),
                json!([{"baseline":"phone@1","ready":3,"started":3}]),
            ),
            vec![Platform::Ios],
        );
        let (started, wait) = world.fill();
        assert_eq!(started.len(), 2);
        assert_eq!(
            wait,
            Decision::Wait {
                why: "kept_on_demand",
                until: None
            }
        );
    }

    #[test]
    fn a_pool_slot_kept_for_one_platform_is_no_room_for_the_other() {
        let mut world = World::new(
            file(json!({}), json!([{"baseline":"phone@1","ready":1}])),
            vec![Platform::Ios],
        );
        // Every free pool slot is kept for Android.
        world.pool_room.ios = PoolRoom::default();
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "pool_full",
                until: None
            }
        );
    }

    #[test]
    fn resume_after_says_how_long_readings_must_have_been_normal() {
        let mut world = World::new(
            file(
                json!({"resume_after":"10s"}),
                json!([{"baseline":"phone@1","ready":1}]),
            ),
            vec![Platform::Ios],
        );
        world.normal_since = world.now - 9_000;
        assert_eq!(
            world.decide(),
            Decision::Wait {
                why: "readings_settling",
                until: Some(world.now + 1_000)
            }
        );
        world.normal_since = world.now - 10_000;
        assert!(matches!(world.decide(), Decision::Spawn { .. }));
    }
}
