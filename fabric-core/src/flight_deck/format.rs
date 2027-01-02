//! Unit formatting shared by the flight deck projectors.

pub(super) const MIB: u64 = 1024 * 1024;

pub(super) fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub(super) fn watts(mw: u64) -> String {
    format!("{}.{} W", mw / 1000, (mw % 1000) / 100)
}

pub(super) fn mib(n: u64) -> String {
    format!("{} MiB", grouped(n))
}

pub(super) fn mhz(n: u32) -> String {
    format!("{} MHz", grouped(u64::from(n)))
}

pub(super) fn percent(bps: u32) -> String {
    format!("{}.{}%", bps / 100, (bps % 100) / 10)
}

pub(super) fn bytes(n: u64) -> String {
    if n >= 1024 * MIB {
        format!("{:.2} GiB", n as f64 / (1024 * MIB) as f64)
    } else if n >= MIB {
        format!("{:.1} MiB", n as f64 / MIB as f64)
    } else {
        format!("{} KiB", n / 1024)
    }
}

pub(super) fn disk_rate(bytes_per_s: u64) -> String {
    match bytes_per_s {
        0 => "0 B/s".into(),
        1..1024 => format!("{bytes_per_s} B/s"),
        n if n < 10 * MIB => format!("{} KiB/s", grouped(n / 1024)),
        n => format!("{} MiB/s", grouped(n / MIB)),
    }
}

pub(super) fn net_rate(bytes_per_s: u64) -> String {
    format!("{:.1} MB/s", bytes_per_s as f64 / 1e6)
}

pub(super) fn micros(us: u64) -> String {
    if us >= 1_000 {
        format!("{:.1} ms", us as f64 / 1e3)
    } else {
        format!("{us} us")
    }
}

pub(super) fn joules(uj: u64) -> String {
    match uj {
        0..1_000 => format!("{uj} uJ"),
        1_000..1_000_000 => format!("{:.1} mJ", uj as f64 / 1e3),
        _ => format!("{} J", grouped(uj / 1_000_000)),
    }
}

pub(super) fn age(seconds: i64) -> String {
    match seconds.max(0) {
        s @ 0..120 => format!("{s}s"),
        s @ 120..7_200 => format!("{}m", s / 60),
        s @ 7_200..172_800 => format!("{}h", s / 3_600),
        s => format!("{}d", s / 86_400),
    }
}

/// First twelve characters of a hash, enough to compare by eye.
pub(super) fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

/// A decimal without trailing zeros, for unitless model readings.
pub(super) fn decimal(n: f64, places: usize) -> String {
    let text = format!("{n:.places$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}
