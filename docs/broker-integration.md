# ブローカー接続ガイド

このリポジトリの部品を、証券会社や取引所につなぐ方法を書きます。
つなぎ目は `pad_fsm::Venue` だけです。これを実装したものを `pad_run::run` に渡せば、**SoftStep** の表示・ランプ・守り・終わり方は、そのまま使えます。

本物の注文を送るコードは、このリポジトリには置きません。使う側のリポジトリに置いてください。

## 1. 全体の形

```mermaid
flowchart LR
    S[SoftStep] -- MIDI --> R[pad-run<br>メインループ]
    R -- 表示・ランプ --> S
    R -- ボタン --> M[pad-fsm<br>状態の機械]
    M -- Action --> V[あなたの Venue]
    V -- Observation --> M
    V <--> B[証券会社の API]
```

- メインループは 10 ms ごとに 1 周します。1 周ごとに `Venue::observe` を呼び、ボタンが効いたときだけ `Venue::submit` を呼びます。
- 状態の機械は、持ち高を覚えません。`observe` が返す断面だけを見ます。
- `Venue` が決めるのは、「頼まれたことを、何本のどんな注文で実現するか」と「断面をどう作るか」です。

## 2. 依存の書き方

```toml
[dependencies]
pad-fsm = { git = "https://github.com/aobathree/softstep-for-trading", rev = "<コミット>" }
pad-run = { git = "https://github.com/aobathree/softstep-for-trading", rev = "<コミット>" }
```

`rev` を固定してください。表示やランプの形が変わったときに、知らずに取り込まないためです。

## 3. `Venue` の約束

```rust
pub trait Venue {
    fn observe(&mut self, now_ms: u64) -> Option<Observation>;
    fn submit(&mut self, action: Action, now_ms: u64) -> Result<(), Rejected>;
    fn take_rejection(&mut self) -> Option<Rejected>;
}
```

`now_ms` は、`pad_run::Clock` の値（起動してからのミリ秒）です。

### `observe`: 断面を返す

1 周ごと（10 ms ごと）に呼ばれます。**中で待たないでください。** API を読むのは別のスレッドにして、ここでは最後に読めた断面を返します。

| 返すもの | 中身 |
|---|---|
| `Some(Observation { position, working })` | その銘柄の、いまの断面 |
| `None` | 読めない（API が答えない、断面が古すぎる、など）。表示は `STOP` になる |

`position` は、その銘柄の持ち高です。

| `Position` | いつ |
|---|---|
| `Flat` | 建玉が無い |
| `Long` | 決まった数量の買い建てだけがある |
| `Short` | 決まった数量の売り建てだけがある |
| `Other` | 上のどれでもない（数量が違う、両方向にある、信用の区分が違う、など）。表示は `STOP` |

`working` は、その銘柄に、まだ終わっていない注文があるかです。**だれが出した注文でも真にします。**
状態の機械が頼んでいないのに真なら、表示は `BUSY` になり、ボタンが効かなくなります。人が証券会社のアプリから出した注文や、使う側のプログラムが自分で出した注文（引けの前の返済など）が、これに当たります。

### `submit`: 頼まれたことを実行に移す

ボタンが効いたときだけ呼ばれます。頼まれるのは 4 つです。

| `Action` | 頼むこと | 着く持ち高 |
|---|---|---|
| `OpenLong` | ノーポジから買い建てる | `Long` |
| `OpenShort` | ノーポジから売り建てる | `Short` |
| `Close { from }` | `from` の向きの建玉を返済する | `Flat` |
| `Reverse { from }` | `from` の向きの建玉を、反対の向きにする | `from` の反対 |

- **受けたら `Ok(())`、その場で断るなら `Err(Rejected(わけ))` を返します。** 断ると、表示に `RJCT` が出て、持ち高の表示に戻ります。わけは画面の行に出ます。
- **ここでは待たないでください。** 発注は別のスレッドに渡して、すぐ戻ります。
- 数量は `Venue` が決めます。状態の機械は数量を知りません。
- **ドテンを何本の注文で実現するかは、`Venue` が決めます。** 信用取引なら「返済 → 反対の新規」の 2 本、持ち高が 1 つにまとまる先物や FX なら 2 倍の数量の 1 本です。
- 使う側の守り（1 日の回数、損失の上限、場の時間の外、など）は、ここで断るのが簡単です。状態の機械には入っていません。

### `take_rejection`: 受けた後の失敗を知らせる

`submit` で受けた後に失敗したら（証券会社が注文を受け付けなかった、ドテンの 2 本目が通らなかった、など）、次の呼び出しで 1 回だけ返します。毎周呼ばれます。無ければ `None` です。

### 頼んだ後に、状態の機械が見るもの

`submit` の後、状態は `WAIT` になります。その後の断面で、次のように決まります。

| 断面 | 状態 |
|---|---|
| 持ち高が着く先になり、`working` が偽 | 着いた持ち高（`FLAT`・`LONG`・`SHRT`） |
| 途中の持ち高（買い建てを頼んで、まだ `Flat`、など） | `WAIT` のまま |
| 10 秒たっても着かない（`Config::pending_timeout_ms`） | `LATE`。注文が生きている間は `LATE` のまま |
| 途中で見えるはずのない持ち高（買い建てを頼んで `Short`、など） | `STOP` |
| `Other` | `STOP` |
| 読めない（`observe` が `None`） | 待つ時間のうちは `WAIT` のまま。過ぎたら `LATE` |
| `take_rejection` が失敗を返した | `RJCT` を出して、断面のとおりの状態に戻る |

`LATE` と `STOP` は、断面がきれい（持ち高が `Flat`・`Long`・`Short` のどれかで、`working` が偽）になれば、自分で持ち高の表示に戻ります。
ドテンの途中で `Flat` が見えても、`WAIT` のままです。2 本目が通らなかったときは、`take_rejection` で知らせてください。表示は `RJCT` の後に `FLAT` になります。

## 4. 実装の例

API を読むスレッドと、発注のスレッドは、使う側で作ります。`Venue` は、その間をつなぐだけです。

```rust
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use pad_fsm::{Action, Observation, Position, Rejected, Venue};

/// 読むスレッドが書き込む、いちばん新しい断面。
#[derive(Debug, Clone, Copy)]
pub struct Snapshot {
    /// その銘柄の持ち高と、生きている注文があるか。
    pub observation: Observation,
    /// 読めた時刻（`pad_run::Clock` の値）。
    pub read_at_ms: u64,
}

/// これより古い断面は、読めなかったことにする。
const STALE_MS: u64 = 3_000;

pub struct BrokerVenue {
    /// 読むスレッドが書き込む。
    latest: Arc<Mutex<Option<Snapshot>>>,
    /// 発注のスレッドへ渡す。
    orders: Sender<Action>,
    /// 発注のスレッドが、受けた後の失敗を返す。
    failures: Receiver<Rejected>,
}

impl Venue for BrokerVenue {
    fn observe(&mut self, now_ms: u64) -> Option<Observation> {
        let snapshot = (*self.latest.lock().ok()?)?;
        (now_ms.saturating_sub(snapshot.read_at_ms) <= STALE_MS).then_some(snapshot.observation)
    }

    fn submit(&mut self, action: Action, _now_ms: u64) -> Result<(), Rejected> {
        // ここで断る: 読むだけの段階、1 日の回数や損失の上限、場の時間の外、など
        self.orders
            .send(action)
            .map_err(|_| Rejected("発注のスレッドが止まっている".to_owned()))
    }

    fn take_rejection(&mut self) -> Option<Rejected> {
        self.failures.try_recv().ok()
    }
}

/// 証券会社の建玉の一覧から、その銘柄の持ち高を決める。`unit` は決まった数量。
pub fn position_of(longs: u64, shorts: u64, unit: u64) -> Position {
    match (longs, shorts) {
        (0, 0) => Position::Flat,
        (q, 0) if q == unit => Position::Long,
        (0, q) if q == unit => Position::Short,
        _ => Position::Other,
    }
}
```

`main` は次の形です。

```rust
fn main() -> Result<(), pad_run::AnyError> {
    // 1. 見張りとして立ち上げられたのなら、見張りだけをして終わる。main の最初に置く
    if let Some(result) = pad_run::guard::run_if_asked() {
        return result;
    }
    let args = pad_run::Args::from_env();
    // 2. 時計を作り、写しを相手に渡す（読めた時刻を、同じ時計で測るため）
    let clock = pad_run::Clock::start();
    let mut venue = BrokerVenue::connect(clock)?;
    // 3. 本物につなぐときは、キーボードから押す手を切る
    let options = pad_run::Options {
        clock,
        keyboard_buttons: false,
        keyboard_practice: false,
        keyboard_select: false,
        ..pad_run::Options::from_args(&args)?
    };
    // 4. 輪を回す。q か Ctrl-C で、表示とランプを消してから戻る
    pad_run::run(&options, &mut venue, &[])
}
```

- `BrokerVenue::connect` は、使う側で書きます（読むスレッドと発注のスレッドを立ち上げる）。
- `Options::from_args` は、`pad demo` と同じ引数（`--note-base`・`--in`・`--out` など）を読みます。
- `guard::run_if_asked` を置き忘れると、片づけずに終わったときの `DEAD` が出ません（見張りのつもりで立ち上げたものが、ふつうに起動してしまいます）。

### キーボードの切り方

| 項目 | 偽にすると | 本物につなぐとき |
|---|---|---|
| `keyboard_buttons` | `b`・`s`・`c`・`r` が効かない | 偽をすすめる。窓に 1 文字入るだけで注文が出るため |
| `keyboard_practice` | `m`（`MODE` の練習）が効かない | 偽をすすめる。うっかり押すと、`g` を押すまでボタンが止まるため |
| `keyboard_select` | `n`・`p`（銘柄を替える）が効かない | 偽をすすめる。窓に 1 文字入るだけで、ボタンが効く銘柄が替わるため |

`g`（`MODE` からの再開）と `q`（終わる）は、いつも効きます。

## 5. 複数の銘柄

銘柄ごとに `Venue` を 1 つ作り、名前を付けて `pad_run::run_slots` に渡します。

```rust
let labels = pad_run::parse_symbols(args.value("symbols"))?; // --symbols 6857,8035,9983
// connect_for は使う側で書く（銘柄ごとの BrokerVenue を作る）
let mut venues: Vec<BrokerVenue> = labels.iter().map(|code| connect_for(code)).collect::<Result<_, _>>()?;
let mut slots: Vec<pad_run::Slot<'_, BrokerVenue>> = venues
    .iter_mut()
    .zip(&labels)
    .map(|(venue, label)| pad_run::Slot { label: label.clone(), venue })
    .collect();
pad_run::run_slots(&options, &mut slots, &[])
```

- 名前は **SoftStep** の表示に出すだけです。部品の側は、それが何の銘柄かを知りません。
- **全部の枠の `observe` が、1 周ごとに呼ばれます。** 1 つの読むスレッドで全部の銘柄を読み、銘柄ごとの断面に分けて渡す形が向いています。API の回数の上限に気をつけてください。
- 4 つのボタンは、選んでいる枠の `submit` にだけ届きます。
- 銘柄を替えるのは `--next`・`--prev` に割り当てたキーです（**SoftStep** の `PadSel` なら `--next note:64`）。

## 6. 本番の前に

1. **練習用の相手で動かす。** `pad demo` で、表示・ランプ・守り・終わり方を、**SoftStep** で見ておきます。
2. **読むだけで動かす。** `submit` がいつも `Err` を返す形にします。**SoftStep** の表示が、証券会社のアプリの建玉と合うかを見ます。手で建てた玉、手で出した注文（`BUSY`）、数量の違う玉（`STOP`）も見ておきます。
3. **返済だけを通す。** `Close` だけを受けて、ほかは断ります。
4. **全部を通す。** 新規とドテンを受けます。

- 全部の建玉と注文は、証券会社のアプリでも見られるようにしておきます。**SoftStep** に出すのは、選んでいる銘柄だけです。
- Windows では、MIDI の口を同時に開けるのは 1 つのプログラムだけです。本物につなぐプログラムを動かしている間は、`pad monitor` や `pad demo` は動かせません。
- Ctrl-C は `pad-run` が受けます。使う側で別に受けないでください（1 つのプログラムに 1 つだけ）。
- `pad_run::run` と `run_slots` は、1 つのプログラムの中で 1 回だけ呼べます。
