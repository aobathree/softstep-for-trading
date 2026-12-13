//! 見張り: 本体のプログラムが、片づけをせずに終わったときに、表示に `DEAD` を出す。
//!
//! 輪（[`crate::run`]）は、起動するときに、自分自身のプログラムを `guard` の引数つきで 1 つ立ち上げ、その標準入力をつかんでおく。
//! きちんと終わるときは `ok` と書いてから閉じる。落ちたとき・強制的に止められたときは、何も書かれずに
//! 閉じるので、見張りが表示に `DEAD` を出し、4 つのボタンのキーを赤にする。
//!
//! 見張りにできないこと: パソコンごと固まったとき、USB が抜けたとき、見張りごと止められたとき。
//! プログラムは生きているが固まっている、というときは、見張りではなく「動いている印」（点滅が止まる）で気づく。
//!
//! 使う側のプログラムは、`main` の最初に [`run_if_asked`] を置く。見張りとして立ち上げられたときに、
//! 見張りだけをして終わるため。置き忘れると、見張りのつもりで立ち上げたものが、ふつうに起動してしまう。

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Duration;

use pad_midi::ports;
use pad_midi::softstep::{Color, Light, SoftStep};

use crate::args::Args;
use crate::{AnyError, DEFAULT_PORT};

/// きちんと終わるときに、本体が見張りに渡す合図。
const RELEASE: &str = "ok";

/// 表示に出す文字。
const DEAD: &str = "DEAD";

/// 見張りとして立ち上げるときの、1 つ目の引数。
const COMMAND: &str = "guard";

/// 見張りとして立ち上げられたのなら、見張りをして、その結果を返す。そうでなければ `None`。
///
/// 使う側のプログラムの `main` の最初に置く。
pub fn run_if_asked() -> Option<Result<(), AnyError>> {
    let args = Args::from_env();
    (args.positional(0) == Some(COMMAND)).then(|| run(&args))
}

/// `pad guard`: 標準入力が閉じるまで待ち、合図が無ければ `DEAD` を出す。
pub fn run(args: &Args) -> Result<(), AnyError> {
    let needle = args.value("out").unwrap_or(DEFAULT_PORT);
    let keys = crate::runner::parse_keys(args.value("keys"))?;
    let mut said = String::new();
    std::io::stdin().read_to_string(&mut said)?;
    if said.trim() == RELEASE {
        return Ok(());
    }
    let mut device = SoftStep::new(ports::open_output(needle)?);
    device.all_off()?;
    device.display(DEAD)?;
    for key in keys {
        device.led(key, Color::Red, Light::On)?;
    }
    // 送った直後に出口を閉じると、最後の数バイトが届かないことがあるので少し待つ
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}

/// 立ち上げた見張り。合図を渡さずに捨てると、見張りは `DEAD` を出す。
pub(crate) struct Guard {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Guard {
    /// 見張りを立ち上げる。
    pub(crate) fn spawn(out: &str, keys: [u8; 4]) -> Result<Self, AnyError> {
        let keys = keys.map(|k| k.to_string()).join(",");
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args([COMMAND, "--out", out, "--keys", &keys])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // 端末からの割り込み（Ctrl-C、端末を閉じた）が見張りに届かないように、別の組にする
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        // Windows: 窓（コンソール）を閉じると、その窓に付いたプログラムがぜんぶ止められる。
        // 見張りを窓に付けずに立ち上げて、本体が止められた後も生き残るようにする。
        // 実機で、この手当てが無いと、窓を × で閉じたときに DEAD が出なかった。
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // DETACHED_PROCESS: 親のコンソールを引き継がない
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            // CREATE_NEW_PROCESS_GROUP: Ctrl-C が届かない別の組にする
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        Ok(Self { child, stdin })
    }

    /// きちんと終わるときに呼ぶ。見張りは何も出さずに終わる。
    pub(crate) fn release(mut self) {
        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.write_all(RELEASE.as_bytes());
        }
        let _ = self.child.wait();
    }
}
