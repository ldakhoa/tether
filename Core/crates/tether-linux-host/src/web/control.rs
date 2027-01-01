//! One explicitly enabled browser controls the private slots while connected.
//! Invalidate previous agent permits, even after that browser disconnects.
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use tether_core::device_holds::{AgentWork, DeviceHolds, WorkChange, WorkPermit};

#[derive(Default)]
struct State {
    generation: u64,
    browser: bool,
    active: usize,
}

#[derive(Default)]
pub struct Control(Mutex<State>);

pub struct Browser {
    control: Arc<Control>,
}
struct Permit {
    control: Arc<Control>,
    generation: u64,
}
struct Ticket {
    control: Arc<Control>,
}

impl Control {
    pub fn take(self: &Arc<Self>) -> Option<Browser> {
        let mut state = self.0.lock().unwrap();
        if state.browser || state.active != 0 {
            return None;
        }
        state.browser = true;
        state.generation += 1;
        Some(Browser {
            control: self.clone(),
        })
    }
    fn available(&self) -> Result<u64, String> {
        let state = self.0.lock().unwrap();
        if state.browser {
            Err("The paired browser has control. Check the device after it disconnects.".into())
        } else {
            Ok(state.generation)
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.control.0.lock().unwrap().browser = false;
    }
}

#[async_trait]
impl DeviceHolds for Control {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        self.available().map(drop)
    }
    async fn release(&self, _: &str) -> bool {
        false
    }
    async fn claim_work(self: Arc<Self>, _: &str) -> Result<Arc<dyn WorkPermit>, String> {
        let generation = self.available()?;
        Ok(Arc::new(Permit {
            control: self,
            generation,
        }))
    }
}

#[async_trait]
impl WorkPermit for Permit {
    async fn begin(&self) -> Option<Box<dyn AgentWork>> {
        let mut state = self.control.0.lock().unwrap();
        if state.browser || state.generation != self.generation {
            return None;
        }
        state.active += 1;
        Some(Box::new(Ticket {
            control: self.control.clone(),
        }))
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.control.0.lock().unwrap().active -= 1;
    }
}

#[async_trait]
impl AgentWork for Ticket {
    async fn finish(self: Box<Self>, _: WorkChange) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn takeover_never_revives_an_old_permit() {
        let control = Arc::new(Control::default());
        let permit = control.clone().claim_work("left").await.unwrap();
        let work = permit.begin().await.unwrap();
        assert!(control.take().is_none());
        drop(work);
        let browser = control.take().unwrap();
        assert!(permit.begin().await.is_none());
        assert!(control.clone().claim_work("left").await.is_err());
        assert!(control.take().is_none());
        drop(browser);
        assert!(permit.begin().await.is_none());
        assert!(control.claim_work("left").await.is_ok());
    }
}
