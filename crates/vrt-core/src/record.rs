//! Turn raw recorded input ([`RecordedEvent`]) into case steps.
//!
//! * mouse down + up at (nearly) the same place: `click`; a second click in
//!   the same place soon after: `click` with `double: true`
//! * mouse down + up further apart: `drag`
//! * wheel notches at one place: one `scroll`
//! * keys that type a character (without ctrl/alt/win): one `type` step per run
//! * other keys: `key` chords, repeated presses folded into `repeat`
//! * pauses longer than [`Options::wait_after_ms`]: a `wait` step, so the
//!   replay gives the app the time it had while recording

use crate::adapter::RecordedEvent;
use crate::model::{MouseButton, Step};

#[derive(Debug, Clone)]
pub struct Options {
    /// Pixels the pointer may move between down and up and still be a click.
    pub click_slop: i32,
    /// Max time between two clicks of a double click.
    pub double_click_ms: u64,
    /// Insert a `wait` for pauses longer than this (0 = never).
    pub wait_after_ms: u64,
    /// Longest `wait` inserted.
    pub max_wait_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options { click_slop: 4, double_click_ms: 500, wait_after_ms: 1500, max_wait_ms: 3000 }
    }
}

const MODS: [&str; 4] = ["ctrl", "alt", "shift", "win"];

/// The chord string for a key with modifiers, in a fixed modifier order.
pub fn chord(key: &str, mods: &[String]) -> String {
    let mut parts: Vec<&str> = MODS.iter().copied().filter(|m| mods.iter().any(|x| x == m)).collect();
    parts.push(key);
    parts.join("+")
}

fn near(a: (i32, i32), b: (i32, i32), slop: i32) -> bool {
    (a.0 - b.0).abs() <= slop && (a.1 - b.1).abs() <= slop
}

pub fn to_steps(events: &[RecordedEvent], o: &Options) -> Vec<Step> {
    let mut steps: Vec<Step> = Vec::new();
    // Pending mouse down: (t, x, y, button).
    let mut down: Option<(u64, i32, i32, MouseButton)> = None;
    // End time and position of the last click, for double clicks.
    let mut last_click: Option<(u64, i32, i32, MouseButton)> = None;
    let mut last_t: Option<u64> = None;
    // Whether the last step may still absorb a following event of the same kind.
    let mut open_type = false;
    let mut open_scroll: Option<(i32, i32, u64)> = None;

    for e in events {
        let t = e.t();
        // A pause before this event (not inside a press: a slow click is still a click).
        if let (Some(prev), None) = (last_t, down) {
            let gap = t.saturating_sub(prev);
            if o.wait_after_ms > 0 && gap > o.wait_after_ms && !matches!(e, RecordedEvent::MouseUp { .. }) {
                let ms = (gap.min(o.max_wait_ms) / 100 * 100).max(100);
                steps.push(Step::Wait { ms });
                open_type = false;
                open_scroll = None;
                last_click = None;
            }
        }
        last_t = Some(t);
        match e {
            RecordedEvent::MouseDown { x, y, button, .. } => {
                down = Some((t, *x, *y, *button));
                open_type = false;
                open_scroll = None;
            }
            RecordedEvent::MouseUp { x, y, button, .. } => {
                let Some((_, dx, dy, db)) = down.take() else { continue };
                if db != *button {
                    continue;
                }
                if near((dx, dy), (*x, *y), o.click_slop) {
                    let is_double = matches!(last_click, Some((lt, lx, ly, lb)) if lb == db && t.saturating_sub(lt) <= o.double_click_ms && near((lx, ly), (dx, dy), o.click_slop))
                        && matches!(steps.last(), Some(Step::Click { double: false, .. }));
                    if is_double {
                        if let Some(Step::Click { double, .. }) = steps.last_mut() {
                            *double = true;
                        }
                        last_click = None;
                    } else {
                        steps.push(Step::Click { x: dx, y: dy, button: db, double: false });
                        last_click = Some((t, dx, dy, db));
                    }
                } else {
                    steps.push(Step::Drag { from: [dx, dy], to: [*x, *y], button: db });
                    last_click = None;
                }
            }
            RecordedEvent::Wheel { x, y, dx, dy, .. } => {
                open_type = false;
                last_click = None;
                match (open_scroll, steps.last_mut()) {
                    (Some((sx, sy, st)), Some(Step::Scroll { dx: sdx, dy: sdy, .. }))
                        if near((sx, sy), (*x, *y), o.click_slop * 4) && t.saturating_sub(st) <= 600 =>
                    {
                        *sdx += dx;
                        *sdy += dy;
                    }
                    _ => steps.push(Step::Scroll { x: *x, y: *y, dx: *dx, dy: *dy }),
                }
                open_scroll = Some((*x, *y, t));
            }
            RecordedEvent::Key { key, mods, text, .. } => {
                last_click = None;
                open_scroll = None;
                let plain = mods.iter().all(|m| m == "shift");
                match text {
                    Some(s) if plain && !s.is_empty() && !s.chars().any(char::is_control) => {
                        match (open_type, steps.last_mut()) {
                            (true, Some(Step::Type { text })) => text.push_str(s),
                            _ => steps.push(Step::Type { text: s.clone() }),
                        }
                        open_type = true;
                    }
                    _ => {
                        if MODS.contains(&key.as_str()) {
                            continue; // a bare modifier press
                        }
                        let c = chord(key, mods);
                        match steps.last_mut() {
                            Some(Step::Key { key: k, repeat }) if *k == c => *repeat += 1,
                            _ => steps.push(Step::Key { key: c, repeat: 1 }),
                        }
                        open_type = false;
                    }
                }
            }
        }
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use RecordedEvent::*;

    fn key(t: u64, k: &str, mods: &[&str], text: Option<&str>) -> RecordedEvent {
        Key { t, key: k.into(), mods: mods.iter().map(|m| m.to_string()).collect(), text: text.map(String::from) }
    }

    #[test]
    fn clicks_drags_and_double_clicks() {
        let l = MouseButton::Left;
        let ev = vec![
            MouseDown { t: 0, x: 10, y: 10, button: l },
            MouseUp { t: 80, x: 11, y: 12, button: l },
            MouseDown { t: 200, x: 11, y: 10, button: l },
            MouseUp { t: 260, x: 11, y: 10, button: l },
            MouseDown { t: 400, x: 50, y: 50, button: MouseButton::Right },
            MouseUp { t: 450, x: 50, y: 50, button: MouseButton::Right },
            MouseDown { t: 600, x: 0, y: 0, button: l },
            MouseUp { t: 900, x: 100, y: 40, button: l },
        ];
        assert_eq!(
            to_steps(&ev, &Options::default()),
            vec![
                Step::Click { x: 10, y: 10, button: l, double: true },
                Step::Click { x: 50, y: 50, button: MouseButton::Right, double: false },
                Step::Drag { from: [0, 0], to: [100, 40], button: l },
            ]
        );
    }

    #[test]
    fn typing_keys_scroll_and_waits() {
        let ev = vec![
            key(0, "h", &[], Some("h")),
            key(50, "i", &["shift"], Some("I")),
            key(100, "shift", &["shift"], None),
            key(150, "enter", &[], Some("\r")),
            key(200, "tab", &[], None),
            key(250, "tab", &[], None),
            key(300, "s", &["ctrl"], Some("\u{13}")),
            Wheel { t: 400, x: 5, y: 5, dx: 0, dy: -1 },
            Wheel { t: 450, x: 6, y: 5, dx: 0, dy: -2 },
            key(5000, "a", &[], Some("a")),
        ];
        assert_eq!(
            to_steps(&ev, &Options::default()),
            vec![
                Step::Type { text: "hI".into() },
                Step::Key { key: "enter".into(), repeat: 1 },
                Step::Key { key: "tab".into(), repeat: 2 },
                Step::Key { key: "ctrl+s".into(), repeat: 1 },
                Step::Scroll { x: 5, y: 5, dx: 0, dy: -3 },
                Step::Wait { ms: 3000 },
                Step::Type { text: "a".into() },
            ]
        );
        assert_eq!(chord("s", &["shift".into(), "ctrl".into()]), "ctrl+shift+s");
    }

    #[test]
    fn unfinished_press_is_dropped() {
        let ev = vec![MouseDown { t: 0, x: 1, y: 1, button: MouseButton::Left }];
        assert!(to_steps(&ev, &Options::default()).is_empty());
    }
}
