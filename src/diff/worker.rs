use std::fmt;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver, RecvTimeoutError, Sender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ropey::Rope;

use crate::diff::{DiffOptions, DiffResult, engine};

struct DiffRequest {
    job_id: u64,
    left: Rope,
    right: Rope,
    left_revision: u64,
    right_revision: u64,
    options: DiffOptions,
    options_generation: u64,
    immediate: bool,
}

/// Non-blocking, channel-backed background diff worker that debounces rapid edits
/// and cancels superseded jobs using `O(1)` `Rope` clones.
pub struct DiffWorker {
    tx: Option<Sender<DiffRequest>>,
    rx: Receiver<DiffResult>,
    latest_job_id: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
}

impl fmt::Debug for DiffWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiffWorker")
            .field("latest_job_id", &self.latest_job_id.load(Ordering::Relaxed))
            .finish()
    }
}

impl DiffWorker {
    pub fn spawn() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<DiffRequest>();
        let (res_tx, res_rx) = mpsc::channel::<DiffResult>();
        let latest_job_id = Arc::new(AtomicU64::new(0));
        let worker_job_id = Arc::clone(&latest_job_id);

        let handle = thread::Builder::new()
            .name("reflex-diff-worker".to_string())
            .spawn(move || worker_loop(req_rx, res_tx, worker_job_id))
            .expect("spawn reflex-diff-worker thread");

        Self {
            tx: Some(req_tx),
            rx: res_rx,
            latest_job_id,
            handle: Some(handle),
        }
    }

    /// Schedules a background diff computation for the given `Rope` snapshots.
    /// Any older in-flight or queued jobs are automatically superseded.
    #[allow(clippy::too_many_arguments)]
    pub fn schedule(
        &self,
        left: Rope,
        right: Rope,
        left_revision: u64,
        right_revision: u64,
        options: DiffOptions,
        options_generation: u64,
        immediate: bool,
    ) -> u64 {
        let job_id = self.latest_job_id.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(tx) = &self.tx {
            let _ = tx.send(DiffRequest {
                job_id,
                left,
                right,
                left_revision,
                right_revision,
                options,
                options_generation,
                immediate,
            });
        }
        job_id
    }

    /// Drains all completed results without blocking and returns the newest one, if any.
    pub fn try_recv_latest(&self) -> Option<DiffResult> {
        let mut latest = None;
        while let Ok(res) = self.rx.try_recv() {
            latest = Some(res);
        }
        latest
    }

    /// Cancels any queued or in-flight background jobs and drains stale results.
    pub fn cancel_pending(&self) {
        self.latest_job_id.fetch_add(1, Ordering::AcqRel);
        while self.rx.try_recv().is_ok() {}
    }

    /// Blocking receive with timeout (useful for tests).
    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<DiffResult> {
        let first = self.rx.recv_timeout(timeout).ok()?;
        let mut latest = first;
        while let Ok(newer) = self.rx.try_recv() {
            latest = newer;
        }
        Some(latest)
    }
}

impl Drop for DiffWorker {
    fn drop(&mut self) {
        // Close sender first so the background thread wakes up and exits cleanly.
        self.tx.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    req_rx: Receiver<DiffRequest>,
    res_tx: Sender<DiffResult>,
    latest_job_id: Arc<AtomicU64>,
) {
    loop {
        let Ok(mut req) = req_rx.recv() else {
            break;
        };

        // Debounce rapid keystrokes while guaranteeing periodic updates under sustained bursts.
        if !req.immediate && req.options.debounce_ms > 0 {
            let debounce = Duration::from_millis(req.options.debounce_ms);
            let burst_start = Instant::now();
            let max_burst = debounce.saturating_mul(3);
            let mut deadline = burst_start + debounce;

            loop {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                match req_rx.recv_timeout(deadline.saturating_duration_since(now)) {
                    Ok(newer) => {
                        req = newer;
                        if req.immediate || req.options.debounce_ms == 0 {
                            break;
                        }
                        let next_debounce = Duration::from_millis(req.options.debounce_ms);
                        let cap = burst_start + max_burst;
                        deadline = (Instant::now() + next_debounce).min(cap);
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }

        // Always drain any already-queued newer snapshots before running the diff.
        while let Ok(newer) = req_rx.try_recv() {
            req = newer;
        }

        // Skip stale jobs before computing.
        if req.job_id < latest_job_id.load(Ordering::Acquire) {
            continue;
        }

        let result = engine::compute_diff(
            &req.left,
            &req.right,
            &req.options,
            req.left_revision,
            req.right_revision,
            req.options_generation,
        );

        // Drop stale result if another edit arrived while computing.
        if req.job_id < latest_job_id.load(Ordering::Acquire) {
            continue;
        }

        if res_tx.send(result).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_debounces_burst_edits_and_returns_latest_revision() {
        let worker = DiffWorker::spawn();
        let opts = DiffOptions {
            debounce_ms: 20,
            ..DiffOptions::default()
        };

        // Fire 10 rapid edits; worker should coalesce and return the final revision (10).
        for rev in 1..=10u64 {
            let left = Rope::from_str(&format!("line 1\nedit {rev}\nline 3"));
            let right = Rope::from_str("line 1\noriginal\nline 3");
            worker.schedule(left, right, rev, 0, opts, 0, false);
        }

        let res = worker
            .recv_timeout(Duration::from_secs(2))
            .expect("worker produced diff result");
        assert_eq!(res.left_revision, 10);
        assert_eq!(res.stats.hunks, 1);
        assert_eq!(res.stats.modified, 1);
        assert_eq!(res.stats.added, 1);
        assert_eq!(res.stats.removed, 1);
    }

    #[test]
    fn worker_immediate_mode_computes_without_debounce_delay() {
        let worker = DiffWorker::spawn();
        let opts = DiffOptions {
            debounce_ms: 500,
            ..DiffOptions::default()
        };

        let start = Instant::now();
        worker.schedule(
            Rope::from_str("alpha\nbeta"),
            Rope::from_str("alpha\ngamma"),
            1,
            1,
            opts,
            1,
            true,
        );

        let res = worker
            .recv_timeout(Duration::from_millis(250))
            .expect("immediate diff returned quickly");
        assert!(start.elapsed() < Duration::from_millis(250));
        assert_eq!(res.stats.hunks, 1);
        assert_eq!(res.options_generation, 1);
    }
}
