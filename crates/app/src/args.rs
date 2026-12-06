//! Command-line options.

use std::path::PathBuf;

pub const USAGE: &str = "usage: sc-cockpit [options]
  --monitor NAME         monitor connector to show on (e.g. DP-1); default: the compositor's choice
  --fill                 fill the whole monitor (default)
  --corner POS           a panel in a corner: top-left, top-right, bottom-left, bottom-right
  --margin PX            gap from the edges in corner mode (default 0: flush, so the
                         pointer can go straight from the game onto the panel)
  --endpoint URL         telemetry endpoint (default http://127.0.0.1:2942)
  --fields FILE          extra field-map TOML, added to the built-in one
  --list-monitors        print monitor connectors and exit
  --list-buttons         print the dashboard's buttons with your current keys and exit
  --telemetry CMD        status | on | off: show or change the telemetry setting in the
                         LUG Helper launch script (on/off write it; restart the game after)
  --relay URL            relay address for social (overrides the setting; for testing)
  --relay-check URL      connect to a relay, check it answers, and exit (sends nothing)
  --fill-binds CMD       plan | apply | undo: give dashboard actions without a keyboard key
                         a spare one in actionmaps.xml (apply/undo only with the game closed)
  --transfer-export FILE seal your social identity and friends list into FILE (new file)
                         and print a transfer code; carry both to the other install
  --transfer-import FILE --code CODE
                         take over the identity and friends list from FILE; add --force
                         to replace a different identity already on this install
  --report               save a local report bundle (log, last crash, versions; home path
                         and user name removed), print what is in it, and exit; sends nothing
  -h, --help             this text";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    Fill,
    Corner { top: bool, left: bool, margin: i32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryCmd {
    Status,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillCmd {
    Plan,
    Apply,
    Undo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferCmd {
    Export(PathBuf),
    Import { file: PathBuf, code: String, force: bool },
}

#[derive(Debug, Clone)]
pub struct Args {
    pub transfer: Option<TransferCmd>,
    pub telemetry: Option<TelemetryCmd>,
    pub fill: Option<FillCmd>,
    pub relay: Option<String>,
    pub relay_check: Option<String>,
    pub monitor: Option<String>,
    pub placement: Placement,
    pub endpoint: String,
    pub fields: Option<PathBuf>,
    pub list_monitors: bool,
    pub list_buttons: bool,
    pub report: bool,
    pub help: bool,
}

pub fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        transfer: None,
        telemetry: None,
        fill: None,
        relay: None,
        relay_check: None,
        monitor: None,
        placement: Placement::Fill,
        endpoint: sc_cockpit_core::telemetry::DEFAULT_ENDPOINT.to_owned(),
        fields: None,
        list_monitors: false,
        list_buttons: false,
        report: false,
        help: false,
    };
    let mut corner: Option<(bool, bool)> = None;
    let mut margin = 0;
    let (mut export, mut import, mut code, mut force) = (None, None, None, false);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--monitor" => a.monitor = Some(val("--monitor")?),
            "--fill" => corner = None,
            "--corner" => {
                corner = Some(match val("--corner")?.as_str() {
                    "top-left" => (true, true),
                    "top-right" => (true, false),
                    "bottom-left" => (false, true),
                    "bottom-right" => (false, false),
                    other => return Err(format!("--corner: unknown position {other}")),
                })
            }
            "--margin" => margin = val("--margin")?.parse().map_err(|_| "--margin needs a number".to_owned())?,
            "--endpoint" => a.endpoint = val("--endpoint")?,
            "--fields" => a.fields = Some(PathBuf::from(val("--fields")?)),
            "--list-monitors" => a.list_monitors = true,
            "--list-buttons" => a.list_buttons = true,
            "--telemetry" => {
                a.telemetry = Some(match val("--telemetry")?.as_str() {
                    "status" => TelemetryCmd::Status,
                    "on" => TelemetryCmd::On,
                    "off" => TelemetryCmd::Off,
                    other => return Err(format!("--telemetry: expected status, on or off, not {other}")),
                })
            }
            "--relay" => a.relay = Some(val("--relay")?),
            "--relay-check" => a.relay_check = Some(val("--relay-check")?),
            "--fill-binds" => {
                a.fill = Some(match val("--fill-binds")?.as_str() {
                    "plan" => FillCmd::Plan,
                    "apply" => FillCmd::Apply,
                    "undo" => FillCmd::Undo,
                    other => return Err(format!("--fill-binds: expected plan, apply or undo, not {other}")),
                })
            }
            "--transfer-export" => export = Some(PathBuf::from(val("--transfer-export")?)),
            "--transfer-import" => import = Some(PathBuf::from(val("--transfer-import")?)),
            "--code" => code = Some(val("--code")?),
            "--force" => force = true,
            "--report" => a.report = true,
            "-h" | "--help" => a.help = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if let Some((top, left)) = corner {
        a.placement = Placement::Corner { top, left, margin };
    }
    a.transfer = match (export, import, code) {
        (Some(_), Some(_), _) => return Err("--transfer-export and --transfer-import go one at a time".into()),
        (Some(f), None, None) if !force => Some(TransferCmd::Export(f)),
        (Some(_), None, _) => return Err("--transfer-export takes no --code or --force".into()),
        (None, Some(file), Some(code)) => Some(TransferCmd::Import { file, code, force }),
        (None, Some(_), None) => return Err("--transfer-import needs --code CODE".into()),
        (None, None, Some(_)) => return Err("--code goes with --transfer-import".into()),
        (None, None, None) if force => return Err("--force goes with --transfer-import".into()),
        (None, None, None) => None,
    };
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Result<Args, String> {
        parse(v.iter().map(|s| s.to_string()))
    }

    #[test]
    fn options() {
        let a = p(&["--monitor", "DP-2", "--corner", "bottom-right", "--margin", "40"]).unwrap();
        assert_eq!(a.monitor.as_deref(), Some("DP-2"));
        assert_eq!(a.placement, Placement::Corner { top: false, left: false, margin: 40 });
        assert_eq!(p(&[]).unwrap().placement, Placement::Fill);
        assert!(p(&["--corner", "middle"]).is_err());
        assert!(p(&["--monitor"]).is_err());
        assert!(p(&["--bogus"]).is_err());
        assert_eq!(p(&["--telemetry", "on"]).unwrap().telemetry, Some(TelemetryCmd::On));
        assert!(p(&["--telemetry", "maybe"]).is_err());
        assert_eq!(p(&["--fill-binds", "undo"]).unwrap().fill, Some(FillCmd::Undo));
        assert!(p(&["--fill-binds"]).is_err());
        assert!(p(&["--report"]).unwrap().report);
        assert_eq!(p(&["--transfer-export", "f"]).unwrap().transfer, Some(TransferCmd::Export("f".into())));
        assert_eq!(p(&["--transfer-import", "f", "--code", "C", "--force"]).unwrap().transfer, Some(TransferCmd::Import { file: "f".into(), code: "C".into(), force: true }));
        assert!(p(&["--transfer-import", "f"]).is_err());
        assert!(p(&["--code", "C"]).is_err());
        assert!(p(&["--force"]).is_err());
        assert!(p(&["--transfer-export", "f", "--transfer-import", "g", "--code", "C"]).is_err());
        assert_eq!(p(&[]).unwrap().transfer, None);
    }
}
