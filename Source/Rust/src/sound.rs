use serde::Deserialize;
use std::{
    f32::consts::TAU,
    ffi::c_void,
    sync::{OnceLock, mpsc},
    thread,
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cue {
    Select,
    Refresh,
    Settings,
    Theme,
    EffectOn,
    EffectOff,
    SoundOn,
    SoundOff,
    Ready,
    Stop,
    Error,
    Hover,
    Start,
    Stream,
    Minimize,
    Maximize,
    Tray,
    Journal,
    Compact,
    FullPanel,
    ExpandDetails,
    CollapseDetails,
    Reopen,
    Hotkey,
    HdrPeak,
    VfgOn,
    VfgOff,
    SrOn,
    SrOff,
    HdrOn,
    HdrOff,
    NrOn,
    NrOff,
    StreamerOn,
    StreamerOff,
    MotionOn,
    MotionOff,
    TelemetryOn,
    TelemetryOff,
    PinOn,
    PinOff,
    SettingsApplied,
    TuneStart,
    TuneCancel,
    TrayExit,
    NrStyleA,
    CancelStart,
    HotkeySaved,
    NrTone,
    TuneOpen,
    TuneGoal,
    TuneResult,
    TuneFallback,
    TuneDetails,
    TrayOpen,
    SettingsClose,
    NrStructure,
    NrSkin,
    NrMaskOn,
    NrMaskOff,
    NrUiOn,
    NrUiOff,
    NrDetailOn,
    NrDetailOff,
    NrStyleB,
    NrStyleC,
    InputRate,
    ProcessingResolution,
    FrameMultiplier,
    GenerationQuality,
    SuperResolutionScale,
    NrResolution,
    TuneClose,
    TuneRetry,
    TuneFold,
    Restore,
    HdrAuto,
    HdrManual,
    NrPasses,
    MenuOpen,
    MenuClose,
    DragBegin,
    DragFinish,
    DragCancel,
    HotkeyCancel,
    InputReject,
    InputFocus,
    ThemeLight,
    ThemeDark,
    FirstOpen,
    TrayDismiss,
    TrayDetails,
    TrayMain,
    TrayCompact,
    CompactHide,
    OverlayHidden,
    OverlayShown,
}

impl Cue {
    const COUNT: usize = Self::OverlayShown as usize + 1;

    fn notes(self) -> &'static [(f32, u32, u32)] {
        match self {
            Self::Select => &[(740., 0, 64)],
            Self::Refresh => &[(659., 0, 82), (988., 65, 113)],
            Self::Settings => &[(587., 0, 90), (784., 65, 120)],
            Self::Theme => &[(740., 0, 77), (932., 70, 110), (1245., 145, 121)],
            Self::EffectOn => &[(554., 0, 76), (831., 68, 116)],
            Self::EffectOff => &[(740., 0, 77), (494., 68, 118)],
            Self::SoundOn => &[(698., 0, 84), (880., 68, 96), (1047., 142, 122)],
            Self::SoundOff => &[(880., 0, 80), (659., 64, 115)],
            Self::Ready => &[(523., 0, 104), (698., 82, 116), (1047., 170, 153)],
            Self::Stop => &[(659., 0, 94), (494., 77, 122)],
            Self::Error => &[(587., 0, 111), (466., 91, 128), (370., 190, 154)],
            Self::Hover => &[(587., 0, 47)],
            Self::MenuOpen => &[(554., 0, 44), (740., 31, 56)],
            Self::MenuClose => &[(659., 0, 41), (493., 29, 53)],
            Self::DragBegin => &[(440., 0, 45), (659., 24, 47)],
            Self::DragFinish => &[(659., 0, 48), (523., 29, 64)],
            Self::DragCancel => &[(494., 0, 58), (392., 35, 49)],
            Self::HotkeyCancel => &[(622., 0, 48), (466., 38, 60)],
            Self::InputReject => &[(494., 0, 54), (415., 45, 84)],
            Self::InputFocus => &[(698., 0, 46), (784., 36, 55)],
            Self::ThemeLight => &[(587., 0, 68), (880., 50, 88), (1175., 106, 116)],
            Self::ThemeDark => &[(880., 0, 72), (659., 51, 86), (440., 108, 118)],
            Self::FirstOpen => &[(440., 0, 92), (659., 66, 100), (880., 139, 151)],
            Self::TrayDismiss => &[(622., 0, 48), (415., 34, 72)],
            Self::TrayDetails => &[(493., 0, 56), (740., 39, 66), (988., 94, 102)],
            Self::TrayMain => &[(523., 0, 67), (784., 51, 89), (988., 122, 118)],
            Self::TrayCompact => &[(988., 0, 54), (740., 43, 75), (587., 96, 80)],
            Self::CompactHide => &[(784., 0, 58), (523., 45, 79)],
            Self::OverlayHidden => &[(554., 0, 49), (440., 35, 66)],
            Self::OverlayShown => &[(440., 0, 47), (554., 34, 75)],
            Self::Start => &[(440., 0, 75), (659., 59, 110)],
            Self::Stream => &[(392., 0, 89), (588., 70, 89), (784., 139, 112)],
            Self::Minimize => &[(592., 0, 62), (445., 47, 93)],
            Self::Maximize => &[(466., 0, 70), (622., 54, 94)],
            Self::Tray => &[(660., 0, 61), (528., 43, 82), (396., 102, 102)],
            Self::Journal => &[(523., 0, 57), (786., 48, 79)],
            Self::Compact => &[(880., 0, 65), (660., 52, 90), (550., 108, 96)],
            Self::FullPanel => &[(440., 0, 75), (554., 62, 85), (740., 124, 125)],
            Self::ExpandDetails => &[(660., 0, 61), (880., 50, 90)],
            Self::CollapseDetails => &[(880., 0, 61), (554., 50, 90)],
            Self::Reopen => &[(494., 0, 70), (740., 61, 105)],
            Self::Hotkey => &[(780., 0, 46), (780., 66, 54)],
            Self::HdrPeak => &[(698., 0, 57), (1047., 52, 110)],
            Self::VfgOn => &[(392., 0, 53), (587., 45, 72)],
            Self::VfgOff => &[(587., 0, 58), (392., 50, 77)],
            Self::SrOn => &[(523., 0, 63), (784., 55, 82)],
            Self::SrOff => &[(784., 0, 68), (523., 60, 87)],
            Self::HdrOn => &[(660., 0, 53), (988., 45, 92)],
            Self::HdrOff => &[(988., 0, 58), (660., 50, 72)],
            Self::NrOn => &[(740., 0, 63), (1175., 55, 77)],
            Self::NrOff => &[(1175., 0, 68), (740., 60, 82)],
            Self::StreamerOn => &[(349., 0, 53), (523., 45, 87)],
            Self::StreamerOff => &[(523., 0, 58), (349., 50, 92)],
            Self::MotionOn => &[(830., 0, 63), (1109., 55, 72)],
            Self::MotionOff => &[(1109., 0, 68), (830., 60, 77)],
            Self::TelemetryOn => &[(466., 0, 53), (698., 45, 82)],
            Self::TelemetryOff => &[(698., 0, 58), (466., 50, 87)],
            Self::PinOn => &[(622., 0, 63), (932., 55, 92)],
            Self::PinOff => &[(932., 0, 68), (622., 60, 72)],
            Self::SettingsApplied => &[(880., 0, 53), (1320., 45, 77)],
            Self::TuneStart => &[(440., 0, 58), (880., 50, 82)],
            Self::TuneCancel => &[(784., 0, 63), (350., 55, 87)],
            Self::TrayExit => &[(554., 0, 68), (277., 60, 92)],
            Self::NrStyleA => &[(698., 0, 53), (932., 45, 72)],
            Self::NrStyleB => &[(784., 0, 45), (988., 39, 66)],
            Self::NrStyleC => &[(932., 0, 50), (698., 43, 68)],
            Self::InputRate => &[(587., 0, 44), (587., 49, 54)],
            Self::ProcessingResolution => &[(494., 0, 60), (698., 51, 77)],
            Self::FrameMultiplier => &[(440., 0, 44), (660., 39, 47), (880., 81, 58)],
            Self::GenerationQuality => &[(660., 0, 61), (831., 50, 84)],
            Self::SuperResolutionScale => &[(523., 0, 49), (1047., 42, 73)],
            Self::NrResolution => &[(698., 0, 51), (1175., 45, 74)],
            Self::NrPasses => &[(740., 0, 43), (740., 48, 54)],
            Self::TuneClose => &[(659., 0, 56), (440., 42, 85)],
            Self::TuneRetry => &[(494., 0, 42), (587., 36, 45), (740., 75, 76)],
            Self::TuneFold => &[(622., 0, 39), (415., 31, 54)],
            Self::Restore => &[(784., 0, 49), (523., 38, 82)],
            Self::HdrAuto => &[(523., 0, 47), (784., 38, 53), (1047., 84, 72)],
            Self::HdrManual => &[(932., 0, 56), (698., 43, 76)],
            Self::CancelStart => &[(587., 0, 50), (392., 42, 88)],
            Self::HotkeySaved => &[(622., 0, 42), (830., 38, 53), (1245., 84, 78)],
            Self::TuneOpen => &[(587., 0, 53), (880., 44, 78)],
            Self::TuneGoal => &[(988., 0, 43), (1175., 36, 58)],
            Self::TuneResult => &[(659., 0, 65), (988., 54, 75), (1319., 118, 89)],
            Self::TuneFallback => &[(740., 0, 58), (554., 48, 77), (659., 115, 78)],
            Self::TuneDetails => &[(831., 0, 43), (622., 35, 63)],
            Self::TrayOpen => &[(554., 0, 45), (740., 39, 55), (932., 88, 72)],
            Self::SettingsClose => &[(784., 0, 52), (587., 43, 79)],
            Self::NrTone => &[(784., 0, 58), (1047., 50, 77)],
            Self::NrStructure => &[(587., 0, 41), (880., 40, 57)],
            Self::NrSkin => &[(659., 0, 64), (831., 57, 91)],
            Self::NrMaskOn => &[(523., 0, 45), (698., 36, 70)],
            Self::NrMaskOff => &[(698., 0, 49), (523., 41, 72)],
            Self::NrUiOn => &[(740., 0, 47), (988., 38, 65)],
            Self::NrUiOff => &[(988., 0, 49), (740., 41, 69)],
            Self::NrDetailOn => &[(659., 0, 44), (880., 37, 48), (1109., 80, 68)],
            Self::NrDetailOff => &[(1109., 0, 44), (880., 37, 48), (659., 80, 68)],
        }
    }

    pub fn play(self, enabled: bool) -> bool {
        self.play_variant(enabled, 0)
    }

    pub fn play_variant(self, enabled: bool, variant: u8) -> bool {
        if !enabled {
            return false;
        }
        static QUEUE: OnceLock<Option<mpsc::Sender<(Cue, u8)>>> = OnceLock::new();
        QUEUE
            .get_or_init(|| {
                let (sender, receiver) = mpsc::channel::<(Cue, u8)>();
                thread::Builder::new()
                    .name("panevanta-audio".into())
                    .spawn(move || {
                        while let Ok((cue, variant)) = receiver.recv() {
                            cue.play_with_mode(true, true, variant);
                        }
                    })
                    .ok()
                    .map(|_| sender)
            })
            .as_ref()
            .is_some_and(|sender| sender.send((self, variant)).is_ok())
    }

    pub fn play_to_end(self, enabled: bool) -> bool {
        self.play_with_mode(enabled, false, 0)
    }

    fn pcm(self, variant: u8) -> &'static [u8] {
        // Immutable buffers: PlaySoundW may still be reading the last sample.
        // A bounded palette avoids allocating per item or per pointer event.
        static WAVES: [OnceLock<Vec<u8>>; Cue::COUNT] = [const { OnceLock::new() }; Cue::COUNT];
        static VARIANTS: [OnceLock<Vec<u8>>; 3 * 256] = [const { OnceLock::new() }; 3 * 256];
        let bank = match self {
            Self::Hover => 0,
            Self::MenuOpen => 1,
            Self::MenuClose => 2,
            _ => 3,
        };
        let level = match self {
            Self::Hover => 0.018,
            Self::MenuOpen | Self::MenuClose | Self::DragBegin | Self::DragFinish | Self::DragCancel => 0.031,
            _ => 0.045,
        };
        if bank == 3 || variant == 0 {
            return WAVES[self as usize].get_or_init(|| waveform(self.notes(), level));
        }
        VARIANTS[bank * 256 + variant as usize].get_or_init(|| {
            // Consonant notes, with a small duration and timbre change for
            // each control. The same control always has the same signature.
            let steps = [0., 3., 7., 10., 5., 12., 2., 9.];
            let offset = steps[usize::from(variant) % steps.len()] - 4.;
            let ratio = 2f32.powf(offset / 12.);
            let notes: Vec<_> = self.notes().iter().map(|&(frequency, start, duration)| {
                (frequency * ratio, start, duration + u32::from(variant / 8))
            }).collect();
            waveform(&notes, level)
        })
    }

    fn play_with_mode(self, enabled: bool, asynchronous: bool, variant: u8) -> bool {
        if !enabled {
            return false;
        }

        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(sound: *const c_void, module: *mut c_void, flags: u32) -> i32;
        }
        const MEMORY_NODEFAULT: u32 = 0x0002 | 0x0004;
        const SND_ASYNC: u32 = 0x0001;
        const SND_NOSTOP: u32 = 0x0010;
        let hover = matches!(self, Self::Hover);
        let wave = self.pcm(variant);
        unsafe {
            PlaySoundW(
                wave.as_ptr().cast(),
                std::ptr::null_mut(),
                MEMORY_NODEFAULT | if asynchronous { SND_ASYNC } else { 0 }
                    | if hover { SND_NOSTOP } else { 0 },
            ) != 0
        }
    }
}

fn waveform(notes: &[(f32, u32, u32)], level: f32) -> Vec<u8> {
    const RATE: u32 = 22_050;
    let at = |ms| (ms * RATE / 1000) as usize;
    let frames = at(notes
        .iter()
        .map(|&(_, start, len)| start + len)
        .max()
        .unwrap());
    let mut pcm = vec![0f32; frames];
    for &(frequency, start, length) in notes {
        let count = at(length);
        let attack = at(12) as f32;
        for (position, output) in pcm[at(start)..at(start) + count].iter_mut().enumerate() {
            let frame = position as f32;
            let attack_gain = 0.5 - 0.5 * (std::f32::consts::PI * (frame / attack).min(1.)).cos();
            let decay = (1. - frame / count as f32).powi(3);
            let phase = frame * TAU * frequency / RATE as f32;
            let wave = phase.sin() + 0.105 * (phase * 2.).sin() + 0.025 * (phase * 3.).sin();
            *output += wave * attack_gain * decay * level;
        }
    }
    let bytes = (pcm.len() * 2) as u32;
    let mut result = Vec::with_capacity(bytes as usize + 44);
    result.extend(b"RIFF");
    result.extend((bytes + 36).to_le_bytes());
    result.extend(b"WAVEfmt ");
    result.extend(16u32.to_le_bytes());
    result.extend(1u16.to_le_bytes());
    result.extend(1u16.to_le_bytes());
    result.extend(RATE.to_le_bytes());
    result.extend((RATE * 2).to_le_bytes());
    result.extend(2u16.to_le_bytes());
    result.extend(16u16.to_le_bytes());
    result.extend(b"data");
    result.extend(bytes.to_le_bytes());
    for sample in pcm {
        result.extend(((sample * i16::MAX as f32) as i16).to_le_bytes());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_cue_has_unique_audible_pcm() {
        let cues = [
            Cue::Select,
            Cue::Refresh,
            Cue::Settings,
            Cue::Theme,
            Cue::EffectOn,
            Cue::EffectOff,
            Cue::SoundOn,
            Cue::SoundOff,
            Cue::Ready,
            Cue::Stop,
            Cue::Error,
            Cue::Hover,
            Cue::Start,
            Cue::Stream,
            Cue::Minimize,
            Cue::Maximize,
            Cue::Tray,
            Cue::Journal,
            Cue::Compact,
            Cue::FullPanel,
            Cue::ExpandDetails,
            Cue::CollapseDetails,
            Cue::Reopen,
            Cue::Hotkey,
            Cue::HdrPeak,
            Cue::VfgOn,
            Cue::VfgOff,
            Cue::SrOn,
            Cue::SrOff,
            Cue::HdrOn,
            Cue::HdrOff,
            Cue::NrOn,
            Cue::NrOff,
            Cue::StreamerOn,
            Cue::StreamerOff,
            Cue::MotionOn,
            Cue::MotionOff,
            Cue::TelemetryOn,
            Cue::TelemetryOff,
            Cue::PinOn,
            Cue::PinOff,
            Cue::SettingsApplied,
            Cue::TuneStart,
            Cue::TuneCancel,
            Cue::TrayExit,
            Cue::NrStyleA,
            Cue::CancelStart,
            Cue::HotkeySaved,
            Cue::NrTone,
            Cue::TuneOpen,
            Cue::TuneGoal,
            Cue::TuneResult,
            Cue::TuneFallback,
            Cue::TuneDetails,
            Cue::TrayOpen,
            Cue::SettingsClose,
            Cue::NrStructure,
            Cue::NrSkin,
            Cue::NrMaskOn,
            Cue::NrMaskOff,
            Cue::NrUiOn,
            Cue::NrUiOff,
            Cue::NrDetailOn,
            Cue::NrDetailOff,
            Cue::NrStyleB,
            Cue::NrStyleC,
            Cue::InputRate,
            Cue::ProcessingResolution,
            Cue::FrameMultiplier,
            Cue::GenerationQuality,
            Cue::SuperResolutionScale,
            Cue::NrResolution,
            Cue::TuneClose,
            Cue::TuneRetry,
            Cue::TuneFold,
            Cue::Restore,
            Cue::HdrAuto,
            Cue::HdrManual,
            Cue::NrPasses,
            Cue::MenuOpen,
            Cue::MenuClose,
            Cue::DragBegin,
            Cue::DragFinish,
            Cue::DragCancel,
            Cue::HotkeyCancel,
            Cue::InputReject,
            Cue::InputFocus,
            Cue::ThemeLight,
            Cue::ThemeDark,
            Cue::FirstOpen,
            Cue::TrayDismiss,
            Cue::TrayDetails,
            Cue::TrayMain,
            Cue::TrayCompact,
            Cue::CompactHide,
            Cue::OverlayHidden,
            Cue::OverlayShown,
        ];
        assert_eq!(cues.len(), Cue::COUNT);
        let mut seen = std::collections::HashSet::new();
        for cue in cues {
            let wave = cue.pcm(0);
            assert!(wave[44..].iter().any(|byte| *byte != 0));
            assert!(seen.insert(wave), "duplicate PCM for cue {}", cue as usize);
        }
        for cue in [Cue::Hover, Cue::MenuOpen, Cue::MenuClose] {
            for variant in 1..=255 {
                let wave = cue.pcm(variant);
                assert!(wave[44..].iter().any(|byte| *byte != 0));
                assert!(seen.insert(wave), "duplicate PCM for cue {} variant {variant}", cue as usize);
            }
        }
        println!("{} action cues, {} distinct PCM signals incl. controls", Cue::COUNT, seen.len());
    }

    #[test]
    fn wave_header_matches_soft_and_distinct_pcm_signals() {
        let ready = waveform(Cue::Ready.notes(), 0.045);
        let stop = waveform(Cue::Stop.notes(), 0.045);
        assert_eq!(&ready[0..4], b"RIFF");
        assert_eq!(&ready[8..12], b"WAVE");
        let length = u32::from_le_bytes(ready[40..44].try_into().unwrap());
        assert_eq!(length as usize, ready[44..].len());
        assert!(
            ready[44..]
                .as_chunks::<2>().0.iter()
                .all(|&bytes| i16::from_le_bytes(bytes).unsigned_abs() < 3_500)
        );
        assert_ne!(ready, stop);
    }
}
