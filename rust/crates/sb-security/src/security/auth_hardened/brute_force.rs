//! `BruteForceProtection`: failures per key, with lockouts that double.

use hashlink::LinkedHashMap;
use sb_js::number::{js_max, js_min};

use crate::security::entropy::now;

/// Largest lockout multiplier (2^n escalation is capped here).
const MAX_LOCKOUT_ESCALATION: f64 = 32.0;
/// Default cap on tracked keys (source IPs); stale and then oldest entries go first.
const DEFAULT_MAX_TRACKED_KEYS: f64 = 10_000.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct BruteForceOptions {
    /// How long after its last failure an unlocked key is forgotten. Defaults to the longest
    /// lockout (base × 32), so the count survives lock expiry and the escalation can build up.
    pub forget_after_ms: Option<f64>,
    /// Maximum number of keys held at once.
    pub max_tracked_keys: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
struct Record {
    count: f64,
    lock_until: f64,
    last_failure_at: f64,
}

/// What `canAttempt` answers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attempt {
    pub allowed: bool,
    /// Seconds.
    pub retry_after: Option<f64>,
}

#[derive(Debug)]
pub struct BruteForceProtection {
    attempts: LinkedHashMap<String, Record>,
    max_attempts: f64,
    lockout_duration: f64,
    forget_after_ms: f64,
    max_tracked_keys: f64,
}

impl Default for BruteForceProtection {
    fn default() -> Self {
        Self::new(None, None, BruteForceOptions::default())
    }
}

impl BruteForceProtection {
    /// `new BruteForceProtection(maxAttempts = 5, lockoutDuration = 30 min, options = {})`.
    pub fn new(
        max_attempts: Option<f64>,
        lockout_duration: Option<f64>,
        options: BruteForceOptions,
    ) -> Self {
        let lockout_duration = lockout_duration.unwrap_or(30.0 * 60.0 * 1000.0);
        Self {
            attempts: LinkedHashMap::new(),
            max_attempts: js_max(1.0, max_attempts.unwrap_or(5.0)),
            lockout_duration,
            forget_after_ms: options
                .forget_after_ms
                .unwrap_or(lockout_duration * MAX_LOCKOUT_ESCALATION),
            max_tracked_keys: js_max(
                1.0,
                options.max_tracked_keys.unwrap_or(DEFAULT_MAX_TRACKED_KEYS),
            ),
        }
    }

    /// Check if login is allowed.
    pub fn can_attempt(&mut self, key: &str) -> Attempt {
        let record = self.attempts.get(key).copied();
        let now = now();

        let Some(record) = record else {
            return Attempt {
                allowed: true,
                retry_after: None,
            };
        };

        if record.lock_until > 0.0 && now < record.lock_until {
            return Attempt {
                allowed: false,
                retry_after: Some(((record.lock_until - now) / 1000.0).ceil()),
            };
        }

        // SEC-13: an expired lock no longer resets the count; the key is forgotten only once
        // it has been quiet long.
        if self.is_stale(&record, now) {
            self.attempts.remove(key);
        }
        Attempt {
            allowed: true,
            retry_after: None,
        }
    }

    /// Record a failed attempt with escalating lockout: at `maxAttempts` failures the key locks
    /// for the base duration, and the lock doubles every further `maxAttempts` failures (up to
    /// 32x). After the first lockout every failure re-locks at once.
    pub fn record_failure(&mut self, key: &str) {
        let now = now();
        let mut record = match self.attempts.get(key) {
            Some(existing) if !self.is_stale(existing, now) => *existing,
            _ => Record {
                count: 0.0,
                lock_until: 0.0,
                last_failure_at: now,
            },
        };
        record.count += 1.0;
        record.last_failure_at = now;
        if record.count >= self.max_attempts {
            let escalation = js_min(
                2_f64.powf((record.count / self.max_attempts).floor() - 1.0),
                MAX_LOCKOUT_ESCALATION,
            );
            record.lock_until = now + self.lockout_duration * escalation;
        }
        // Re-insert so the order is least-recently-failed first (eviction order).
        self.attempts.remove(key);
        self.attempts.insert(key.to_owned(), record);
        if self.attempts.len() as f64 > self.max_tracked_keys {
            self.evict(now);
        }
    }

    /// Number of keys currently tracked (bounded by `maxTrackedKeys`).
    pub fn tracked_key_count(&self) -> usize {
        self.attempts.len()
    }

    fn is_stale(&self, record: &Record, now: f64) -> bool {
        now >= record.lock_until && now - record.last_failure_at >= self.forget_after_ms
    }

    /// SEC-13: drop stale keys, then the least recently failed ones, down to 90% of the cap (so
    /// a flood of new keys does not pay a full sweep per failure).
    fn evict(&mut self, now: f64) {
        let forget_after_ms = self.forget_after_ms;
        self.attempts.retain(|_, record| {
            !(now >= record.lock_until && now - record.last_failure_at >= forget_after_ms)
        });
        let target = self.max_tracked_keys - (self.max_tracked_keys / 10.0).floor();
        while !self.attempts.is_empty() && self.attempts.len() as f64 > target {
            self.attempts.pop_front();
        }
    }

    /// Record a successful login.
    pub fn record_success(&mut self, key: &str) {
        self.attempts.remove(key);
    }

    /// Reset the attempts of a key.
    pub fn reset(&mut self, key: &str) {
        self.attempts.remove(key);
    }

    /// Current attempt count.
    pub fn get_attempt_count(&self, key: &str) -> f64 {
        self.attempts.get(key).map_or(0.0, |r| r.count)
    }
}
