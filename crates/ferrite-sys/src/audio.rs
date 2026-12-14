//! Sound, through WirePlumber's `wpctl`.

use crate::run;

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    pub default: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    pub outputs: Vec<Device>,
    pub inputs: Vec<Device>,
}

impl Audio {
    pub fn output(&self) -> Option<&Device> {
        self.outputs
            .iter()
            .find(|d| d.default)
            .or(self.outputs.first())
    }
    pub fn input(&self) -> Option<&Device> {
        self.inputs
            .iter()
            .find(|d| d.default)
            .or(self.inputs.first())
    }
}

/// Outputs (sinks) and inputs (sources), from `wpctl status`.
pub fn status() -> Result<Audio, String> {
    Ok(parse_status(&run(&["wpctl", "status"])?))
}

fn parse_status(text: &str) -> Audio {
    let mut audio = Audio::default();
    let mut in_audio = false;
    let mut section = "";
    for raw in text.lines() {
        if !raw.starts_with(' ')
            && !raw.starts_with('│')
            && !raw.starts_with('├')
            && !raw.starts_with('└')
        {
            in_audio = raw.trim() == "Audio";
            continue;
        }
        if !in_audio {
            continue;
        }
        let line = raw.trim_start_matches([' ', '│', '├', '└', '─']).trim_end();
        if line.ends_with(':') {
            section = match line {
                "Sinks:" => "sinks",
                "Sources:" => "sources",
                _ => "",
            };
            continue;
        }
        if section.is_empty() || line.is_empty() {
            continue;
        }
        let default = line.starts_with('*');
        let line = line.trim_start_matches('*').trim();
        let Some((id, rest)) = line.split_once(". ") else {
            continue;
        };
        let Ok(id) = id.trim().parse() else { continue };
        let (name, vol) = match rest.rsplit_once("[vol:") {
            Some((n, v)) => (
                n.trim().to_string(),
                v.trim_end_matches(']').trim().to_string(),
            ),
            None => (rest.trim().to_string(), String::new()),
        };
        let volume = vol
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        let d = Device {
            id,
            name,
            volume,
            muted: vol.contains("MUTED"),
            default,
        };
        if section == "sinks" {
            audio.outputs.push(d);
        } else {
            audio.inputs.push(d);
        }
    }
    audio
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

/// (volume 0..1.5, muted) of the default output.
pub fn volume() -> Option<(f32, bool)> {
    let out = run(&["wpctl", "get-volume", SINK]).ok()?;
    let v = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((v, out.contains("MUTED")))
}

pub fn set_volume(v: f32) -> Result<(), String> {
    let v = v.clamp(0.0, 1.5);
    run(&["wpctl", "set-volume", SINK, &format!("{v:.2}")])?;
    run(&["wpctl", "set-mute", SINK, "0"]).map(|_| ())
}

/// Up or down by `step` (0.05 = 5%), never past 100% this way.
pub fn change_volume(step: f32) -> Result<(), String> {
    let pct = format!(
        "{}%{}",
        (step.abs() * 100.0).round(),
        if step > 0.0 { "+" } else { "-" }
    );
    run(&["wpctl", "set-volume", "-l", "1.0", SINK, &pct])?;
    run(&["wpctl", "set-mute", SINK, "0"]).map(|_| ())
}

pub fn toggle_mute() -> Result<(), String> {
    run(&["wpctl", "set-mute", SINK, "toggle"]).map(|_| ())
}

pub fn toggle_mic_mute() -> Result<(), String> {
    run(&["wpctl", "set-mute", SOURCE, "toggle"]).map(|_| ())
}

pub fn mic_muted() -> bool {
    run(&["wpctl", "get-volume", SOURCE]).is_ok_and(|o| o.contains("MUTED"))
}

pub fn set_device_volume(id: u32, v: f32) -> Result<(), String> {
    run(&[
        "wpctl",
        "set-volume",
        &id.to_string(),
        &format!("{:.2}", v.clamp(0.0, 1.5)),
    ])
    .map(|_| ())
}

pub fn set_device_mute(id: u32, muted: bool) -> Result<(), String> {
    run(&[
        "wpctl",
        "set-mute",
        &id.to_string(),
        if muted { "1" } else { "0" },
    ])
    .map(|_| ())
}

pub fn set_default(id: u32) -> Result<(), String> {
    run(&["wpctl", "set-default", &id.to_string()]).map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_wpctl() {
        let text = "PipeWire 'pipewire-0' [1.4.0, me@host, cookie:1]\n └─ Clients:\n        33. WirePlumber\n\nAudio\n ├─ Devices:\n │      42. Built-in Audio                      [alsa]\n │  \n ├─ Sinks:\n │  *   50. Built-in Audio Analog Stereo        [vol: 0.40]\n │      60. HDMI Output                          [vol: 1.00 MUTED]\n │  \n ├─ Sources:\n │  *   51. Built-in Audio Analog Stereo        [vol: 1.00]\n │  \n ├─ Filters:\n │  \n └─ Streams:\n\nVideo\n ├─ Devices:\n │      70. Camera [v4l2]\n";
        let a = super::parse_status(text);
        assert_eq!(a.outputs.len(), 2);
        assert_eq!(a.outputs[0].id, 50);
        assert!(a.outputs[0].default);
        assert!((a.outputs[0].volume - 0.4).abs() < 1e-6);
        assert!(a.outputs[1].muted);
        assert_eq!(a.output().unwrap().name, "Built-in Audio Analog Stereo");
        assert_eq!(a.inputs.len(), 1);
    }
}
