//! 銘柄の枠の並び。枠ごとに状態の機械を 1 つ持ち、ボタンは「いま選んでいる枠」にだけ渡す。
//!
//! 入出力は無い（相手は [`Venue`] として受け取る）。時刻はミリ秒の数として外から渡す。
//!
//! - **ボタンは、選んでいる枠の機械にだけ渡す。**
//! - **断面は、全部の枠で毎周読む。** 選んでいない枠でも、頼んだ注文の結果を追い続ける。
//! - **持ち高は覚えない。** どの枠の状態も、その枠の相手の断面から読む（機械がそうしている）。
//!
//! 違う銘柄を選んだまま踏まないための守り:
//!
//! - 銘柄を替えた直後は、しばらくボタンを効かせない（[`Pressed::Guarded`]）。
//! - 選んでいる枠が約定を待っている間は、銘柄を替えられない（[`Refusal::Waiting`]）。

use pad_fsm::{Button, Config, Machine, Outcome, Rejected, State, Venue, pump};

/// 銘柄の枠 1 つ。名前と、その銘柄の相手。
pub struct Slot<'a, V> {
    /// SoftStep 2 の 4 文字の表示に出す名前（`9983` など。1〜4 文字、数字と英大文字）。
    /// 枠が 1 つだけのときは、空でもよい（空なら、銘柄は表示に出さない）。
    pub label: String,
    /// その銘柄の、取引の相手。
    pub venue: &'a mut V,
}

/// 銘柄を替える向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// 前の枠へ。1 つ目の前は、最後の枠。
    Prev,
    /// 次の枠へ。最後の次は、1 つ目の枠。
    Next,
}

/// 銘柄を替えられなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// 枠が 1 つしか無い。
    Single,
    /// 本体の設定が違うので、止めている。
    Halted,
    /// 選んでいる枠が、頼んだ結果を待っている。
    Waiting,
}

/// ボタンを 1 つ入れた結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pressed {
    /// 本体の設定が違うので、止めている。機械には入れていない。
    Halted,
    /// 銘柄を替えた直後なので、効かせない。機械には入れていない。
    Guarded {
        /// 効くようになるまでの残り（ミリ秒）。
        left_ms: u64,
    },
    /// 選んでいる枠の機械に入れた。ボタンの結果と、相手が受けなかった理由（あれば）。
    Pumped(Outcome, Option<Rejected>),
}

/// 枠ごとの機械と、いま選んでいる枠。
#[derive(Debug, Clone)]
pub(crate) struct Deck {
    machines: Vec<Machine>,
    /// この周に、もう回した枠。
    pumped: Vec<bool>,
    selected: usize,
    guard_ms: u64,
    switched_ms: Option<u64>,
}

impl Deck {
    /// `count` 個の枠。最初は 1 つ目を選んでいる。`guard_ms` は、替えた直後にボタンを効かせない長さ。
    pub(crate) fn new(count: usize, config: Config, guard_ms: u64) -> Self {
        Self {
            machines: vec![Machine::new(config); count],
            pumped: vec![false; count],
            selected: 0,
            guard_ms,
            switched_ms: None,
        }
    }

    /// 枠の数。
    pub(crate) const fn len(&self) -> usize {
        self.machines.len()
    }

    /// いま選んでいる枠（0 始まり）。
    pub(crate) const fn selected(&self) -> usize {
        self.selected
    }

    /// 枠の状態。番号が外なら、まだ見ていない扱い。
    pub(crate) fn state(&self, index: usize) -> State {
        self.machines.get(index).map_or(State::Unsynced, Machine::state)
    }

    /// 銘柄を替えた直後で、まだボタンを効かせない間なら、残りのミリ秒。
    pub(crate) fn guarded(&self, now_ms: u64) -> Option<u64> {
        let since = now_ms.saturating_sub(self.switched_ms?);
        (since < self.guard_ms).then(|| self.guard_ms - since)
    }

    /// 銘柄を替える。替えたら、新しく選んだ枠の番号。
    pub(crate) fn select(&mut self, now_ms: u64, step: Step, halted: bool) -> Result<usize, Refusal> {
        let count = self.len();
        if count < 2 {
            return Err(Refusal::Single);
        }
        if halted {
            return Err(Refusal::Halted);
        }
        if matches!(self.state(self.selected), State::Pending { .. }) {
            return Err(Refusal::Waiting);
        }
        self.selected = match step {
            Step::Next => (self.selected + 1) % count,
            Step::Prev => (self.selected + count - 1) % count,
        };
        self.switched_ms = Some(now_ms);
        Ok(self.selected)
    }

    /// ボタンを、選んでいる枠に入れる。
    pub(crate) fn press<V: Venue>(
        &mut self,
        slots: &mut [Slot<'_, V>],
        now_ms: u64,
        button: Button,
        halted: bool,
    ) -> Pressed {
        if halted {
            return Pressed::Halted;
        }
        if let Some(left_ms) = self.guarded(now_ms) {
            return Pressed::Guarded { left_ms };
        }
        let index = self.selected;
        match (
            self.machines.get_mut(index),
            slots.get_mut(index),
            self.pumped.get_mut(index),
        ) {
            (Some(machine), Some(slot), Some(pumped)) => {
                *pumped = true;
                let (outcome, rejection) = pump(machine, &mut *slot.venue, now_ms, Some(button));
                Pressed::Pumped(outcome, rejection)
            }
            _ => Pressed::Pumped(Outcome::None, None),
        }
    }

    /// 1 周の終わり。この周にまだ回していない枠を、ボタンなしで回す（失敗を拾う → 断面を読む）。
    ///
    /// 返すのは、相手が受けなかった枠の番号と、その理由。
    pub(crate) fn settle<V: Venue>(
        &mut self,
        slots: &mut [Slot<'_, V>],
        now_ms: u64,
    ) -> Vec<(usize, Rejected)> {
        let mut rejections = Vec::new();
        let seats = self.machines.iter_mut().zip(self.pumped.iter_mut());
        for (index, ((machine, pumped), slot)) in seats.zip(slots.iter_mut()).enumerate() {
            if !std::mem::replace(pumped, false) {
                let (_, rejection) = pump(machine, &mut *slot.venue, now_ms, None);
                rejections.extend(rejection.map(|r| (index, r)));
            }
        }
        rejections
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pad_fsm::{Action, BlockReason, Observation, Position};

    /// 決めた遅れの後に約定したことにする、小さな相手。頼まれた数を数える。
    #[derive(Debug, Default)]
    struct Toy {
        position: Option<Position>,
        due: Option<(u64, Position)>,
        fill_ms: u64,
        submitted: Vec<Action>,
        reject: bool,
    }

    impl Toy {
        fn new(fill_ms: u64) -> Self {
            Self {
                position: Some(Position::Flat),
                fill_ms,
                ..Self::default()
            }
        }
    }

    impl Venue for Toy {
        fn observe(&mut self, now_ms: u64) -> Option<Observation> {
            if let Some((due, goal)) = self.due
                && now_ms >= due
            {
                self.position = Some(goal);
                self.due = None;
            }
            self.position.map(|position| Observation {
                position,
                working: self.due.is_some(),
            })
        }

        fn submit(&mut self, action: Action, now_ms: u64) -> Result<(), Rejected> {
            if self.reject {
                return Err(Rejected("断った".to_owned()));
            }
            self.submitted.push(action);
            self.due = Some((now_ms + self.fill_ms, action.goal()));
            Ok(())
        }

        fn take_rejection(&mut self) -> Option<Rejected> {
            None
        }
    }

    const GUARD_MS: u64 = 900;

    fn config() -> Config {
        Config {
            pending_timeout_ms: 5_000,
            min_press_interval_ms: 300,
        }
    }

    /// 相手を `count` 個と、その機械。1 回回して、どの枠も `FLAT` にしておく。
    fn setup(count: usize, fill_ms: u64) -> (Deck, Vec<Toy>) {
        let mut toys: Vec<Toy> = (0..count).map(|_| Toy::new(fill_ms)).collect();
        let mut deck = Deck::new(count, config(), GUARD_MS);
        deck.settle(&mut slots(&mut toys), 0);
        (deck, toys)
    }

    fn slots(toys: &mut [Toy]) -> Vec<Slot<'_, Toy>> {
        toys.iter_mut()
            .enumerate()
            .map(|(i, venue)| Slot {
                label: format!("{}", 1_000 + i),
                venue,
            })
            .collect()
    }

    /// 輪の 1 周と同じ形: ボタンを入れてから、周の終わり（残りの枠を回す）。
    fn turn(deck: &mut Deck, toys: &mut [Toy], now_ms: u64, button: Button) -> Pressed {
        let pressed = deck.press(&mut slots(toys), now_ms, button, false);
        deck.settle(&mut slots(toys), now_ms);
        pressed
    }

    #[test]
    fn next_and_prev_wrap_around() {
        let (mut deck, _) = setup(3, 400);
        assert_eq!(deck.selected(), 0);
        assert_eq!(deck.select(10, Step::Next, false), Ok(1));
        assert_eq!(deck.select(20, Step::Next, false), Ok(2));
        assert_eq!(deck.select(30, Step::Next, false), Ok(0));
        assert_eq!(deck.select(40, Step::Prev, false), Ok(2));
        assert_eq!(deck.select(50, Step::Prev, false), Ok(1));
        assert_eq!(deck.selected(), 1);
    }

    #[test]
    fn a_single_slot_does_not_switch() {
        let (mut deck, _) = setup(1, 400);
        assert_eq!(deck.select(10, Step::Next, false), Err(Refusal::Single));
        assert_eq!(deck.select(10, Step::Prev, false), Err(Refusal::Single));
        assert_eq!(deck.selected(), 0);
        // 替えていないので、ボタンは止まらない
        assert_eq!(deck.guarded(10), None);
    }

    #[test]
    fn a_wrong_device_setting_stops_both_switching_and_buttons() {
        let (mut deck, mut toys) = setup(3, 400);
        assert_eq!(deck.select(10, Step::Next, true), Err(Refusal::Halted));
        assert_eq!(deck.selected(), 0);
        assert_eq!(
            deck.press(&mut slots(&mut toys), 10, Button::Buy, true),
            Pressed::Halted
        );
        assert!(toys.iter().all(|t| t.submitted.is_empty()));
    }

    #[test]
    fn the_slot_cannot_be_left_while_it_waits_for_a_fill() {
        let (mut deck, mut toys) = setup(3, 400);
        let pressed = deck.press(&mut slots(&mut toys), 100, Button::Buy, false);
        assert_eq!(pressed, Pressed::Pumped(Outcome::Submit(Action::OpenLong), None));
        deck.settle(&mut slots(&mut toys), 100);
        assert!(matches!(deck.state(0), State::Pending { .. }));
        assert_eq!(deck.select(200, Step::Next, false), Err(Refusal::Waiting));
        assert_eq!(deck.selected(), 0);
        // 約定したら、替えられる
        deck.settle(&mut slots(&mut toys), 500);
        assert_eq!(deck.state(0), State::Long);
        assert_eq!(deck.select(600, Step::Next, false), Ok(1));
    }

    #[test]
    fn buttons_do_not_work_right_after_a_switch() {
        let (mut deck, mut toys) = setup(3, 400);
        assert_eq!(deck.select(1_000, Step::Next, false), Ok(1));
        assert_eq!(deck.guarded(1_000), Some(900));
        assert_eq!(
            deck.press(&mut slots(&mut toys), 1_100, Button::Buy, false),
            Pressed::Guarded { left_ms: 800 }
        );
        assert_eq!(
            deck.press(&mut slots(&mut toys), 1_899, Button::Buy, false),
            Pressed::Guarded { left_ms: 1 }
        );
        assert!(toys.iter().all(|t| t.submitted.is_empty()));
        // 0.9 秒たてば効く
        assert_eq!(deck.guarded(1_900), None);
        assert_eq!(
            deck.press(&mut slots(&mut toys), 1_900, Button::Buy, false),
            Pressed::Pumped(Outcome::Submit(Action::OpenLong), None)
        );
    }

    #[test]
    fn a_button_reaches_only_the_selected_venue() {
        let (mut deck, mut toys) = setup(3, 400);
        assert_eq!(deck.select(0, Step::Next, false), Ok(1));
        deck.press(&mut slots(&mut toys), 1_000, Button::Sell, false);
        deck.settle(&mut slots(&mut toys), 1_000);
        assert!(toys[0].submitted.is_empty());
        assert_eq!(toys[1].submitted, vec![Action::OpenShort]);
        assert!(toys[2].submitted.is_empty());
        deck.settle(&mut slots(&mut toys), 1_500);
        assert_eq!(deck.state(0), State::Flat);
        assert_eq!(deck.state(1), State::Short);
        assert_eq!(deck.state(2), State::Flat);
    }

    #[test]
    fn each_slot_keeps_its_own_position() {
        let (mut deck, mut toys) = setup(3, 400);
        turn(&mut deck, &mut toys, 1_000, Button::Buy);
        deck.settle(&mut slots(&mut toys), 1_500);
        assert_eq!(deck.select(1_600, Step::Next, false), Ok(1));
        turn(&mut deck, &mut toys, 2_600, Button::Sell);
        deck.settle(&mut slots(&mut toys), 3_100);
        assert_eq!(deck.select(3_200, Step::Prev, false), Ok(0));
        // 1 つ目に戻って返済しても、2 つ目の売り建ては残る
        turn(&mut deck, &mut toys, 4_200, Button::Close);
        deck.settle(&mut slots(&mut toys), 4_700);
        assert_eq!(deck.state(0), State::Flat);
        assert_eq!(deck.state(1), State::Short);
        assert_eq!(deck.state(2), State::Flat);
    }

    #[test]
    fn an_unselected_slot_keeps_reading_its_venue() {
        // 約定が遅れる相手（6 秒）。待つ時間（5 秒）を過ぎると LATE になり、そこで銘柄を替えられる
        let (mut deck, mut toys) = setup(2, 6_000);
        turn(&mut deck, &mut toys, 1_000, Button::Buy);
        deck.settle(&mut slots(&mut toys), 6_000);
        assert_eq!(deck.state(0), State::Blocked(BlockReason::Timeout));
        assert_eq!(deck.select(6_100, Step::Next, false), Ok(1));
        // 離れた後で約定しても、その枠は断面から持ち高の状態に戻る
        deck.settle(&mut slots(&mut toys), 7_000);
        assert_eq!(deck.state(0), State::Long);
        assert_eq!(deck.state(1), State::Flat);
    }

    #[test]
    fn a_refusal_comes_back_with_the_press() {
        let (mut deck, mut toys) = setup(2, 400);
        toys[0].reject = true;
        let pressed = deck.press(&mut slots(&mut toys), 1_000, Button::Buy, false);
        assert!(matches!(
            pressed,
            Pressed::Pumped(Outcome::Submit(Action::OpenLong), Some(_))
        ));
        // 断られた同じ周のうちに、断面のとおり（FLAT）に戻る
        assert_eq!(deck.state(0), State::Flat);
        assert!(deck.settle(&mut slots(&mut toys), 1_000).is_empty());
    }

    #[test]
    fn every_slot_is_pumped_once_per_turn() {
        let (mut deck, mut toys) = setup(3, 400);
        // ボタンで回した枠は、周の終わりにもう 1 回は回さない（同じ周に 2 回 `observe` しない）。
        // 回していない枠だけが、ここで断面を読む
        deck.press(&mut slots(&mut toys), 1_000, Button::Buy, false);
        assert!(matches!(deck.state(0), State::Pending { .. }));
        assert!(deck.settle(&mut slots(&mut toys), 1_000).is_empty());
        assert!(matches!(deck.state(0), State::Pending { .. }));
        // 次の周は、全部の枠を回す
        deck.settle(&mut slots(&mut toys), 1_400);
        assert_eq!(deck.state(0), State::Long);
    }
}
