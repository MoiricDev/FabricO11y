use fabric_core::{DDSketch, FastDDSketch};
use proptest::prelude::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static COUNTING_THREAD: Cell<bool> = const { Cell::new(false) };
}

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING_THREAD.try_with(|c| c.get()).unwrap_or(false) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING_THREAD.try_with(|c| c.get()).unwrap_or(false) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL_ALLOC: CountingAlloc = CountingAlloc;

fn count_allocs<F: FnOnce()>(f: F) -> usize {
    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING_THREAD.with(|c| c.set(true));
    f();
    COUNTING_THREAD.with(|c| c.set(false));
    ALLOC_COUNT.load(Ordering::SeqCst)
}

#[test]
fn fast_ddsketch_zero_heap_allocations_on_insert_merge_quantile() {
    let mut a = FastDDSketch::<512>::new(0.01);
    let mut b = FastDDSketch::<512>::default();
    assert_eq!(a.max_bins(), 512);
    assert!((a.alpha() - 0.01).abs() < 1e-12);
    assert_eq!(a.quantile(0.5), None);

    let allocs = count_allocs(|| {
        for i in 1..=2_000 {
            let v = (i as f64) * 0.25;
            a.insert(v);
            b.insert(v * 2.0 + 1e-6);
        }
        a.insert(1e-12);
        a.insert(1e12);
        a.insert(f64::NAN);
        a.insert(f64::INFINITY);
        a.insert(f64::NEG_INFINITY);
        a.merge(&b);
        let p50 = a.quantile(0.5).unwrap();
        let p95 = a.quantile(0.95).unwrap();
        let p99 = a.quantile(0.99).unwrap();
        assert!(p50 <= p95 && p95 <= p99);
    });
    assert_eq!(
        allocs, 0,
        "FastDDSketch::<512> insert/merge/quantile must perform 0 heap allocations"
    );

    assert_eq!(a.count(), 4_002);
    assert!(a.bin_len() <= a.max_bins());
    let dd: DDSketch = a.to_ddsketch();
    assert_eq!(dd.count(), a.count());
    let p50_fast = a.quantile(0.5).unwrap();
    let p50_dd = dd.quantile(0.5).unwrap();
    assert!((p50_fast - p50_dd).abs() / p50_dd.max(1e-9) < 0.05);

    a.reset();
    assert_eq!(a.count(), 0);
    assert_eq!(a.min(), None);
    assert_eq!(a.max(), None);
    assert_eq!(a.quantile(0.5), None);
}

#[test]
fn fast_ddsketch_ignores_non_finite_and_tracks_collapse_counts() {
    let mut sketch = FastDDSketch::<512>::new(0.02);
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        sketch.insert(v);
    }
    assert_eq!(sketch.count(), 0);
    assert_eq!(sketch.quantile(0.5), None);

    // Wide dynamic range with extreme low and high outliers forces boundary collapse.
    for i in 1..=200 {
        sketch.insert(i as f64);
    }
    sketch.insert(1e-15);
    sketch.insert(1e15);
    assert_eq!(sketch.count(), 202);
    assert!(
        sketch.collapsed_low_count() + sketch.collapsed_high_count() > 0,
        "expected boundary collapse on 30-order-of-magnitude range"
    );
    let min = sketch.min().unwrap();
    let p50 = sketch.quantile(0.5).unwrap();
    let p95 = sketch.quantile(0.95).unwrap();
    let p99 = sketch.quantile(0.99).unwrap();
    let max = sketch.max().unwrap();
    assert!(min <= p50 && p50 <= p95 && p95 <= p99 && p99 <= max);
}

proptest! {
    #[test]
    fn prop_in_range_relative_accuracy_within_alpha(
        values in prop::collection::vec(1.0f64..10_000.0, 20..200)
    ) {
        let alpha = 0.02;
        let mut sketch = FastDDSketch::<512>::new(alpha);
        for &v in &values {
            sketch.insert(v);
        }
        let mut sorted = values;
        sorted.sort_by(f64::total_cmp);

        for q in [0.05, 0.5, 0.95, 0.99] {
            let est = sketch.quantile(q).unwrap();
            let rank = ((q * (sorted.len() as f64)).ceil() as usize).clamp(1, sorted.len()) - 1;
            let exact = sorted[rank];
            let rel_err = (est - exact).abs() / exact;
            prop_assert!(
                rel_err <= alpha + 1e-6,
                "q={q}: est={est}, exact={exact}, rel_err={rel_err} > alpha={alpha}"
            );
        }
    }

    #[test]
    fn prop_wide_range_monotonic_quantiles_and_merge_consistency(
        left in prop::collection::vec(1e-9f64..1e9, 1..80),
        right in prop::collection::vec(1e-9f64..1e9, 1..80),
    ) {
        let mut s_left = FastDDSketch::<512>::new(0.01);
        let mut s_right = FastDDSketch::<512>::new(0.01);
        let mut s_combined = FastDDSketch::<512>::new(0.01);

        for &v in &left {
            s_left.insert(v);
            s_combined.insert(v);
        }
        for &v in &right {
            s_right.insert(v);
            s_combined.insert(v);
        }
        s_left.insert(f64::NAN);
        s_right.insert(f64::INFINITY);

        let mut merged = s_left.clone();
        merged.merge(&s_right);

        prop_assert_eq!(merged.count(), (left.len() + right.len()) as u64);
        prop_assert_eq!(merged.count(), s_combined.count());
        prop_assert_eq!(merged.min(), s_combined.min());
        prop_assert_eq!(merged.max(), s_combined.max());

        let min = merged.min().unwrap();
        let p50 = merged.quantile(0.5).unwrap();
        let p95 = merged.quantile(0.95).unwrap();
        let p99 = merged.quantile(0.99).unwrap();
        let max = merged.max().unwrap();
        prop_assert!(min <= p50 && p50 <= p95 && p95 <= p99 && p99 <= max);
    }
}
