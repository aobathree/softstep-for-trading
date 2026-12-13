//! 届いた MIDI のバイト列を読む。

/// MIDI のメッセージ 1 つ。チャンネルは 1〜16。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// ノートオン（強さ 0 はノートオフとして扱う）。
    NoteOn {
        /// チャンネル。
        channel: u8,
        /// ノート番号。
        note: u8,
        /// 強さ（1〜127）。
        velocity: u8,
    },
    /// ノートオフ。
    NoteOff {
        /// チャンネル。
        channel: u8,
        /// ノート番号。
        note: u8,
    },
    /// コントロールチェンジ。
    ControlChange {
        /// チャンネル。
        channel: u8,
        /// コントロール番号。
        control: u8,
        /// 値（0〜127）。
        value: u8,
    },
    /// プログラムチェンジ。
    ProgramChange {
        /// チャンネル。
        channel: u8,
        /// プログラム番号。
        program: u8,
    },
    /// 上のどれでもない（ピッチベンド、システムのメッセージ、など）。
    Other(Vec<u8>),
}

impl Message {
    /// バイト列から読む。
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Self {
        let other = || Self::Other(bytes.to_vec());
        let Some(&status) = bytes.first() else {
            return other();
        };
        let channel = (status & 0x0F) + 1;
        match (status & 0xF0, bytes.get(1).copied(), bytes.get(2).copied()) {
            (0x90, Some(note), Some(0)) | (0x80, Some(note), _) => Self::NoteOff { channel, note },
            (0x90, Some(note), Some(velocity)) => Self::NoteOn {
                channel,
                note,
                velocity,
            },
            (0xB0, Some(control), Some(value)) => Self::ControlChange {
                channel,
                control,
                value,
            },
            (0xC0, Some(program), _) => Self::ProgramChange { channel, program },
            _ => other(),
        }
    }

    /// ノート（オンかオフ）か。
    #[must_use]
    pub const fn is_note(&self) -> bool {
        matches!(self, Self::NoteOn { .. } | Self::NoteOff { .. })
    }

    /// チャンネルを持たないメッセージか（時計、生存の知らせ、システムエクスクルーシブ、など。空も含む）。
    ///
    /// 本体の設定（プリセット）が何であっても届きうるので、「設定が違う」の手がかりにはしない。
    #[must_use]
    pub fn is_system(&self) -> bool {
        match self {
            Self::Other(bytes) => bytes.first().is_none_or(|status| *status >= 0xF0),
            _ => false,
        }
    }
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoteOn {
                channel,
                note,
                velocity,
            } => write!(f, "note-on  ch{channel:<2} note {note:<3} vel {velocity}"),
            Self::NoteOff { channel, note } => write!(f, "note-off ch{channel:<2} note {note}"),
            Self::ControlChange {
                channel,
                control,
                value,
            } => {
                write!(f, "cc       ch{channel:<2} cc   {control:<3} val {value}")
            }
            Self::ProgramChange { channel, program } => write!(f, "program  ch{channel:<2} pc   {program}"),
            Self::Other(bytes) => {
                write!(f, "other   ")?;
                for b in bytes {
                    write!(f, " {b:02X}")?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_common_messages() {
        assert_eq!(
            Message::parse(&[0x90, 60, 100]),
            Message::NoteOn {
                channel: 1,
                note: 60,
                velocity: 100
            }
        );
        assert_eq!(
            Message::parse(&[0x90, 60, 0]),
            Message::NoteOff { channel: 1, note: 60 }
        );
        assert_eq!(
            Message::parse(&[0x81, 60, 64]),
            Message::NoteOff { channel: 2, note: 60 }
        );
        assert_eq!(
            Message::parse(&[0xB0, 20, 127]),
            Message::ControlChange {
                channel: 1,
                control: 20,
                value: 127
            }
        );
        assert_eq!(
            Message::parse(&[0xCF, 7]),
            Message::ProgramChange {
                channel: 16,
                program: 7
            }
        );
        assert_eq!(Message::parse(&[0xF8]), Message::Other(vec![0xF8]));
        assert_eq!(Message::parse(&[]), Message::Other(vec![]));
    }

    #[test]
    fn tells_notes_and_system_messages_from_the_rest() {
        let kinds = |bytes: &[u8]| {
            let m = Message::parse(bytes);
            (m.is_note(), m.is_system())
        };
        // ノート（オン・オフ）
        assert_eq!(kinds(&[0x90, 60, 127]), (true, false));
        assert_eq!(kinds(&[0x80, 60, 0]), (true, false));
        // ノートでもシステムでもない: コントロールチェンジ、プログラムチェンジ、ピッチベンド
        assert_eq!(kinds(&[0xB0, 21, 127]), (false, false));
        assert_eq!(kinds(&[0xC0, 3]), (false, false));
        assert_eq!(kinds(&[0xE0, 0, 64]), (false, false));
        // システム: 時計、生存の知らせ、空
        assert_eq!(kinds(&[0xF8]), (false, true));
        assert_eq!(kinds(&[0xFE]), (false, true));
        assert_eq!(kinds(&[]), (false, true));
    }
}
