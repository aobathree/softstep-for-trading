//! `pad demo`: 状態の機械を、注文を出さない練習用の相手で動かす。
//!
//! 輪（ボタンを読む・機械を回す・表示とランプを出す）は `pad-run` にある。ここは、練習用の相手を作って渡すだけ。
//! `--symbols` を書くと、名前の数だけ練習用の相手を作り、銘柄の枠として渡す。

use pad_fsm::Position;
use pad_run::{AnyError, Args, ExtraKey, Options, Slot};
use pad_sim::{SimConfig, SimVenue};

pub fn run(args: &Args) -> Result<(), AnyError> {
    let fill_ms: u64 = args
        .parsed("fill-ms")?
        .unwrap_or(SimConfig::default().fill_delay_ms);
    let labels = pad_run::parse_symbols(args.value("symbols"))?;
    // 名前を書かなければ、枠は 1 つで、名前は無い（銘柄は表示に出ない）
    let labels = if labels.is_empty() {
        vec![String::new()]
    } else {
        labels
    };
    let starts = parse_starts(args.value("start"), labels.len())?;
    let options = Options::from_args(args)?;
    let mut venues: Vec<SimVenue> = starts
        .into_iter()
        .map(|start| {
            SimVenue::new(SimConfig {
                fill_delay_ms: fill_ms,
            })
            .with_position(start)
        })
        .collect();
    println!("練習用の相手: 1 本の約定まで {fill_ms} ms。本物の注文は出さない。");
    if labels.len() > 1 {
        println!(
            "練習用の相手を、銘柄の枠の数（{}）だけ作った。持ち高は、枠ごとに別。",
            labels.len()
        );
    }
    let extra: [ExtraKey<SimVenue>; 2] = [
        ExtraKey {
            key: 'x',
            help: "失敗の練習: 次に頼む注文を、相手に 1 回だけ断らせる",
            act: |venue| {
                venue.reject_next_submit();
                "（失敗の練習）次に頼む注文を、相手が 1 回だけ断る".to_owned()
            },
        },
        ExtraKey {
            key: 'd',
            help: "失敗の練習: 次のドテンで、返済だけ約定させて、反対の新規を不成立にする",
            act: |venue| {
                venue.drop_next_reverse_second_leg();
                "（失敗の練習）次のドテンは、返済だけ約定して、反対の新規が不成立になる".to_owned()
            },
        },
    ];
    let mut slots: Vec<Slot<'_, SimVenue>> = venues
        .iter_mut()
        .zip(&labels)
        .map(|(venue, label)| Slot {
            label: label.clone(),
            venue,
        })
        .collect();
    pad_run::run_slots(&options, &mut slots, &extra)?;
    drop(slots);
    if labels.len() > 1 {
        for (label, venue) in labels.iter().zip(&venues) {
            println!(
                "  {label}: 約定 {} 本、終わりの持ち高 {}",
                venue.fills(),
                position_name(venue.position())
            );
        }
    }
    let fills: u64 = venues.iter().map(SimVenue::fills).sum();
    println!("終わり。練習用の相手の約定は {fills} 本。");
    Ok(())
}

/// `--start` を、枠ごとの最初の持ち高に直す。
///
/// 1 つだけ書けば、全部の枠が同じ持ち高で始まる。コンマで並べるなら、枠と同じ数だけ書く。
fn parse_starts(spec: Option<&str>, count: usize) -> Result<Vec<Position>, AnyError> {
    let Some(spec) = spec else {
        return Ok(vec![Position::Flat; count]);
    };
    let starts: Vec<Position> = spec
        .split(',')
        .map(|s| match s.trim() {
            "flat" => Ok(Position::Flat),
            "long" => Ok(Position::Long),
            "short" => Ok(Position::Short),
            other => Err(format!("--start は flat / long / short: {other}")),
        })
        .collect::<Result<_, _>>()?;
    match starts.as_slice() {
        [one] => Ok(vec![*one; count]),
        many if many.len() == count => Ok(starts),
        _ => Err(format!("--start は 1 つか、銘柄の枠と同じ数（{count}）だけ書く: {spec}").into()),
    }
}

const fn position_name(position: Position) -> &'static str {
    match position {
        Position::Flat => "ノーポジ",
        Position::Long => "買い建て",
        Position::Short => "売り建て",
        Position::Other => "そのほか",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_start_applies_to_every_slot() {
        assert_eq!(parse_starts(None, 3).unwrap_or_default(), vec![Position::Flat; 3]);
        assert_eq!(
            parse_starts(Some("long"), 3).unwrap_or_default(),
            vec![Position::Long; 3]
        );
        assert_eq!(
            parse_starts(Some("short"), 1).unwrap_or_default(),
            vec![Position::Short]
        );
    }

    #[test]
    fn starts_can_be_listed_per_slot() {
        assert_eq!(
            parse_starts(Some("long,flat,short"), 3).unwrap_or_default(),
            vec![Position::Long, Position::Flat, Position::Short]
        );
        // 数が合わない、知らない言葉は断る
        assert!(parse_starts(Some("long,flat"), 3).is_err());
        assert!(parse_starts(Some("up"), 1).is_err());
    }
}
