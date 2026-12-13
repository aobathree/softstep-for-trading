//! 引数の読み取り（`--名前 値` と、名前だけの旗と、順番で読むもの）。

use std::collections::HashMap;
use std::str::FromStr;

/// 値を取らない旗。
const FLAGS: &[&str] = &["no-device", "no-program", "say-display"];

/// 読んだ引数。
#[derive(Debug, Default)]
pub struct Args {
    positional: Vec<String>,
    values: HashMap<String, String>,
    flags: Vec<String>,
}

impl Args {
    /// コマンドラインから読む。
    pub fn from_env() -> Self {
        Self::parse(std::env::args().skip(1))
    }

    /// 空白で区切った 1 行から読む（テスト用）。
    #[cfg(test)]
    pub(crate) fn parse_line(line: &str) -> Self {
        Self::parse(line.split_whitespace().map(str::to_owned))
    }

    fn parse(items: impl Iterator<Item = String>) -> Self {
        let mut args = Self::default();
        let mut items = items.peekable();
        while let Some(item) = items.next() {
            match item.strip_prefix("--") {
                Some(name) if FLAGS.contains(&name) => args.flags.push(name.to_owned()),
                Some(name) if !name.is_empty() => {
                    if let Some(value) = items.next() {
                        args.values.insert(name.to_owned(), value);
                    }
                }
                _ => args.positional.push(item),
            }
        }
        args
    }

    /// 順番で読む引数。
    pub fn positional(&self, index: usize) -> Option<&str> {
        self.positional.get(index).map(String::as_str)
    }

    /// `--名前 値` の値。
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// `--名前 値` の値を、型に直して読む。
    pub fn parsed<T>(&self, name: &str) -> Result<Option<T>, String>
    where
        T: FromStr,
        T::Err: std::fmt::Display,
    {
        self.value(name)
            .map(|v| v.parse::<T>().map_err(|e| format!("--{name} {v}: {e}")))
            .transpose()
    }

    /// 旗が立っているか。
    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Args {
        Args::parse_line(line)
    }

    #[test]
    fn reads_positionals_values_and_flags() {
        let a = parse("softstep led 3 green on --port SSCOM --no-device");
        assert_eq!(a.positional(0), Some("softstep"));
        assert_eq!(a.positional(4), Some("on"));
        assert_eq!(a.positional(5), None);
        assert_eq!(a.value("port"), Some("SSCOM"));
        assert!(a.flag("no-device"));
        assert!(!a.flag("other"));
    }

    #[test]
    fn a_flag_does_not_swallow_the_next_argument() {
        let a = parse("demo --no-program --note-base 60");
        assert!(a.flag("no-program"));
        assert_eq!(a.parsed::<u8>("note-base"), Ok(Some(60)));
        assert_eq!(a.parsed::<u8>("program"), Ok(None));
    }

    #[test]
    fn parses_typed_values() {
        let a = parse("monitor --secs 20 --press x");
        assert_eq!(a.parsed::<u64>("secs"), Ok(Some(20)));
        assert_eq!(a.parsed::<u64>("missing"), Ok(None));
        assert!(a.parsed::<u8>("press").is_err());
    }
}
