//! Bounded listing work on macOS. A second worker can take over when a filesystem call stalls.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

use super::Gen;

const MAX_WORKERS: usize = 2;

type Work = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    active: usize,
    pending: Option<(Gen, Work)>,
}

#[derive(Default)]
pub(super) struct ListWorkers(Arc<Mutex<State>>);

impl ListWorkers {
    pub(super) fn enqueue(
        &self,
        current: &AtomicU64,
        generation: Gen,
        run: impl FnOnce() + Send + 'static,
    ) -> io::Result<()> {
        let mut state = self.0.lock();
        if current.load(Ordering::Acquire) != generation {
            return Ok(());
        }
        state.pending = Some((generation, Box::new(run)));
        if state.active == MAX_WORKERS {
            return Ok(());
        }
        let queue = Arc::clone(&self.0);
        let spawn = std::thread::Builder::new()
            .name(format!("list-{generation}"))
            .spawn(move || run_jobs(&queue));
        let result = match spawn {
            Ok(_) => {
                // The new worker needs this lock before it can take a request.
                state.active += 1;
                Ok(())
            }
            Err(_) if state.active != 0 => Ok(()), // The remaining worker can take it.
            Err(err) => {
                state.pending = None;
                Err(err)
            }
        };
        drop(state);
        result
    }

    pub(super) fn discard_stale(&self, current: &AtomicU64) {
        let mut state = self.0.lock();
        let current = current.load(Ordering::Acquire);
        if state
            .pending
            .as_ref()
            .is_some_and(|(generation, _)| *generation != current)
        {
            state.pending = None;
        }
    }
}

fn run_jobs(queue: &Mutex<State>) {
    loop {
        let mut state = queue.lock();
        let Some((_, run)) = state.pending.take() else {
            state.active -= 1;
            drop(state);
            return;
        };
        drop(state);
        // A panic from the result sink must not discard this worker's slot or the pending job.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err() {
            log::error!("directory listing result sink panicked");
        }
    }
}
