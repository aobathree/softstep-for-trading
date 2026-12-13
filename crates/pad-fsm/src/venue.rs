//! 取引の相手とのつなぎ目。状態の機械は、この形でしか相手を見ない。

/// 建玉の向き。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// 買い建て。
    Long,
    /// 売り建て。
    Short,
}

impl Side {
    /// 反対の向き。
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Long => Self::Short,
            Self::Short => Self::Long,
        }
    }
}

/// 相手の断面から読んだ、その銘柄の持ち高。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Position {
    /// 建玉が無い。
    Flat,
    /// 決まった数量の買い建てが 1 つ。
    Long,
    /// 決まった数量の売り建てが 1 つ。
    Short,
    /// 上のどれでもない（数量が違う・両方向にある・区分が違う、など）。
    Other,
}

impl Position {
    /// 向きから持ち高へ。
    #[must_use]
    pub const fn from_side(side: Side) -> Self {
        match side {
            Side::Long => Self::Long,
            Side::Short => Self::Short,
        }
    }
}

/// 相手の断面の 1 回ぶん。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Observation {
    /// その銘柄の持ち高。
    pub position: Position,
    /// その銘柄に、まだ終わっていない注文があるか（だれが出したものでも）。
    pub working: bool,
}

impl Observation {
    /// 持ち高が 3 つのどれかで、生きている注文が無い。
    #[must_use]
    pub const fn is_clean(self) -> bool {
        !self.working && !matches!(self.position, Position::Other)
    }
}

/// 頼んだことを相手が受けなかった。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Rejected {}

/// 取引の相手とのつなぎ。本物の発注を送る実装は、このリポジトリには置かない。
pub trait Venue {
    /// いまの断面を読む。読めなかったら `None`。
    fn observe(&mut self, now_ms: u64) -> Option<Observation>;

    /// 状態の機械が頼んだことを実行に移す。受けなかったら [`Rejected`]。
    ///
    /// 受けた後で失敗したとき（ドテンの 2 本目が通らなかった、など）は、次の `take_rejection` で知らせる。
    fn submit(&mut self, action: crate::Action, now_ms: u64) -> Result<(), Rejected>;

    /// `submit` を受けた後で起きた失敗があれば、1 回だけ返す。
    fn take_rejection(&mut self) -> Option<Rejected>;
}

/// 1 周ぶんを回す: ボタン（あれば）→ 頼む → 失敗を拾う → 断面を読む。
///
/// 返すのはボタンの結果（押していなければ [`crate::Outcome::None`]）と、相手が受けなかった理由（あれば）。
pub fn pump<V: Venue>(
    machine: &mut crate::Machine,
    venue: &mut V,
    now_ms: u64,
    button: Option<crate::Button>,
) -> (crate::Outcome, Option<Rejected>) {
    use crate::{Event, Outcome};

    let mut rejection = None;
    let outcome = match button {
        Some(b) => machine.step(now_ms, Event::Button(b)),
        None => Outcome::None,
    };
    if let Outcome::Submit(action) = outcome
        && let Err(r) = venue.submit(action, now_ms)
    {
        machine.step(now_ms, Event::Rejected);
        rejection = Some(r);
    }
    if let Some(r) = venue.take_rejection() {
        machine.step(now_ms, Event::Rejected);
        rejection = Some(r);
    }
    match venue.observe(now_ms) {
        Some(obs) => machine.step(now_ms, Event::Observed(obs)),
        None => machine.step(now_ms, Event::Unreadable),
    };
    (outcome, rejection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, BlockReason, Button, Config, IgnoreReason, Machine, Outcome, State};

    /// 決めた断面を返すだけの相手。`submit` はいつも受ける。
    struct Scripted {
        now: Observation,
        rejection: Option<Rejected>,
        submitted: Vec<Action>,
    }

    impl Scripted {
        fn new(position: Position) -> Self {
            Self {
                now: Observation {
                    position,
                    working: false,
                },
                rejection: None,
                submitted: Vec::new(),
            }
        }

        fn show(&mut self, position: Position, working: bool) {
            self.now = Observation { position, working };
        }
    }

    impl Venue for Scripted {
        fn observe(&mut self, _now_ms: u64) -> Option<Observation> {
            Some(self.now)
        }

        fn submit(&mut self, action: Action, _now_ms: u64) -> Result<(), Rejected> {
            self.submitted.push(action);
            Ok(())
        }

        fn take_rejection(&mut self) -> Option<Rejected> {
            self.rejection.take()
        }
    }

    #[test]
    fn an_order_the_machine_did_not_ask_for_is_busy_until_it_ends() {
        // 相手の側が、ボタンなしで返済の注文を出した形（引けの前に預ける引成、人が画面から出した注文）
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Long);
        pump(&mut m, &mut v, 0, None);
        assert_eq!(m.state(), State::Long);

        v.show(Position::Long, true);
        pump(&mut m, &mut v, 1_000, None);
        assert_eq!(m.state(), State::Blocked(BlockReason::WorkingOrder));
        assert_eq!(m.state().label(), "BUSY");

        // 注文が生きている間は、返済のボタンも効かない。相手には何も頼まない
        let (outcome, rejection) = pump(&mut m, &mut v, 2_000, Some(Button::Close));
        assert_eq!(outcome, Outcome::Ignored(IgnoreReason::Blocked));
        assert!(rejection.is_none());
        assert!(v.submitted.is_empty());

        // 長く生きていても、BUSY のまま（頼んだ注文ではないので、LATE にはならない）
        pump(&mut m, &mut v, 300_000, None);
        assert_eq!(m.state().label(), "BUSY");

        // 約定して建玉が消えたら、断面のとおりに戻る
        v.show(Position::Flat, false);
        pump(&mut m, &mut v, 301_000, None);
        assert_eq!(m.state(), State::Flat);
    }

    #[test]
    fn a_reverse_whose_second_leg_fails_is_reported_and_lands_flat() {
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Long);
        pump(&mut m, &mut v, 0, None);

        let (outcome, _) = pump(&mut m, &mut v, 1_000, Some(Button::Reverse));
        assert_eq!(outcome, Outcome::Submit(Action::Reverse { from: Side::Long }));
        assert_eq!(m.state().label(), "WAIT");

        // 返済は約定した。反対の新規は、まだ（相手は working を真のままにしている）
        v.show(Position::Flat, true);
        pump(&mut m, &mut v, 1_500, None);
        assert_eq!(m.state().label(), "WAIT");

        // 2 本目が通らなかった。同じ周で、失敗が返り、機械は断面のとおり FLAT になる
        v.show(Position::Flat, false);
        v.rejection = Some(Rejected("2 本目が通らなかった".to_owned()));
        let (outcome, rejection) = pump(&mut m, &mut v, 2_000, None);
        assert_eq!(outcome, Outcome::None);
        assert_eq!(rejection, Some(Rejected("2 本目が通らなかった".to_owned())));
        assert_eq!(m.state(), State::Flat);
        assert_eq!(v.submitted.len(), 1);
    }

    #[test]
    fn a_single_order_refused_after_submit_returned_ok_lands_on_what_the_venue_shows() {
        // 相手が submit をすぐ受けて（Ok）、少し後で「送り先が受けなかった」と知らせる形。ドテンに限らない
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Flat);
        pump(&mut m, &mut v, 0, None);

        let (outcome, rejection) = pump(&mut m, &mut v, 1_000, Some(Button::Buy));
        assert_eq!(outcome, Outcome::Submit(Action::OpenLong));
        assert!(rejection.is_none());
        assert_eq!(m.state().label(), "WAIT");

        // 相手の側の「注文の途中」で working が真の間も、待ちのまま
        v.show(Position::Flat, true);
        pump(&mut m, &mut v, 1_100, None);
        assert_eq!(m.state().label(), "WAIT");

        // 失敗が返る。口座は変わっていない。同じ周で FLAT に戻り、ボタンがまた効く
        v.show(Position::Flat, false);
        v.rejection = Some(Rejected("受けなかった".to_owned()));
        let (_, rejection) = pump(&mut m, &mut v, 1_500, None);
        assert_eq!(rejection, Some(Rejected("受けなかった".to_owned())));
        assert_eq!(m.state(), State::Flat);
        let (outcome, _) = pump(&mut m, &mut v, 2_000, Some(Button::Sell));
        assert_eq!(outcome, Outcome::Submit(Action::OpenShort));
    }

    #[test]
    fn a_close_that_ends_unfilled_goes_back_to_the_position() {
        // 返済が、約定せずに終わった（人が取り消した、など）。玉は残っている
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Long);
        pump(&mut m, &mut v, 0, None);
        pump(&mut m, &mut v, 1_000, Some(Button::Close));
        v.show(Position::Long, true);
        pump(&mut m, &mut v, 1_500, None);
        assert_eq!(m.state().label(), "WAIT");

        v.show(Position::Long, false);
        v.rejection = Some(Rejected("返済が、約定せずに終わった".to_owned()));
        let (_, rejection) = pump(&mut m, &mut v, 3_000, None);
        assert!(rejection.is_some());
        assert_eq!(m.state(), State::Long);
    }

    #[test]
    fn a_fill_that_shows_up_after_the_timeout_is_late_and_then_the_position() {
        // 約定はしたが、建玉が見えるまでが待つ時間（既定 10 秒）より長い。相手は working を真のままにしている
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Flat);
        pump(&mut m, &mut v, 0, None);
        pump(&mut m, &mut v, 1_000, Some(Button::Buy));

        v.show(Position::Flat, true);
        pump(&mut m, &mut v, 10_999, None);
        assert_eq!(m.state().label(), "WAIT");
        pump(&mut m, &mut v, 11_000, None);
        assert_eq!(m.state().label(), "LATE");

        // LATE の間は、ボタンは効かない。建玉が見えたら、そのまま LONG になる
        let (outcome, _) = pump(&mut m, &mut v, 12_000, Some(Button::Close));
        assert_eq!(outcome, Outcome::Ignored(IgnoreReason::Blocked));
        v.show(Position::Long, false);
        pump(&mut m, &mut v, 18_000, None);
        assert_eq!(m.state(), State::Long);

        // 待つ時間を長くしておけば、同じ流れで LATE は出ない
        let mut m = Machine::new(Config {
            pending_timeout_ms: 60_000,
            ..Config::default()
        });
        let mut v = Scripted::new(Position::Flat);
        pump(&mut m, &mut v, 0, None);
        pump(&mut m, &mut v, 1_000, Some(Button::Buy));
        v.show(Position::Flat, true);
        pump(&mut m, &mut v, 17_000, None);
        assert_eq!(m.state().label(), "WAIT");
        v.show(Position::Long, false);
        pump(&mut m, &mut v, 18_000, None);
        assert_eq!(m.state(), State::Long);
    }

    #[test]
    fn a_failure_reported_while_an_order_is_still_alive_shows_busy_first() {
        // 失敗を知らせた周に、まだ注文が生きて見えるなら、BUSY を経て、断面のとおりに戻る
        let mut m = Machine::new(Config::default());
        let mut v = Scripted::new(Position::Long);
        pump(&mut m, &mut v, 0, None);
        pump(&mut m, &mut v, 1_000, Some(Button::Reverse));

        v.show(Position::Flat, true);
        v.rejection = Some(Rejected("2 本目が通らなかった".to_owned()));
        let (_, rejection) = pump(&mut m, &mut v, 2_000, None);
        assert!(rejection.is_some());
        assert_eq!(m.state().label(), "BUSY");

        v.show(Position::Flat, false);
        pump(&mut m, &mut v, 2_500, None);
        assert_eq!(m.state(), State::Flat);
    }
}
