//! 表示の輪: ボタンを読み、状態の機械を回し、表示とランプを出す。
//!
//! 取引の相手は [`pad_fsm::Venue`] として外から受け取る。この crate は、相手が練習用か本物かを知らない。
//! **本物の注文を送るコードは、ここにも置かない。** 本物につなぐ実装は、使う側のリポジトリが持つ。
//!
//! 使う側のプログラムの形:
//!
//! ```no_run
//! # use pad_fsm::{Action, Observation, Rejected, Venue};
//! # struct MyVenue;
//! # impl Venue for MyVenue {
//! #     fn observe(&mut self, _: u64) -> Option<Observation> { None }
//! #     fn submit(&mut self, _: Action, _: u64) -> Result<(), Rejected> { Err(Rejected("読むだけ".into())) }
//! #     fn take_rejection(&mut self) -> Option<Rejected> { None }
//! # }
//! fn main() -> Result<(), pad_run::AnyError> {
//!     // 1. 見張りとして立ち上げられたのなら、見張りだけをして終わる。main の最初に置く
//!     if let Some(result) = pad_run::guard::run_if_asked() {
//!         return result;
//!     }
//!     // 2. 時計を作る。相手の側の「読めた時刻」も、この時計で測る
//!     let clock = pad_run::Clock::start();
//!     let mut venue = MyVenue; // 時計の写しを渡して作る
//!     // 3. 輪を回す。q か Ctrl-C で、表示とランプを消してから戻る
//!     let options = pad_run::Options {
//!         clock,
//!         ..pad_run::Options::from_args(&pad_run::Args::from_env())?
//!     };
//!     pad_run::run(&options, &mut venue, &[])
//! }
//! ```
//!
//! 複数の銘柄を切り替えるときは、銘柄ごとに相手を作り、名前を付けて [`run_slots`] に渡す:
//!
//! ```no_run
//! # use pad_fsm::{Action, Observation, Rejected, Venue};
//! # struct MyVenue;
//! # impl Venue for MyVenue {
//! #     fn observe(&mut self, _: u64) -> Option<Observation> { None }
//! #     fn submit(&mut self, _: Action, _: u64) -> Result<(), Rejected> { Err(Rejected("読むだけ".into())) }
//! #     fn take_rejection(&mut self) -> Option<Rejected> { None }
//! # }
//! # fn main() -> Result<(), pad_run::AnyError> {
//! # let args = pad_run::Args::from_env();
//! # let options = pad_run::Options::from_args(&args)?;
//! // `--symbols 9983,6857,8035`。名前は、SoftStep 2 の 4 文字の表示に出す（1〜4 文字、数字と英大文字）
//! let labels = pad_run::parse_symbols(args.value("symbols"))?;
//! let mut venues: Vec<MyVenue> = labels.iter().map(|_| MyVenue).collect(); // 銘柄ごとの相手
//! let mut slots: Vec<pad_run::Slot<'_, MyVenue>> = venues
//!     .iter_mut()
//!     .zip(&labels)
//!     .map(|(venue, label)| pad_run::Slot { label: label.clone(), venue })
//!     .collect();
//! pad_run::run_slots(&options, &mut slots, &[])
//! # }
//! ```
//!
//! - 4 つのボタンは、選んでいる枠の相手にだけ届く。**`observe` は、全部の枠の相手で、1 周ごとに呼ばれる。**
//! - 銘柄は、`Options::select` に割り当てた「押すところ」（`--prev`・`--next`）か、キーボードの `n`・`p` で替える。
//!   枠が 2 つ以上のとき、`n`・`p` は足すキー（[`ExtraKey`]）に使えない。
//!   **本物の相手につなぐときは、`Options::keyboard_select` を偽にして、キーボードの `n`・`p` を切る**
//!   （替えるのは、割り当てた「押すところ」だけになる）。
//! - 銘柄を替えた直後（`Options::select_guard_ms`）はボタンが効かず、約定を待っている間（`WAIT`）は替えられない。
//! - **pad の側は、銘柄が何かを知らない。** 知っているのは、表示に出す名前だけ。
//!
//! 気をつけること:
//!
//! - **Ctrl-C は、この部品が受ける**（`ctrlc` の受け手は、1 つのプログラムに 1 つだけ）。使う側で別に受けない。
//! - **`Venue::observe` は 1 周ごと（10 ms ごと）に呼ばれる。** 中で待たない。
//! - **Windows では、MIDI の口を同時に開けるのは 1 つだけ。** `pad monitor` や `pad demo` と同時には動かせない。

mod args;
mod face;
pub mod guard;
mod runner;
mod slots;

use std::time::Instant;

pub use args::Args;
pub use face::parse_symbols;
pub use runner::{ExtraKey, Options, Program, note_mapping, parse_keys, run, run_slots};
pub use slots::{Slot, Step};

/// この crate の関数が返す失敗。
pub type AnyError = Box<dyn std::error::Error>;

/// SoftStep の入口・出口を選ぶときの、名前の一部（既定）。`pad ports` で確かめた名前に合わせる。
///
/// OS ごとに名前が違うので、OS で選ぶ（実機で見た名前。docs/specification.md の 9 章）。
/// - Windows: 口は `SoftStep` と `MIDIIN2 (SoftStep)`・`MIDIOUT2 (SoftStep)`。`SoftStep` はどちらにも合うが、
///   合うものが 2 つあれば先のほうを選ぶので、先に並ぶ `SoftStep` になる。
/// - そのほか（macOS）: 口は `SoftStep Control Surface` と `SoftStep Expander`。
pub const DEFAULT_PORT: &str = default_port(cfg!(windows));

/// OS ごとの、既定の口の名前の一部。
const fn default_port(windows: bool) -> &'static str {
    if windows {
        "SoftStep"
    } else {
        "SoftStep Control Surface"
    }
}

/// 輪の時計。作ったときからのミリ秒を返す。後戻りしない（壁の時計ではない）。
///
/// [`pad_fsm::Venue`] の `now_ms` に渡るのは、この時計の値。相手の側が「最後に読めた時刻」を
/// 同じ時計で測れるように、写しを渡せる。
#[derive(Debug, Clone, Copy)]
pub struct Clock(Instant);

impl Clock {
    /// いまを 0 として、時計を始める。
    #[must_use]
    pub fn start() -> Self {
        Self(Instant::now())
    }

    /// 始めてからのミリ秒。
    #[must_use]
    pub fn now_ms(self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_follows_the_os() {
        // 実機で見た名前（docs/specification.md の 9 章）
        assert_eq!(default_port(true), "SoftStep");
        assert_eq!(default_port(false), "SoftStep Control Surface");
        assert_eq!(DEFAULT_PORT, default_port(cfg!(windows)));
        // Windows の既定は、1 つ目の口にも 2 つ目の口にも合う。先に並ぶほうが選ばれることに頼っている
        assert!("MIDIIN2 (SoftStep)".contains(default_port(true)));
    }

    #[test]
    fn the_clock_does_not_go_back() {
        let clock = Clock::start();
        let copy = clock;
        let first = clock.now_ms();
        assert!(copy.now_ms() >= first);
    }
}
