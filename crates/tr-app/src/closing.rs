//! Background work that must get a chance to finish before the app exits,
//! such as telling the host that a session is over.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

type Count = (Mutex<usize>, Condvar);

#[derive(Default)]
pub struct Closing(Arc<Count>);

/// Counts one piece of work as done when dropped, even by a panic.
struct Done(Arc<Count>);

impl Drop for Done {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        self.0.1.notify_all();
    }
}

impl Closing {
    pub fn run(&self, work: impl FnOnce() + Send + 'static) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        let done = Done(self.0.clone());
        std::thread::spawn(move || {
            let _done = done;
            work();
        });
    }

    /// Block until everything is done, `limit` at most. False when it ran
    /// out of time.
    pub fn wait(&self, limit: Duration) -> bool {
        let count = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (left, _) = self
            .0
            .1
            .wait_timeout_while(count, limit, |n| *n > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *left == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    const LONG: Duration = Duration::from_secs(10);

    #[test]
    fn nothing_running_does_not_wait() {
        assert!(Closing::default().wait(Duration::ZERO));
    }

    #[test]
    fn waits_for_all_of_them() {
        let c = Closing::default();
        let finished = Arc::new(AtomicUsize::new(0));
        for ms in [5, 60, 30] {
            let f = finished.clone();
            c.run(move || {
                std::thread::sleep(Duration::from_millis(ms));
                f.fetch_add(1, Ordering::SeqCst);
            });
        }
        assert!(c.wait(LONG));
        assert_eq!(finished.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_stuck_one_does_not_hold_the_exit() {
        let c = Closing::default();
        let (release, stuck) = mpsc::channel::<()>();
        c.run(move || {
            let _ = stuck.recv();
        });
        assert!(!c.wait(Duration::from_millis(20)));
        drop(release);
        assert!(c.wait(LONG));
    }

    #[test]
    fn a_panic_counts_as_done() {
        let c = Closing::default();
        c.run(|| panic!("expected by the test"));
        assert!(c.wait(LONG));
    }
}
