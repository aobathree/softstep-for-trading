//! 状態の機械の本体。

use crate::venue::{Observation, Position, Side};

/// 人が押すボタン。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    /// ノーポジから買い建てる。
    Buy,
    /// ノーポジから売り建てる。
    Sell,
    /// 建玉を返済してノーポジにする。
    Close,
    /// 建玉を反対の向きにする（ドテン）。
    Reverse,
}

impl Button {
    /// 4 つ全部。表示やランプを作るときに回す。
    pub const ALL: [Self; 4] = [Self::Buy, Self::Sell, Self::Close, Self::Reverse];
}

/// 状態の機械が、取引の相手とのつなぎに頼むこと。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// 買い建てる。
    OpenLong,
    /// 売り建てる。
    OpenShort,
    /// `from` の向きの建玉を返済する。
    Close {
        /// いま持っている向き。
        from: Side,
    },
    /// `from` の向きの建玉を、反対の向きにする。
    Reverse {
        /// いま持っている向き。
        from: Side,
    },
}

impl Action {
    /// うまくいったときに着く持ち高。
    #[must_use]
    pub const fn goal(self) -> Position {
        match self {
            Self::OpenLong => Position::Long,
            Self::OpenShort => Position::Short,
            Self::Close { .. } => Position::Flat,
            Self::Reverse { from } => Position::from_side(from.opposite()),
        }
    }

    /// 途中で見えてよい持ち高か。ここに無い持ち高が見えたら、想定の外として止める。
    const fn may_see(self, position: Position) -> bool {
        match (self, position) {
            (_, Position::Other) => false,
            (Self::OpenLong, Position::Flat | Position::Long)
            | (Self::OpenShort, Position::Flat | Position::Short)
            | (Self::Reverse { .. }, Position::Flat | Position::Long | Position::Short) => true,
            (Self::Close { from }, p) => matches!(p, Position::Flat) || same(p, from),
            _ => false,
        }
    }
}

const fn same(position: Position, side: Side) -> bool {
    matches!(
        (position, side),
        (Position::Long, Side::Long) | (Position::Short, Side::Short)
    )
}

/// ボタンを効かなくしている理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockReason {
    /// 持ち高が 3 つのどれでもない（数量が違う、両方向にある、など）。
    OtherPosition,
    /// 頼んでいる途中に、想定の外の持ち高が見えた。
    Unexpected,
    /// 自分が頼んだものではない注文が生きている（人がアプリから出した注文、など）。
    WorkingOrder,
    /// 頼んだ結果が、決めた時間のうちに見えなかった。
    ///
    /// 断面に注文が生きている間は、この理由のままにする（頼んだ注文が遅れている）。
    /// 断面がきれいになれば、ほかの理由と同じように、持ち高の状態に戻る。
    Timeout,
    /// 頼んだことを相手が受けなかった。
    Rejected,
    /// 相手の断面が読めない。
    Unreadable,
}

/// 状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// まだ相手の断面を 1 回も見ていない。
    Unsynced,
    /// ノーポジ。
    Flat,
    /// 買い建て。
    Long,
    /// 売り建て。
    Short,
    /// 頼んだ結果を待っている。
    Pending {
        /// 頼んだこと。
        action: Action,
        /// 頼んだ時刻（ミリ秒）。
        since_ms: u64,
    },
    /// ボタンを効かなくしている。
    Blocked(BlockReason),
}

impl State {
    /// 4 文字の表示（英数字だけ。4 文字の表示器にそのまま出せる）。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unsynced => "SYNC",
            Self::Flat => "FLAT",
            Self::Long => "LONG",
            Self::Short => "SHRT",
            Self::Pending { .. } => "WAIT",
            Self::Blocked(BlockReason::WorkingOrder) => "BUSY",
            Self::Blocked(BlockReason::Timeout) => "LATE",
            Self::Blocked(_) => "STOP",
        }
    }

    /// いま、このボタンは効くか。
    #[must_use]
    pub const fn enabled(self, button: Button) -> bool {
        matches!(
            (self, button),
            (Self::Flat, Button::Buy | Button::Sell)
                | (Self::Long | Self::Short, Button::Close | Button::Reverse)
        )
    }

    const fn from_position(position: Position) -> Self {
        match position {
            Position::Flat => Self::Flat,
            Position::Long => Self::Long,
            Position::Short => Self::Short,
            Position::Other => Self::Blocked(BlockReason::OtherPosition),
        }
    }
}

/// 状態の機械に入るできごと。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Event {
    /// 人がボタンを押した。
    Button(Button),
    /// 相手の断面を読んだ。
    Observed(Observation),
    /// 相手の断面が読めなかった。
    Unreadable,
    /// 頼んだことを相手が受けなかった（受けた後の失敗も含む）。
    Rejected,
}

/// ボタンが何も起こさなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IgnoreReason {
    /// まだ断面を見ていない。
    NotSynced,
    /// 頼んだ結果を待っている。
    Pending,
    /// 止めている。
    Blocked,
    /// 建玉が無いのに、返済かドテンを押した。
    NoPosition,
    /// 建玉があるのに、買い建てか売り建てを押した。
    AlreadyHolding,
    /// 前に効いたボタンから、決めた間隔がたっていない。
    TooSoon,
}

/// できごとを 1 つ入れた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// 外に頼むことは無い（状態は変わったかもしれない）。
    None,
    /// これを取引の相手に頼む。
    Submit(Action),
    /// ボタンは何も起こさなかった。
    Ignored(IgnoreReason),
}

/// 守りの数字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// 頼んでから結果が見えるまで待つ時間（ミリ秒）。過ぎたら止める。
    pub pending_timeout_ms: u64,
    /// ボタンが 1 回効いてから、次に効くまでの最短の間隔（ミリ秒）。二度押しへの備え。
    pub min_press_interval_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pending_timeout_ms: 10_000,
            min_press_interval_ms: 300,
        }
    }
}

/// 状態の機械。
#[derive(Debug, Clone)]
pub struct Machine {
    config: Config,
    state: State,
    last_accepted_ms: Option<u64>,
}

impl Machine {
    /// 新しい機械。最初は [`State::Unsynced`]。
    #[must_use]
    pub const fn new(config: Config) -> Self {
        Self {
            config,
            state: State::Unsynced,
            last_accepted_ms: None,
        }
    }

    /// いまの状態。
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// できごとを 1 つ入れる。`now_ms` は外から渡す時刻（ミリ秒。戻らないこと）。
    pub fn step(&mut self, now_ms: u64, event: Event) -> Outcome {
        match event {
            Event::Button(button) => self.on_button(now_ms, button),
            Event::Observed(obs) => {
                self.state = self.on_observed(now_ms, obs);
                Outcome::None
            }
            Event::Unreadable => {
                self.state = match self.state {
                    State::Pending { since_ms, .. } if !self.timed_out(now_ms, since_ms) => self.state,
                    State::Pending { .. } => State::Blocked(BlockReason::Timeout),
                    _ => State::Blocked(BlockReason::Unreadable),
                };
                Outcome::None
            }
            Event::Rejected => {
                if matches!(self.state, State::Pending { .. }) {
                    self.state = State::Blocked(BlockReason::Rejected);
                }
                Outcome::None
            }
        }
    }

    fn on_button(&mut self, now_ms: u64, button: Button) -> Outcome {
        let action = match (self.state, button) {
            (State::Unsynced, _) => return Outcome::Ignored(IgnoreReason::NotSynced),
            (State::Pending { .. }, _) => return Outcome::Ignored(IgnoreReason::Pending),
            (State::Blocked(_), _) => return Outcome::Ignored(IgnoreReason::Blocked),
            (State::Flat, Button::Close | Button::Reverse) => {
                return Outcome::Ignored(IgnoreReason::NoPosition);
            }
            (State::Long | State::Short, Button::Buy | Button::Sell) => {
                return Outcome::Ignored(IgnoreReason::AlreadyHolding);
            }
            (State::Flat, Button::Buy) => Action::OpenLong,
            (State::Flat, Button::Sell) => Action::OpenShort,
            (State::Long, Button::Close) => Action::Close { from: Side::Long },
            (State::Short, Button::Close) => Action::Close { from: Side::Short },
            (State::Long, Button::Reverse) => Action::Reverse { from: Side::Long },
            (State::Short, Button::Reverse) => Action::Reverse { from: Side::Short },
        };
        if let Some(last) = self.last_accepted_ms
            && now_ms.saturating_sub(last) < self.config.min_press_interval_ms
        {
            return Outcome::Ignored(IgnoreReason::TooSoon);
        }
        self.last_accepted_ms = Some(now_ms);
        self.state = State::Pending {
            action,
            since_ms: now_ms,
        };
        Outcome::Submit(action)
    }

    fn on_observed(&self, now_ms: u64, obs: Observation) -> State {
        match self.state {
            State::Pending { action, since_ms } => {
                if matches!(obs.position, Position::Other) {
                    State::Blocked(BlockReason::OtherPosition)
                } else if !action.may_see(obs.position) {
                    State::Blocked(BlockReason::Unexpected)
                } else if obs.position == action.goal() && !obs.working {
                    State::from_position(obs.position)
                } else if self.timed_out(now_ms, since_ms) {
                    State::Blocked(BlockReason::Timeout)
                } else {
                    self.state
                }
            }
            State::Unsynced | State::Flat | State::Long | State::Short | State::Blocked(_) => {
                if matches!(obs.position, Position::Other) {
                    State::Blocked(BlockReason::OtherPosition)
                } else if obs.working {
                    // 頼んだ注文が遅れている間は、「遅れている」のままにする。
                    // 自分が頼んだものではない注文（`WorkingOrder`）と、表示で見分けるため
                    if matches!(self.state, State::Blocked(BlockReason::Timeout)) {
                        self.state
                    } else {
                        State::Blocked(BlockReason::WorkingOrder)
                    }
                } else {
                    State::from_position(obs.position)
                }
            }
        }
    }

    const fn timed_out(&self, now_ms: u64, since_ms: u64) -> bool {
        now_ms.saturating_sub(since_ms) >= self.config.pending_timeout_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAN_FLAT: Observation = Observation {
        position: Position::Flat,
        working: false,
    };
    const CLEAN_LONG: Observation = Observation {
        position: Position::Long,
        working: false,
    };
    const CLEAN_SHORT: Observation = Observation {
        position: Position::Short,
        working: false,
    };

    fn synced(obs: Observation) -> Machine {
        let mut m = Machine::new(Config {
            pending_timeout_ms: 1_000,
            min_press_interval_ms: 0,
        });
        m.step(0, Event::Observed(obs));
        m
    }

    #[test]
    fn starts_unsynced_and_ignores_buttons() {
        let mut m = Machine::new(Config::default());
        assert_eq!(m.state(), State::Unsynced);
        for b in Button::ALL {
            assert_eq!(
                m.step(0, Event::Button(b)),
                Outcome::Ignored(IgnoreReason::NotSynced)
            );
        }
        assert_eq!(m.state(), State::Unsynced);
    }

    #[test]
    fn adopts_the_observed_position() {
        assert_eq!(synced(CLEAN_FLAT).state(), State::Flat);
        assert_eq!(synced(CLEAN_LONG).state(), State::Long);
        assert_eq!(synced(CLEAN_SHORT).state(), State::Short);
        let other = Observation {
            position: Position::Other,
            working: false,
        };
        assert_eq!(synced(other).state(), State::Blocked(BlockReason::OtherPosition));
        let busy = Observation {
            position: Position::Flat,
            working: true,
        };
        assert_eq!(synced(busy).state(), State::Blocked(BlockReason::WorkingOrder));
    }

    #[test]
    fn only_the_right_buttons_work_in_each_state() {
        let cases = [
            (CLEAN_FLAT, Button::Buy, Some(Action::OpenLong)),
            (CLEAN_FLAT, Button::Sell, Some(Action::OpenShort)),
            (CLEAN_FLAT, Button::Close, None),
            (CLEAN_FLAT, Button::Reverse, None),
            (CLEAN_LONG, Button::Buy, None),
            (CLEAN_LONG, Button::Sell, None),
            (
                CLEAN_LONG,
                Button::Close,
                Some(Action::Close { from: Side::Long }),
            ),
            (
                CLEAN_LONG,
                Button::Reverse,
                Some(Action::Reverse { from: Side::Long }),
            ),
            (CLEAN_SHORT, Button::Buy, None),
            (CLEAN_SHORT, Button::Sell, None),
            (
                CLEAN_SHORT,
                Button::Close,
                Some(Action::Close { from: Side::Short }),
            ),
            (
                CLEAN_SHORT,
                Button::Reverse,
                Some(Action::Reverse { from: Side::Short }),
            ),
        ];
        for (obs, button, want) in cases {
            let mut m = synced(obs);
            let before = m.state();
            assert_eq!(before.enabled(button), want.is_some(), "{obs:?} {button:?}");
            let got = m.step(1, Event::Button(button));
            match want {
                Some(action) => {
                    assert_eq!(got, Outcome::Submit(action));
                    assert_eq!(m.state(), State::Pending { action, since_ms: 1 });
                }
                None => {
                    assert!(
                        matches!(got, Outcome::Ignored(_)),
                        "{obs:?} {button:?} -> {got:?}"
                    );
                    assert_eq!(m.state(), before);
                }
            }
        }
    }

    #[test]
    fn pending_ignores_every_button() {
        let mut m = synced(CLEAN_FLAT);
        assert_eq!(
            m.step(1, Event::Button(Button::Buy)),
            Outcome::Submit(Action::OpenLong)
        );
        for b in Button::ALL {
            assert_eq!(
                m.step(2, Event::Button(b)),
                Outcome::Ignored(IgnoreReason::Pending)
            );
        }
    }

    #[test]
    fn pending_waits_until_the_goal_is_seen_without_working_orders() {
        let mut m = synced(CLEAN_FLAT);
        m.step(1, Event::Button(Button::Buy));
        m.step(
            2,
            Event::Observed(Observation {
                position: Position::Flat,
                working: true,
            }),
        );
        assert!(matches!(m.state(), State::Pending { .. }));
        m.step(
            3,
            Event::Observed(Observation {
                position: Position::Long,
                working: true,
            }),
        );
        assert!(matches!(m.state(), State::Pending { .. }));
        m.step(4, Event::Observed(CLEAN_LONG));
        assert_eq!(m.state(), State::Long);
    }

    #[test]
    fn reverse_may_pass_through_flat() {
        let mut m = synced(CLEAN_LONG);
        assert_eq!(
            m.step(1, Event::Button(Button::Reverse)),
            Outcome::Submit(Action::Reverse { from: Side::Long })
        );
        m.step(2, Event::Observed(CLEAN_FLAT));
        assert!(matches!(m.state(), State::Pending { .. }));
        m.step(3, Event::Observed(CLEAN_SHORT));
        assert_eq!(m.state(), State::Short);
    }

    #[test]
    fn rejected_reverse_lands_on_what_the_venue_shows() {
        let mut m = synced(CLEAN_LONG);
        m.step(1, Event::Button(Button::Reverse));
        m.step(2, Event::Observed(CLEAN_FLAT));
        m.step(3, Event::Rejected);
        assert_eq!(m.state(), State::Blocked(BlockReason::Rejected));
        m.step(4, Event::Observed(CLEAN_FLAT));
        assert_eq!(m.state(), State::Flat);
    }

    #[test]
    fn timeout_blocks_and_stays_late_while_the_order_is_alive() {
        let mut m = synced(CLEAN_FLAT);
        m.step(1, Event::Button(Button::Buy));
        let still_working = Observation {
            position: Position::Flat,
            working: true,
        };
        m.step(1_001, Event::Observed(still_working));
        assert_eq!(m.state(), State::Blocked(BlockReason::Timeout));
        // 注文が生きている間は、「遅れている」のまま。自分が頼んだものではない注文（BUSY）とは別に見せる
        m.step(1_002, Event::Observed(still_working));
        assert_eq!(m.state(), State::Blocked(BlockReason::Timeout));
        assert_eq!(m.state().label(), "LATE");
        assert_eq!(
            m.step(1_003, Event::Button(Button::Buy)),
            Outcome::Ignored(IgnoreReason::Blocked)
        );
        m.step(1_004, Event::Observed(CLEAN_LONG));
        assert_eq!(m.state(), State::Long);
    }

    #[test]
    fn unexpected_position_while_pending_blocks() {
        let mut m = synced(CLEAN_FLAT);
        m.step(1, Event::Button(Button::Buy));
        m.step(2, Event::Observed(CLEAN_SHORT));
        assert_eq!(m.state(), State::Blocked(BlockReason::Unexpected));
    }

    #[test]
    fn the_venue_is_the_truth_when_nothing_is_pending() {
        let mut m = synced(CLEAN_LONG);
        m.step(1, Event::Observed(CLEAN_FLAT));
        assert_eq!(m.state(), State::Flat);
        m.step(
            2,
            Event::Observed(Observation {
                position: Position::Flat,
                working: true,
            }),
        );
        assert_eq!(m.state(), State::Blocked(BlockReason::WorkingOrder));
        m.step(3, Event::Observed(CLEAN_SHORT));
        assert_eq!(m.state(), State::Short);
    }

    #[test]
    fn unreadable_venue_disables_buttons() {
        let mut m = synced(CLEAN_LONG);
        m.step(1, Event::Unreadable);
        assert_eq!(m.state(), State::Blocked(BlockReason::Unreadable));
        assert_eq!(
            m.step(2, Event::Button(Button::Close)),
            Outcome::Ignored(IgnoreReason::Blocked)
        );
        m.step(3, Event::Observed(CLEAN_LONG));
        assert_eq!(m.state(), State::Long);
    }

    #[test]
    fn a_second_press_too_soon_is_ignored() {
        let mut m = Machine::new(Config {
            pending_timeout_ms: 1_000,
            min_press_interval_ms: 300,
        });
        m.step(0, Event::Observed(CLEAN_LONG));
        assert!(matches!(
            m.step(100, Event::Button(Button::Reverse)),
            Outcome::Submit(_)
        ));
        m.step(150, Event::Observed(CLEAN_SHORT));
        assert_eq!(
            m.step(200, Event::Button(Button::Reverse)),
            Outcome::Ignored(IgnoreReason::TooSoon)
        );
        assert_eq!(m.state(), State::Short);
        assert!(matches!(
            m.step(400, Event::Button(Button::Reverse)),
            Outcome::Submit(_)
        ));
    }

    #[test]
    fn a_late_order_that_disappears_returns_to_what_the_venue_shows() {
        // 遅れた注文が、約定しないまま消えた（取り消した、失効した）。断面がきれいなので、持ち高の状態に戻る
        let mut m = synced(CLEAN_FLAT);
        m.step(1, Event::Button(Button::Buy));
        let still_working = Observation {
            position: Position::Flat,
            working: true,
        };
        m.step(1_001, Event::Observed(still_working));
        assert_eq!(m.state(), State::Blocked(BlockReason::Timeout));
        m.step(1_002, Event::Observed(CLEAN_FLAT));
        assert_eq!(m.state(), State::Flat);
    }

    #[test]
    fn a_late_order_does_not_hide_a_position_that_fits_nothing() {
        let mut m = synced(CLEAN_FLAT);
        m.step(1, Event::Button(Button::Buy));
        let still_working = Observation {
            position: Position::Flat,
            working: true,
        };
        m.step(1_001, Event::Observed(still_working));
        m.step(
            1_002,
            Event::Observed(Observation {
                position: Position::Other,
                working: true,
            }),
        );
        assert_eq!(m.state(), State::Blocked(BlockReason::OtherPosition));
    }

    #[test]
    fn an_order_nobody_asked_for_is_busy_and_not_late() {
        let working = Observation {
            position: Position::Long,
            working: true,
        };
        let m = synced(working);
        assert_eq!(m.state(), State::Blocked(BlockReason::WorkingOrder));
        assert_eq!(m.state().label(), "BUSY");
    }

    #[test]
    fn labels_fit_a_four_character_display() {
        let states = [
            State::Unsynced,
            State::Flat,
            State::Long,
            State::Short,
            State::Pending {
                action: Action::OpenLong,
                since_ms: 0,
            },
            State::Blocked(BlockReason::WorkingOrder),
            State::Blocked(BlockReason::Timeout),
        ];
        for s in states {
            assert_eq!(s.label().len(), 4, "{s:?}");
            assert!(s.label().is_ascii());
        }
        // 止めている理由のうち、表示で見分けるのは 3 つ（注文が生きている、頼んだ注文が遅れている、そのほか）
        assert_eq!(State::Blocked(BlockReason::WorkingOrder).label(), "BUSY");
        assert_eq!(State::Blocked(BlockReason::Timeout).label(), "LATE");
        assert_eq!(State::Blocked(BlockReason::Unreadable).label(), "STOP");
    }
}
