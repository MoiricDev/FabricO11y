//! Bounded lock-free `GreedyMemoryPool` and RAII `MemoryReservation` accounting.
//!
//! Replaces DataFusion's `memory_pool` with zero external dependencies and exact
//! byte-level reservation tracking across Parquet footer decoding, batch buffering,
//! group-by state, and bounded result collection.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Hard-capped memory pool enforcing a strict total byte ceiling across concurrent consumers.
#[derive(Debug)]
pub struct GreedyMemoryPool {
    limit: usize,
    used: AtomicUsize,
}

impl GreedyMemoryPool {
    /// Creates a new memory pool with ceiling `limit` bytes.
    #[must_use]
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            used: AtomicUsize::new(0),
        }
    }

    /// Returns the number of bytes currently reserved across all live reservations.
    #[must_use]
    pub fn reserved(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }

    /// Returns the pool ceiling in bytes.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    fn try_grow(&self, consumer: &str, current_res: usize, delta: usize) -> Result<(), String> {
        if delta == 0 {
            return Ok(());
        }
        let mut cur = self.used.load(Ordering::Acquire);
        loop {
            let next = cur.checked_add(delta).filter(|&n| n <= self.limit);
            let Some(next) = next else {
                let available = self.limit.saturating_sub(cur);
                return Err(format!(
                    "Resources exhausted: Failed to allocate additional {delta} bytes for {consumer} with {current_res} bytes already allocated for this reservation - {available} bytes remain available for the total pool"
                ));
            };
            match self
                .used
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Ok(()),
                Err(observed) => cur = observed,
            }
        }
    }

    fn shrink(&self, delta: usize) {
        if delta == 0 {
            return;
        }
        self.used.fetch_sub(delta, Ordering::AcqRel);
    }
}

/// Named consumer descriptor used to open a `MemoryReservation` against a `GreedyMemoryPool`.
#[derive(Debug, Clone)]
pub struct MemoryConsumer {
    name: String,
}

impl MemoryConsumer {
    /// Creates a new consumer label.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }

    /// Registers a zero-byte reservation against `pool`.
    #[must_use]
    pub fn register(&self, pool: &Arc<GreedyMemoryPool>) -> MemoryReservation {
        MemoryReservation {
            consumer: self.name.clone(),
            size: AtomicUsize::new(0),
            pool: Arc::clone(pool),
        }
    }
}

/// RAII memory reservation automatically releasing its tracked bytes to the pool on drop.
pub struct MemoryReservation {
    consumer: String,
    size: AtomicUsize,
    pool: Arc<GreedyMemoryPool>,
}

impl fmt::Debug for MemoryReservation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryReservation")
            .field("consumer", &self.consumer)
            .field("size", &self.size.load(Ordering::Relaxed))
            .finish()
    }
}

impl MemoryReservation {
    /// Returns the number of bytes currently held by this reservation.
    #[must_use]
    pub fn size(&self) -> usize {
        self.size.load(Ordering::Acquire)
    }

    /// Attempts to grow this reservation by `delta` bytes.
    pub fn try_grow(&self, delta: usize) -> Result<(), String> {
        if delta == 0 {
            return Ok(());
        }
        let cur = self.size.load(Ordering::Acquire);
        self.pool.try_grow(&self.consumer, cur, delta)?;
        self.size.fetch_add(delta, Ordering::AcqRel);
        Ok(())
    }

    /// Releases `delta` bytes back to the pool.
    pub fn shrink(&self, delta: usize) {
        if delta == 0 {
            return;
        }
        let mut cur = self.size.load(Ordering::Acquire);
        loop {
            let actual = delta.min(cur);
            if actual == 0 {
                return;
            }
            match self.size.compare_exchange_weak(
                cur,
                cur - actual,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.pool.shrink(actual);
                    return;
                }
                Err(observed) => cur = observed,
            }
        }
    }

    /// Resizes this reservation to `new_size` bytes, growing or shrinking atomically.
    pub fn try_resize(&self, new_size: usize) -> Result<(), String> {
        let cur = self.size.load(Ordering::Acquire);
        if new_size > cur {
            self.try_grow(new_size - cur)
        } else if new_size < cur {
            self.shrink(cur - new_size);
            Ok(())
        } else {
            Ok(())
        }
    }

    /// Frees all bytes currently held by this reservation.
    pub fn free(&self) {
        let held = self.size.swap(0, Ordering::AcqRel);
        if held > 0 {
            self.pool.shrink(held);
        }
    }

    /// Splits `bytes` from this reservation into an independent child reservation (net pool delta = 0).
    #[must_use]
    pub fn split(&self, bytes: usize) -> Self {
        let mut cur = self.size.load(Ordering::Acquire);
        let taken = loop {
            let take = bytes.min(cur);
            match self.size.compare_exchange_weak(
                cur,
                cur - take,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break take,
                Err(observed) => cur = observed,
            }
        };
        Self {
            consumer: self.consumer.clone(),
            size: AtomicUsize::new(taken),
            pool: Arc::clone(&self.pool),
        }
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        self.free();
    }
}
