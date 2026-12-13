//! MIDI のデバイスの層。
//!
//! - つながっている入口と出口の一覧、名前の一部で選んで開く（[`ports`]）
//! - 届いたバイト列を読む（[`Message`]）
//! - 「押した」を 1 回だけ取り出す（[`PressDetector`]。押している間に値が流れ続けるデバイス向け）
//! - 2 つを一緒に押したときに、どちらも効かせない（[`OneAtATime`]）
//! - KMI SoftStep のランプと 4 文字の表示（[`softstep`]）

mod message;
pub mod ports;
mod press;
pub mod softstep;

pub use message::Message;
pub use press::{Control, Dropped, Edge, OneAtATime, PressDetector, Thresholds};

/// この crate のエラー。
#[derive(Debug)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for Error {}

pub(crate) fn err(context: &str, e: impl std::fmt::Display) -> Error {
    Error(format!("{context}: {e}"))
}
