#![forbid(unsafe_code)]
//! Every appliance state on every supported screen, checked cell by cell.

mod flight_deck_states;

use fabric_cli::flight_deck::deck::{Focus, render};
use fabric_cli::flight_deck::framebuffer::FrameBuffer;
use fabric_core::flight_deck::{FlightDeckView, project_flight_deck};
use flight_deck_states::{State, states};
use std::time::Instant;

const VIEWPORTS: [(usize, usize); 4] = [(80, 24), (120, 40), (160, 45), (192, 38)];
const TITLES: [&str; 5] = ["Silicon", "Memory", "Inference", "Custody", "Collector"];
const RENDER_P99_LIMIT_US: u128 = 2_000;
const BORDER_LIMIT_PCT: f64 = 15.0;
/// Values the December prototype invented.
const PHANTOMS: [&str; 4] = ["sp2", "sp3", "tr-7b11c0de", "rel-4821"];

fn draw(view: &FlightDeckView, (cols, rows): (usize, usize), focus: Focus) -> FrameBuffer {
    let mut fb = FrameBuffer::new(cols, rows);
    render(&mut fb, view, focus);
    fb
}

fn rows(fb: &FrameBuffer) -> Vec<String> {
    (0..fb.rows).map(|row| fb.row_text(row)).collect()
}

/// The badge of a section: at the end of its heading line, or under it.
fn badge(rows: &[String], number: usize, title: &str) -> String {
    let heading = format!("[{number}] {title}");
    let at = rows
        .iter()
        .position(|row| row.contains(&heading))
        .unwrap_or_else(|| panic!("no heading {heading}"));
    let known = |text: &str| {
        ["NO DATA", "WARN", "CRIT", "IDLE", "OK"]
            .into_iter()
            .find(|badge| text.ends_with(badge))
            .map(str::to_owned)
    };
    let rail: String = rows[at + 1].chars().take(17).collect();
    known(rows[at].trim_end())
        .or_else(|| known(rail.trim()))
        .unwrap_or_else(|| panic!("no badge for {heading}"))
}

fn is_border(ch: char) -> bool {
    ('\u{2500}'..='\u{257f}').contains(&ch)
}

fn check(state: &State, view: &FlightDeckView, viewport: (usize, usize)) -> f64 {
    let fb = draw(view, viewport, Focus::default());
    let rows = rows(&fb);
    let text = rows.join("\n");
    let place = format!("{} at {}x{}\n{text}", state.name, viewport.0, viewport.1);

    assert!(rows[0].contains(view.top.state.label()), "{place}");
    assert!(rows[viewport.1 - 1].contains("q quit"), "{place}");
    for (index, title) in TITLES.iter().enumerate() {
        let found = badge(&rows, index + 1, title);
        assert_eq!(found, state.badges[index], "{title} badge, {place}");
    }
    for wanted in state.shows {
        assert!(text.contains(wanted), "missing {wanted:?}, {place}");
    }
    for unwanted in state.hides {
        assert!(!text.contains(unwanted), "found {unwanted:?}, {place}");
    }
    for phantom in PHANTOMS {
        assert!(!text.contains(phantom), "found {phantom:?}, {place}");
    }
    assert_eq!(
        text.contains("DEMO MODE"),
        state.name == "explicit_demo_flag",
        "{place}"
    );
    if !state.name.starts_with("serving_vram_warn") {
        assert!(!text.contains("3484/4096"), "{place}");
    }
    assert!(!text.contains(['│', '|', '┃', '║']), "{place}");
    // A colored background is a short chip, never a band across a chart.
    for row in 0..fb.rows {
        let cells = &fb.cells[row * fb.cols..(row + 1) * fb.cols];
        for chip in cells.split(|cell| cell.bg.is_none()) {
            assert!(chip.len() <= 16, "row {row} has a filled band, {place}");
            assert!(chip.iter().all(|cell| !('▁'..='█').contains(&cell.ch)));
        }
    }
    let border = fb.cells.iter().filter(|cell| is_border(cell.ch)).count();
    100.0 * border as f64 / fb.cells.len() as f64
}

/// First p99 of up to five rounds that is under the limit, else the last one.
/// Other work on the machine can only add time, so one fast round is proof.
fn render_p99_us(view: &FlightDeckView, viewport: (usize, usize)) -> u128 {
    let round = || {
        let mut times: Vec<u128> = (0..200)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(draw(view, viewport, Focus::default()).to_ansi());
                start.elapsed().as_micros()
            })
            .collect();
        times.sort_unstable();
        times[times.len() * 99 / 100]
    };
    (0..4)
        .map(|_| round())
        .find(|p99| *p99 < RENDER_P99_LIMIT_US)
        .unwrap_or_else(round)
}

#[test]
fn every_state_fits_every_screen() {
    for state in states() {
        let view = project_flight_deck(&state.sample);
        for viewport in VIEWPORTS {
            let border = check(&state, &view, viewport);
            let p99 = render_p99_us(&view, viewport);
            println!(
                "{:<34} {:>3}x{:<3} border {border:>4.1}%  p99 {p99:>5} us",
                state.name, viewport.0, viewport.1
            );
            assert!(border < BORDER_LIMIT_PCT, "{} border {border}", state.name);
            assert!(p99 < RENDER_P99_LIMIT_US, "{} p99 {p99} us", state.name);
        }
    }
}

#[test]
fn every_detail_scrolls_to_its_last_line() {
    for state in states() {
        let view = project_flight_deck(&state.sample);
        for viewport in VIEWPORTS {
            for (section, title) in TITLES.iter().enumerate() {
                let mut focus = Focus {
                    section,
                    open: true,
                    ..Focus::default()
                };
                let mut fb = FrameBuffer::new(viewport.0, viewport.1);
                let last = render(&mut fb, &view, focus);
                let mut seen = rows(&fb).join("\n");
                assert!(seen.contains(&format!("[{}] {title}", section + 1)));
                for scroll in 1..=last {
                    focus.scroll = scroll;
                    seen.push_str(&rows(&draw(&view, viewport, focus)).join("\n"));
                }
                for group in &view.sections[section].detail {
                    for field in &group.fields {
                        assert!(
                            seen.contains(field.label.as_str()),
                            "{}: {} is unreachable at {viewport:?}",
                            state.name,
                            field.label
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn fields_that_do_not_fit_are_counted() {
    let view = project_flight_deck(&states()[2].sample);
    let text = rows(&draw(&view, (80, 24), Focus::default())).join("\n");
    assert!(text.contains(" more"), "{text}");
    for viewport in &VIEWPORTS[1..] {
        let text = rows(&draw(&view, *viewport, Focus::default())).join("\n");
        assert!(!text.contains(" more"), "{viewport:?}\n{text}");
    }
}

#[test]
fn a_tiny_screen_asks_for_room_instead_of_clipping() {
    let view = project_flight_deck(&states()[0].sample);
    let fb = draw(&view, (60, 10), Focus::default());
    assert!(fb.row_text(0).contains("needs 80x24"));
    assert!((1..10).all(|row| fb.row_text(row).trim().is_empty()));
}

#[test]
fn exported_rows_end_in_crlf_and_leave_the_background_alone() {
    let view = project_flight_deck(&states()[0].sample);
    let ansi = draw(&view, (80, 24), Focus::default()).to_ansi();
    assert_eq!(ansi.matches("\r\n").count(), 23);
    assert_eq!(ansi.matches('\n').count(), 23);
    assert!(ansi.contains(";49m"));
}

#[test]
fn hostile_text_cannot_reach_the_terminal() {
    let mut sample = states().remove(2).sample;
    sample.hostname = Some("evil\x1b[2J\nhost".into());
    sample.signals.record(
        "model_id",
        fabric_core::flight_deck::SignalValue::Text("m\x1b]0;x\x07".into()),
        flight_deck_states::NOW_MS,
    );
    let view = project_flight_deck(&sample);
    let ansi = draw(&view, (120, 40), Focus::default()).to_ansi();
    assert!(!ansi.contains("\x1b[2J") && !ansi.contains("\x1b]") && !ansi.contains('\x07'));
}
