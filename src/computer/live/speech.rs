// Copyright (c) 2026 Artithera and Agenthera contributors.
// Licensed under AGPL-3.0-only with additional terms under Section 7; see LICENSE and LICENSE-TERMS.md.

use super::*;
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Media::Speech::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

#[derive(Clone, Default)]
pub(crate) enum MicrophoneState {
    #[default]
    Off,
    Starting,
    Listening,
    Stopping,
    Error(String),
}

#[derive(Default)]
pub(super) struct Microphone(Mutex<MicrophoneState>);

impl Microphone {
    pub(super) fn stop(&self) {
        if let Ok(mut state) = self.0.lock() {
            if matches!(
                *state,
                MicrophoneState::Starting | MicrophoneState::Listening
            ) {
                *state = MicrophoneState::Stopping;
            }
        }
    }

    fn requested(&self) -> bool {
        self.0.lock().is_ok_and(|state| {
            matches!(
                *state,
                MicrophoneState::Starting | MicrophoneState::Listening
            )
        })
    }
}

pub(crate) fn microphone_state() -> MicrophoneState {
    active_live()
        .and_then(|(_, live)| live.microphone.0.lock().ok().map(|state| state.clone()))
        .unwrap_or_default()
}

pub(crate) fn toggle_microphone() -> Result<(), String> {
    let (shared, live) = active_live().ok_or("Live desktop is no longer active.")?;
    {
        let mut state = live
            .microphone
            .0
            .lock()
            .map_err(|_| "Microphone state unavailable.")?;
        match *state {
            MicrophoneState::Starting | MicrophoneState::Listening => {
                *state = MicrophoneState::Stopping;
                return Ok(());
            }
            MicrophoneState::Stopping => return Ok(()),
            MicrophoneState::Off | MicrophoneState::Error(_) => *state = MicrophoneState::Starting,
        }
    }
    let worker_live = live.clone();
    if let Err(error) = thread::Builder::new()
        .name("agenthera-windows-speech".into())
        .spawn(move || {
            let result = recognize(&shared, &worker_live);
            if let Ok(mut state) = worker_live.microphone.0.lock() {
                *state = match result {
                    Err(error) if !matches!(*state, MicrophoneState::Stopping) => {
                        MicrophoneState::Error(error)
                    }
                    _ => MicrophoneState::Off,
                };
            }
        })
    {
        let error = format!("Starting microphone worker: {error}");
        if let Ok(mut state) = live.microphone.0.lock() {
            *state = MicrophoneState::Error(error.clone());
        }
        return Err(error);
    }
    Ok(())
}

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct SpeechString(PWSTR);

impl Drop for SpeechString {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast())) };
    }
}

fn recognize(shared: &Shared, live: &LiveDesktop) -> Result<(), String> {
    if check(shared).is_err() || !live.microphone.requested() {
        return Ok(());
    }
    // SAPI objects and their COM apartment stay on this worker thread.
    unsafe { recognize_in_apartment(shared, live) }.map_err(|error| {
        format!("Windows speech recognition failed. Check microphone access and the installed speech language. {error}")
    })
}

unsafe fn recognize_in_apartment(shared: &Shared, live: &LiveDesktop) -> windows::core::Result<()> {
    CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    let _apartment = ComApartment;
    let recognizer: ISpRecognizer = CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_ALL)?;
    recognizer.SetRecoState(SPRST_INACTIVE)?;
    let category: ISpObjectTokenCategory =
        CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
    category.SetId(SPCAT_AUDIOIN, false)?;
    let input_id = SpeechString(category.GetDefaultTokenId()?);
    let input: ISpObjectToken = CoCreateInstance(&SpObjectToken, None, CLSCTX_ALL)?;
    input.SetId(PCWSTR::null(), PCWSTR(input_id.0.as_ptr()), false)?;
    recognizer.SetInput(&input, true)?;
    let context = recognizer.CreateRecoContext()?;
    context.SetNotifyWin32Event()?;
    let interest = (1 << SPEI_RECOGNITION.0) | (1 << SPEI_RESERVED1.0) | (1 << SPEI_RESERVED2.0);
    context.SetInterest(interest, interest)?;
    let grammar = context.CreateGrammar(1)?;
    grammar.LoadDictation(PCWSTR::null(), SPLO_STATIC)?;
    grammar.SetDictationState(SPRS_ACTIVE)?;
    if let Ok(mut state) = live.microphone.0.lock() {
        if check(shared).is_err() || !matches!(*state, MicrophoneState::Starting) {
            return Ok(());
        }
        recognizer.SetRecoState(SPRST_ACTIVE_ALWAYS)?;
        *state = MicrophoneState::Listening;
    }

    while check(shared).is_ok() && live.microphone.requested() {
        context.WaitForNotifyEvent(75)?;
        for _ in 0..8 {
            let mut event = SPEVENT::default();
            let mut fetched = 0;
            context.GetEvents(1, &mut event, &mut fetched)?;
            if fetched == 0 {
                break;
            }
            // Only recognition events were subscribed. SAPI transfers the event's
            // reference to the caller, so dropping this result releases it once.
            if event.lParam.0 == 0 {
                continue;
            }
            let result = ISpRecoResult::from_raw(event.lParam.0 as *mut c_void);
            let mut text = SpeechString(PWSTR::null());
            result.GetText(u32::MAX, u32::MAX, true, &mut text.0, None)?;
            if let Ok(text) = text.0.to_string() {
                if check(shared).is_ok() && live.microphone.requested() {
                    let _ = live.enqueue(&text);
                }
            }
        }
    }
    recognizer.SetRecoState(SPRST_INACTIVE_WITH_PURGE)
}
