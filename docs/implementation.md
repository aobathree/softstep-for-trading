# 実装ガイド

コードの分け方と、中の動きを書きます。直すときや、別のデバイスに広げるときの手がかりです。

## 1. crate の分け方

| crate | 中身 | 外への依存 |
|---|---|---|
| `pad-fsm` | 状態の機械と、取引の相手とのつなぎ目（`Venue`）。入出力を持たない | なし |
| `pad-sim` | 練習用の相手。決めた遅れの後に約定したことにする。失敗を仕込める | `pad-fsm` |
| `pad-midi` | MIDI の入口と出口、「押した」の検知、一緒に踏んだときの守り、**SoftStep** のランプと表示 | `midir` |
| `pad-run` | メインループ（ボタンを読む・機械を回す・表示とランプを出す）、銘柄の枠、見張り | `pad-fsm`・`pad-midi`・`ctrlc`・`crossterm` |
| `pad-cli` | 確認用のコマンド `pad` | 上の 4 つ |

```mermaid
flowchart BT
    sim[pad-sim] --> fsm[pad-fsm]
    run[pad-run] --> fsm
    run --> midi[pad-midi]
    cli[pad-cli] --> run
    cli --> sim
    cli --> midi
    cli --> fsm
```

守ること:

- **`pad-fsm` に入出力を足さない。** 時刻もミリ秒の数として外から渡します。依存する crate も足しません。テストが速く、決まった結果になります。
- **持ち高を覚えない。** 状態は、いつも `Venue::observe` の断面から決めます。機械の中に、持ち高の数え上げを足しません。
- **本物の注文を送るコードを、このリポジトリに置かない。** 証券会社の API や鍵も置きません。本物につなぐのは、使う側が `Venue` を実装して行います（[ブローカー接続ガイド](broker-integration.md)）。

## 2. 状態の機械（`pad-fsm`）

### 状態とできごと

| 状態 | 中身 |
|---|---|
| `Unsynced` | 断面をまだ見ていない |
| `Flat`・`Long`・`Short` | 落ち着いた状態。ボタンが効くのはここだけ |
| `Pending { action, since_ms }` | 頼んだ結果を待っている |
| `Blocked(BlockReason)` | ボタンを効かなくしている。理由は `OtherPosition`・`Unexpected`・`WorkingOrder`・`Timeout`・`Rejected`・`Unreadable` |

できごと（`Event`）は 4 つです: `Button`、`Observed(Observation)`、`Unreadable`、`Rejected`。
`Machine::step(now_ms, event)` が `Outcome` を返します。`Submit(action)` なら相手に頼み、`Ignored(わけ)` ならボタンは何も起こしていません。

```mermaid
stateDiagram-v2
    [*] --> Unsynced
    Unsynced --> Flat: 断面
    Flat --> Pending: 買い建て・売り建て
    Long --> Pending: 返済・ドテン
    Short --> Pending: 返済・ドテン
    Pending --> Flat: 着いた
    Pending --> Long: 着いた
    Pending --> Short: 着いた
    Pending --> Blocked: 時間切れ・断られた・想定の外
    Flat --> Blocked: 注文が生きている・持ち高がほかの形・読めない
    Blocked --> Flat: 断面がきれい
    Blocked --> Long: 断面がきれい
    Blocked --> Short: 断面がきれい
```

（`Unsynced` からは、断面しだいで `Long`・`Short`・`Blocked` にも行きます。`Long`・`Short` から `Blocked` へも、`Flat` と同じです。）

### ボタン

| 状態 | 買い建て | 売り建て | 返済 | ドテン |
|---|---|---|---|---|
| `Flat` | `OpenLong` | `OpenShort` | 効かない（建玉が無い） | 効かない（建玉が無い） |
| `Long` | 効かない（もう建玉がある） | 同じ | `Close { from: Long }` | `Reverse { from: Long }` |
| `Short` | 効かない（もう建玉がある） | 同じ | `Close { from: Short }` | `Reverse { from: Short }` |
| ほか | 効かない | 効かない | 効かない | 効かない |

効いたボタンから `Config::min_press_interval_ms`（既定 300 ms）の間は、次のボタンが効きません（`TooSoon`）。

### 待っている間の断面

`Pending` のとき、断面を次の順で見ます。

1. 持ち高が `Other` → `Blocked(OtherPosition)`
2. 頼んだことの途中で見えてよい持ち高でない → `Blocked(Unexpected)`（`Action::may_see`。ドテンは 3 つとも見えてよい。返済は、もとの向きとノーポジ）
3. 着く先（`Action::goal`）で、生きている注文が無い → 着いた持ち高
4. 頼んでから `Config::pending_timeout_ms`（既定 10 秒）を過ぎた → `Blocked(Timeout)`
5. ほか → `Pending` のまま

落ち着いた状態と `Blocked` のときは、`Other` なら `Blocked(OtherPosition)`、注文が生きていれば `Blocked(WorkingOrder)`（`Timeout` のときは `Timeout` のまま）、ほかは断面の持ち高です。
こうして、止まった状態からは、断面がきれいになれば自分で戻ります。

### 1 周の回し方（`pump`）

`pad_fsm::pump` が、1 周ぶんを決まった順で回します。

1. ボタンがあれば `step(Button)`。`Submit` なら `Venue::submit`。断られたら `step(Rejected)`
2. `Venue::take_rejection` に失敗があれば `step(Rejected)`
3. `Venue::observe` を読み、`step(Observed)` か `step(Unreadable)`

断られた同じ周のうちに断面を読むので、`Blocked(Rejected)` はすぐ持ち高の状態に戻ります。そのため、断られたことは機械の表示（`STOP`）ではなく、メインループが重ねる `RJCT` で見せます。

## 3. 練習用の相手（`pad-sim`）

`SimVenue` は `Venue` を実装した、注文を出さない相手です。

- 頼まれた注文を、`SimConfig::fill_delay_ms` の後に約定させます。その間、`working` は真です。
- ドテンは、信用取引と同じく「返済 → 反対の新規」の 2 本を、遅れ 1 つぶんずつ順に約定させます。
- 失敗の仕込み: `reject_next_submit`（次の `submit` を断る）、`drop_next_reverse_second_leg`（ドテンの 2 本目を落とし、`take_rejection` で知らせる）、`set_unreadable`（断面を読めなくする）。
- `with_position` で、最初の持ち高を決められます。

## 4. メインループ（`pad-run`）

### 入口

入力は、どれも 1 本のチャンネルに入ります。

| 出どころ | 入れるもの |
|---|---|
| MIDI の入口（`midir` のスレッド） | 押した・離した（`PressDetector` で値のしきい値をまたいだ所だけ）、ノート以外が届いた、何か届いた |
| キーボード（端末なら 1 キーずつ、そうでなければ標準入力の行） | ボタン、銘柄の切り替え、使う側が足したキー（`ExtraKey`）、再開、終わり |
| Ctrl-C（`ctrlc`） | 終わり |

### 1 周（10 ms ごと）

1. チャンネルに溜まった入力を全部読む。押したは `OneAtATime` に入れ、離したも知らせる。ノート以外が届いたら止める（`MODE`）。
2. `OneAtATime::poll` から、「一緒に踏んだ」の間を待ち終わった押したを 1 つ取り出し、ボタンか銘柄の切り替えにする。
3. ボタンは `Deck::press` で、選んでいる枠の機械に入れる（止めている間と、銘柄を替えた直後は入れない）。
4. `Deck::settle` で、この周にまだ回していない枠を、ボタンなしで回す。**全部の枠で断面を読む。**
5. 断られた枠には、`RJCT` を出す時刻の終わりを付ける。
6. 選んでいる枠の状態から、表示の 4 文字と 4 つのランプを決める（`frame` → `shown_frame` → `slot_frame`）。状態と銘柄の入れ替わりは `Alternation` が決める。
7. 前と違えば送る。同じでも、`Refresh` が言えば送り直す（**SoftStep** から何か届いた後と、0.5 秒ごと）。
8. 動いている印のランプを、`Heartbeat` が言えば切り替える。

終わるときは、全部のランプと表示を消し、見張りに `ok` を渡してから戻ります。

### 一緒に踏んだときの守り（`OneAtATime`）

- 押したをすぐには渡さず、`window_ms`（既定 50 ms）待ちます。その間に別の押したが届いたら、2 つとも捨てます。
- 待った後に別のキーが届いたら、後のほうだけを捨てます（先のほうは、もう渡しています）。
- 別のキーを踏んでいる間に届いたもの、別のキーを離した直後（`window_ms` のうち）に届いたものも捨てます。**SoftStep** の Single Key は、2 つを一緒に踏むと、1 つ目を離した瞬間に 2 つ目を出すためです。
- 離したが届かなくても、3 秒たてば離したとみなします。

捨てたわけ（`Dropped`）は、画面に 1 行出します。

### 見張り（`guard`）

メインループは、起動のときに自分自身のプログラムを `guard` の引数つきで立ち上げ、その標準入力をつかんでおきます。

- きちんと終わるときは `ok` と書いてから閉じます。見張りは何もせずに終わります。
- 落ちた・強制的に止められたときは、何も書かれずに閉じます。見張りが `DEAD` を出し、4 つのボタンのキーを赤にします。
- 端末からの割り込みが見張りに届かないように、Unix では別のプロセスグループにします。
  Windows では `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` で立ち上げます。窓を閉じると、その窓に付いたプログラムが全部止められるためです。
- そのため、使う側の `main` の最初に `guard::run_if_asked` を置きます。

## 5. SoftStep との MIDI のやりとり

どれもチャンネル 1 です。キーの番号は、**SoftStep** の印字（下の段 1〜5、上の段 6〜9 と 0）で扱います。

| 向き | 中身 | MIDI |
|---|---|---|
| **SoftStep** → パソコン | キーを踏んだ・離した（[外部仕様](specification.md#6-softstep-の設定)の設定） | ノートオン・オフ。印字 1〜9 がノート 60〜68、0 が 69（設定しだい） |
| パソコン → **SoftStep** | 赤のランプ | コントロールチェンジ 20〜29 |
| | 緑のランプ | コントロールチェンジ 110〜119 |
| | 4 文字の表示 | コントロールチェンジ 50〜53（1〜4 文字目）。値は文字のコード（48〜122）。空白は 32 |
| | 設定を選ぶ | プログラムチェンジ |

- ランプの番号は、印字ではなく並びの順（0 始まり）です。印字 1 が 0 番目、印字 0 が 9 番目です（`softstep::index_of`）。
- ランプの値: 0 = 消灯、1 = 点灯、2 = 遅い点滅、3 = 速い点滅。**取扱説明書（2.01 版 5.7 節）とは、番号の数え方と点滅の速さが違います。** 実機に合わせています。
- 動いている印は、**SoftStep** に点滅を頼まず、点灯と消灯を交互に送ります。点滅を頼むと、プログラムが止まった後も **SoftStep** が点滅し続けるためです。
- ほかのデバイスに広げるときは、`pad-midi` に `softstep` と同じ形のモジュールを足し、`pad-run` の `draw` から呼びます。ボタンの割り当ては `--buy cc:N` などで決められます（値が流れ続けるコントロールチェンジも、`PressDetector` が押した 1 回にまとめます）。

## 6. 開発の決まり

コミットの前に、次の 3 つを通します。

```bash
cargo fmt --all
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

- `unsafe` は使えません（`forbid`）。`unwrap`・`expect`・`panic!` も使いません（`deny`。テストの中は使えます）。
- 時刻を使うものは、ミリ秒の数を引数で受けて、テストで時刻を決められる形にします（`Machine`・`OneAtATime`・`Deck`・`Alternation`・`Heartbeat`・`Refresh`）。
- **SoftStep** なしで、メインループまで確かめられます。`pad demo --no-device --say-display` に標準入力から流し込むと、表示とランプに出すはずのものが画面に出ます（[外部仕様](specification.md#7-キーボードと標準入力)）。
- macOS だけで通る書き方をしたら、Windows での扱いも書きます（`#[cfg(windows)]`）。
