use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tether_hub_link::agent::DeviceAgent;

use super::*;
use crate::guest::tests::{EMULATOR, Mac, SIMULATOR};

/// The live path of a machine, with what it was told.
#[derive(Default)]
struct Glass {
    touches: Mutex<Vec<TouchPoint>>,
    broken: AtomicBool,
}

struct Still;

impl Feed for Still {
    fn keyframe(&self) {}
}

#[async_trait]
impl DeviceScreens for Glass {
    async fn open(&self, _: String, _: Options, _: Arc<Pictures>) -> Result<Box<dyn Feed>, Code> {
        Ok(Box::new(Still))
    }

    async fn send_touches(&self, _: &str, touches: &[TouchPoint]) -> Result<(), Code> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(Code::DeviceFailed);
        }
        self.touches.lock().unwrap().extend(touches);
        Ok(())
    }
}

impl Glass {
    fn told(&self) -> Vec<TouchPoint> {
        std::mem::take(&mut self.touches.lock().unwrap())
    }
}

struct World {
    mac: Mac,
    glass: Arc<Glass>,
    agent: Arc<dyn DeviceAgent>,
    screen: Arc<dyn ScreenDevice>,
}

async fn world(device: &'static str, watching: bool) -> World {
    let mac = Mac::new(device, None);
    let glass = Arc::new(Glass::default());
    let agent = crate::open(crate::Opening {
        watching,
        unattended: false,
        screens: Some(glass.clone()),
        ..mac.opening(None, None)
    })
    .unwrap();
    agent.claim().await.unwrap();
    let screen = agent.lease_device().unwrap().screen().unwrap();
    World {
        mac,
        glass,
        agent,
        screen,
    }
}

fn touch(finger: u8, phase: Phase, x: f64, y: f64) -> Touch {
    Touch {
        finger,
        phase,
        x,
        y,
    }
}

fn done(down: bool) -> Touched {
    Touched {
        result: Ok(()),
        down,
    }
}

fn refused(code: Code, down: bool) -> Touched {
    Touched {
        result: Err(code),
        down,
    }
}

#[tokio::test]
async fn touches_reach_the_device_in_points_and_only_when_they_fit() {
    let world = world(SIMULATOR, true).await;
    let screen = &world.screen;
    let inputs = screen.inputs().await;
    assert_eq!(inputs.fingers, 2);
    assert!(inputs.features.contains(&"touch"));

    // A finger that never began, and one more than the device has.
    let wrong = [touch(0, Phase::Move, 0.5, 0.5)];
    assert_eq!(
        screen.touch(&wrong).await,
        refused(Code::WrongFinger, false)
    );
    let third = [touch(2, Phase::Begin, 0.5, 0.5)];
    assert_eq!(
        screen.touch(&third).await,
        refused(Code::Unsupported, false)
    );
    assert!(world.glass.told().is_empty());

    assert_eq!(
        screen.touch(&[touch(0, Phase::Begin, 0.5, 0.25)]).await,
        done(true)
    );
    let size = world.mac.session().display_info().unwrap().point_size();
    let at = Point::new(size.width / 2.0, size.height / 4.0);
    assert_eq!(
        world.glass.told(),
        [TouchPoint::new(0, TouchPhase::Began, at)]
    );
    let twice = [touch(0, Phase::Begin, 0.5, 0.5)];
    assert_eq!(screen.touch(&twice).await, refused(Code::WrongFinger, true));
    let two = [
        touch(0, Phase::End, 0.5, 0.5),
        touch(1, Phase::Begin, 0.1, 0.1),
    ];
    assert_eq!(screen.touch(&two).await, done(true));
    assert_eq!(
        screen.touch(&[touch(1, Phase::End, 0.1, 0.1)]).await,
        done(false)
    );
    // One cleanup serves the whole hold.
    assert_eq!(world.mac.sessions.restores.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_emulator_takes_five_fingers() {
    let world = world(EMULATOR, true).await;
    assert_eq!(world.screen.inputs().await.fingers, MAX_FINGERS);
}

#[tokio::test]
async fn a_takeover_in_the_middle_of_a_drag_lifts_the_finger_where_it_was() {
    let world = world(SIMULATOR, true).await;
    let screen = &world.screen;
    screen.touch(&[touch(0, Phase::Begin, 0.0, 0.0)]).await;
    screen.touch(&[touch(0, Phase::Move, 1.0, 1.0)]).await;
    world.glass.told();

    // What the device sessions run before they give the device to anyone else.
    let restore = world.mac.sessions.restores.lock().unwrap()[0].clone();
    assert_eq!(restore.kind(), "holdTouches");
    world.glass.broken.store(true, Ordering::SeqCst);
    assert!(!restore.run().await, "the finger is still down");
    world.glass.broken.store(false, Ordering::SeqCst);
    assert!(restore.run().await);
    let size = world.mac.session().display_info().unwrap().point_size();
    let at = Point::new(size.width, size.height);
    assert_eq!(
        world.glass.told(),
        [TouchPoint::new(0, TouchPhase::Cancelled, at)]
    );

    // The socket may not know yet that the hold is over.
    let late = [touch(0, Phase::Begin, 0.5, 0.5)];
    assert_eq!(screen.touch(&late).await, refused(Code::HoldEnded, false));
    assert!(screen.lift().await && restore.run().await);
    assert!(world.glass.told().is_empty());
}

#[tokio::test]
async fn a_device_that_fails_keeps_the_finger_on_the_list_until_it_is_lifted() {
    let world = world(SIMULATOR, true).await;
    let screen = &world.screen;
    world.glass.broken.store(true, Ordering::SeqCst);
    let begin = [touch(0, Phase::Begin, 0.5, 0.5)];
    assert_eq!(
        screen.touch(&begin).await,
        refused(Code::DeviceFailed, true)
    );
    assert!(!screen.lift().await);
    world.glass.broken.store(false, Ordering::SeqCst);
    assert!(screen.lift().await);
    assert_eq!(world.glass.told()[0].phase, TouchPhase::Cancelled);
    assert_eq!(screen.touch(&begin).await, done(true));
}

#[tokio::test]
async fn nobody_touches_a_device_without_its_hold_or_watches_where_that_is_off() {
    let world = world(SIMULATOR, false).await;
    let pictures = Arc::new(Pictures::new(tether_hub_link::lease::screen::Codec::H264));
    let options = Options { jpeg_fps: None };
    let opened = world.screen.open(options, pictures).await;
    assert_eq!(opened.err(), Some(Code::WatchingOff));

    world.agent.release().await;
    let begin = [touch(0, Phase::Begin, 0.5, 0.5)];
    assert_eq!(
        world.screen.touch(&begin).await,
        refused(Code::HoldEnded, false)
    );
    assert!(world.glass.told().is_empty());
}

#[tokio::test]
async fn a_machine_that_offers_no_screens_has_none() {
    let mac = Mac::new(SIMULATOR, None);
    let agent = mac.open(None);
    agent.claim().await.unwrap();
    assert!(agent.lease_device().unwrap().screen().is_none());
}
