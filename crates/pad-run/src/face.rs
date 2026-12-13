//! 4 文字の表示に、状態と銘柄の名前を、かわるがわる出す。その「いまはどちらか」を決める。
//!
//! 入出力は無い。時刻はミリ秒の数として外から渡す。

use crate::AnyError;

/// 表示に出すもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Face {
    /// 状態（`FLAT`・`LONG` など）。
    Status,
    /// 銘柄の枠の名前（`9983` など）。
    Symbol,
}

/// 入れ替わりの起点。この時刻から、`first` を先に出す。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Anchor {
    /// 起点の時刻（ミリ秒）。
    pub at_ms: u64,
    /// 先に出すほう。銘柄を替えた直後は銘柄、状態が変わった直後は状態。
    pub first: Face,
}

/// 入れ替わりの長さ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Alternation {
    /// 状態を出しておく長さ（ミリ秒）。
    pub status_ms: u64,
    /// 銘柄を出しておく長さ（ミリ秒）。0 なら、銘柄は出さない。
    pub symbol_ms: u64,
}

impl Alternation {
    /// いま出すのは、状態か銘柄か。
    ///
    /// どちらかの長さが 0 なら、いつも状態（状態が出なくなる形は作らない）。
    pub(crate) const fn face(self, now_ms: u64, anchor: Anchor) -> Face {
        if self.symbol_ms == 0 || self.status_ms == 0 {
            return Face::Status;
        }
        let phase = now_ms.saturating_sub(anchor.at_ms) % (self.status_ms + self.symbol_ms);
        match anchor.first {
            Face::Symbol if phase < self.symbol_ms => Face::Symbol,
            Face::Symbol => Face::Status,
            Face::Status if phase < self.status_ms => Face::Status,
            Face::Status => Face::Symbol,
        }
    }
}

/// 枠の名前に使えない言葉。SoftStep 2 の 4 文字の表示に出る、ほかの言葉と同じもの。
///
/// 状態の表示、輪が重ねる表示（`MODE`・`RJCT`）、見張りの `DEAD`、SoftStep 2 の設定の名前（`PAD`）、
/// SoftStep 2 が挿した直後に流す `SOFT`・`STEP`、`pad softstep sweep` の `TEST`・`DONE`。
pub(crate) const TAKEN: [&str; 16] = [
    "SYNC", "FLAT", "LONG", "SHRT", "WAIT", "BUSY", "LATE", "STOP", "MODE", "RJCT", "DEAD", "PAD", "SOFT",
    "STEP", "TEST", "DONE",
];

/// 枠の名前として使えるか。1〜4 文字、数字と英大文字だけ、ほかの表示と同じ言葉ではない。
pub(crate) fn check_label(label: &str) -> Result<(), String> {
    if label.is_empty() || label.chars().count() > 4 {
        return Err(format!("銘柄の名前は 1〜4 文字: 「{label}」"));
    }
    if !label
        .chars()
        .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    {
        return Err(format!("銘柄の名前は、数字と英大文字だけ: 「{label}」"));
    }
    if TAKEN.contains(&label) {
        return Err(format!(
            "銘柄の名前「{label}」は、ほかの表示と同じ言葉なので使えない"
        ));
    }
    Ok(())
}

/// 枠の名前の並びとして使えるか。どれも [`check_label`] を通り、同じ名前が 2 つ無い。
pub(crate) fn check_labels<'a>(labels: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for label in labels {
        check_label(label)?;
        if seen.contains(&label) {
            return Err(format!("銘柄の名前「{label}」が 2 つある"));
        }
        seen.push(label);
    }
    Ok(())
}

/// `--symbols 9983,6857,8035` の値を、枠の名前の並びに直す。英小文字は大文字にする。
///
/// 書いていなければ、空の並び（枠は 1 つで、名前は無い。銘柄は表示に出さない）。
pub fn parse_symbols(spec: Option<&str>) -> Result<Vec<String>, AnyError> {
    let Some(spec) = spec else {
        return Ok(Vec::new());
    };
    let labels: Vec<String> = spec.split(',').map(|s| s.trim().to_ascii_uppercase()).collect();
    check_labels(labels.iter().map(String::as_str))?;
    Ok(labels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMES: Alternation = Alternation {
        status_ms: 1_500,
        symbol_ms: 900,
    };

    #[test]
    fn after_a_switch_the_symbol_comes_first() {
        let anchor = Anchor {
            at_ms: 10_000,
            first: Face::Symbol,
        };
        assert_eq!(TIMES.face(10_000, anchor), Face::Symbol);
        assert_eq!(TIMES.face(10_899, anchor), Face::Symbol);
        assert_eq!(TIMES.face(10_900, anchor), Face::Status);
        assert_eq!(TIMES.face(12_399, anchor), Face::Status);
        // 1 巡（2.4 秒）で、また銘柄に戻る
        assert_eq!(TIMES.face(12_400, anchor), Face::Symbol);
        assert_eq!(TIMES.face(13_300, anchor), Face::Status);
    }

    #[test]
    fn after_a_state_change_the_status_comes_first() {
        let anchor = Anchor {
            at_ms: 500,
            first: Face::Status,
        };
        assert_eq!(TIMES.face(500, anchor), Face::Status);
        assert_eq!(TIMES.face(1_999, anchor), Face::Status);
        assert_eq!(TIMES.face(2_000, anchor), Face::Symbol);
        assert_eq!(TIMES.face(2_899, anchor), Face::Symbol);
        assert_eq!(TIMES.face(2_900, anchor), Face::Status);
        // 起点より前の時刻が来ても、先に出すほうのまま
        assert_eq!(TIMES.face(0, anchor), Face::Status);
    }

    #[test]
    fn a_zero_length_never_hides_the_status() {
        let anchor = Anchor {
            at_ms: 0,
            first: Face::Symbol,
        };
        let no_symbol = Alternation {
            status_ms: 1_500,
            symbol_ms: 0,
        };
        let no_status = Alternation {
            status_ms: 0,
            symbol_ms: 900,
        };
        for now in [0, 100, 899, 900, 5_000] {
            assert_eq!(no_symbol.face(now, anchor), Face::Status);
            assert_eq!(no_status.face(now, anchor), Face::Status);
        }
    }

    #[test]
    fn labels_are_short_plain_and_not_a_status_word() {
        for ok in ["9983", "130A", "7", "NK"] {
            assert!(check_label(ok).is_ok(), "{ok}");
        }
        for bad in [
            "", "99830", "99.8", "abcd", "あ", "FLAT", "LONG", "SHRT", "RJCT", "MODE", "DEAD", "PAD",
        ] {
            assert!(check_label(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_word_the_display_can_show_is_taken() {
        use pad_fsm::{Action, BlockReason, State};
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
            State::Blocked(BlockReason::Rejected),
        ];
        for state in states {
            assert!(TAKEN.contains(&state.label()), "{}", state.label());
        }
    }

    #[test]
    fn symbols_are_read_from_a_comma_list() {
        assert_eq!(parse_symbols(None).unwrap_or_default(), Vec::<String>::new());
        assert_eq!(
            parse_symbols(Some("9983, 6857,130a")).unwrap_or_default(),
            vec!["9983", "6857", "130A"]
        );
        // 同じ名前が 2 つ、状態と同じ言葉、長すぎる名前は断る
        assert!(parse_symbols(Some("9983,9983")).is_err());
        assert!(parse_symbols(Some("9983,flat")).is_err());
        assert!(parse_symbols(Some("9983,68570")).is_err());
        assert!(parse_symbols(Some("9983,")).is_err());
    }
}
