//! KMI SoftStep（1 / 2）のランプと 4 文字の表示。
//!
//! 取扱説明書 2.01 版の 5.7 節「External Control Of SoftStep」による:
//!
//! - 赤のランプ: コントロールチェンジ 20〜29 が「キー 0〜9」。値 0 = 消灯、1 = 点灯、2 = 速い点滅、3 = 遅い点滅
//! - 緑のランプ: コントロールチェンジ 110〜119 が「キー 0〜9」。値は同じ
//! - 表示: コントロールチェンジ 50〜53 が 1〜4 文字目。値は 48〜122（数字・大文字・小文字・一部の記号）
//! - USB では「SSCOM Port 1」に送る
//!
//! 説明書はチャンネルを書いていないので、チャンネル 1 で送る（実機で確かめた）。
//!
//! **説明書の「キー 0〜9」は、本体の印字ではなく、並びの順番（0 始まり）だった**（2026-11-30、SoftStep 2 の実機）。
//! 順番 0 が印字「1」、順番 4 が印字「5」、…、順番 9 が印字「0」（10 個目）。
//! この crate の `key` は、どこでも**本体の印字**（1〜9 と 0）で受ける。
//!
//! **点滅の速さの値も、説明書と逆だった**（同じ日、同じ実機）。値 2 が遅い点滅、値 3 が速い点滅。
//! 表示の空白は、説明書に無い値 32 で送ると空白に見えた。

use crate::Error;
use crate::ports::Output;

/// キーの数。番号は本体の印字どおり 0〜9（上の段が 6 7 8 9 0、下の段が 1 2 3 4 5）。
pub const KEYS: u8 = 10;

/// ランプの色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// 赤。
    Red,
    /// 緑。
    Green,
}

/// ランプの光り方。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Light {
    /// 消灯。
    Off,
    /// 点灯。
    On,
    /// 速い点滅。
    FastFlash,
    /// 遅い点滅。
    SlowFlash,
}

/// 赤のランプのコントロールチェンジの番号（並びの 1 個目 = 印字「1」のキーの分）。
const RED_BASE: u8 = 20;
/// 緑のランプのコントロールチェンジの番号（並びの 1 個目 = 印字「1」のキーの分）。
const GREEN_BASE: u8 = 110;
/// 表示の 1 文字目のコントロールチェンジの番号。
const DISPLAY_BASE: u8 = 50;
/// コントロールチェンジ、チャンネル 1。
const CC_CH1: u8 = 0xB0;

/// 本体の印字（1〜9 と 0）から、並びの順番（0 始まり）へ。印字「0」は 10 個目。
///
/// ランプの番号も、キーを踏んだときに届くノート番号も、この順番で並ぶ（実機で確かめた）。
#[must_use]
pub const fn index_of(key: u8) -> u8 {
    (key + KEYS - 1) % KEYS
}

/// ランプ 1 つを変えるバイト列。`key` は本体の印字（0〜9）。9 を超えたら `None`。
#[must_use]
pub fn led_bytes(key: u8, color: Color, light: Light) -> Option<[u8; 3]> {
    if key >= KEYS {
        return None;
    }
    let base = match color {
        Color::Red => RED_BASE,
        Color::Green => GREEN_BASE,
    };
    let value = match light {
        Light::Off => 0,
        Light::On => 1,
        // 説明書は 2 = 速い・3 = 遅いと書くが、実機（SoftStep 2）では逆だった
        Light::SlowFlash => 2,
        Light::FastFlash => 3,
    };
    Some([CC_CH1, base + index_of(key), value])
}

/// 表示の 4 文字ぶんのバイト列。足りない分は空白、長い分は切る。
///
/// 説明書が挙げる範囲（48〜122）の外の文字は、空白（32）として送る。実機（SoftStep 2）では空白に見えた。
#[must_use]
pub fn display_bytes(text: &str) -> [[u8; 3]; 4] {
    let mut chars = text.chars();
    let mut out = [[CC_CH1, 0, 0]; 4];
    for (i, slot) in (0_u8..).zip(out.iter_mut()) {
        let value = match chars.next() {
            Some(c) if ('0'..='z').contains(&c) => c as u8,
            _ => b' ',
        };
        *slot = [CC_CH1, DISPLAY_BASE + i, value];
    }
    out
}

/// 「動いている印」。パソコンの側がランプを点けたり消したりし続ける。
///
/// 本体に「点滅」を頼むと、パソコンのプログラムが止まった後も本体が勝手に点滅し続けるので、
/// 動いている印にならない。ここでは点灯と消灯を 1 回ずつ送り続ける。プログラムが止まると、
/// ランプは点いたままか消えたままで止まる。
#[derive(Debug, Clone)]
pub struct Heartbeat {
    half_period_ms: u64,
    last: Option<bool>,
}

impl Heartbeat {
    /// `half_period_ms` ごとに点灯と消灯を入れ替える（0 は 1 として扱う）。
    #[must_use]
    pub const fn new(half_period_ms: u64) -> Self {
        Self {
            half_period_ms: if half_period_ms == 0 { 1 } else { half_period_ms },
            last: None,
        }
    }

    /// いまの時刻で、ランプを変える必要があれば、その光り方を返す。
    pub fn tick(&mut self, now_ms: u64) -> Option<Light> {
        let on = (now_ms / self.half_period_ms).is_multiple_of(2);
        if self.last == Some(on) {
            return None;
        }
        self.last = Some(on);
        Some(if on { Light::On } else { Light::Off })
    }
}

/// 表示とランプを「出し直す時」を決める。
///
/// 本体は、設定（プリセット）によっては、キーを踏むたびに表示とランプを自分で書き換える
/// （`NOTE` では、表示にキーの名前を出し、踏んでいる間そのキーの緑を点ける）。パソコンの側が出した
/// 状態の表示は、そのたびに崩れる。そこで、次の 3 つの時に出し直す:
///
/// - 状態が変わった時（すぐ）
/// - 本体から何か届いた後（[`Self::poke`]。続けて届いても、`min_gap_ms` に 1 回まで）
/// - 何も無くても `period_ms` ごと
#[derive(Debug, Clone)]
pub struct Refresh {
    period_ms: u64,
    min_gap_ms: u64,
    last_ms: Option<u64>,
    poked: bool,
}

impl Refresh {
    /// `period_ms` ごとに出し直す。本体から届いた後の出し直しは、`min_gap_ms` に 1 回まで。
    #[must_use]
    pub const fn new(period_ms: u64, min_gap_ms: u64) -> Self {
        Self {
            period_ms,
            min_gap_ms,
            last_ms: None,
            poked: false,
        }
    }

    /// 本体から何か届いた（本体が表示やランプを書き換えたかもしれない）。
    pub const fn poke(&mut self) {
        self.poked = true;
    }

    /// いま出し直すか。`changed` は、出すものが変わった時に真にする。真を返したら、呼んだ側が出し直す。
    pub fn due(&mut self, now_ms: u64, changed: bool) -> bool {
        let fire = match self.last_ms {
            None => true,
            Some(last) => {
                let elapsed = now_ms.saturating_sub(last);
                changed || elapsed >= self.period_ms || (self.poked && elapsed >= self.min_gap_ms)
            }
        };
        if fire {
            self.last_ms = Some(now_ms);
            self.poked = false;
        }
        fire
    }
}

/// SoftStep への出口。
pub struct SoftStep {
    output: Output,
}

impl SoftStep {
    /// 開いた出口から作る。
    #[must_use]
    pub const fn new(output: Output) -> Self {
        Self { output }
    }

    /// 開いている出口の名前。
    #[must_use]
    pub fn port_name(&self) -> &str {
        &self.output.name
    }

    /// ランプ 1 つを変える。
    ///
    /// # Errors
    /// キーの番号が 9 を超えるとき、送れなかったとき。
    pub fn led(&mut self, key: u8, color: Color, light: Light) -> Result<(), Error> {
        let bytes = led_bytes(key, color, light).ok_or_else(|| Error(format!("キーの番号は 0〜9: {key}")))?;
        self.output.send(&bytes)
    }

    /// コントロールチェンジを 1 つ、チャンネル 1 で送る（確かめる用。ランプと表示は [`Self::led`]・[`Self::display`] で）。
    ///
    /// # Errors
    /// 番号か値が 127 を超えるとき。送れなかったとき。
    pub fn control_change(&mut self, control: u8, value: u8) -> Result<(), Error> {
        if control > 127 || value > 127 {
            return Err(Error(format!("番号と値は 0〜127: {control}・{value}")));
        }
        self.output.send(&[CC_CH1, control, value])
    }

    /// 4 文字の表示を書く。
    ///
    /// # Errors
    /// 送れなかったとき。
    pub fn display(&mut self, text: &str) -> Result<(), Error> {
        for bytes in display_bytes(text) {
            self.output.send(&bytes)?;
        }
        Ok(())
    }

    /// プログラムチェンジを 1 つ送る（チャンネル 1）。`wire` は MIDI の線の上の値（0〜127）。
    ///
    /// 説明書 5.7.3 節によると、単独で動く形（Standalone）では、これで本体の設定（プリセット）が切り替わる。
    /// 値 0 がセットリストの 1 番目（docs/specification.md の 6 章）。
    ///
    /// # Errors
    /// 値が 127 を超えるとき、送れなかったとき。
    pub fn program_change(&mut self, wire: u8) -> Result<(), Error> {
        if wire > 127 {
            return Err(Error(format!("プログラムチェンジの値は 0〜127: {wire}")));
        }
        self.output.send(&[0xC0, wire])
    }

    /// 全部のランプを消す。
    ///
    /// # Errors
    /// 送れなかったとき。
    pub fn all_off(&mut self) -> Result<(), Error> {
        for key in 0..KEYS {
            self.led(key, Color::Red, Light::Off)?;
            self.led(key, Color::Green, Light::Off)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn led_bytes_follow_the_manual_and_the_real_key_order() {
        // 印字「1」が並びの 1 個目、印字「0」が 10 個目（実機で確かめた並び）
        assert_eq!(led_bytes(1, Color::Red, Light::On), Some([0xB0, 20, 1]));
        // 点滅の値は実機に合わせる: 2 = 遅い、3 = 速い（説明書とは逆）
        assert_eq!(led_bytes(0, Color::Red, Light::FastFlash), Some([0xB0, 29, 3]));
        assert_eq!(led_bytes(1, Color::Green, Light::SlowFlash), Some([0xB0, 110, 2]));
        assert_eq!(led_bytes(0, Color::Green, Light::Off), Some([0xB0, 119, 0]));
        assert_eq!(led_bytes(5, Color::Green, Light::On), Some([0xB0, 114, 1]));
        assert_eq!(led_bytes(9, Color::Red, Light::On), Some([0xB0, 28, 1]));
        assert_eq!(led_bytes(10, Color::Green, Light::On), None);
    }

    #[test]
    fn heartbeat_toggles_once_per_half_period() {
        let mut h = Heartbeat::new(500);
        assert_eq!(h.tick(0), Some(Light::On));
        assert_eq!(h.tick(10), None);
        assert_eq!(h.tick(499), None);
        assert_eq!(h.tick(500), Some(Light::Off));
        assert_eq!(h.tick(999), None);
        assert_eq!(h.tick(1_000), Some(Light::On));
        // 間が飛んでも、いまの位相に合わせる
        assert_eq!(h.tick(5_600), Some(Light::Off));
        assert_eq!(h.tick(5_700), None);
    }

    #[test]
    fn refresh_fires_on_change_on_a_period_and_after_a_poke() {
        let mut r = Refresh::new(500, 100);
        // 最初の 1 回は必ず出す
        assert!(r.due(0, false));
        assert!(!r.due(10, false));
        // 状態が変わったら、すぐ
        assert!(r.due(20, true));
        // 何も無くても、決めた間隔で
        assert!(!r.due(519, false));
        assert!(r.due(520, false));
        // 本体から届いた後は、短い間をあけて 1 回だけ
        r.poke();
        assert!(!r.due(530, false));
        r.poke();
        assert!(!r.due(619, false));
        assert!(r.due(620, false));
        assert!(!r.due(730, false));
    }

    #[test]
    fn refresh_is_rate_limited_while_messages_keep_arriving() {
        // 値が流れ続ける設定（PRES など）のときも、出し直しは 100 ms に 1 回まで
        let mut r = Refresh::new(500, 100);
        let fired = (0..=1_000_u64)
            .step_by(10)
            .filter(|&now| {
                r.poke();
                r.due(now, false)
            })
            .count();
        assert_eq!(fired, 11);
    }

    #[test]
    fn display_bytes_follow_the_manual() {
        // 説明書の例: 3 文字目に「3」を出すには、コントロールチェンジ 52 を値 51 で送る
        assert_eq!(display_bytes("__3_")[2], [0xB0, 52, 51]);
        let long = display_bytes("LONG");
        assert_eq!(
            long,
            [
                [0xB0, 50, b'L'],
                [0xB0, 51, b'O'],
                [0xB0, 52, b'N'],
                [0xB0, 53, b'G']
            ]
        );
    }

    #[test]
    fn display_pads_truncates_and_blanks_unknown_characters() {
        assert_eq!(display_bytes("A")[1], [0xB0, 51, b' ']);
        assert_eq!(display_bytes("ABCDE")[3], [0xB0, 53, b'D']);
        assert_eq!(display_bytes("あ!")[0], [0xB0, 50, b' ']);
        assert_eq!(display_bytes("あ!")[1], [0xB0, 51, b' ']);
    }
}
