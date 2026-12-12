use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_secs(1);
const TIMEOUT: Duration = Duration::from_secs(5);
const COOLDOWN: Duration = Duration::from_secs(30);

pub fn threshold(text: &str) -> Result<u32, String> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (60..=95).contains(n))
        .ok_or_else(|| "Enter a whole temperature from 60 to 95 C.".into())
}

#[derive(Default)]
struct Cycle {
    retry_at: Option<Instant>,
    report_at: Option<Instant>,
}

impl Cycle {
    fn due(&self, now: Instant, temp: u32, limit: u32, elapsed: Duration) -> bool {
        elapsed < TIMEOUT && temp >= limit && self.retry_at.is_none_or(|at| now >= at)
    }
    fn recovered(&mut self, now: Instant, success: bool) {
        self.retry_at = Some(now + if success { COOLDOWN } else { TIMEOUT });
    }
    fn report_error(&mut self, now: Instant) -> bool {
        if self.report_at.is_some_and(|at| now < at) {
            return false;
        }
        self.report_at = Some(now + COOLDOWN);
        true
    }
}

pub struct Monitor {
    request: mpsc::SyncSender<()>,
    running: Arc<AtomicBool>,
    operation: Arc<Mutex<Option<Instant>>>,
    reported: Option<Instant>,
}

impl Monitor {
    pub fn start(
        limit: Arc<AtomicU32>,
        mut read: impl FnMut() -> Result<u32, String> + Send + 'static,
        recover: impl Fn() -> Result<String, String> + Send + 'static,
        notify: impl Fn(bool, String) + Send + 'static,
    ) -> Self {
        let (request, receive) = mpsc::sync_channel(1);
        let running = Arc::new(AtomicBool::new(true));
        let operation = Arc::new(Mutex::new(None));
        let state = Self {
            request,
            running: running.clone(),
            operation: operation.clone(),
            reported: None,
        };
        std::thread::spawn(move || {
            let mut cycle = Cycle::default();
            let mut manual = false;
            while running.load(Ordering::Acquire) {
                let start = Instant::now();
                *operation.lock().unwrap() = Some(start);
                let reading = read();
                if !running.load(Ordering::Acquire) {
                    break;
                }
                let threshold = limit.load(Ordering::Acquire);
                let now = Instant::now();
                match reading {
                    Ok(temp) if cycle.due(now, temp, threshold, now - start) => {
                        let (success, message) = match recover() {
                            Ok(message) => (true, message),
                            Err(message) => (false, message),
                        };
                        cycle.recovered(Instant::now(), success);
                        notify(success, message);
                    }
                    Ok(temp) if manual && now - start < TIMEOUT => {
                        let message = if temp < threshold {
                            "below threshold"
                        } else {
                            "recovery cooldown active"
                        };
                        notify(true, format!("{temp} C: {message}"));
                    }
                    Err(e) if manual || cycle.report_error(now) => notify(false, e),
                    _ => {}
                }
                *operation.lock().unwrap() = None;
                match receive.recv_timeout(POLL) {
                    Ok(()) => manual = true,
                    Err(mpsc::RecvTimeoutError::Timeout) => manual = false,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });
        state
    }
    pub fn check(&self) {
        let _ = self.request.try_send(());
    }
    pub fn timed_out(&mut self) -> bool {
        let start = *self.operation.lock().unwrap();
        if start.is_some_and(|t| t.elapsed() >= TIMEOUT) && self.reported != start {
            self.reported = start;
            return true;
        }
        false
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retries_and_stale_reads() {
        let now = Instant::now();
        let mut c = Cycle::default();
        assert!(!c.due(now, 90, 85, TIMEOUT));
        assert!(!c.due(now, 84, 85, Duration::ZERO));
        assert!(c.due(now, 85, 85, Duration::ZERO));
        for (ok, wait) in [(false, TIMEOUT), (true, COOLDOWN)] {
            c.recovered(now, ok);
            assert!(!c.due(now + wait - POLL, 90, 85, POLL));
            assert!(c.due(now + wait, 90, 85, POLL));
        }
        for s in ["", "85.5", "59", "96"] {
            assert!(threshold(s).is_err());
        }
        for s in ["60", "85", "95"] {
            assert!(threshold(s).is_ok());
        }
    }
    #[test]
    fn blocked_gpu_does_not_stall_another_or_recover_after_stop() {
        let limit = Arc::new(AtomicU32::new(85));
        let (started, wait_start) = mpsc::channel();
        let (resume, blocked) = mpsc::channel();
        let (write, writes) = mpsc::channel();
        let first = Monitor::start(
            limit.clone(),
            move || {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(99)
            },
            move || {
                write.send(()).unwrap();
                Ok(String::new())
            },
            |_, _| {},
        );
        wait_start.recv_timeout(POLL).unwrap();
        let (tx, rx) = mpsc::channel();
        let second = Monitor::start(
            limit,
            || Ok(90),
            || Ok(String::new()),
            move |ok, _| {
                let _ = tx.send(ok);
            },
        );
        assert!(rx.recv_timeout(POLL).unwrap());
        drop(first);
        resume.send(()).unwrap();
        assert_eq!(
            writes.recv_timeout(POLL),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        drop(second);
    }
}
