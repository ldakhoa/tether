//! A gesture belongs to one page and one concrete session, even after its
//! emulator slot has been reused. Hold browser control through the last lift.
use super::control::Browser;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use tether_core::{
    device::DeviceSession,
    model::{Point, TouchPhase, TouchPoint},
};
use tokio::task::JoinHandle;

struct Gesture {
    session: Arc<dyn DeviceSession>,
    down: BTreeMap<u8, Point>,
}

pub struct Touches {
    browser: Arc<Browser>,
    active: HashMap<String, Gesture>,
    lifting: Vec<JoinHandle<()>>,
}

impl Touches {
    pub fn new(browser: Browser) -> Self {
        Self {
            browser: Arc::new(browser),
            active: HashMap::new(),
            lifting: Vec::new(),
        }
    }

    pub async fn send(
        &mut self,
        id: &str,
        session: Arc<dyn DeviceSession>,
        points: &[TouchPoint],
    ) -> Option<()> {
        let gesture = self.active.entry(id.to_owned()).or_insert_with(|| Gesture {
            session: session.clone(),
            down: BTreeMap::new(),
        });
        if !Arc::ptr_eq(&gesture.session, &session) {
            self.cancel(id);
            return None;
        }

        let mut next = gesture.down.clone();
        for point in points {
            let valid = match point.phase {
                TouchPhase::Began => next.insert(point.finger, point.location).is_none(),
                TouchPhase::Moved => next.insert(point.finger, point.location).is_some(),
                TouchPhase::Ended | TouchPhase::Cancelled => next.remove(&point.finger).is_some(),
            };
            if !valid {
                self.cancel(id);
                return None;
            }
        }
        // A cancelled write may already have reached Android. Keep even the
        // fingers being lifted until the session acknowledges this update.
        for point in points {
            gesture.down.insert(point.finger, point.location);
        }
        if session.send_touches(points).await.is_err() {
            self.cancel(id);
            return None;
        }
        gesture.down = next;
        if gesture.down.is_empty() {
            self.active.remove(id);
        }
        Some(())
    }

    /// A stream end can arrive inside select! while another message is ready.
    /// Detach the cleanup so cancellation of the next frame cannot interrupt it.
    pub fn cancel(&mut self, id: &str) {
        if let Some(gesture) = self.active.remove(id)
            && !gesture.down.is_empty()
        {
            self.lifting.push(gesture.lift(self.browser.clone()));
        }
    }

    pub async fn finish_lifts(&mut self) {
        for task in self.lifting.drain(..) {
            let _ = task.await;
        }
    }
}

impl Gesture {
    fn lift(self, browser: Arc<Browser>) -> JoinHandle<()> {
        tokio::spawn(async move {
            let points: Vec<_> = self
                .down
                .into_iter()
                .map(|(finger, at)| TouchPoint::new(finger, TouchPhase::Cancelled, at))
                .collect();
            let _ = self.session.send_touches(&points).await;
            drop(browser);
        })
    }
}

impl Drop for Touches {
    fn drop(&mut self) {
        for (_, gesture) in self.active.drain() {
            drop(gesture.lift(self.browser.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::control::Control;
    use super::*;
    use TouchPhase::*;
    use tether_core::testing::{FakeEvent, FakeSession, sample_devices};

    fn point(finger: u8, phase: TouchPhase, x: f64) -> TouchPoint {
        TouchPoint::new(finger, phase, Point::new(x, 5.0))
    }

    fn session() -> Arc<FakeSession> {
        Arc::new(FakeSession::new(sample_devices("fixture").remove(0)))
    }

    #[tokio::test]
    async fn disconnect_lifts_every_active_finger_before_control_changes_hands() {
        let control = Arc::new(Control::default());
        let mut page = Touches::new(control.take().unwrap());
        let first = session();
        let other = session();
        page.send(
            "first",
            first.clone(),
            &[point(0, Began, 1.), point(2, Began, 2.)],
        )
        .await
        .unwrap();
        page.send("first", first.clone(), &[point(0, Moved, 3.)])
            .await
            .unwrap();
        page.send("other", other.clone(), &[point(0, Began, 4.)])
            .await
            .unwrap();
        page.send("other", other.clone(), &[point(0, Ended, 4.)])
            .await
            .unwrap();
        drop(page);
        // No task switch yet. The cleanup still owns the original browser grant.
        assert!(control.take().is_none());
        let grant = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let Some(grant) = control.take() {
                    return grant;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let mut next = Touches::new(grant);
        assert_eq!(
            first.touches().last(),
            Some(&(Cancelled, Point::new(3., 5.)))
        );
        assert!(
            first
                .events()
                .iter()
                .any(|e| matches!(e, FakeEvent::ExtraTouch(t) if *t == point(2, Cancelled, 2.)))
        );
        assert_eq!(other.touches().len(), 2);
        next.send("first", first.clone(), &[point(0, Began, 6.)])
            .await
            .unwrap();
        next.send("first", first.clone(), &[point(0, Ended, 6.)])
            .await
            .unwrap();
        assert_eq!(first.touches().last(), Some(&(Ended, Point::new(6., 5.))));
    }

    #[tokio::test]
    async fn stopping_one_mirror_or_replacing_a_slot_never_lifts_on_another_session() {
        let control = Arc::new(Control::default());
        let mut page = Touches::new(control.take().unwrap());
        let first = session();
        let other = session();
        let replacement = session();
        page.send("first", first.clone(), &[point(0, Began, 1.)])
            .await
            .unwrap();
        page.send("other", other.clone(), &[point(0, Began, 2.)])
            .await
            .unwrap();
        page.cancel("first");
        page.cancel("first");
        page.finish_lifts().await;
        assert_eq!(
            first.touches(),
            [(Began, Point::new(1., 5.)), (Cancelled, Point::new(1., 5.))]
        );
        assert_eq!(other.touches().len(), 1);
        assert!(
            page.send("other", replacement.clone(), &[point(0, Moved, 3.)])
                .await
                .is_none()
        );
        page.finish_lifts().await;
        assert!(replacement.touches().is_empty());
        assert_eq!(
            other.touches().last(),
            Some(&(Cancelled, Point::new(2., 5.)))
        );
        assert!(
            page.send("other", replacement.clone(), &[point(0, Moved, 4.)])
                .await
                .is_none()
        );
        assert!(replacement.touches().is_empty());
    }
}
