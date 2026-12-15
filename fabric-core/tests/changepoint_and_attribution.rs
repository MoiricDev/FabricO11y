use fabric_core::{
    AttributionPair, DriftContext, EwmaMadDetector, FastDDSketch, HostSnapshot, NamedRegimeShift,
    PageHinkleyCusum, PillarKind, ShiftDirection, StreamingBivariateAttribution, WelfordCovariance,
    evaluate_five_pillars,
};

fn batch_stats(xs: &[f64], ys: &[f64]) -> (f64, f64, f64, f64) {
    let n = xs.len() as f64;
    let mx = xs.iter().sum::<f64>() / n;
    let my = ys.iter().sum::<f64>() / n;
    let mut sxx = 0.0;
    let mut syy = 0.0;
    let mut sxy = 0.0;
    for (&x, &y) in xs.iter().zip(ys.iter()) {
        let dx = x - mx;
        let dy = y - my;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let cov = sxy / (n - 1.0);
    let r = sxy / (sxx * syy).sqrt();
    let beta = sxy / sxx;
    let r2 = r * r;
    (cov, r, beta, r2)
}

#[test]
fn page_hinkley_cusum_fits_in_cache_line_and_ignores_non_finite() {
    assert!(std::mem::size_of::<PageHinkleyCusum>() <= 64);

    let mut ph = PageHinkleyCusum::new(2.0, 20.0, 10);
    assert_eq!(ph.observe(f64::NAN), None);
    assert_eq!(ph.observe(f64::INFINITY), None);
    assert_eq!(ph.observe(f64::NEG_INFINITY), None);
    assert_eq!(ph.samples(), 0);

    for _ in 0..10 {
        assert_eq!(ph.observe(100.0), None);
    }
    assert_eq!(ph.samples(), 10);
    assert!((ph.baseline_mean() - 100.0).abs() < 1e-9);
    assert_eq!(ph.observe(f64::NAN), None);
    assert_eq!(ph.samples(), 10);

    ph.reset();
    assert_eq!(ph.samples(), 0);
    assert_eq!(ph.pos_cusum(), 0.0);
    assert_eq!(ph.neg_cusum(), 0.0);
}

#[test]
fn page_hinkley_catches_gentle_shift_missed_by_ewma_mad_and_domain_shifts() {
    let mut ewma = EwmaMadDetector::default();
    let mut ph_up = PageHinkleyCusum::new(2.0, 20.0, 10);

    for _ in 0..12 {
        assert!(!ewma.observe(100.0).is_anomalous);
        assert_eq!(ph_up.observe(100.0), None);
    }

    let mut ewma_caught = false;
    let mut ph_finding = None;
    for _ in 0..40 {
        if ewma.observe(112.0).is_anomalous {
            ewma_caught = true;
        }
        if ph_finding.is_none() {
            ph_finding = ph_up.observe(112.0);
        }
    }
    assert!(
        !ewma_caught,
        "EwmaMadDetector::default() should miss gentle 100 -> 112 step shift"
    );
    let up = ph_finding.expect("PageHinkleyCusum must detect 100 -> 112 ShiftDirection::Up");
    assert_eq!(up.direction, ShiftDirection::Up);
    assert!(up.samples_since_onset > 0);
    assert!(up.cusum_score > 0.0);
    assert!(up.shift_estimate > 0.0);

    // Downward step shift: FCLK P-state drop 1800 -> 900 MHz
    let mut ph_fclk = PageHinkleyCusum::new(25.0, 300.0, 8);
    for _ in 0..8 {
        assert_eq!(ph_fclk.observe(1800.0), None);
    }
    let fclk_drop = (0..10)
        .find_map(|_| ph_fclk.observe(900.0))
        .expect("FCLK drop 1800 -> 900 MHz must trigger ShiftDirection::Down");
    assert_eq!(fclk_drop.direction, ShiftDirection::Down);
    assert!(fclk_drop.samples_since_onset > 0);
    assert!(fclk_drop.cusum_score > 0.0);

    // T2 fault bursts, LoRA ΔNLL drift, and <think> entropy runaway
    for (baseline, shifted, delta, thresh) in [
        (0.0, 3.0, 0.25, 4.0),   // acumen.t2_hits burst
        (0.05, 0.45, 0.05, 0.8), // imprint.delta_nll_ub_unats drift
        (1.2, 3.8, 0.2, 4.0),    // acumen.top32_entropy_unats runaway
    ] {
        let mut detector = PageHinkleyCusum::new(delta, thresh, 8);
        for _ in 0..8 {
            assert_eq!(detector.observe(baseline), None);
        }
        let found = (0..25)
            .find_map(|_| detector.observe(shifted))
            .expect("upward regime shift should trigger");
        assert_eq!(found.direction, ShiftDirection::Up);
        assert!(found.samples_since_onset > 0);
        assert!(found.cusum_score > 0.0);
    }
}

#[test]
fn welford_covariance_matches_batch_with_large_offset_and_parallel_merge() {
    let offset = 1.0e9;
    let xs_raw = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    let ys_raw = [2.1, 4.0, 6.2, 7.9, 10.1, 12.0, 14.3, 15.8, 18.2, 20.0];
    let xs: Vec<f64> = xs_raw.iter().map(|&x| offset + x).collect();
    let ys: Vec<f64> = ys_raw.iter().map(|&y| offset + y).collect();

    let (exp_cov, exp_r, exp_beta, exp_r2) = batch_stats(&xs, &ys);

    let mut left = WelfordCovariance::new();
    let mut right = WelfordCovariance::new();
    for (&x, &y) in xs[..5].iter().zip(&ys[..5]) {
        left.observe(x, y);
    }
    for (&x, &y) in xs[5..].iter().zip(&ys[5..]) {
        right.observe(x, y);
    }
    left.observe(f64::NAN, 1.0);
    right.observe(1.0, f64::INFINITY);

    let mut merged = left;
    merged.merge(&right);

    assert_eq!(merged.count(), 10);
    assert!((merged.covariance().unwrap() - exp_cov).abs() < 1e-6);
    assert!((merged.pearson_r().unwrap() - exp_r).abs() < 1e-6);
    assert!((merged.slope_beta().unwrap() - exp_beta).abs() < 1e-6);
    assert!((merged.r_squared().unwrap() - exp_r2).abs() < 1e-6);
}

#[test]
fn streaming_bivariate_attribution_covers_all_four_pairs_and_merges() {
    assert_eq!(AttributionPair::ALL.len(), 4);
    let mut a = StreamingBivariateAttribution::new();
    let mut b = StreamingBivariateAttribution::new();

    for (idx, &pair) in AttributionPair::ALL.iter().enumerate() {
        let (xm, ym) = pair.metrics();
        assert!(!xm.is_empty() && !ym.is_empty());

        for i in 1..=10 {
            let x = (i as f64) + (idx as f64) * 0.1;
            let y = match pair {
                AttributionPair::LatencyVsAccelClockMhz => 2000.0 - 50.0 * x,
                _ => 3.0 * x + 1.5,
            };
            if i <= 5 {
                a.observe(pair, x, y);
            } else {
                b.observe(pair, x, y);
            }
        }
    }

    let mut combined = a;
    combined.merge(&b);
    let summaries = combined.summaries();
    assert_eq!(summaries.len(), 4);

    for pair in AttributionPair::ALL {
        let finding = combined.summary(pair);
        assert_eq!(finding.pair, pair);
        assert_eq!(finding.samples, 10);
        let r = finding.pearson_r.unwrap();
        let r2 = finding.r_squared.unwrap();
        let beta = finding.slope_beta.unwrap();
        assert!(r2 > 0.999, "expected near-exact linear fit for {pair:?}");
        if pair == AttributionPair::LatencyVsAccelClockMhz {
            assert!(r < -0.99 && beta < 0.0);
        } else {
            assert!(r > 0.99 && beta > 0.0);
        }
    }
}

#[test]
fn evaluate_five_pillars_emits_distribution_findings_for_sketch_shifts_and_attribution() {
    let mut sketch = FastDDSketch::<512>::new(0.01);
    for _ in 0..95 {
        sketch.insert(10.0);
    }
    for _ in 0..5 {
        sketch.insert(150.0);
    }

    let mut attr = StreamingBivariateAttribution::new();
    for i in 1..=8 {
        let x = i as f64;
        attr.observe(AttributionPair::LatencyVsAcumenT2Hits, x, 10.0 * x + 2.0);
    }
    let attr_finding = attr.summary(AttributionPair::LatencyVsAcumenT2Hits);
    assert!(attr_finding.samples >= 5);
    assert!(attr_finding.r_squared.unwrap() >= 0.50);

    let shift = NamedRegimeShift {
        metric: "acumen.t2_hits".into(),
        finding: fabric_core::RegimeShiftFinding {
            direction: ShiftDirection::Up,
            shift_estimate: 3.0,
            cusum_score: 12.5,
            samples_since_onset: 5,
        },
    };

    let ctx = DriftContext {
        now_unix_ms: 1_700_000_010_000,
        last_collection_watermark_ms: 1_700_000_009_000,
        max_staleness_ms: 15_000,
        fast_latency_sketch: Some(sketch),
        regime_shifts: vec![shift.clone()],
        bivariate_attributions: vec![attr_finding.clone()],
        ..Default::default()
    };

    let snapshot = HostSnapshot::default();
    let report = evaluate_five_pillars(&snapshot, &ctx, Some(PillarKind::Distribution));
    let dist_findings: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.pillar == "distribution")
        .collect();

    assert!(
        dist_findings.len() >= 3,
        "expected >= 3 distribution findings (sketch, regime_shift, attribution), got {dist_findings:?}"
    );
    assert_eq!(report.regime_shifts.len(), 1);
    assert_eq!(report.regime_shifts[0], shift);
    assert_eq!(report.attributions.len(), 1);
    assert_eq!(report.attributions[0], attr_finding);
}
