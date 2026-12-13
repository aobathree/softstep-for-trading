//! 「押した」を 1 回だけ取り出す。
//!
//! デバイスによって、押している間じゅう値が流れ続けるもの（圧力のコントロールチェンジ）と、
//! 押したときと離したときに 1 回ずつ送るもの（ノート）がある。どちらでも、値がしきい値を
//! 下から上にまたいだときだけを「押した」と数える。離す側のしきい値を低くして、境目での
//! ばたつきを 1 回にまとめる。

use std::collections::HashMap;

use crate::Message;

/// 押すところ 1 つ。チャンネルは見ない。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Control {
    /// コントロールチェンジの番号。
    Cc(u8),
    /// ノート番号。
    Note(u8),
}

impl std::str::FromStr for Control {
    type Err = String;

    /// `cc:20` か `note:60` の形。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (kind, number) = s
            .split_once(':')
            .ok_or_else(|| format!("`cc:20` か `note:60` の形で: {s}"))?;
        let number: u8 = number.parse().map_err(|_| format!("番号は 0〜127: {s}"))?;
        if number > 127 {
            return Err(format!("番号は 0〜127: {s}"));
        }
        match kind {
            "cc" => Ok(Self::Cc(number)),
            "note" => Ok(Self::Note(number)),
            _ => Err(format!("`cc:20` か `note:60` の形で: {s}")),
        }
    }
}

impl std::fmt::Display for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cc(n) => write!(f, "cc:{n}"),
            Self::Note(n) => write!(f, "note:{n}"),
        }
    }
}

/// 押した・離したのしきい値（0〜127）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thresholds {
    /// この値以上になったら「押した」。
    pub press: u8,
    /// この値以下になったら「離した」。`press` より小さくする。
    pub release: u8,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            press: 64,
            release: 20,
        }
    }
}

/// 押したことの検知。
#[derive(Debug, Clone, Default)]
pub struct PressDetector {
    thresholds: Thresholds,
    down: HashMap<Control, bool>,
}

impl PressDetector {
    /// 新しい検知器。
    #[must_use]
    pub fn new(thresholds: Thresholds) -> Self {
        Self {
            thresholds,
            down: HashMap::new(),
        }
    }

    /// メッセージを 1 つ入れる。「押した」になったら、その押すところを返す。
    pub fn feed(&mut self, message: &Message) -> Option<Control> {
        match self.edge(message) {
            Some(Edge::Press(control)) => Some(control),
            _ => None,
        }
    }

    /// メッセージを 1 つ入れる。「押した」か「離した」になったら、それを返す。
    pub fn edge(&mut self, message: &Message) -> Option<Edge> {
        let (control, value) = match *message {
            Message::ControlChange { control, value, .. } => (Control::Cc(control), value),
            Message::NoteOn { note, velocity, .. } => {
                (Control::Note(note), velocity.max(self.thresholds.press))
            }
            Message::NoteOff { note, .. } => (Control::Note(note), 0),
            Message::ProgramChange { .. } | Message::Other(_) => return None,
        };
        let down = self.down.entry(control).or_insert(false);
        if !*down && value >= self.thresholds.press {
            *down = true;
            Some(Edge::Press(control))
        } else if *down && value <= self.thresholds.release {
            *down = false;
            Some(Edge::Release(control))
        } else {
            None
        }
    }
}

/// 「押した」と「離した」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    /// 押した。
    Press(Control),
    /// 離した。
    Release(Control),
}

/// 「押した」を捨てた理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dropped {
    /// 別のところと、ほぼ同時に押した。先に届いた `with` も捨てた。
    Together {
        /// 先に届いて、一緒に捨てたほう。
        with: Control,
        /// 先のほうが届いてから、何ミリ秒後に届いたか。
        gap_ms: u64,
    },
    /// 別のところが押されている間に届いた。`held` は、もう効いた後かもしれない。
    WhileHeld {
        /// 押されたままのほう。
        held: Control,
        /// 押されたままのほうが届いてから、何ミリ秒後に届いたか。
        gap_ms: u64,
    },
    /// 別のところを離した直後に届いた。
    ///
    /// 「同時に 1 つだけ」の設定のデバイスは、2 つ同時に押すと、1 つ目を離した瞬間に 2 つ目の「押した」を出す
    /// （SoftStep 2 の Single Key。2026-11-30 の実機で 3.9 ms 後）。
    AfterRelease {
        /// 直前に離したほう。
        of: Control,
        /// 離してから、何ミリ秒後に届いたか。
        gap_ms: u64,
    },
}

/// 2 つを一緒に押したときに、効かせない。
///
/// 足で踏むデバイスでは、ねらったキーと一緒に別のキーを踏むことがある。どちらをねらったのかは分からないので、
/// **どちらも捨てる**。そのために、「押した」をすぐには渡さず、`window_ms` だけ待つ。その間に別の「押した」が
/// 届いたら、2 つとも捨てる。待った後に別のところが届いたら、後から届いたほうだけを捨てる（先のほうは、もう渡している）。
///
/// 時刻はミリ秒の数として外から渡す（戻らないこと）。
#[derive(Debug, Clone)]
pub struct OneAtATime {
    window_ms: u64,
    stale_ms: u64,
    down: HashMap<Control, u64>,
    waiting: Option<(Control, u64)>,
    last_release: Option<(Control, u64)>,
}

impl OneAtATime {
    /// `window_ms` は、「一緒に押した」と数える間。`stale_ms` は、押されたままのところを「もう離した」とみなすまでの時間
    /// （「離した」が届かなかったときに、ほかのボタンがずっと効かなくなるのを防ぐ）。
    #[must_use]
    pub fn new(window_ms: u64, stale_ms: u64) -> Self {
        Self {
            window_ms,
            stale_ms,
            down: HashMap::new(),
            waiting: None,
            last_release: None,
        }
    }

    /// 「押した」が届いた。捨てたら、その理由を返す。捨てなかったら、[`Self::poll`] が後で渡す。
    pub fn press(&mut self, now_ms: u64, control: Control) -> Option<Dropped> {
        let stale_ms = self.stale_ms;
        self.down
            .retain(|_, since| now_ms.saturating_sub(*since) < stale_ms);
        let held = self
            .down
            .iter()
            .filter(|(c, _)| **c != control)
            .min_by_key(|(_, since)| **since)
            .map(|(c, since)| (*c, *since));
        let dropped = match (self.waiting, held, self.last_release) {
            (Some((with, since)), _, _) if with != control => {
                self.waiting = None;
                Some(Dropped::Together {
                    with,
                    gap_ms: now_ms.saturating_sub(since),
                })
            }
            (_, Some((held, since)), _) => Some(Dropped::WhileHeld {
                held,
                gap_ms: now_ms.saturating_sub(since),
            }),
            (_, _, Some((of, at))) if of != control && now_ms.saturating_sub(at) < self.window_ms => {
                Some(Dropped::AfterRelease {
                    of,
                    gap_ms: now_ms.saturating_sub(at),
                })
            }
            _ => {
                self.waiting = Some((control, now_ms));
                None
            }
        };
        self.down.insert(control, now_ms);
        dropped
    }

    /// 「離した」が届いた。
    pub fn release(&mut self, now_ms: u64, control: Control) {
        if self.down.remove(&control).is_some() {
            self.last_release = Some((control, now_ms));
        }
    }

    /// 待ち終わった「押した」があれば渡す。周ごとに呼ぶ。
    pub fn poll(&mut self, now_ms: u64) -> Option<Control> {
        let (control, since) = self.waiting?;
        if now_ms.saturating_sub(since) < self.window_ms {
            return None;
        }
        self.waiting = None;
        Some(control)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cc(control: u8, value: u8) -> Message {
        Message::ControlChange {
            channel: 1,
            control,
            value,
        }
    }

    #[test]
    fn a_pressure_stream_is_one_press() {
        let mut d = PressDetector::default();
        let values = [3, 20, 63, 64, 90, 127, 110, 70, 40, 21, 30, 66, 20, 0];
        let presses: Vec<_> = values.iter().filter_map(|&v| d.feed(&cc(110, v))).collect();
        assert_eq!(presses, vec![Control::Cc(110)]);
        assert_eq!(d.feed(&cc(110, 80)), Some(Control::Cc(110)));
    }

    #[test]
    fn notes_press_on_note_on_and_release_on_note_off() {
        let mut d = PressDetector::default();
        let on = Message::NoteOn {
            channel: 1,
            note: 60,
            velocity: 5,
        };
        let off = Message::NoteOff { channel: 1, note: 60 };
        assert_eq!(d.feed(&on), Some(Control::Note(60)));
        assert_eq!(d.feed(&on), None);
        assert_eq!(d.feed(&off), None);
        assert_eq!(d.feed(&on), Some(Control::Note(60)));
    }

    #[test]
    fn edges_report_releases_too() {
        let mut d = PressDetector::default();
        let on = Message::NoteOn {
            channel: 1,
            note: 60,
            velocity: 127,
        };
        let off = Message::NoteOff { channel: 1, note: 60 };
        assert_eq!(d.edge(&on), Some(Edge::Press(Control::Note(60))));
        assert_eq!(d.edge(&on), None);
        assert_eq!(d.edge(&off), Some(Edge::Release(Control::Note(60))));
        assert_eq!(d.edge(&off), None);
    }

    const A: Control = Control::Note(60);
    const B: Control = Control::Note(62);
    const C: Control = Control::Note(66);

    fn filter() -> OneAtATime {
        OneAtATime::new(50, 3_000)
    }

    #[test]
    fn a_single_press_is_passed_after_the_window() {
        let mut f = filter();
        assert_eq!(f.press(1_000, A), None);
        assert_eq!(f.poll(1_010), None);
        assert_eq!(f.poll(1_049), None);
        assert_eq!(f.poll(1_050), Some(A));
        assert_eq!(f.poll(1_060), None);
        f.release(1_400, A);
        // 短く踏んで、待ち終わる前に離しても、1 回として渡す
        assert_eq!(f.press(2_000, B), None);
        f.release(2_020, B);
        assert_eq!(f.poll(2_050), Some(B));
    }

    #[test]
    fn two_presses_together_are_both_dropped() {
        let mut f = filter();
        assert_eq!(f.press(1_000, A), None);
        assert_eq!(f.press(1_030, B), Some(Dropped::Together { with: A, gap_ms: 30 }));
        assert_eq!(f.poll(1_050), None);
        assert_eq!(f.poll(1_200), None);
        // 2 つとも踏まれている間は、3 つ目も捨てる
        assert_eq!(
            f.press(1_300, C),
            Some(Dropped::WhileHeld { held: A, gap_ms: 300 })
        );
        f.release(1_500, A);
        f.release(1_510, B);
        f.release(1_520, C);
        // 全部離した後は、ふつうに効く
        assert_eq!(f.press(2_000, A), None);
        assert_eq!(f.poll(2_050), Some(A));
    }

    #[test]
    fn together_also_counts_when_the_first_was_already_released() {
        let mut f = filter();
        assert_eq!(f.press(1_000, A), None);
        f.release(1_020, A);
        assert_eq!(f.press(1_040, B), Some(Dropped::Together { with: A, gap_ms: 40 }));
        assert_eq!(f.poll(1_100), None);
    }

    #[test]
    fn a_late_second_press_is_dropped_but_the_first_stands() {
        let mut f = filter();
        assert_eq!(f.press(1_000, A), None);
        assert_eq!(f.poll(1_050), Some(A));
        assert_eq!(
            f.press(1_200, B),
            Some(Dropped::WhileHeld { held: A, gap_ms: 200 })
        );
        assert_eq!(f.poll(1_300), None);
    }

    #[test]
    fn a_press_right_after_another_release_is_dropped() {
        // SoftStep 2 の Single Key の実機の形: 1 つ目のオフの 3.9 ms 後に、2 つ目のオンが届く
        let mut f = filter();
        assert_eq!(f.press(137_505, A), None);
        assert_eq!(f.poll(137_555), Some(A));
        f.release(138_609, A);
        assert_eq!(
            f.press(138_613, B),
            Some(Dropped::AfterRelease { of: A, gap_ms: 4 })
        );
        f.release(138_643, B);
        assert_eq!(f.poll(138_700), None);
        // 踏み替えは、ふつうは 50 ms より長くあく。あけば効く
        assert_eq!(f.press(139_000, A), None);
        assert_eq!(f.poll(139_050), Some(A));
        // 同じキーを続けて踏むのは、間が短くても効く
        f.release(139_100, A);
        assert_eq!(f.press(139_120, A), None);
        assert_eq!(f.poll(139_170), Some(A));
    }

    #[test]
    fn a_key_stuck_down_stops_blocking_after_a_while() {
        // 「離した」が届かなかったとき: いつまでも、ほかのボタンを止めない
        let mut f = filter();
        assert_eq!(f.press(1_000, A), None);
        assert_eq!(f.poll(1_050), Some(A));
        assert_eq!(
            f.press(3_999, B),
            Some(Dropped::WhileHeld {
                held: A,
                gap_ms: 2_999
            })
        );
        f.release(4_100, B);
        assert_eq!(f.press(4_200, B), None);
        assert_eq!(f.poll(4_250), Some(B));
    }

    #[test]
    fn a_zero_window_passes_at_once_and_still_drops_overlaps() {
        let mut f = OneAtATime::new(0, 3_000);
        assert_eq!(f.press(1_000, A), None);
        assert_eq!(f.poll(1_000), Some(A));
        assert_eq!(f.press(1_001, B), Some(Dropped::WhileHeld { held: A, gap_ms: 1 }));
    }

    #[test]
    fn controls_are_tracked_separately() {
        let mut d = PressDetector::default();
        assert_eq!(d.feed(&cc(20, 127)), Some(Control::Cc(20)));
        assert_eq!(d.feed(&cc(21, 127)), Some(Control::Cc(21)));
        assert_eq!(d.feed(&cc(20, 127)), None);
    }

    #[test]
    fn parses_control_specs() {
        assert_eq!("cc:20".parse::<Control>(), Ok(Control::Cc(20)));
        assert_eq!("note:60".parse::<Control>(), Ok(Control::Note(60)));
        assert!("cc:200".parse::<Control>().is_err());
        assert!("key:1".parse::<Control>().is_err());
        assert!("20".parse::<Control>().is_err());
    }
}
