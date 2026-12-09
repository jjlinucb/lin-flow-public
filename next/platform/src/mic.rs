//! The microphone, through cpal on Core Audio.
//! Every take opens a fresh stream on whatever the default input is right then, so a USB mic
//! plugged in a minute ago is the microphone for the next take without anything to restart. A
//! Bluetooth headset is the exception: the Mac's built-in mic records instead while there is one.
//!
//! Audio arrives at the device's own rate and layout and leaves as 16 kHz mono, the one format
//! the rest of the app knows.

use crate::{deadline, OnChunk};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use linflow_core::audio::{mono_mix_interleaved, StreamingResampler};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Shared {
    first_audio: Mutex<Option<Duration>>,
    heard: AtomicBool,
    error: Mutex<Option<String>>,
    /// Set as the microphone is let go. Audio from a stream whose stop hung is dropped here, so
    /// it never reaches the next take or a meeting file that has closed.
    closed: AtomicBool,
}

/// An open microphone. Dropping it stops the stream.
pub struct Microphone {
    pub device: String,
    pub sample_rate: u32,
    pub channels: u16,
    started: Instant,
    shared: Arc<Shared>,
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

fn to_f32_i16(data: &[i16]) -> Vec<f32> {
    data.iter().map(|&s| s as f32 / 32768.0).collect()
}

fn to_f32_u16(data: &[u16]) -> Vec<f32> {
    data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0).collect()
}

fn to_f32_i32(data: &[i32]) -> Vec<f32> {
    data.iter().map(|&s| s as f32 / 2_147_483_648.0).collect()
}

struct Pipeline {
    channels: usize,
    resampler: StreamingResampler,
    on_chunk: OnChunk,
    shared: Arc<Shared>,
    started: Instant,
}

impl Pipeline {
    fn push(&mut self, interleaved: &[f32]) {
        if interleaved.is_empty() || self.shared.closed.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut first) = self.shared.first_audio.try_lock() {
            if first.is_none() {
                *first = Some(self.started.elapsed());
            }
        }
        if !self.shared.heard.load(Ordering::Relaxed) && interleaved.iter().any(|&s| s != 0.0) {
            self.shared.heard.store(true, Ordering::Relaxed);
        }
        let mono = mono_mix_interleaved(interleaved, self.channels);
        let out = self.resampler.feed(&mono);
        if !out.is_empty() {
            (self.on_chunk)(&out);
        }
    }
}

impl Microphone {
    /// Opens the default input. Fails when there is none or the OS refuses it; on the Mac the
    /// first refusal is the microphone permission, which only John can grant.
    pub fn start(on_chunk: OnChunk) -> Result<Microphone, String> {
        let shared = Arc::new(Shared::default());
        let started = Instant::now();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(String, u32, u16), String>>();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let thread_shared = shared.clone();
        // A cpal stream may not leave the thread that built it, so one thread owns it from
        // start to stop.
        let thread = std::thread::Builder::new()
            .name("linflow.capture".into())
            .spawn(move || {
                let stream = match open(on_chunk, thread_shared, started) {
                    Ok((stream, name, rate, channels)) => {
                        let _ = ready_tx.send(Ok((name, rate, channels)));
                        stream
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = stop_rx.recv();
                drop(stream);
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(deadline::START_LIMIT) {
            Ok(Ok((device, sample_rate, channels))) => {
                log::info!("Microphone open: {device} at {sample_rate} Hz, {channels} ch");
                Ok(Microphone { device, sample_rate, channels, started, shared, stop: Some(stop_tx), thread: Some(thread) })
            }
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                // The thread is still stuck in the driver; let it go rather than wait on it. If it
                // opens later, the dropped sender stops it at once.
                shared.closed.store(true, Ordering::Relaxed);
                drop(stop_tx);
                log::error!("microphone: did not open within {} s; it is left behind", deadline::START_LIMIT.as_secs());
                Err(format!("The audio device did not open within {} seconds.", deadline::START_LIMIT.as_secs()))
            }
        }
    }

    /// How long the device took to deliver its first audio, once it has.
    pub fn first_audio(&self) -> Option<Duration> {
        *self.shared.first_audio.lock().ok()?
    }

    /// Whether anything but digital zeros has arrived. A muted or dead input sends zeros.
    pub fn heard_anything(&self) -> bool {
        self.shared.heard.load(Ordering::Relaxed)
    }

    /// What the stream reported going wrong, such as the device being unplugged.
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().ok()?.clone()
    }

    pub fn running_for(&self) -> Duration {
        self.started.elapsed()
    }
}

/// Stops the stream, waiting at most `deadline::STOP_LIMIT` for Core Audio to let go.
impl Drop for Microphone {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Relaxed);
        let stop = self.stop.take();
        let thread = self.thread.take();
        deadline::stop_within("microphone", deadline::STOP_LIMIT, move || {
            drop(stop);
            if let Some(t) = thread {
                let _ = t.join();
            }
        });
    }
}

fn open(on_chunk: OnChunk, shared: Arc<Shared>, started: Instant) -> Result<(cpal::Stream, String, u32, u16), String> {
    let host = cpal::default_host();
    let device = preferred_input(&host).or_else(|| host.default_input_device()).ok_or("No microphone is connected.")?;
    let config = device.default_input_config().map_err(|e| format!("Couldn't read the microphone's format: {e}"))?;
    let name = device.name().unwrap_or_else(|_| "Audio device".into());
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let rate = stream_config.sample_rate.0;
    let channels = stream_config.channels;
    let mut pipe = Pipeline { channels: channels.max(1) as usize, resampler: StreamingResampler::new(rate), on_chunk, shared: shared.clone(), started };
    let err_shared = shared.clone();
    let on_error = move |e: cpal::StreamError| {
        log::warn!("Microphone stream: {e}");
        if let Ok(mut slot) = err_shared.error.lock() {
            *slot = Some(e.to_string());
        }
    };
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_input_stream(&stream_config, move |d: &[f32], _: &cpal::InputCallbackInfo| pipe.push(d), on_error, None),
        cpal::SampleFormat::I16 => device.build_input_stream(&stream_config, move |d: &[i16], _: &cpal::InputCallbackInfo| pipe.push(&to_f32_i16(d)), on_error, None),
        cpal::SampleFormat::U16 => device.build_input_stream(&stream_config, move |d: &[u16], _: &cpal::InputCallbackInfo| pipe.push(&to_f32_u16(d)), on_error, None),
        cpal::SampleFormat::I32 => device.build_input_stream(&stream_config, move |d: &[i32], _: &cpal::InputCallbackInfo| pipe.push(&to_f32_i32(d)), on_error, None),
        other => return Err(format!("{name} sends {other:?} audio, which Lin Flow cannot read.")),
    }
    .map_err(|e| format!("Couldn't open {name}: {e}"))?;
    stream.play().map_err(|e| format!("Couldn't start {name}: {e}"))?;
    Ok((stream, name, rate, channels))
}

/// The built-in mic when the default input is a Bluetooth headset (`prefer_built_in`), found
/// among cpal's inputs by the name Core Audio gives it. None keeps the default input.
fn preferred_input(host: &cpal::Host) -> Option<cpal::Device> {
    let (default, inputs) = crate::os::input_devices()?;
    let name = linflow_core::audio::prefer_built_in(&default, &inputs)?;
    let device = host.input_devices().ok()?.find(|d| d.name().ok().as_deref() == Some(name.as_str()));
    if device.is_some() {
        log::info!("microphone: {} is a Bluetooth headset; recording from {name} instead", default.name);
    }
    device
}

/// The default input's name.
pub fn default_input_name() -> Option<String> {
    cpal::default_host().default_input_device()?.name().ok()
}

/// The default output's name: where the call is playing.
pub fn default_output_name() -> Option<String> {
    cpal::default_host().default_output_device()?.name().ok()
}
