//! Separate launch and compiler gates. Neither limits already open Sky requests.
use std::sync::{Condvar, Mutex};

pub struct Gate {
    active: Mutex<usize>,
    ready: Condvar,
    limit: usize,
}
pub struct Permit<'a>(&'a Gate);
impl Gate {
    pub const fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            ready: Condvar::new(),
            limit,
        }
    }
    pub fn acquire(&self) -> Permit<'_> {
        let mut active = self
            .ready
            .wait_while(self.active.lock().unwrap(), |count| *count >= self.limit)
            .unwrap();
        *active += 1;
        Permit(self)
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap() -= 1;
        self.0.ready.notify_one();
    }
}
