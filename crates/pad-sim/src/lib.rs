//! 注文を出さない練習用の相手（偽の取引所）。
//!
//! 頼まれたことを、決めた遅れの後に「約定した」ことにする。本物の注文は 1 本も出さない。
//! ドテンは、信用取引と同じく「返済 → 反対の新規」の 2 本を順に約定させる。
//! 失敗の練習のために、次の頼みを断る・ドテンの 2 本目を落とす、を仕込める。

use pad_fsm::{Action, Observation, Position, Rejected, Side, Venue};

/// 約定を待っている 1 本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leg {
    Open(Side),
    Close,
}

/// 練習用の相手の設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimConfig {
    /// 1 本の注文が約定するまでの遅れ（ミリ秒）。
    pub fill_delay_ms: u64,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self { fill_delay_ms: 400 }
    }
}

/// 練習用の相手。
#[derive(Debug, Clone)]
pub struct SimVenue {
    config: SimConfig,
    position: Position,
    queue: Vec<(u64, Leg)>,
    reject_next_submit: bool,
    drop_reverse_second_leg: bool,
    unreadable: bool,
    pending_rejection: Option<Rejected>,
    fills: u64,
}

impl SimVenue {
    /// ノーポジから始める。
    #[must_use]
    pub const fn new(config: SimConfig) -> Self {
        Self {
            config,
            position: Position::Flat,
            queue: Vec::new(),
            reject_next_submit: false,
            drop_reverse_second_leg: false,
            unreadable: false,
            pending_rejection: None,
            fills: 0,
        }
    }

    /// 決めた持ち高から始める（朝にアプリから建てた玉がある、という練習）。
    #[must_use]
    pub const fn with_position(mut self, position: Position) -> Self {
        self.position = position;
        self
    }

    /// 次の頼みを 1 回だけ断る。
    pub const fn reject_next_submit(&mut self) {
        self.reject_next_submit = true;
    }

    /// 次のドテンで、返済だけ約定させて反対の新規を落とす。
    pub const fn drop_next_reverse_second_leg(&mut self) {
        self.drop_reverse_second_leg = true;
    }

    /// 断面を読めなくする・戻す。
    pub const fn set_unreadable(&mut self, unreadable: bool) {
        self.unreadable = unreadable;
    }

    /// いまの本当の持ち高（表示やテスト用）。
    #[must_use]
    pub const fn position(&self) -> Position {
        self.position
    }

    /// これまでに約定した本数。
    #[must_use]
    pub const fn fills(&self) -> u64 {
        self.fills
    }

    fn settle(&mut self, now_ms: u64) {
        while let Some(&(due, leg)) = self.queue.first() {
            if due > now_ms {
                break;
            }
            self.queue.remove(0);
            self.fills += 1;
            self.position = match leg {
                Leg::Open(side) => Position::from_side(side),
                Leg::Close => Position::Flat,
            };
            if leg == Leg::Close && self.drop_reverse_second_leg && !self.queue.is_empty() {
                self.drop_reverse_second_leg = false;
                self.queue.clear();
                self.pending_rejection =
                    Some(Rejected("ドテンの 2 本目（反対の新規）が通らなかった".to_owned()));
            }
        }
    }
}

impl Venue for SimVenue {
    fn observe(&mut self, now_ms: u64) -> Option<Observation> {
        self.settle(now_ms);
        if self.unreadable {
            return None;
        }
        Some(Observation {
            position: self.position,
            working: !self.queue.is_empty(),
        })
    }

    fn submit(&mut self, action: Action, now_ms: u64) -> Result<(), Rejected> {
        self.settle(now_ms);
        if self.reject_next_submit {
            self.reject_next_submit = false;
            return Err(Rejected("練習用の相手が断った（仕込み）".to_owned()));
        }
        if !self.queue.is_empty() {
            return Err(Rejected("前の注文がまだ終わっていない".to_owned()));
        }
        let d = self.config.fill_delay_ms;
        let legs: &[(u64, Leg)] = match (action, self.position) {
            (Action::OpenLong, Position::Flat) => &[(d, Leg::Open(Side::Long))],
            (Action::OpenShort, Position::Flat) => &[(d, Leg::Open(Side::Short))],
            (Action::Close { from: Side::Long }, Position::Long)
            | (Action::Close { from: Side::Short }, Position::Short) => &[(d, Leg::Close)],
            (Action::Reverse { from: Side::Long }, Position::Long) => {
                &[(d, Leg::Close), (2 * d, Leg::Open(Side::Short))]
            }
            (Action::Reverse { from: Side::Short }, Position::Short) => {
                &[(d, Leg::Close), (2 * d, Leg::Open(Side::Long))]
            }
            _ => {
                return Err(Rejected(format!(
                    "いまの持ち高（{:?}）では {action:?} を受けられない",
                    self.position
                )));
            }
        };
        self.queue
            .extend(legs.iter().map(|&(after, leg)| (now_ms + after, leg)));
        Ok(())
    }

    fn take_rejection(&mut self) -> Option<Rejected> {
        self.pending_rejection.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pad_fsm::{BlockReason, Button, Config, Machine, Outcome, State, pump};

    fn setup(fill_delay_ms: u64) -> (Machine, SimVenue) {
        let mut m = Machine::new(Config {
            pending_timeout_ms: 5_000,
            min_press_interval_ms: 0,
        });
        let mut v = SimVenue::new(SimConfig { fill_delay_ms });
        pump(&mut m, &mut v, 0, None);
        (m, v)
    }

    #[test]
    fn buy_then_close() {
        let (mut m, mut v) = setup(100);
        assert_eq!(m.state(), State::Flat);
        pump(&mut m, &mut v, 10, Some(Button::Buy));
        assert!(matches!(m.state(), State::Pending { .. }));
        pump(&mut m, &mut v, 109, None);
        assert!(matches!(m.state(), State::Pending { .. }));
        pump(&mut m, &mut v, 110, None);
        assert_eq!(m.state(), State::Long);
        pump(&mut m, &mut v, 200, Some(Button::Close));
        pump(&mut m, &mut v, 300, None);
        assert_eq!(m.state(), State::Flat);
        assert_eq!(v.fills(), 2);
    }

    #[test]
    fn reverse_is_two_fills_and_passes_through_flat() {
        let (mut m, mut v) = setup(100);
        pump(&mut m, &mut v, 0, Some(Button::Sell));
        pump(&mut m, &mut v, 100, None);
        assert_eq!(m.state(), State::Short);
        pump(&mut m, &mut v, 200, Some(Button::Reverse));
        pump(&mut m, &mut v, 300, None);
        assert_eq!(v.position(), Position::Flat);
        assert!(matches!(m.state(), State::Pending { .. }));
        pump(&mut m, &mut v, 400, None);
        assert_eq!(m.state(), State::Long);
        assert_eq!(v.fills(), 3);
    }

    #[test]
    fn dropped_second_leg_ends_flat() {
        let (mut m, mut v) = setup(100);
        pump(&mut m, &mut v, 0, Some(Button::Buy));
        pump(&mut m, &mut v, 100, None);
        v.drop_next_reverse_second_leg();
        pump(&mut m, &mut v, 200, Some(Button::Reverse));
        // 返済が約定した周: 断面を読んだ時点で 2 本目が落ち、次の周で失敗が届く
        pump(&mut m, &mut v, 300, None);
        let (_, rejection) = pump(&mut m, &mut v, 301, None);
        assert!(rejection.is_some());
        assert_eq!(m.state(), State::Flat);
        assert_eq!(v.position(), Position::Flat);
    }

    #[test]
    fn rejected_submit_returns_to_the_observed_state() {
        let (mut m, mut v) = setup(100);
        v.reject_next_submit();
        let (outcome, rejection) = pump(&mut m, &mut v, 10, Some(Button::Buy));
        assert!(matches!(outcome, Outcome::Submit(_)));
        assert!(rejection.is_some());
        assert_eq!(m.state(), State::Flat);
        assert_eq!(v.fills(), 0);
    }

    #[test]
    fn unreadable_venue_blocks_until_it_comes_back() {
        let (mut m, mut v) = setup(100);
        v.set_unreadable(true);
        pump(&mut m, &mut v, 10, None);
        assert_eq!(m.state(), State::Blocked(BlockReason::Unreadable));
        v.set_unreadable(false);
        pump(&mut m, &mut v, 20, None);
        assert_eq!(m.state(), State::Flat);
    }

    #[test]
    fn starts_from_a_position_opened_elsewhere() {
        let mut m = Machine::new(Config::default());
        let mut v = SimVenue::new(SimConfig::default()).with_position(Position::Long);
        pump(&mut m, &mut v, 0, None);
        assert_eq!(m.state(), State::Long);
    }

    /// でたらめに押し続けても、持ち高は 3 つのどれかに収まり、落ち着いた状態は相手と一致する。
    #[test]
    fn random_presses_never_leave_the_three_positions() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut m = Machine::new(Config {
            pending_timeout_ms: 2_000,
            min_press_interval_ms: 50,
        });
        let mut v = SimVenue::new(SimConfig { fill_delay_ms: 120 });
        let mut now = 0_u64;
        let mut submitted = 0_u32;
        for _ in 0..200_000 {
            now += next() % 60;
            let r = next() % 100;
            let button = match r {
                0..=9 => Some(Button::Buy),
                10..=19 => Some(Button::Sell),
                20..=29 => Some(Button::Close),
                30..=39 => Some(Button::Reverse),
                _ => None,
            };
            match r {
                97 => v.reject_next_submit(),
                98 => v.drop_next_reverse_second_leg(),
                _ => {}
            }
            let (outcome, _) = pump(&mut m, &mut v, now, button);
            if matches!(outcome, Outcome::Submit(_)) {
                submitted += 1;
            }
            assert!(!matches!(v.position(), Position::Other));
            match m.state() {
                State::Flat => assert_eq!(v.position(), Position::Flat),
                State::Long => assert_eq!(v.position(), Position::Long),
                State::Short => assert_eq!(v.position(), Position::Short),
                _ => {}
            }
        }
        assert!(submitted > 1_000, "押した回数が少なすぎる: {submitted}");
    }
}
