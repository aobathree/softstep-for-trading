//! 確認用のコマンド `pad`。本物の注文は出さない。

mod demo;

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pad_midi::softstep::{Color, KEYS, Light, SoftStep};
use pad_midi::{Message, PressDetector, Thresholds, ports};

use pad_run::{AnyError, Args, DEFAULT_PORT};

const HELP: &str = "\
pad — MIDI パッドの確認用のコマンド（本物の注文は出さない）

使い方:
  pad ports
      つながっている MIDI の入口と出口の名前を並べる
  pad monitor [--port 名前の一部] [--secs 秒] [--press 値] [--release 値]
      届いたメッセージを 1 行ずつ出す。「押した」と数えたところに印をつける
  pad softstep display 文字 [--port 名前の一部]
      4 文字の表示に書く
  pad softstep led キー red|green off|on|fast|slow [--port 名前の一部]
      ランプ 1 つを変える（キーは 0〜9）
  pad softstep sweep [--port 名前の一部]
      全部のキーのランプを順に光らせて、最後に消す
  pad softstep off [--port 名前の一部]
      全部のランプと、表示の文字を消す
  pad softstep program 値 [--port 名前の一部]
      プログラムチェンジを送って、本体の設定（プリセット）を切り替える（値は 0〜127）
  pad softstep cc 番号 値 [--port 名前の一部]
      コントロールチェンジを 1 つ、チャンネル 1 で送る（本体がその値を受けるかを確かめる用。番号と値は 0〜127）
  pad demo [--in 名前の一部] [--out 名前の一部] [--no-device]
           [--keys 買,売,返,ド] [--note-base ノート番号]
           [--buy cc:N|note:N] [--sell ...] [--close ...] [--reverse ...]
           [--fill-ms ミリ秒] [--start flat|long|short] [--secs 秒] [--heartbeat-key キー]
           [--program 値] [--no-program] [--together-ms ミリ秒] [--reject-ms ミリ秒]
           [--symbols 名前,名前,…] [--prev cc:N|note:N] [--next ...]
           [--status-ms ミリ秒] [--symbol-ms ミリ秒] [--select-guard-ms ミリ秒] [--say-display]
      状態の機械を、注文を出さない練習用の相手で動かす。
      --keys は 4 つのボタンを置くキー（本体の印字。既定 1,3,7,9）。
      --heartbeat-key は「動いている印」を出すキー（既定 5）。動いている間、緑が 0.5 秒ごとに点いたり消えたりする。
      止まると、点いたままか消えたままになる。片づけずに終わったときは、表示に DEAD が出る。
      --note-base 60 は「キー 1 がノート 60、あとは並びの順」という設定のデバイス向けで、
      置いたキーをそのままボタンにする。個別に決めるなら --buy などで書く。
      本体の設定（プリセット）への備え（割り当てがノートだけのとき）:
        起動するときに、プログラムチェンジ（既定は値 0）を送って、設定を選ぶ。
        値を変えるなら --program、送らないなら --no-program。
        ノート以外が届いたら「設定が違う」と知らせて、ボタンを止める（表示は MODE、4 つのキーが赤）。
        このとき設定を選び直す。本体を確かめてから、キーボードの g で再開する。
      2 つのキーを一緒に踏んだら、どちらも効かせない。一緒と数える間は --together-ms（既定 50）。
      キーを踏んでから効くまでが、このぶん遅れる。間をあけて 2 つ目を踏んだときは、後から踏んだほうだけ効かせない。
      相手が注文を受けなかったら、表示に RJCT を出してから、持ち高の表示に戻す。出す時間は --reject-ms（既定 900。0 で出さない）。
      ランプは変えない。踏んだのは届いたが、取引としては成り立たなかった、という知らせ。
      表示とランプは、状態が変わった時のほかに、本体から何か届いた後と 0.5 秒ごとにも出し直す。
      複数の銘柄を切り替える:
        --symbols 9983,6857,8035 で、銘柄の枠を作る（名前は 1〜4 文字、数字と英大文字。枠ごとに練習用の相手を 1 つ）。
        4 つのボタンは、選んでいる枠にだけ効く。--start は、1 つ書けば全部の枠、long,flat,short のように並べれば枠ごと。
        --prev と --next は、銘柄を替える「押すところ」（--buy と同じ書き方）。キーボードの p と n でも替えられる。
        表示は、状態（--status-ms、既定 1500）と銘柄（--symbol-ms、既定 900。0 で出さない）を、かわるがわる出す。
        WAIT・RJCT・MODE の間は、状態だけを出す。
        銘柄を替えた直後は、ボタンが効かない（--select-guard-ms、既定 900。その間は表示に銘柄、4 つのキーのランプは消える）。
        約定を待っている間（WAIT）は、銘柄を替えられない。
        --say-display を付けると、表示とランプに出すものが変わるたびに、画面にも 1 行出す（デバイスなしで確かめる用）。
      キーボードからも押せる（1 キーで効く。Enter は要らない）:
        b = 買い建て, s = 売り建て, c = 返済, r = ドテン
        n = 次の銘柄, p = 前の銘柄（--symbols で枠を 2 つ以上作ったとき）
        x = 失敗の練習: 次に頼む注文を、相手に 1 回だけ断らせる
        d = 失敗の練習: 次のドテンで、返済だけ約定させて、反対の新規を不成立にする
        m = 失敗の練習: 本体の設定が違うときの形（ノートではないもの）が、届いたことにする
        g = 「設定が違う」で止まった後に、再開する
        q か Ctrl-C = 終わる（表示とランプを消してから終わる）
";

fn main() {
    let args = Args::from_env();
    let result = match args.positional(0) {
        Some("ports") => cmd_ports(),
        Some("monitor") => cmd_monitor(&args),
        Some("softstep") => cmd_softstep(&args),
        Some("demo") => demo::run(&args),
        // `pad demo` が自分で立ち上げる見張り。人が打つものではない
        Some("guard") => pad_run::guard::run(&args),
        Some("help" | "--help" | "-h") | None => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("知らないコマンド: {other}（`pad help` で使い方）").into()),
    };
    if let Err(e) = result {
        eprintln!("pad: {e}");
        std::process::exit(1);
    }
}

fn cmd_ports() -> Result<(), AnyError> {
    println!("入口（デバイス → パソコン）:");
    for name in ports::input_names()? {
        println!("  {name}");
    }
    println!("出口（パソコン → デバイス）:");
    for name in ports::output_names()? {
        println!("  {name}");
    }
    Ok(())
}

fn cmd_monitor(args: &Args) -> Result<(), AnyError> {
    let needle = args.value("port").unwrap_or(DEFAULT_PORT);
    let secs: Option<u64> = args.parsed("secs")?;
    let thresholds = Thresholds {
        press: args.parsed("press")?.unwrap_or(Thresholds::default().press),
        release: args.parsed("release")?.unwrap_or(Thresholds::default().release),
    };
    let (tx, rx) = mpsc::channel::<(Instant, u64, Vec<u8>)>();
    let input = ports::open_input(needle, move |stamp, bytes| {
        // 受け手が先に終わっていたら捨てる
        let _ = tx.send((Instant::now(), stamp, bytes.to_vec()));
    })?;
    println!("入口「{}」を読んでいる。止めるには Ctrl-C。", input.name);
    println!(
        "しきい値: 押した = {} 以上、離した = {} 以下",
        thresholds.press, thresholds.release
    );
    println!("{:>9}  {:>9}  メッセージ", "経過 ms", "前から ms");

    let started = Instant::now();
    let deadline = secs.map(|s| started + Duration::from_secs(s));
    let mut detector = PressDetector::new(thresholds);
    let mut counts: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut last_stamp: Option<u64> = None;
    loop {
        let wait = match deadline {
            Some(d) => match d.checked_duration_since(Instant::now()) {
                Some(left) => left,
                None => break,
            },
            None => Duration::from_secs(3600),
        };
        let Ok((at, stamp, bytes)) = rx.recv_timeout(wait) else {
            if deadline.is_some() {
                break;
            }
            continue;
        };
        let message = Message::parse(&bytes);
        let pressed = detector.feed(&message);
        let since_last = last_stamp.map_or(0.0, |prev| stamp.saturating_sub(prev) as f64 / 1000.0);
        last_stamp = Some(stamp);
        let key = match &message {
            Message::ControlChange { control, .. } => format!("cc:{control}"),
            Message::NoteOn { note, .. } | Message::NoteOff { note, .. } => format!("note:{note}"),
            Message::ProgramChange { .. } => "program".to_owned(),
            Message::Other(_) => "other".to_owned(),
        };
        let entry = counts.entry(key).or_insert((0, 0));
        entry.0 += 1;
        let mark = match pressed {
            Some(control) => {
                entry.1 += 1;
                format!("   <== 押した {control}")
            }
            None => String::new(),
        };
        let elapsed = at.duration_since(started).as_secs_f64() * 1000.0;
        println!("{elapsed:>9.1}  {since_last:>9.1}  {message}{mark}");
    }
    println!();
    println!("まとめ（押すところごとの、届いた数と「押した」の数）:");
    for (key, (messages, presses)) in &counts {
        println!("  {key:<10} 届いた {messages:>6}  押した {presses:>4}");
    }
    if counts.is_empty() {
        println!("  何も届かなかった");
    }
    Ok(())
}

fn cmd_softstep(args: &Args) -> Result<(), AnyError> {
    let needle = args.value("port").unwrap_or(DEFAULT_PORT);
    let mut device = SoftStep::new(ports::open_output(needle)?);
    println!("出口「{}」に送る。", device.port_name());
    match args.positional(1) {
        Some("display") => {
            let text = args
                .positional(2)
                .ok_or("表示する文字が要る: pad softstep display LONG")?;
            device.display(text)?;
            println!("表示に「{text}」を送った。");
        }
        Some("led") => {
            let key: u8 = args.positional(2).ok_or("キーの番号（0〜9）が要る")?.parse()?;
            let color = match args.positional(3) {
                Some("red") => Color::Red,
                Some("green") => Color::Green,
                _ => return Err("色は red か green".into()),
            };
            let light = match args.positional(4) {
                Some("off") => Light::Off,
                Some("on") => Light::On,
                Some("fast") => Light::FastFlash,
                Some("slow") => Light::SlowFlash,
                _ => return Err("光り方は off / on / fast / slow".into()),
            };
            device.led(key, color, light)?;
            println!("キー {key} の {color:?} を {light:?} にした。");
        }
        Some("sweep") => {
            device.all_off()?;
            device.display("TEST")?;
            for color in [Color::Green, Color::Red] {
                for key in (1..KEYS).chain([0]) {
                    device.led(key, color, Light::On)?;
                    std::thread::sleep(Duration::from_millis(250));
                    device.led(key, color, Light::Off)?;
                }
            }
            device.display("DONE")?;
            println!("キー 1〜9、0 の順に、緑 → 赤で 1 つずつ光らせた。表示は TEST → DONE。");
        }
        Some("off") => {
            // pad demo の終わりの片づけと同じ。ランプだけでは、表示の文字（DEAD など）が残る
            device.all_off()?;
            device.display("    ")?;
            println!("全部のランプと、表示の文字を消した。");
        }
        Some("program") => {
            let wire: u8 = args
                .positional(2)
                .ok_or("値（0〜127）が要る: pad softstep program 2")?
                .parse()?;
            device.program_change(wire)?;
            println!("プログラムチェンジ（値 {wire}）を送った。本体の設定（プリセット）が切り替わるはず。");
        }
        Some("cc") => {
            let control: u8 = args
                .positional(2)
                .ok_or("番号（0〜127）が要る: pad softstep cc 7 64")?
                .parse()?;
            let value: u8 = args
                .positional(3)
                .ok_or("値（0〜127）が要る: pad softstep cc 7 64")?
                .parse()?;
            device.control_change(control, value)?;
            println!("コントロールチェンジ（番号 {control}、値 {value}、チャンネル 1）を送った。");
        }
        _ => return Err("pad softstep display|led|sweep|off|program|cc（`pad help` で使い方）".into()),
    }
    // 送った直後に出口を閉じると、最後の数バイトが届かないことがあるので少し待つ
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}
