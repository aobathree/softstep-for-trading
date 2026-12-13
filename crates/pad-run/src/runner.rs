//! 表示の輪の本体。`pad demo` の中にあったものを、相手（[`Venue`]）を外から受け取る形で切り出した。

use std::io::{BufRead, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

use pad_fsm::{Action, BlockReason, Button, Config, IgnoreReason, Outcome, Side, State, Venue};
use pad_midi::softstep::{Color, Heartbeat, Light, Refresh, SoftStep, index_of};
use pad_midi::{Control, Dropped, Edge, Message, OneAtATime, PressDetector, ports};

use crate::args::Args;
use crate::face::{Alternation, Anchor, Face, check_labels};
use crate::guard::Guard;
use crate::slots::{Deck, Pressed, Refusal, Slot, Step};
use crate::{AnyError, Clock, DEFAULT_PORT};

/// 4 つのボタンを置くキーの既定（買い建て・売り建て・返済・ドテン）。たがいに隣り合わない 4 つ。
/// 下の段に建てる 2 つ、上の段に返済とドテン。キー 4 と 5 は 2026-11-30 の実機で届かなかったので避けている。
const DEFAULT_KEYS: [u8; 4] = [1, 3, 7, 9];

/// 1 周の間隔。
const TICK: Duration = Duration::from_millis(10);

/// 「動いている印」を出すキーの既定。4 つのボタンのキーと隣り合わない。
const DEFAULT_HEARTBEAT_KEY: u8 = 5;

/// 「動いている印」の点灯と消灯の長さ。
const HEARTBEAT_HALF_PERIOD_MS: u64 = 500;

/// 何も無くても、表示とランプを出し直す間隔。本体が自分で書き換えた分を、ここで戻す。
const REFRESH_PERIOD_MS: u64 = 500;

/// 本体から何か届いた後の出し直しは、この間に 1 回まで（値が流れ続ける設定のときに、送りすぎない）。
const REFRESH_MIN_GAP_MS: u64 = 100;

/// 起動するときに選ぶ本体の設定（プリセット）。プログラムチェンジの線の上の値。0 = セットリストの 1 番目。
const DEFAULT_PROGRAM: u8 = 0;

/// 設定を選んだ直後は、届いたものを「設定が違う」と数えない。
/// 2026-11-30 の実機では、値 0 を送った直後にコントロールチェンジ 0 が 1 つ届いた（返事かどうかは不明）。
const SETTLE: Duration = Duration::from_millis(500);

/// 2 つのキーを「一緒に踏んだ」と数える間の既定。キーを踏んでから効くまでが、このぶん遅れる。
const DEFAULT_TOGETHER_MS: u64 = 50;

/// 踏まれたままのキーを「もう離した」とみなすまでの時間。「離した」が届かなかったときに、
/// ほかのボタンがずっと効かなくなるのを防ぐ。
const HELD_STALE_MS: u64 = 3_000;

/// 本体の設定が違うので、ボタンを止めているときの表示。
const WRONG_MODE: &str = "MODE";

/// 頼んだ注文を相手が受けなかった直後に、しばらく出す表示（Reject）。
/// 踏んだのは届いたが、取引としては成り立たなかった、という知らせ。状態の機械はすぐ元の状態に戻るので、
/// 機械の表示（`STOP`）は見えない。ここで別に出す。
const REJECTED: &str = "RJCT";

/// `RJCT` を出しておく時間の既定。過ぎたら、持ち高の表示に戻す。
/// 2026-11-30 の実機で、700 ms でも読めたが、ユーザーの求めで 900 ms に伸ばした。
const DEFAULT_REJECT_SHOW_MS: u64 = 900;

/// 状態と銘柄を入れ替えて出すときの、状態を出しておく長さの既定。
const DEFAULT_STATUS_SHOW_MS: u64 = 1_500;

/// 状態と銘柄を入れ替えて出すときの、銘柄を出しておく長さの既定。
/// `RJCT` が 900 ms で読めた（2026-11-30 の実機）ことから、同じ長さにしている。銘柄の表示は、実機ではまだ見ていない。
const DEFAULT_SYMBOL_SHOW_MS: u64 = 900;

/// 銘柄を替えた直後に、4 つのボタンを効かせない長さの既定。この間、表示には銘柄を出す。
const DEFAULT_SELECT_GUARD_MS: u64 = 900;

/// 輪がいつも使うキーボードのキー。足すキー（[`ExtraKey`]）には使えない。
const RESERVED_KEYS: [char; 7] = ['b', 's', 'c', 'r', 'm', 'g', 'q'];

/// 銘柄の枠が 2 つ以上あるときに、輪が使うキーボードのキー（次の銘柄・前の銘柄）。
const SELECT_KEYS: [char; 2] = ['n', 'p'];

/// 起動するときに、本体の設定（プリセット）を選ぶか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    /// 割り当てがノートだけのときに、既定の値（0）を送る。
    Auto,
    /// この値を送る（0〜127）。
    Value(u8),
    /// 送らない。
    None,
}

/// 輪の設定。
#[derive(Debug, Clone)]
pub struct Options {
    /// 輪の時計。[`Venue`] の `now_ms` に渡る。
    pub clock: Clock,
    /// 状態の機械の設定。
    pub machine: Config,
    /// デバイスを使うか。偽なら、キーボードと画面だけ。
    pub use_device: bool,
    /// 入口の名前の一部。
    pub input_port: String,
    /// 出口の名前の一部。
    pub output_port: String,
    /// 4 つのボタンを置くキー（本体の印字。買い建て・売り建て・返済・ドテン）。
    pub keys: [u8; 4],
    /// 「動いている印」を出すキー。
    pub heartbeat_key: u8,
    /// デバイスの「押すところ」と、ボタンの割り当て。空なら、デバイスの入口は読まない。
    pub mapping: Vec<(Control, Button)>,
    /// 起動するときに選ぶ本体の設定。
    pub program: Program,
    /// 2 つのキーを「一緒に踏んだ」と数える間（ミリ秒）。
    pub together_ms: u64,
    /// 相手が注文を受けなかったときに、`RJCT` を出しておく時間（ミリ秒）。0 で出さない。
    pub reject_ms: u64,
    /// デバイスの「押すところ」と、銘柄を替える向きの割り当て。空なら、デバイスからは替えない。
    pub select: Vec<(Control, Step)>,
    /// 状態と銘柄を入れ替えて出すときの、状態を出しておく長さ（ミリ秒）。
    pub status_ms: u64,
    /// 同じく、銘柄を出しておく長さ（ミリ秒）。0 で、銘柄を入れ替えには出さない。
    pub symbol_ms: u64,
    /// 銘柄を替えた直後に、4 つのボタンを効かせない長さ（ミリ秒）。この間、表示には銘柄を出す。0 で、すぐ効く。
    pub select_guard_ms: u64,
    /// 表示とランプに出すものが変わるたびに、画面にも 1 行出すか（SoftStep 2 なしで、何が出るはずかを見るため）。
    pub say_display: bool,
    /// この秒数で終わる。`None` なら、`q` か Ctrl-C まで。
    pub secs: Option<u64>,
    /// キーボードの b・s・c・r を、4 つのボタンとして効かせるか。
    pub keyboard_buttons: bool,
    /// キーボードの m（失敗の練習: 本体の設定が違うときの形が、届いたことにする）を効かせるか。
    /// 本物の相手につなぐときは、偽にする。うっかり押すと、`g` を押すまでボタンが止まるため。
    /// `g`（再開）は、偽にしても効く。本体の設定が本当に違って止まったときに要る。
    pub keyboard_practice: bool,
    /// キーボードの n・p（次の銘柄・前の銘柄）を効かせるか。銘柄の枠が 2 つ以上のときだけ、意味がある。
    /// 本物の相手につなぐときは、偽にする。窓に 1 文字入るだけで、ボタンが効く銘柄が替わるため。
    /// 偽にしたら、替えるのは [`Self::select`] に割り当てた「押すところ」だけ。
    /// 偽にしても、n・p は足すキー（[`ExtraKey`]）には使えない（枠が 2 つ以上のとき）。
    pub keyboard_select: bool,
    /// 見張り（片づけずに終わったら `DEAD` を出す）を立ち上げるか。
    /// 真にするなら、使う側の `main` の最初に [`crate::guard::run_if_asked`] を置く。
    pub guard: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            clock: Clock::start(),
            machine: Config::default(),
            use_device: true,
            input_port: DEFAULT_PORT.to_owned(),
            output_port: DEFAULT_PORT.to_owned(),
            keys: DEFAULT_KEYS,
            heartbeat_key: DEFAULT_HEARTBEAT_KEY,
            mapping: Vec::new(),
            program: Program::Auto,
            together_ms: DEFAULT_TOGETHER_MS,
            reject_ms: DEFAULT_REJECT_SHOW_MS,
            select: Vec::new(),
            status_ms: DEFAULT_STATUS_SHOW_MS,
            symbol_ms: DEFAULT_SYMBOL_SHOW_MS,
            select_guard_ms: DEFAULT_SELECT_GUARD_MS,
            say_display: false,
            secs: None,
            keyboard_buttons: true,
            keyboard_practice: true,
            keyboard_select: true,
            guard: true,
        }
    }
}

impl Options {
    /// `pad demo` と同じ引数から読む（`--in`・`--out`・`--no-device`・`--keys`・`--note-base`・
    /// `--buy` など・`--heartbeat-key`・`--program`・`--no-program`・`--together-ms`・`--reject-ms`・`--secs`・
    /// `--prev`・`--next`・`--status-ms`・`--symbol-ms`・`--select-guard-ms`・`--say-display`）。
    ///
    /// 銘柄の枠の名前（`--symbols`）は、ここでは読まない。使う側が [`crate::parse_symbols`] で読んで、枠を作る。
    pub fn from_args(args: &Args) -> Result<Self, AnyError> {
        let keys = parse_keys(args.value("keys"))?;
        let mut mapping: Vec<(Control, Button)> = [
            ("buy", Button::Buy),
            ("sell", Button::Sell),
            ("close", Button::Close),
            ("reverse", Button::Reverse),
        ]
        .into_iter()
        .filter_map(|(name, button)| {
            args.parsed::<Control>(name)
                .transpose()
                .map(|c| c.map(|c| (c, button)))
        })
        .collect::<Result<_, _>>()?;
        // `--note-base 60`: キーの並びの順にノート番号が並ぶ設定（SoftStep の「キーごとにノート」）なら、
        // 個別に書かなかったボタンを、置いたキーのノート番号に割り当てる
        if let Some(base) = args.parsed::<u8>("note-base")? {
            for (control, button) in note_mapping(base, keys)? {
                if mapping.iter().all(|(_, b)| *b != button) {
                    mapping.push((control, button));
                }
            }
        }
        let select: Vec<(Control, Step)> = [("prev", Step::Prev), ("next", Step::Next)]
            .into_iter()
            .filter_map(|(name, step)| {
                args.parsed::<Control>(name)
                    .transpose()
                    .map(|c| c.map(|c| (c, step)))
            })
            .collect::<Result<_, _>>()?;
        let program = if args.flag("no-program") {
            Program::None
        } else {
            args.parsed::<u8>("program")?
                .map_or(Program::Auto, Program::Value)
        };
        let defaults = Self::default();
        Ok(Self {
            use_device: !args.flag("no-device"),
            input_port: args.value("in").unwrap_or(DEFAULT_PORT).to_owned(),
            output_port: args.value("out").unwrap_or(DEFAULT_PORT).to_owned(),
            keys,
            heartbeat_key: args.parsed("heartbeat-key")?.unwrap_or(defaults.heartbeat_key),
            mapping,
            program,
            together_ms: args.parsed("together-ms")?.unwrap_or(defaults.together_ms),
            reject_ms: args.parsed("reject-ms")?.unwrap_or(defaults.reject_ms),
            select,
            status_ms: args.parsed("status-ms")?.unwrap_or(defaults.status_ms),
            symbol_ms: args.parsed("symbol-ms")?.unwrap_or(defaults.symbol_ms),
            select_guard_ms: args
                .parsed("select-guard-ms")?
                .unwrap_or(defaults.select_guard_ms),
            say_display: args.flag("say-display"),
            secs: args.parsed("secs")?,
            ..defaults
        })
    }

    fn check(&self) -> Result<(), AnyError> {
        if self.keys.iter().any(|&k| k > 9) {
            return Err("ボタンのキーの番号は 0〜9".into());
        }
        if self.heartbeat_key > 9 || self.keys.contains(&self.heartbeat_key) {
            return Err("--heartbeat-key は 0〜9 で、4 つのボタンのキーと別のキー".into());
        }
        if matches!(self.program, Program::Value(p) if p > 127) {
            return Err("--program は 0〜127".into());
        }
        for (i, (control, _)) in self.select.iter().enumerate() {
            let on_a_button = self.mapping.iter().any(|(c, _)| c == control);
            let twice = self.select.iter().skip(i + 1).any(|(c, _)| c == control);
            if on_a_button || twice {
                return Err(
                    format!("銘柄を替える割り当て（{control}）が、ほかの割り当てと重なっている").into(),
                );
            }
        }
        if self.status_ms == 0 {
            return Err("--status-ms は 1 以上（0 だと、状態が表示に出なくなる）".into());
        }
        Ok(())
    }
}

/// 「キー 1 がノート `base`、あとは並びの順」という設定のデバイス向けの割り当て。
/// 4 つのボタンを、置いたキーのノート番号に割り当てる。
pub fn note_mapping(base: u8, keys: [u8; 4]) -> Result<Vec<(Control, Button)>, AnyError> {
    Button::ALL
        .into_iter()
        .zip(keys)
        .map(|(button, key)| {
            let note = base
                .checked_add(index_of(key))
                .filter(|n| *n <= 127)
                .ok_or("--note-base が大きすぎる")?;
            Ok((Control::Note(note), button))
        })
        .collect()
}

/// 使う側が足す、キーボードのキー 1 つ。相手（[`Venue`]）に何かをさせる。
///
/// 練習用の相手の「失敗の練習」のように、相手ごとに違う操作を足すためのもの。
pub struct ExtraKey<V> {
    /// キー（半角の英小文字や数字 1 つ）。輪が使うキー（b・s・c・r・m・g・q。銘柄の枠が 2 つ以上なら n・p も）とは別のもの。
    pub key: char,
    /// 起動のときに画面に出す説明。
    pub help: &'static str,
    /// 押されたときにすること。銘柄の枠が 2 つ以上なら、選んでいる枠の相手に働く。返した 1 行を、時刻をつけて画面に出す。
    pub act: fn(&mut V) -> String,
}

enum Input {
    Press(Button),
    /// 銘柄を替える（キーボードから）。
    Select(Step),
    /// デバイスの「押すところ」が押された。2 つ目は、届いた時刻（始めてからのミリ秒）。
    Down(Control, u64),
    /// デバイスの「押すところ」が離された。
    Up(Control, u64),
    /// 本体から何か届いた（本体が表示やランプを書き換えたかもしれない）。
    Arrived,
    /// 本体から、ノートではないものが届いた（設定が違う）。
    Foreign(Message),
    /// 「設定が違う」で止めたのを、再開する。
    Resume,
    /// 使う側が足したキー（[`ExtraKey`] の並びの何番目か）。
    Extra(usize),
    Quit,
}

/// キーボードの n・p で銘柄を替えられるか。枠が 2 つ以上で、切っていないとき。
const fn select_by_keyboard(options: &Options, many: bool) -> bool {
    many && options.keyboard_select
}

/// 銘柄を替える手が 1 つも無いか。枠が 2 つ以上あるのに、「押すところ」の割り当てが無く、キーボードも切ってある。
fn no_way_to_select(options: &Options, many: bool) -> bool {
    many && options.select.is_empty() && !options.keyboard_select
}

/// キーボードのどのキーを効かせるか。
#[derive(Debug, Clone)]
struct Keys {
    /// b・s・c・r を 4 つのボタンとして効かせるか。
    buttons: bool,
    /// m（失敗の練習）を効かせるか。
    practice: bool,
    /// n・p（次の銘柄・前の銘柄）を効かせるか。銘柄の枠が 2 つ以上のとき。
    select: bool,
    /// 使う側が足したキー。
    extra: Vec<char>,
}

/// 端末を「1 キーずつ読む」形にしている間は真。この間は、行の終わりに復帰（`\r`）も要る。
static RAW: AtomicBool = AtomicBool::new(false);

/// 1 行を出す。端末が 1 キーずつ読む形のときも、行の頭がずれないようにする。
macro_rules! say {
    ($($arg:tt)*) => {
        if RAW.load(Ordering::Relaxed) {
            print!("{}\r\n", format_args!($($arg)*));
        } else {
            println!($($arg)*);
        }
    };
}

/// 端末を 1 キーずつ読む形にする。捨てるときに元へ戻す（エラーで抜けるときも）。
struct RawTerminal;

impl RawTerminal {
    /// キーボードが端末につながっているときだけ切り替える。流し込みのときは `None`。
    fn enable() -> Option<Self> {
        if !std::io::stdin().is_terminal() || crossterm::terminal::enable_raw_mode().is_err() {
            return None;
        }
        RAW.store(true, Ordering::Relaxed);
        Some(Self)
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        RAW.store(false, Ordering::Relaxed);
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// 輪を回す。`q` か Ctrl-C（か `options.secs`）で、表示とランプを消してから戻る。
///
/// - `venue`: 取引の相手。1 周ごと（10 ms ごと）に `observe` が呼ばれる。
/// - `extra`: 使う側が足すキーボードのキー。要らなければ空。
///
/// 銘柄は 1 つで、表示に銘柄の名前は出ない。複数の銘柄を切り替えるなら [`run_slots`]。
///
/// Ctrl-C の受け手をここで置く。1 つのプログラムの中で、2 回は呼べない。
pub fn run<V: Venue>(options: &Options, venue: &mut V, extra: &[ExtraKey<V>]) -> Result<(), AnyError> {
    let mut slots = [Slot {
        label: String::new(),
        venue,
    }];
    run_slots(options, &mut slots, extra)
}

/// 輪を、銘柄の枠の並びで回す。`q` か Ctrl-C（か `options.secs`）で、表示とランプを消してから戻る。
///
/// - `slots`: 銘柄の枠。枠ごとに、名前と取引の相手。最初は 1 つ目を選んでいる。
///   **どの枠の相手も、1 周ごと（10 ms ごと）に `observe` が呼ばれる**（選んでいない枠も）。
/// - `extra`: 使う側が足すキーボードのキー。**選んでいる枠の相手**に働く。要らなければ空。
///
/// 4 つのボタンは、選んでいる枠にだけ効く。銘柄は、`options.select` に割り当てた「押すところ」か、
/// キーボードの `n`（次）・`p`（前）で替える。表示には、状態と枠の名前を、かわるがわる出す。
///
/// 枠が 1 つで名前が空なら、[`run`] と同じ（銘柄は表示に出ない。`n`・`p` も使わない）。
///
/// Ctrl-C の受け手をここで置く。1 つのプログラムの中で、2 回は呼べない。
pub fn run_slots<V: Venue>(
    options: &Options,
    slots: &mut [Slot<'_, V>],
    extra: &[ExtraKey<V>],
) -> Result<(), AnyError> {
    options.check()?;
    check_slots(slots)?;
    let count = slots.len();
    let many = count > 1;
    if let Some(k) = extra.iter().find(|k| {
        let key = k.key.to_ascii_lowercase();
        RESERVED_KEYS.contains(&key) || (many && SELECT_KEYS.contains(&key))
    }) {
        return Err(format!(
            "足すキー「{}」は、輪が使っている（b・s・c・r・m・g・q。銘柄の枠が 2 つ以上なら n・p も）",
            k.key
        )
        .into());
    }
    let keys = options.keys;
    let heartbeat_key = options.heartbeat_key;
    let use_device = options.use_device;
    let together_ms = options.together_ms;
    let reject_ms = options.reject_ms;
    let mapping = &options.mapping;
    let select = &options.select;

    // 時刻の起点。デバイスの入口の側でも、相手の側でも使う
    let clock = options.clock;
    let begun = Instant::now();
    let (tx, rx) = mpsc::channel::<Input>();

    let read_device = use_device && !(mapping.is_empty() && select.is_empty());
    // 割り当てがノートだけなら、本体は「キーごとにノート」の設定のはず。ノート以外が届いたら、設定が違う
    let watch = read_device
        && mapping.iter().all(|(c, _)| matches!(c, Control::Note(_)))
        && select.iter().all(|(c, _)| matches!(c, Control::Note(_)));
    // 起動するときに選ぶ設定。割り当てがノートだけのときは、書かなくても既定の値を送る
    let program: Option<u8> = match options.program {
        Program::None => None,
        Program::Value(p) => Some(p),
        Program::Auto => watch.then_some(DEFAULT_PROGRAM),
    };
    // デバイスの入口: 割り当てた「押すところ」が押されたら送る
    let _input = if read_device {
        let tx = tx.clone();
        let mut detector = PressDetector::default();
        let input = ports::open_input(&options.input_port, move |_, bytes| {
            let message = Message::parse(bytes);
            if message.is_system() {
                return;
            }
            if watch && !message.is_note() {
                let _ = tx.send(Input::Foreign(message));
                return;
            }
            let _ = tx.send(Input::Arrived);
            // 割り当てていないところの「押した」も送る（一緒に踏んだかどうかを見るため）
            let at = clock.now_ms();
            match detector.edge(&message) {
                Some(Edge::Press(control)) => {
                    let _ = tx.send(Input::Down(control, at));
                }
                Some(Edge::Release(control)) => {
                    let _ = tx.send(Input::Up(control, at));
                }
                None => {}
            }
        })?;
        say!("入口「{}」を読む。", input.name);
        for (control, button) in mapping {
            say!("  {control} = {}", button_name(*button));
        }
        for (control, step) in select {
            say!("  {control} = {}", step_name(*step));
        }
        say!(
            "2 つを一緒に踏んだら、どちらも効かせない（一緒と数える間は {together_ms} ms。踏んでから効くまで、このぶん待つ）。"
        );
        if watch {
            say!("ノート以外が届いたら「設定が違う」と知らせて、ボタンを止める。");
        } else {
            say!("割り当てにノート以外があるので、本体の設定の違いは見張らない。");
        }
        Some(input)
    } else {
        say!("デバイスの入口は使わない（割り当てが無いか、--no-device）。キーボードで押す。");
        None
    };

    // デバイスの出口: 表示とランプ
    let mut device = if use_device {
        match ports::open_output(&options.output_port) {
            Ok(output) => {
                say!(
                    "出口「{}」に表示とランプを出す。キーは 買 {} / 売 {} / 返 {} / ド {}。",
                    output.name,
                    keys[0],
                    keys[1],
                    keys[2],
                    keys[3]
                );
                if reject_ms > 0 {
                    say!(
                        "相手が注文を受けなかったら、表示に {REJECTED} を {reject_ms} ms 出してから、持ち高の表示に戻す。"
                    );
                }
                Some(SoftStep::new(output))
            }
            Err(e) => {
                say!("出口を開けないので、表示は画面だけ: {e}");
                None
            }
        }
    } else {
        None
    };
    // 銘柄の枠
    let alternation = Alternation {
        status_ms: options.status_ms,
        symbol_ms: options.symbol_ms,
    };
    if many {
        let names: Vec<&str> = slots.iter().map(|s| s.label.as_str()).collect();
        say!(
            "銘柄の枠は {count} つ: {}。最初は {}。4 つのボタンは、選んでいる銘柄にだけ効く。",
            names.join("・"),
            label_of(slots, 0)
        );
        say!(
            "銘柄を替えた直後の {} ms は、ボタンが効かない（表示に銘柄を出す）。約定を待っている間（WAIT）は、替えられない。",
            options.select_guard_ms
        );
        if no_way_to_select(options, many) {
            say!(
                "注意: 銘柄を替える手が無い（--next・--prev の割り当てが無く、キーボードの n・p も切ってある）。最初の銘柄のままになる。"
            );
        }
    }
    if !label_of(slots, 0).is_empty() && alternation.symbol_ms > 0 {
        say!(
            "表示は、状態（{} ms）と銘柄（{} ms）を、かわるがわる出す。WAIT・{REJECTED}・{WRONG_MODE} の間は、状態だけ。",
            alternation.status_ms,
            alternation.symbol_ms
        );
    }
    // 設定を選んだ直後の「読み流す時間」の終わり
    let mut quiet_until: Option<Instant> = None;
    // 読み流したことを、もう知らせたか
    let mut quiet_said = false;
    if let Some(d) = device.as_mut() {
        if let Some(p) = program {
            d.program_change(p)?;
            quiet_until = Some(Instant::now() + SETTLE);
            say!("プログラムチェンジ（値 {p}）を送って、本体の設定（プリセット）を選んだ。");
        }
        d.all_off()?;
    }
    // 見張り: このプログラムが片づけずに終わったら、表示に DEAD を出す
    let guard = match device.as_ref() {
        Some(d) => {
            say!(
                "動いている印: キー {heartbeat_key} の緑が 0.5 秒ごとに点いたり消えたりする。止まったら、このプログラムは動いていない。"
            );
            if options.guard {
                say!("片づけずに終わったとき（落ちた・強制的に止めた）は、表示に DEAD が出る。");
                Some(Guard::spawn(d.port_name(), keys)?)
            } else {
                None
            }
        }
        None => None,
    };
    let mut heartbeat = Heartbeat::new(HEARTBEAT_HALF_PERIOD_MS);

    // Ctrl-C でも、表示とランプを消してから終わる。消さずに終わると、古い状態が表示に残る
    let on_interrupt = tx.clone();
    ctrlc::set_handler(move || {
        let _ = on_interrupt.send(Input::Quit);
    })
    .map_err(|e| format!("Ctrl-C を受ける用意ができない: {e}"))?;
    say!("キーボード（1 キーで効く。Enter は要らない。英数（半角）にしておく。かなだと効かない）:");
    if options.keyboard_buttons {
        say!("  b = 買い建て   s = 売り建て   c = 返済   r = ドテン");
    }
    if select_by_keyboard(options, many) {
        say!("  n = 次の銘柄   p = 前の銘柄");
    }
    for k in extra {
        say!("  {} = {}", k.key, k.help);
    }
    if options.keyboard_practice {
        say!("  m = 失敗の練習: 本体の設定が違うときの形（ノートではないもの）が、届いたことにする");
    }
    say!("  g = 「設定が違う」で止まった後に、再開する");
    say!("  q か Ctrl-C = 終わる（表示とランプを消してから終わる）");
    // ここから先は、端末を 1 キーずつ読む形にする。`terminal` を捨てると元に戻る
    let terminal = RawTerminal::enable();
    let keyboard = Keys {
        buttons: options.keyboard_buttons,
        practice: options.keyboard_practice,
        select: select_by_keyboard(options, many),
        extra: extra.iter().map(|k| k.key.to_ascii_lowercase()).collect(),
    };
    spawn_keyboard(tx, terminal.is_some(), keyboard);

    let mut deck = Deck::new(count, options.machine, options.select_guard_ms);
    let deadline = options.secs.map(|s| begun + Duration::from_secs(s));
    // 枠ごとの、前の周の状態
    let mut shown: Vec<Option<State>> = vec![None; count];
    // 枠ごとの、相手が注文を受けなかった後に `RJCT` を出しておく時刻の終わり
    let mut rejected_until: Vec<Option<u64>> = vec![None; count];
    // 状態と銘柄の入れ替わりの起点。銘柄を替えたら銘柄を先に、状態が変わったら状態を先に出す
    let mut anchor = status_first(0);
    // いま表示とランプに出ているもの
    let mut drawn: Option<(String, [(Light, Light); 4])> = None;
    let mut one_at_a_time = OneAtATime::new(together_ms, HELD_STALE_MS);
    let mut refresh = Refresh::new(REFRESH_PERIOD_MS, REFRESH_MIN_GAP_MS);
    // 本体の設定が違うので、ボタンを止めている
    let mut halted = false;

    'outer: loop {
        let now_ms = clock.now_ms();
        let mut acts: Vec<Act> = Vec::new();
        while let Ok(input) = rx.try_recv() {
            match input {
                Input::Press(b) => acts.push(Act::Press(b)),
                Input::Select(step) => acts.push(Act::Select(step)),
                Input::Down(control, at) => {
                    if let Some(dropped) = one_at_a_time.press(at, control) {
                        say!(
                            "[{now_ms:>7} ms] {}",
                            dropped_line(mapping, select, control, dropped)
                        );
                    }
                }
                Input::Up(control, at) => one_at_a_time.release(at, control),
                Input::Arrived => refresh.poke(),
                Input::Foreign(message) => {
                    refresh.poke();
                    if halted {
                        continue;
                    }
                    if let Some(until) = quiet_until
                        && Instant::now() < until
                    {
                        // 読み流すのは、選んだ後の最初の 1 つだけ知らせる（流れ続けるときに画面を埋めない）
                        if !std::mem::replace(&mut quiet_said, true) {
                            say!("[{now_ms:>7} ms] 設定を選んだ直後に届いたので、読み流す: {message}");
                        }
                        continue;
                    }
                    halted = true;
                    say!(
                        "[{now_ms:>7} ms] 設定が違う: ノートではないものが届いた（{message}）。ボタンを止める。"
                    );
                    if let (Some(d), Some(p)) = (device.as_mut(), program) {
                        d.program_change(p)?;
                        quiet_until = Some(Instant::now() + SETTLE);
                        quiet_said = false;
                        say!("[{now_ms:>7} ms] プログラムチェンジ（値 {p}）を送って、設定を選び直した。");
                    }
                    say!("[{now_ms:>7} ms] 本体の設定を確かめてから、キーボードの g で再開する。");
                }
                Input::Resume => {
                    if halted {
                        halted = false;
                        anchor = status_first(now_ms);
                        say!("[{now_ms:>7} ms] 再開した。ボタンが効く。");
                    } else {
                        say!("[{now_ms:>7} ms] 止めていない（g は「設定が違う」で止まった後に使う）");
                    }
                }
                Input::Extra(index) => {
                    if let (Some(k), Some(slot)) = (extra.get(index), slots.get_mut(deck.selected())) {
                        let line = (k.act)(&mut *slot.venue);
                        say!("[{now_ms:>7} ms] {}{line}", tag(&slot.label));
                    }
                }
                Input::Quit => break 'outer,
            }
        }
        // 「一緒に踏んだ」の間を待ち終わった分だけを、ボタン（か、銘柄の切り替え）として渡す
        if let Some(control) = one_at_a_time.poll(now_ms) {
            if let Some(&(_, button)) = mapping.iter().find(|(c, _)| *c == control) {
                acts.push(Act::Press(button));
            } else if let Some(&(_, step)) = select.iter().find(|(c, _)| *c == control) {
                acts.push(Act::Select(step));
            }
        }
        // この周に、相手が注文を受けなかった枠
        let mut rejected: Vec<usize> = Vec::new();
        for act in acts {
            let index = deck.selected();
            let tag = tag(label_of(slots, index));
            match act {
                Act::Select(step) => match deck.select(now_ms, step, halted) {
                    Ok(chosen) => {
                        anchor = Anchor {
                            at_ms: now_ms,
                            first: Face::Symbol,
                        };
                        say!(
                            "[{now_ms:>7} ms] {} → 銘柄 = {}（{count} つのうち {} つ目）  状態 = {}",
                            step_name(step),
                            label_of(slots, chosen),
                            chosen + 1,
                            deck.state(chosen).label()
                        );
                    }
                    Err(refusal) => say!(
                        "[{now_ms:>7} ms] {} → 効かない（{}）",
                        step_name(step),
                        refusal_name(refusal)
                    ),
                },
                // 止めている間と、銘柄を替えた直後は、ボタンを機械に入れない。相手の断面は読み続ける
                Act::Press(button) => match deck.press(slots, now_ms, button, halted) {
                    Pressed::Halted => say!(
                        "[{now_ms:>7} ms] {tag}{} → 効かない（設定が違うので止めている。g で再開）",
                        button_name(button)
                    ),
                    Pressed::Guarded { left_ms } => say!(
                        "[{now_ms:>7} ms] {tag}{} → 効かない（銘柄を替えた直後。あと {left_ms} ms）",
                        button_name(button)
                    ),
                    Pressed::Pumped(outcome, rejection) => {
                        match outcome {
                            Outcome::Submit(action) => say!(
                                "[{now_ms:>7} ms] {tag}{} → {}",
                                button_name(button),
                                action_name(action)
                            ),
                            Outcome::Ignored(reason) => {
                                say!(
                                    "[{now_ms:>7} ms] {tag}{} → 効かない（{}）",
                                    button_name(button),
                                    ignore_name(reason)
                                );
                            }
                            Outcome::None => {}
                        }
                        if report_rejection(now_ms, &tag, rejection.as_ref()) {
                            rejected.push(index);
                        }
                    }
                },
            }
        }
        // この周にボタンで回さなかった枠を、ボタンなしで回す（選んでいない枠も、断面を読み続ける）
        for (index, rejection) in deck.settle(slots, now_ms) {
            report_rejection(now_ms, &tag(label_of(slots, index)), Some(&rejection));
            rejected.push(index);
        }
        let selected = deck.selected();
        for (index, until) in rejected_until.iter_mut().enumerate() {
            let turned = if rejected.contains(&index) && reject_ms > 0 {
                *until = Some(now_ms.saturating_add(reject_ms));
                true
            } else if until.is_some_and(|until| now_ms >= until) {
                *until = None;
                true
            } else {
                false
            };
            if turned && index == selected {
                anchor = status_first(now_ms);
            }
        }
        if let Some(d) = device.as_mut()
            && let Some(light) = heartbeat.tick(now_ms)
        {
            d.led(heartbeat_key, Color::Green, light)?;
        }
        for (index, last) in shown.iter_mut().enumerate() {
            let state = deck.state(index);
            if *last != Some(state) && !same_kind(*last, state) {
                say!(
                    "[{now_ms:>7} ms] {}状態 = {}  {}",
                    tag(label_of(slots, index)),
                    state.label(),
                    state_name(state)
                );
                if index == selected {
                    anchor = status_first(now_ms);
                }
            }
            *last = Some(state);
        }
        let frame = slot_frame(
            deck.state(selected),
            halted,
            rejected_until.get(selected).is_some_and(Option::is_some),
            label_of(slots, selected),
            alternation.face(now_ms, anchor),
            deck.guarded(now_ms).is_some(),
        );
        let fresh = drawn
            .as_ref()
            .is_none_or(|(text, lights)| text != frame.text || *lights != frame.lights);
        if fresh {
            if options.say_display {
                say!(
                    "[{now_ms:>7} ms] 表示 = {}  ランプ（買・売・返・ド）= {}",
                    frame.text,
                    lights_name(frame.lights)
                );
            }
            drawn = Some((frame.text.to_owned(), frame.lights));
        }
        // 出すものが変わった時のほかに、本体から何か届いた後と、決めた間隔ごとにも出し直す
        if let Some(d) = device.as_mut()
            && refresh.due(now_ms, fresh)
        {
            draw(d, &frame, keys)?;
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        std::thread::sleep(TICK);
    }

    if let Some(d) = device.as_mut() {
        d.all_off()?;
        d.display("    ")?;
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(guard) = guard {
        guard.release();
    }
    drop(terminal);
    Ok(())
}

/// 枠の並びとして使えるか。1 つ以上で、名前が決まりどおり。枠が 1 つだけなら、名前は空でもよい。
fn check_slots<V>(slots: &[Slot<'_, V>]) -> Result<(), AnyError> {
    match slots {
        [] => Err("銘柄の枠が 1 つも無い".into()),
        [only] if only.label.is_empty() => Ok(()),
        _ => Ok(check_labels(slots.iter().map(|s| s.label.as_str()))?),
    }
}

/// 枠の名前。番号が外なら空。
fn label_of<'a, V>(slots: &'a [Slot<'_, V>], index: usize) -> &'a str {
    slots.get(index).map_or("", |s| s.label.as_str())
}

/// 画面の行の頭に付ける、枠の名前（`[9983] `）。名前が無ければ、何も付けない。
fn tag(label: &str) -> String {
    if label.is_empty() {
        String::new()
    } else {
        format!("[{label}] ")
    }
}

/// 入れ替わりの起点を、いまにする。状態を先に出す。
const fn status_first(now_ms: u64) -> Anchor {
    Anchor {
        at_ms: now_ms,
        first: Face::Status,
    }
}

/// 1 周のうちに、順に片づけること。
enum Act {
    Press(Button),
    Select(Step),
}

/// 表示を出し直さなくてよいか（待っている間は、頼んだ時刻が違うだけで同じ表示）。
fn same_kind(shown: Option<State>, state: State) -> bool {
    matches!((shown, state), (Some(State::Pending { action: a, .. }), State::Pending { action: b, .. }) if a == b)
}

/// 相手が受けなかったことを画面に出す。受けなかったのなら真を返す。
fn report_rejection(now_ms: u64, tag: &str, rejection: Option<&pad_fsm::Rejected>) -> bool {
    if let Some(r) = rejection {
        say!("[{now_ms:>7} ms] {tag}相手が受けなかった: {r}");
    }
    rejection.is_some()
}

/// デバイスの「押すところ」の呼び名。ボタンか、銘柄の切り替えに割り当ててあれば、その名前をつける。
fn control_name(mapping: &[(Control, Button)], select: &[(Control, Step)], control: Control) -> String {
    let name = mapping
        .iter()
        .find(|(c, _)| *c == control)
        .map(|&(_, button)| button_name(button))
        .or_else(|| {
            select
                .iter()
                .find(|(c, _)| *c == control)
                .map(|&(_, step)| step_name(step))
        });
    match name {
        Some(name) => format!("{name}（{control}）"),
        None => format!("割り当ての無いキー（{control}）"),
    }
}

/// 「押した」を捨てたときに、画面に出す 1 行。
fn dropped_line(
    mapping: &[(Control, Button)],
    select: &[(Control, Step)],
    control: Control,
    dropped: Dropped,
) -> String {
    let this = control_name(mapping, select, control);
    match dropped {
        Dropped::Together { with, gap_ms } => format!(
            "一緒に踏んだ: {} と {this}（差 {gap_ms} ms）。どちらも効かせない",
            control_name(mapping, select, with)
        ),
        Dropped::WhileHeld { held, gap_ms } => format!(
            "{this} → 効かない（{} が踏まれている間に届いた。{gap_ms} ms 後）",
            control_name(mapping, select, held)
        ),
        Dropped::AfterRelease { of, gap_ms } => format!(
            "{this} → 効かない（{} を離した {gap_ms} ms 後に届いた。一緒に踏んだとみなす）",
            control_name(mapping, select, of)
        ),
    }
}

/// 表示とランプに出すもの。ランプは、4 つのボタンの順に（緑, 赤）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frame<'a> {
    text: &'a str,
    lights: [(Light, Light); 4],
}

/// いまの状態から、出すものを決める。`halted` は、本体の設定が違うのでボタンを止めているとき。
fn frame(state: State, halted: bool) -> Frame<'static> {
    if halted {
        return Frame {
            text: WRONG_MODE,
            lights: [(Light::Off, Light::On); 4],
        };
    }
    Frame {
        text: state.label(),
        lights: Button::ALL.map(|button| match state {
            State::Flat | State::Long | State::Short if state.enabled(button) => (Light::On, Light::Off),
            State::Pending { .. } => (Light::FastFlash, Light::Off),
            State::Blocked(_) => (Light::Off, Light::On),
            _ => (Light::Off, Light::Off),
        }),
    }
}

/// [`frame`] に、「相手が注文を受けなかった」の知らせを重ねる。
///
/// 重ねるのは表示の文字だけ。ランプは、いまの状態（どのボタンが効くか）のままにする。
/// 本体の設定が違うとき（`MODE`）は、そちらを出す。
fn shown_frame(state: State, halted: bool, rejected: bool) -> Frame<'static> {
    let mut shown = frame(state, halted);
    if rejected && !halted {
        shown.text = REJECTED;
    }
    shown
}

/// [`shown_frame`] に、選んでいる銘柄の枠の名前を重ねる。
///
/// - 銘柄を替えた直後（`guarded`）: 表示は枠の名前。4 つのボタンはまだ効かないので、ランプは消す。
/// - そのほか: `face` が銘柄のときだけ、表示を枠の名前にする。ランプは変えない。
///   約定を待っている間（`WAIT`）と `RJCT` の間は、入れ替えない（状態だけを出し続ける）。
/// - 本体の設定が違うとき（`MODE`）は、そちらを出す。枠の名前が空なら、何も重ねない。
fn slot_frame<'a>(
    state: State,
    halted: bool,
    rejected: bool,
    label: &'a str,
    face: Face,
    guarded: bool,
) -> Frame<'a> {
    let mut shown: Frame<'a> = shown_frame(state, halted, rejected);
    if halted {
        return shown;
    }
    if guarded {
        shown.lights = [(Light::Off, Light::Off); 4];
    }
    let steady = !rejected && !matches!(state, State::Pending { .. });
    if !label.is_empty() && (guarded || (steady && face == Face::Symbol)) {
        shown.text = label;
    }
    shown
}

/// 4 つのボタンのランプを、画面の 1 行に出すための言葉（買い建て・売り建て・返済・ドテンの順）。
fn lights_name(lights: [(Light, Light); 4]) -> String {
    lights
        .map(|pair| match pair {
            (Light::Off, Light::Off) => "消",
            (Light::On, Light::Off) => "緑",
            (Light::Off, Light::On) => "赤",
            (Light::FastFlash | Light::SlowFlash, Light::Off) => "緑の点滅",
            (Light::Off, Light::FastFlash | Light::SlowFlash) => "赤の点滅",
            _ => "緑と赤",
        })
        .join("・")
}

fn draw(device: &mut SoftStep, frame: &Frame<'_>, keys: [u8; 4]) -> Result<(), AnyError> {
    device.display(frame.text)?;
    for (key, (green, red)) in keys.into_iter().zip(frame.lights) {
        device.led(key, Color::Green, green)?;
        device.led(key, Color::Red, red)?;
    }
    Ok(())
}

/// キーボードが英数（半角）になっていないときに届く文字か。かな・全角の英数字など。
fn needs_ascii_keyboard(c: char) -> bool {
    !c.is_ascii()
}

/// 文字 1 つを、入力に直す。
fn input_for(c: char, keys: &Keys) -> Option<Input> {
    let c = c.to_ascii_lowercase();
    if let Some(index) = keys.extra.iter().position(|k| *k == c) {
        return Some(Input::Extra(index));
    }
    match c {
        'b' if keys.buttons => Some(Input::Press(Button::Buy)),
        's' if keys.buttons => Some(Input::Press(Button::Sell)),
        'c' if keys.buttons => Some(Input::Press(Button::Close)),
        'r' if keys.buttons => Some(Input::Press(Button::Reverse)),
        'n' if keys.select => Some(Input::Select(Step::Next)),
        'p' if keys.select => Some(Input::Select(Step::Prev)),
        'g' => Some(Input::Resume),
        // 失敗の練習: `TOGL` の設定でキー 2 を踏んだときの形（コントロールチェンジ 21 の値 127）が届いたことにする
        'm' if keys.practice => Some(Input::Foreign(Message::ControlChange {
            channel: 1,
            control: 21,
            value: 127,
        })),
        'q' => Some(Input::Quit),
        _ => None,
    }
}

/// キーボードを読む。端末なら 1 キーずつ（Enter は要らない）、流し込みなら 1 行ずつ。
fn spawn_keyboard(tx: Sender<Input>, raw: bool, keys: Keys) {
    if raw {
        std::thread::spawn(move || {
            while let Ok(event) = crossterm::event::read() {
                let Event::Key(key) = event else { continue };
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                let input = match key.code {
                    // 1 キーずつ読む形では、Ctrl-C は割り込みにならず、ただのキーとして届く
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Some(Input::Quit),
                    KeyCode::Char(c) => {
                        if needs_ascii_keyboard(c) {
                            say!(
                                "「{c}」が届いた。キーボードを英数（半角）にしてください。かなのままだと、g・q などが効かない。"
                            );
                        }
                        input_for(c, &keys)
                    }
                    _ => None,
                };
                if let Some(input) = input
                    && tx.send(input).is_err()
                {
                    return;
                }
            }
        });
        return;
    }
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            for token in line.split_whitespace() {
                // `wait:500` は、次を読む前に 500 ms 待つ（手で打たずに流し込むとき用）
                if let Some(ms) = token.strip_prefix("wait:").and_then(|v| v.parse::<u64>().ok()) {
                    std::thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                let mut chars = token.chars();
                let input = match (chars.next().and_then(|c| input_for(c, &keys)), chars.next()) {
                    (Some(input), None) => input,
                    _ => {
                        say!("知らない入力: {token}（効くキーは、起動のときの一覧のとおり）");
                        continue;
                    }
                };
                if tx.send(input).is_err() {
                    return;
                }
            }
        }
    });
}

pub fn parse_keys(spec: Option<&str>) -> Result<[u8; 4], AnyError> {
    let Some(spec) = spec else {
        return Ok(DEFAULT_KEYS);
    };
    let keys: Vec<u8> = spec
        .split(',')
        .map(|k| k.trim().parse::<u8>())
        .collect::<Result<_, _>>()?;
    let keys: [u8; 4] = keys
        .try_into()
        .map_err(|_| "--keys はキーの番号を 4 つ（買,売,返,ド）")?;
    if keys.iter().any(|&k| k > 9) {
        return Err("--keys のキーの番号は 0〜9".into());
    }
    Ok(keys)
}

const fn button_name(button: Button) -> &'static str {
    match button {
        Button::Buy => "買い建て",
        Button::Sell => "売り建て",
        Button::Close => "返済",
        Button::Reverse => "ドテン",
    }
}

const fn step_name(step: Step) -> &'static str {
    match step {
        Step::Prev => "前の銘柄",
        Step::Next => "次の銘柄",
    }
}

const fn refusal_name(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Single => "銘柄の枠が 1 つしか無い",
        Refusal::Halted => "設定が違うので止めている。g で再開",
        Refusal::Waiting => "約定を待っている間は、銘柄を替えられない",
    }
}

const fn action_name(action: Action) -> &'static str {
    match action {
        Action::OpenLong => "買い建てを頼んだ",
        Action::OpenShort => "売り建てを頼んだ",
        Action::Close { from: Side::Long } => "買い建ての返済を頼んだ",
        Action::Close { from: Side::Short } => "売り建ての返済を頼んだ",
        Action::Reverse { from: Side::Long } => "ドテン（買い → 売り）を頼んだ",
        Action::Reverse { from: Side::Short } => "ドテン（売り → 買い）を頼んだ",
    }
}

const fn ignore_name(reason: IgnoreReason) -> &'static str {
    match reason {
        IgnoreReason::NotSynced => "まだ断面を見ていない",
        IgnoreReason::Pending => "頼んだ結果を待っている",
        IgnoreReason::Blocked => "止めている",
        IgnoreReason::NoPosition => "建玉が無い",
        IgnoreReason::AlreadyHolding => "もう建玉がある",
        IgnoreReason::TooSoon => "前に押してから間が無い",
    }
}

fn state_name(state: State) -> String {
    match state {
        State::Unsynced => "まだ断面を見ていない".to_owned(),
        State::Flat => "ノーポジ（効く: 買い建て・売り建て）".to_owned(),
        State::Long => "買い建て（効く: 返済・ドテン）".to_owned(),
        State::Short => "売り建て（効く: 返済・ドテン）".to_owned(),
        State::Pending { .. } => "約定を待っている（どのボタンも効かない）".to_owned(),
        State::Blocked(reason) => format!("止めている: {}（どのボタンも効かない）", block_name(reason)),
    }
}

/// 止めている理由。表示はどれも `STOP`（か `BUSY`・`LATE`）なので、画面の行で見分ける。
const fn block_name(reason: BlockReason) -> &'static str {
    match reason {
        BlockReason::OtherPosition => "建玉が想定と違う（数量・向き・区分など）",
        BlockReason::Unexpected => "頼んでいる途中に、想定の外の建玉が見えた",
        BlockReason::WorkingOrder => "自分が頼んだものではない注文が生きている",
        BlockReason::Timeout => "頼んだ注文が、待つ時間のうちに約定していない",
        BlockReason::Rejected => "頼んだことを相手が受けなかった",
        BlockReason::Unreadable => "相手の断面が読めない",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pad demo` と同じキー（4 つのボタンと、練習用の相手の x・d）。
    fn demo_keys() -> Keys {
        Keys {
            buttons: true,
            practice: true,
            select: false,
            extra: vec!['x', 'd'],
        }
    }

    const ON: (Light, Light) = (Light::On, Light::Off);
    const OFF: (Light, Light) = (Light::Off, Light::Off);
    const RED: (Light, Light) = (Light::Off, Light::On);

    #[test]
    fn the_frame_lights_only_the_buttons_that_work() {
        // ボタンの順は、買い建て・売り建て・返済・ドテン
        assert_eq!(
            frame(State::Flat, false),
            Frame {
                text: "FLAT",
                lights: [ON, ON, OFF, OFF]
            }
        );
        assert_eq!(
            frame(State::Long, false),
            Frame {
                text: "LONG",
                lights: [OFF, OFF, ON, ON]
            }
        );
        assert_eq!(
            frame(State::Short, false),
            Frame {
                text: "SHRT",
                lights: [OFF, OFF, ON, ON]
            }
        );
        assert_eq!(
            frame(State::Unsynced, false),
            Frame {
                text: "SYNC",
                lights: [OFF; 4]
            }
        );
    }

    #[test]
    fn the_frame_shows_waiting_and_stopped() {
        let waiting = State::Pending {
            action: Action::OpenLong,
            since_ms: 0,
        };
        assert_eq!(
            frame(waiting, false),
            Frame {
                text: "WAIT",
                lights: [(Light::FastFlash, Light::Off); 4]
            }
        );
        assert_eq!(
            frame(State::Blocked(BlockReason::Timeout), false),
            Frame {
                text: "LATE",
                lights: [RED; 4]
            }
        );
    }

    #[test]
    fn a_wrong_device_setting_hides_the_state_behind_mode() {
        // 設定が違うときは、持ち高が何であっても、効くボタンがあるようには見せない
        for state in [State::Flat, State::Long, State::Short, State::Unsynced] {
            assert_eq!(
                frame(state, true),
                Frame {
                    text: "MODE",
                    lights: [RED; 4]
                }
            );
        }
    }

    #[test]
    fn the_mode_label_differs_from_every_state_label() {
        let states = [
            State::Unsynced,
            State::Flat,
            State::Long,
            State::Short,
            State::Pending {
                action: Action::OpenShort,
                since_ms: 0,
            },
            State::Blocked(BlockReason::WorkingOrder),
            State::Blocked(BlockReason::Timeout),
            State::Blocked(BlockReason::Rejected),
        ];
        assert!(states.iter().all(|s| s.label() != WRONG_MODE));
        assert_eq!(WRONG_MODE.len(), 4);
        assert!(states.iter().all(|s| s.label() != REJECTED));
        assert_ne!(REJECTED, WRONG_MODE);
        assert_eq!(REJECTED.len(), 4);
    }

    #[test]
    fn kana_and_full_width_letters_ask_for_an_ascii_keyboard() {
        // かなモードで x を打つと「ｘ」や「っ」が届く。効くキーは、どれも半角
        for c in ['ｘ', 'っ', 'ｄ', 'ｇ', 'ｑ', 'あ'] {
            assert!(needs_ascii_keyboard(c), "{c}");
            assert!(input_for(c, &demo_keys()).is_none(), "{c}");
        }
        for c in ['b', 's', 'c', 'r', 'x', 'd', 'm', 'g', 'q', 'z', '1'] {
            assert!(!needs_ascii_keyboard(c), "{c}");
        }
    }

    #[test]
    fn a_rejection_changes_the_text_and_keeps_the_lights() {
        // 断られた後も、どのボタンが効くかは、いまの状態のまま見せる
        assert_eq!(
            shown_frame(State::Flat, false, true),
            Frame {
                text: "RJCT",
                lights: [ON, ON, OFF, OFF]
            }
        );
        assert_eq!(
            shown_frame(State::Long, false, true),
            Frame {
                text: "RJCT",
                lights: [OFF, OFF, ON, ON]
            }
        );
        // 知らせが無ければ、もとのまま
        assert_eq!(
            shown_frame(State::Short, false, false),
            frame(State::Short, false)
        );
    }

    #[test]
    fn a_wrong_device_setting_wins_over_a_rejection() {
        assert_eq!(shown_frame(State::Long, true, true), frame(State::Long, true));
    }

    #[test]
    fn dropped_presses_are_explained_with_button_names() {
        let mapping = [
            (Control::Note(60), Button::Buy),
            (Control::Note(66), Button::Close),
        ];
        assert_eq!(
            dropped_line(
                &mapping,
                &[],
                Control::Note(66),
                Dropped::Together {
                    with: Control::Note(60),
                    gap_ms: 23
                }
            ),
            "一緒に踏んだ: 買い建て（note:60） と 返済（note:66）（差 23 ms）。どちらも効かせない"
        );
        assert_eq!(
            dropped_line(
                &mapping,
                &[],
                Control::Note(61),
                Dropped::WhileHeld {
                    held: Control::Note(60),
                    gap_ms: 120
                }
            ),
            "割り当ての無いキー（note:61） → 効かない（買い建て（note:60） が踏まれている間に届いた。120 ms 後）"
        );
    }

    #[test]
    fn g_resumes_and_the_other_keys_keep_their_meaning() {
        let keys = demo_keys();
        assert!(matches!(input_for('g', &keys), Some(Input::Resume)));
        assert!(matches!(input_for('m', &keys), Some(Input::Foreign(m)) if !m.is_note() && !m.is_system()));
        assert!(matches!(input_for('G', &keys), Some(Input::Resume)));
        assert!(matches!(input_for('c', &keys), Some(Input::Press(Button::Close))));
        assert!(matches!(input_for('q', &keys), Some(Input::Quit)));
        assert!(input_for('z', &keys).is_none());
    }

    #[test]
    fn extra_keys_reach_the_venue_and_buttons_can_be_switched_off() {
        let keys = demo_keys();
        assert!(matches!(input_for('x', &keys), Some(Input::Extra(0))));
        assert!(matches!(input_for('D', &keys), Some(Input::Extra(1))));
        // 足していなければ、x も d も何もしない
        let plain = Keys {
            buttons: false,
            practice: false,
            select: false,
            extra: Vec::new(),
        };
        assert!(input_for('x', &plain).is_none());
        // キーボードのボタンを切ると、b・s・c・r は効かない。g と q は効く
        for c in ['b', 's', 'c', 'r'] {
            assert!(input_for(c, &plain).is_none(), "{c}");
        }
        // 失敗の練習の m も切れる。切っても、g（再開）と q は効く
        assert!(input_for('m', &plain).is_none());
        assert!(matches!(input_for('g', &plain), Some(Input::Resume)));
        assert!(matches!(input_for('q', &plain), Some(Input::Quit)));
    }

    #[test]
    fn unreadable_and_other_position_are_told_apart_on_the_screen() {
        // 表示はどちらも STOP。画面の行で見分ける
        let unreadable = State::Blocked(BlockReason::Unreadable);
        let other = State::Blocked(BlockReason::OtherPosition);
        assert_eq!(unreadable.label(), "STOP");
        assert_eq!(other.label(), "STOP");
        assert_ne!(state_name(unreadable), state_name(other));
        assert!(state_name(unreadable).contains("読めない"));
        assert!(state_name(other).contains("建玉が想定と違う"));
    }

    #[test]
    fn note_base_maps_the_four_keys_in_order() {
        let mapping = note_mapping(60, [1, 3, 7, 9]).unwrap_or_default();
        assert_eq!(
            mapping,
            vec![
                (Control::Note(60), Button::Buy),
                (Control::Note(62), Button::Sell),
                (Control::Note(66), Button::Close),
                (Control::Note(68), Button::Reverse),
            ]
        );
        assert!(note_mapping(125, [1, 3, 7, 9]).is_err());
    }

    #[test]
    fn options_are_checked_before_anything_is_opened() {
        assert!(Options::default().check().is_ok());
        let clash = Options {
            heartbeat_key: 1,
            ..Options::default()
        };
        assert!(clash.check().is_err());
        let program = Options {
            program: Program::Value(128),
            ..Options::default()
        };
        assert!(program.check().is_err());
    }

    /// 銘柄の枠が 2 つ以上のときのキー（n・p が効く）。
    fn many_keys() -> Keys {
        Keys {
            select: true,
            ..demo_keys()
        }
    }

    #[test]
    fn n_and_p_can_be_cut_so_that_only_the_pad_switches_the_symbol() {
        // 既定は、効かせる。枠が 1 つなら、どちらでも効かない
        let on = Options::default();
        assert!(on.keyboard_select);
        assert!(select_by_keyboard(&on, true));
        assert!(!select_by_keyboard(&on, false));
        // 切ると、枠が 2 つ以上でも効かない
        let off = Options {
            keyboard_select: false,
            ..Options::default()
        };
        assert!(!select_by_keyboard(&off, true));
        let keys = Keys {
            select: select_by_keyboard(&off, true),
            ..demo_keys()
        };
        assert!(input_for('n', &keys).is_none());
        assert!(input_for('p', &keys).is_none());
        // 切っても、g（再開）と q は効く
        assert!(matches!(input_for('g', &keys), Some(Input::Resume)));
        assert!(matches!(input_for('q', &keys), Some(Input::Quit)));
        // 引数には、切る書き方が無い（使う側が、項目で切る）。割り当ては、切っても読まれる
        let args = Args::parse_line("demo --note-base 60 --next note:64");
        let wired = Options {
            keyboard_select: false,
            ..Options::from_args(&args).unwrap_or_default()
        };
        assert_eq!(wired.select, vec![(Control::Note(64), Step::Next)]);
        assert!(wired.check().is_ok());
        // 替える手が 1 つも無い形は、見分けられる（起動のときに知らせる）
        assert!(no_way_to_select(&off, true));
        assert!(!no_way_to_select(&off, false));
        assert!(!no_way_to_select(&wired, true));
        assert!(!no_way_to_select(&on, true));
    }

    #[test]
    fn n_and_p_switch_the_symbol_only_when_there_are_slots_to_switch() {
        let keys = many_keys();
        assert!(matches!(input_for('n', &keys), Some(Input::Select(Step::Next))));
        assert!(matches!(input_for('P', &keys), Some(Input::Select(Step::Prev))));
        // 枠が 1 つのときは、n も p も何もしない（使う側が、足すキーに使える）
        assert!(input_for('n', &demo_keys()).is_none());
        assert!(input_for('p', &demo_keys()).is_none());
    }

    #[test]
    fn the_symbol_takes_turns_with_a_settled_state() {
        // ランプは、どちらを出している間も「効くボタン」のまま
        let status = slot_frame(State::Long, false, false, "9983", Face::Status, false);
        let symbol = slot_frame(State::Long, false, false, "9983", Face::Symbol, false);
        assert_eq!(status, frame(State::Long, false));
        assert_eq!(
            symbol,
            Frame {
                text: "9983",
                lights: [OFF, OFF, ON, ON]
            }
        );
        // 止めている状態（BUSY・LATE・STOP）でも入れ替える。ランプは赤のまま
        let late = slot_frame(
            State::Blocked(BlockReason::Timeout),
            false,
            false,
            "9983",
            Face::Symbol,
            false,
        );
        assert_eq!(
            late,
            Frame {
                text: "9983",
                lights: [RED; 4]
            }
        );
    }

    #[test]
    fn waiting_rejected_and_mode_do_not_take_turns() {
        let waiting = State::Pending {
            action: Action::OpenLong,
            since_ms: 0,
        };
        assert_eq!(
            slot_frame(waiting, false, false, "9983", Face::Symbol, false),
            frame(waiting, false)
        );
        assert_eq!(
            slot_frame(State::Flat, false, true, "9983", Face::Symbol, false),
            shown_frame(State::Flat, false, true)
        );
        // 設定が違うときは、替えた直後でも MODE
        assert_eq!(
            slot_frame(State::Flat, true, false, "9983", Face::Symbol, true),
            frame(State::Flat, true)
        );
    }

    #[test]
    fn right_after_a_switch_the_symbol_shows_and_no_button_is_lit() {
        // 入れ替わりの番が状態でも、替えた直後は銘柄を出す
        for face in [Face::Status, Face::Symbol] {
            assert_eq!(
                slot_frame(State::Long, false, false, "6857", face, true),
                Frame {
                    text: "6857",
                    lights: [OFF; 4]
                }
            );
        }
    }

    #[test]
    fn a_slot_without_a_name_shows_only_the_state() {
        // 枠が 1 つで名前が無いとき（`run`）は、これまでと同じ
        for state in [State::Flat, State::Long, State::Short, State::Unsynced] {
            assert_eq!(
                slot_frame(state, false, false, "", Face::Symbol, false),
                frame(state, false)
            );
        }
    }

    #[test]
    fn dropped_presses_name_the_symbol_controls() {
        let mapping = [(Control::Note(60), Button::Buy)];
        let select = [(Control::Note(70), Step::Prev), (Control::Note(71), Step::Next)];
        assert_eq!(
            dropped_line(
                &mapping,
                &select,
                Control::Note(60),
                Dropped::Together {
                    with: Control::Note(71),
                    gap_ms: 12
                }
            ),
            "一緒に踏んだ: 次の銘柄（note:71） と 買い建て（note:60）（差 12 ms）。どちらも効かせない"
        );
    }

    #[test]
    fn slots_need_names_unless_there_is_only_one() {
        struct Nothing;
        fn slots<'a>(names: &[&str], venues: &'a mut [Nothing]) -> Vec<Slot<'a, Nothing>> {
            venues
                .iter_mut()
                .zip(names)
                .map(|(venue, name)| Slot {
                    label: (*name).to_owned(),
                    venue,
                })
                .collect()
        }
        let mut venues = [Nothing, Nothing, Nothing];
        assert!(check_slots::<Nothing>(&[]).is_err());
        assert!(check_slots(&slots(&[""], &mut venues)).is_ok());
        assert!(check_slots(&slots(&["9983"], &mut venues)).is_ok());
        assert!(check_slots(&slots(&["9983", "6857", "8035"], &mut venues)).is_ok());
        assert!(check_slots(&slots(&["9983", ""], &mut venues)).is_err());
        assert!(check_slots(&slots(&["9983", "9983"], &mut venues)).is_err());
        assert!(check_slots(&slots(&["9983", "LONG"], &mut venues)).is_err());
    }

    #[test]
    fn the_symbol_controls_are_read_from_the_arguments() {
        let args = Args::parse_line(
            "demo --note-base 60 --prev note:70 --next note:71 --symbol-ms 700 --say-display",
        );
        let options = Options::from_args(&args).unwrap_or_default();
        assert_eq!(
            options.select,
            vec![(Control::Note(70), Step::Prev), (Control::Note(71), Step::Next)]
        );
        assert_eq!(options.symbol_ms, 700);
        assert_eq!(options.status_ms, DEFAULT_STATUS_SHOW_MS);
        assert_eq!(options.select_guard_ms, DEFAULT_SELECT_GUARD_MS);
        assert!(options.say_display);
        assert!(options.check().is_ok());
        // 「次の銘柄」だけでもよい（SoftStep 2 のキー 5 = ノート 64 だけで、順に送る形）
        let next_only =
            Options::from_args(&Args::parse_line("demo --note-base 60 --next note:64")).unwrap_or_default();
        assert_eq!(next_only.select, vec![(Control::Note(64), Step::Next)]);
        assert!(next_only.check().is_ok());
        // 書かなければ、デバイスからは替えない
        let plain = Options::from_args(&Args::parse_line("demo --note-base 60")).unwrap_or_default();
        assert!(plain.select.is_empty());
        assert!(!plain.say_display);
    }

    #[test]
    fn a_symbol_control_cannot_share_a_key_with_a_button() {
        // キー 1（ノート 60）は買い建て。同じところを「次の銘柄」にはできない
        let clash =
            Options::from_args(&Args::parse_line("demo --note-base 60 --next note:60")).unwrap_or_default();
        assert!(clash.check().is_err());
        let twice = Options {
            select: vec![(Control::Note(70), Step::Prev), (Control::Note(70), Step::Next)],
            ..Options::default()
        };
        assert!(twice.check().is_err());
        // 状態を出す長さを 0 にはできない
        let hidden = Options {
            status_ms: 0,
            ..Options::default()
        };
        assert!(hidden.check().is_err());
    }
}
