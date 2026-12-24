//! What a reminder sounds like. The sounds are a few decaying tones added up when they are needed, so
//! they take no room in the program. Shared by the notifier, which plays them with a reminder, and
//! the settings, where they can be tried.

const RATE: u32 = 32_000;
/// The loudest point: soft next to the system's own sounds.
const PEAK: f32 = 0.3;

/// One tone: when it starts, its pitch and how far that rises, how loud it is and how fast it fades.
struct Tone {
    at: f32,
    pitch: f32,
    rise: f32,
    level: f32,
    fade: f32,
}

/// A struck bar or bell: partials above the pitch, each fainter and shorter than the one below.
fn struck(at: f32, pitch: f32, level: f32, partials: &[[f32; 3]]) -> Vec<Tone> {
    partials.iter().map(|[ratio, share, fade]| Tone { at, pitch: pitch * ratio, rise: 0., level: level * share, fade: *fade }).collect()
}

fn tones(name: &str) -> Option<Vec<Tone>> {
    const BELL: &[[f32; 3]] = &[[1., 1., 0.55], [2., 0.3, 0.3], [3.01, 0.12, 0.18], [4.2, 0.05, 0.1]];
    const BAR: &[[f32; 3]] = &[[1., 1., 0.2], [3.93, 0.22, 0.06], [9.2, 0.05, 0.025]];
    Some(match name {
        // D6 and the A above it.
        "chime" => [struck(0., 1174.7, 1., BELL), struck(0.17, 1760., 0.75, BELL)].into_iter().flatten().collect(),
        "drop" => vec![
            Tone { at: 0., pitch: 620., rise: 1.1, level: 1., fade: 0.075 },
            Tone { at: 0.16, pitch: 840., rise: 1.1, level: 0.6, fade: 0.06 },
        ],
        // G5, then C6.
        "wood" => [struck(0., 784., 1., BAR), struck(0.13, 1046.5, 0.9, BAR)].into_iter().flatten().collect(),
        _ => return None,
    })
}

/// A complete WAV file, or nothing for a name that is not one of ours.
pub fn wave(name: &str) -> Option<Vec<u8>> {
    use std::f32::consts::TAU;
    let tones = tones(name)?;
    // Until the last tone is down to a five-hundredth.
    let length = tones.iter().map(|tone| tone.at + tone.fade * 6.2).fold(0., f32::max);
    let count = (length * RATE as f32) as usize;
    let mut samples = vec![0f32; count];
    for tone in &tones {
        let start = (tone.at * RATE as f32) as usize;
        let mut phase = 0f32;
        for (index, sample) in samples.iter_mut().skip(start).enumerate() {
            let time = index as f32 / RATE as f32;
            phase = (phase + tone.pitch * (1. + tone.rise * (1. - (-time / 0.03).exp())) / RATE as f32).fract();
            // Three milliseconds to come in, so nothing clicks.
            let attack = (time / 0.003).min(1.);
            *sample += tone.level * attack * (-time / tone.fade).exp() * (phase * TAU).sin();
        }
    }
    let loudest = samples.iter().fold(0f32, |most, sample| most.max(sample.abs())).max(1e-6);
    let tail = (0.02 * RATE as f32) as usize;
    let data: Vec<u8> = samples
        .iter()
        .enumerate()
        .flat_map(|(index, sample)| {
            let end = ((count - index) as f32 / tail as f32).min(1.);
            ((sample / loudest * PEAK * end * f32::from(i16::MAX)) as i16).to_le_bytes()
        })
        .collect();
    let size = data.len() as u32;
    let mut file = Vec::with_capacity(44 + data.len());
    file.extend(b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1u16, 1].iter().flat_map(|value| value.to_le_bytes()));
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend([2u16, 16].iter().flat_map(|value| value.to_le_bytes()));
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    file.extend(data);
    Some(file)
}

/// The sound chosen in the settings; `system` when there is none.
#[allow(dead_code)] // Only the notifier reads it.
pub fn chosen(home: &std::path::Path) -> String {
    let settings = std::fs::read(home.join("desktop-preview-settings.json")).ok();
    let settings = settings.and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok()).unwrap_or_default();
    settings["reminderSound"].as_str().unwrap_or("system").to_owned()
}

/// Until it has faded.
#[cfg(windows)]
pub fn play(file: &[u8]) {
    use windows::{
        core::PCWSTR,
        Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC},
    };
    // SAFETY: with SND_MEMORY the pointer is to a WAV file in memory, which outlives the call.
    unsafe {
        let _ = PlaySoundW(PCWSTR(file.as_ptr().cast()), None, SND_MEMORY | SND_NODEFAULT | SND_SYNC);
    }
}

/// Whether sounds would be out of place: do not disturb, a presentation, a game or a film. The
/// system sees to its own notification sound, but not to ours.
#[cfg(windows)]
#[allow(dead_code)] // Only the notifier asks.
pub fn unwanted() -> bool {
    use windows::{
        Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP},
        UI::Notifications::{ToastNotificationManager, ToastNotificationMode},
    };
    // SAFETY: no arguments, one plain result.
    let busy = unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| state != QUNS_ACCEPTS_NOTIFICATIONS && state != QUNS_APP);
    // Known since Windows 11; before that only the state above says so.
    let mode = ToastNotificationManager::GetDefault().and_then(|manager| manager.NotificationMode());
    busy || mode.is_ok_and(|mode| mode != ToastNotificationMode::Unrestricted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_a_soft_short_wav_without_clicks() {
        for name in ["chime", "drop", "wood"] {
            let file = wave(name).unwrap();
            assert_eq!((&file[..4], &file[8..16], &file[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
            let size = u32::from_le_bytes(file[40..44].try_into().unwrap()) as usize;
            assert_eq!((size, u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize), (file.len() - 44, file.len() - 8));
            let samples: Vec<i32> = file[44..].chunks(2).map(|pair| i32::from(i16::from_le_bytes([pair[0], pair[1]]))).collect();
            let seconds = samples.len() as f32 / RATE as f32;
            assert!((0.3..4.).contains(&seconds), "{name}: {seconds} s");
            let peak = samples.iter().map(|sample| sample.abs()).max().unwrap();
            assert!((9_000..=9_831).contains(&peak), "{name}: {peak}");
            assert!(samples[0].abs() < 50 && samples.last().unwrap().abs() < 50, "{name}");
            // It starts at once: the ear should not wait for the light.
            assert!(samples[..RATE as usize / 50].iter().any(|sample| sample.abs() > 4_000), "{name}");
        }
        assert!(wave("system").is_none() && wave("off").is_none());
    }
}
