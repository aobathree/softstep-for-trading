//! つながっている MIDI の入口と出口。

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

use crate::{Error, err};

const CLIENT: &str = "aobathree-pad";

/// 入口（デバイス → パソコン）の名前の一覧。
///
/// # Errors
/// OS の MIDI の機能を開けなかったとき。
pub fn input_names() -> Result<Vec<String>, Error> {
    let midi = MidiInput::new(CLIENT).map_err(|e| err("MIDI の入口を開けない", e))?;
    Ok(midi
        .ports()
        .iter()
        .filter_map(|p| midi.port_name(p).ok())
        .collect())
}

/// 出口（パソコン → デバイス）の名前の一覧。
///
/// # Errors
/// OS の MIDI の機能を開けなかったとき。
pub fn output_names() -> Result<Vec<String>, Error> {
    let midi = MidiOutput::new(CLIENT).map_err(|e| err("MIDI の出口を開けない", e))?;
    Ok(midi
        .ports()
        .iter()
        .filter_map(|p| midi.port_name(p).ok())
        .collect())
}

/// 開いた入口。捨てると閉じる。
pub struct Input {
    /// 開いた入口の名前。
    pub name: String,
    _connection: MidiInputConnection<()>,
}

/// 名前に `needle` を含む最初の入口を開く。届いたメッセージごとに `on_message` を呼ぶ。
///
/// `on_message` の 1 つ目はデバイスの側の時刻（マイクロ秒。起点は OS が決める）、2 つ目は生のバイト列。
///
/// # Errors
/// 合う入口が無いとき、開けなかったとき。
pub fn open_input<F>(needle: &str, mut on_message: F) -> Result<Input, Error>
where
    F: FnMut(u64, &[u8]) + Send + 'static,
{
    let mut midi = MidiInput::new(CLIENT).map_err(|e| err("MIDI の入口を開けない", e))?;
    midi.ignore(Ignore::None);
    let ports = midi.ports();
    let found = ports.iter().find_map(|p| {
        let name = midi.port_name(p).ok()?;
        name.to_lowercase()
            .contains(&needle.to_lowercase())
            .then_some((p, name))
    });
    let Some((port, name)) = found else {
        return Err(Error(format!("名前に「{needle}」を含む MIDI の入口が無い")));
    };
    let connection = midi
        .connect(
            port,
            "pad-in",
            move |stamp, bytes, ()| on_message(stamp, bytes),
            (),
        )
        .map_err(|e| err("MIDI の入口につなげない", e))?;
    Ok(Input {
        name,
        _connection: connection,
    })
}

/// 開いた出口。
pub struct Output {
    /// 開いた出口の名前。
    pub name: String,
    connection: MidiOutputConnection,
}

impl Output {
    /// バイト列を 1 つ送る。
    ///
    /// # Errors
    /// 送れなかったとき。
    pub fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.connection.send(bytes).map_err(|e| err("MIDI を送れない", e))
    }
}

/// 名前に `needle` を含む最初の出口を開く。
///
/// # Errors
/// 合う出口が無いとき、開けなかったとき。
pub fn open_output(needle: &str) -> Result<Output, Error> {
    let midi = MidiOutput::new(CLIENT).map_err(|e| err("MIDI の出口を開けない", e))?;
    let ports = midi.ports();
    let found = ports.iter().find_map(|p| {
        let name = midi.port_name(p).ok()?;
        name.to_lowercase()
            .contains(&needle.to_lowercase())
            .then_some((p, name))
    });
    let Some((port, name)) = found else {
        return Err(Error(format!("名前に「{needle}」を含む MIDI の出口が無い")));
    };
    let connection = midi
        .connect(port, "pad-out")
        .map_err(|e| err("MIDI の出口につなげない", e))?;
    Ok(Output { name, connection })
}
