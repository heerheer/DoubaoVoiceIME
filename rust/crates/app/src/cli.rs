use doubao_voice_core::AsrEngineKind;
use doubao_voice_win_platform::InjectMode;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliArgs {
    pub device: Option<usize>,
    pub wav: Option<PathBuf>,
    pub engine: Option<AsrEngineKind>,
    pub once: bool,
    pub inject: InjectMode,
    pub no_inject: bool,
    pub no_ui: bool,
    pub no_tray: bool,
    pub settings: bool,
    pub verbose: bool,
}

impl CliArgs {
    pub fn parse<I, S>(iter: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut args = Self::default();
        let mut it = iter.into_iter().map(Into::into);
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--device" => {
                    let val = it.next().ok_or("missing value for --device")?;
                    let idx = val
                        .parse::<usize>()
                        .map_err(|_| format!("invalid --device value: {val}"))?;
                    args.device = Some(idx);
                }
                "--wav" => {
                    let val = it.next().ok_or("missing value for --wav")?;
                    args.wav = Some(PathBuf::from(val));
                }
                "--engine" => {
                    let val = it.next().ok_or("missing value for --engine")?;
                    args.engine = Some(AsrEngineKind::from_str(&val)?);
                }
                "--once" => args.once = true,
                "--inject" => {
                    let val = it.next().ok_or("missing value for --inject")?;
                    args.inject = match val.as_str() {
                        "auto" => InjectMode::Auto,
                        "unicode" => InjectMode::Unicode,
                        "paste" => InjectMode::Paste,
                        other => return Err(format!("invalid --inject mode: {other}")),
                    };
                }
                "--no-inject" => args.no_inject = true,
                "--no-ui" => args.no_ui = true,
                "--no-tray" => args.no_tray = true,
                "--settings" => args.settings = true,
                "--verbose" => args.verbose = true,
                other => return Err(format!("unknown argument: {other}")),
            }
        }
        if args.once && args.wav.is_none() {
            return Err("--once requires --wav FILE".to_string());
        }
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_cli_flags() {
        let parsed = CliArgs::parse([
            "--once",
            "--wav",
            "test.wav",
            "--engine",
            "wetype",
            "--inject",
            "paste",
            "--no-inject",
            "--verbose",
        ])
        .unwrap();
        assert!(parsed.once);
        assert_eq!(parsed.wav, Some(PathBuf::from("test.wav")));
        assert_eq!(parsed.engine, Some(AsrEngineKind::Wetype));
        assert_eq!(parsed.inject, InjectMode::Paste);
        assert!(parsed.no_inject);
        assert!(parsed.verbose);
    }

    #[test]
    fn once_without_wav_fails() {
        let err = CliArgs::parse(["--once"]).unwrap_err();
        assert_eq!(err, "--once requires --wav FILE");
    }
}
