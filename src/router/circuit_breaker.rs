use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Closed,   // Normal operation
    Open,     // Failing, reject requests
    HalfOpen, // Testing if recovered
}

// The Circuit Breaker uses Atomic fields alongside an unsynchronized `Instant` wrapped 
// in an unsafe block (not shown here, but typically atomic u64 mapping) or a RwLock
// in more advanced setups. Here we use atomics for fast failure counting.
#[derive(Debug)]
pub struct CircuitBreaker {
    max_failures: usize,
    timeout: Duration,
    failures: AtomicUsize,
    state: parking_lot::RwLock<State>,
    last_failure_time: parking_lot::RwLock<Option<Instant>>,
}

impl CircuitBreaker {
    pub fn new(max_failures: usize, timeout: Duration) -> Self {
        Self {
            max_failures,
            timeout,
            failures: AtomicUsize::new(0),
            state: parking_lot::RwLock::new(State::Closed),
            last_failure_time: parking_lot::RwLock::new(None),
        }
    }

    pub fn is_allowed(&self) -> bool {
        let state = *self.state.read();
        match state {
            State::Closed => true,
            State::Open => {
                let last_failure = *self.last_failure_time.read();
                if let Some(time) = last_failure {
                    if time.elapsed() >= self.timeout {
                        *self.state.write() = State::HalfOpen;
                        return true;
                    }
                }
                false
            }
            State::HalfOpen => true, // allow one request through
        }
    }

    pub fn record_success(&self) {
        self.failures.store(0, Ordering::Release);
        *self.state.write() = State::Closed;
        *self.last_failure_time.write() = None;
    }

    pub fn record_failure(&self) {
        let prev = self.failures.fetch_add(1, Ordering::AcqRel);
        if prev + 1 >= self.max_failures {
            *self.state.write() = State::Open;
            *self.last_failure_time.write() = Some(Instant::now());
        }
    }
}
