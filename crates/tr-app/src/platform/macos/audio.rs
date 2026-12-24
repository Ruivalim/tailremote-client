//! The host's audio: Opus packets decoded with AudioToolbox, played on the
//! default output device through a jitter buffer.
//!
//! Decoding happens on the main thread as packets arrive; the output unit's
//! render callback (a real time thread) only copies from the jitter buffer,
//! and outputs silence rather than wait when the lock is busy.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::Mutex;

use objc2_audio_toolbox::{
    AURenderCallbackStruct, AudioComponentDescription, AudioComponentFindNext,
    AudioComponentInstanceDispose, AudioComponentInstanceNew, AudioConverterDispose,
    AudioConverterFillComplexBuffer, AudioConverterNew, AudioConverterRef, AudioConverterReset,
    AudioOutputUnitStart, AudioOutputUnitStop, AudioUnit, AudioUnitInitialize,
    AudioUnitRenderActionFlags, AudioUnitSetProperty, AudioUnitUninitialize,
    kAudioUnitManufacturer_Apple, kAudioUnitProperty_SetRenderCallback,
    kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, kAudioUnitSubType_DefaultOutput,
    kAudioUnitType_Output,
};
use objc2_core_audio_types::{
    AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription, AudioTimeStamp,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, kAudioFormatOpus,
};

use crate::jitter::Jitter;

const RATE: f64 = 48_000.0;
const CHANNELS: u32 = 2;
/// The longest Opus packet, 120 ms.
const MAX_PACKET_FRAMES: usize = 5760;
/// Wait for 60 ms of audio before playing; drop down to that when more
/// than 200 ms pile up.
const TARGET_FRAMES: usize = 48 * 60;
const MAX_FRAMES: usize = 48 * 200;
/// Status our input callback returns when it has nothing more to give.
const NO_MORE_INPUT: i32 = 0x6e6d6f72; // 'nmor'

fn opus_format() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: kAudioFormatOpus,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 960,
        mBytesPerFrame: 0,
        mChannelsPerFrame: CHANNELS,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

fn pcm_format() -> AudioStreamBasicDescription {
    let bytes = 4 * CHANNELS;
    AudioStreamBasicDescription {
        mSampleRate: RATE,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: bytes,
        mFramesPerPacket: 1,
        mBytesPerFrame: bytes,
        mChannelsPerFrame: CHANNELS,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

fn check(status: i32, what: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (OSStatus {status})"))
    }
}

/// Opus to interleaved f32 stereo.
pub struct Decoder {
    conv: AudioConverterRef,
    out: Vec<f32>,
}

/// One packet handed to the converter by `feed`.
struct Input<'a> {
    data: &'a [u8],
    desc: AudioStreamPacketDescription,
    given: bool,
}

unsafe extern "C-unwind" fn feed(
    _conv: AudioConverterRef,
    packets: NonNull<u32>,
    list: NonNull<AudioBufferList>,
    descs: *mut *mut AudioStreamPacketDescription,
    user: *mut c_void,
) -> i32 {
    // SAFETY: `user` is the `Input` that `decode` passes and outlives the call.
    let input = unsafe { &mut *user.cast::<Input>() };
    unsafe {
        if input.given {
            *packets.as_ptr() = 0;
            return NO_MORE_INPUT;
        }
        let buf = &mut (*list.as_ptr()).mBuffers[0];
        buf.mData = input.data.as_ptr() as *mut c_void;
        buf.mDataByteSize = input.data.len() as u32;
        buf.mNumberChannels = CHANNELS;
        *packets.as_ptr() = 1;
        if !descs.is_null() {
            *descs = &mut input.desc;
        }
    }
    input.given = true;
    0
}

impl Decoder {
    pub fn new() -> Result<Self, String> {
        let (src, dst) = (opus_format(), pcm_format());
        let mut conv: AudioConverterRef = ptr::null_mut();
        check(
            unsafe {
                AudioConverterNew(
                    NonNull::from(&src),
                    NonNull::from(&dst),
                    NonNull::from(&mut conv),
                )
            },
            "Opus decoder",
        )?;
        Ok(Self {
            conv,
            out: vec![0.0; MAX_PACKET_FRAMES * CHANNELS as usize],
        })
    }

    /// Decode one packet; the samples are valid until the next call.
    pub fn decode(&mut self, packet: &[u8]) -> Result<&[f32], String> {
        if packet.is_empty() {
            return Ok(&[]);
        }
        let mut input = Input {
            data: packet,
            desc: AudioStreamPacketDescription {
                mStartOffset: 0,
                mVariableFramesInPacket: 0,
                mDataByteSize: packet.len() as u32,
            },
            given: false,
        };
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [objc2_core_audio_types::AudioBuffer {
                mNumberChannels: CHANNELS,
                mDataByteSize: (self.out.len() * 4) as u32,
                mData: self.out.as_mut_ptr().cast(),
            }],
        };
        let mut frames = MAX_PACKET_FRAMES as u32;
        let status = unsafe {
            AudioConverterFillComplexBuffer(
                self.conv,
                Some(feed),
                (&mut input as *mut Input).cast(),
                NonNull::from(&mut frames),
                NonNull::from(&mut list),
                ptr::null_mut(),
            )
        };
        if status != 0 && status != NO_MORE_INPUT {
            unsafe { AudioConverterReset(self.conv) };
            return Err(format!("Opus decode failed (OSStatus {status})"));
        }
        Ok(&self.out[..frames as usize * CHANNELS as usize])
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { AudioConverterDispose(self.conv) };
    }
}

/// What the render callback reads from.
type Shared = Mutex<Jitter>;

unsafe extern "C-unwind" fn render(
    refcon: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> i32 {
    if data.is_null() {
        return 0;
    }
    // SAFETY: the refcon is the boxed `Shared` that `Player` keeps alive
    // until the unit is disposed; the buffer holds `frames` interleaved
    // stereo f32 frames, the format set on the unit's input.
    let shared = unsafe { refcon.cast::<Shared>().as_ref() };
    let buf = unsafe { &mut (*data).mBuffers[0] };
    let len = (frames * CHANNELS) as usize;
    if buf.mData.is_null() || (buf.mDataByteSize as usize) < len * 4 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(buf.mData.cast::<f32>(), len) };
    match shared.try_lock() {
        Ok(mut j) => j.pull(out),
        Err(_) => out.fill(0.0),
    }
    0
}

/// Plays the host's audio on the default output device.
pub struct Player {
    unit: AudioUnit,
    shared: Box<Shared>,
    decoder: Decoder,
    errors: u64,
}

impl Player {
    pub fn new() -> Result<Self, String> {
        let decoder = Decoder::new()?;
        let shared = Box::new(Mutex::new(Jitter::new(
            CHANNELS as usize,
            TARGET_FRAMES,
            MAX_FRAMES,
        )));
        let desc = AudioComponentDescription {
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_DefaultOutput,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        let comp = unsafe { AudioComponentFindNext(ptr::null_mut(), NonNull::from(&desc)) };
        if comp.is_null() {
            return Err("no default audio output".into());
        }
        let mut unit: AudioUnit = ptr::null_mut();
        check(
            unsafe { AudioComponentInstanceNew(comp, NonNull::from(&mut unit)) },
            "audio output",
        )?;
        // From here on `Drop` cleans up, whatever fails next.
        let player = Self {
            unit,
            shared,
            decoder,
            errors: 0,
        };
        let fmt = pcm_format();
        check(
            unsafe {
                AudioUnitSetProperty(
                    unit,
                    kAudioUnitProperty_StreamFormat,
                    kAudioUnitScope_Input,
                    0,
                    (&fmt as *const AudioStreamBasicDescription).cast(),
                    size_of::<AudioStreamBasicDescription>() as u32,
                )
            },
            "audio output format",
        )?;
        let cb = AURenderCallbackStruct {
            inputProc: Some(render),
            inputProcRefCon: (&*player.shared as *const Shared).cast_mut().cast(),
        };
        check(
            unsafe {
                AudioUnitSetProperty(
                    unit,
                    kAudioUnitProperty_SetRenderCallback,
                    kAudioUnitScope_Input,
                    0,
                    (&cb as *const AURenderCallbackStruct).cast(),
                    size_of::<AURenderCallbackStruct>() as u32,
                )
            },
            "audio render callback",
        )?;
        check(unsafe { AudioUnitInitialize(unit) }, "audio output init")?;
        check(unsafe { AudioOutputUnitStart(unit) }, "audio output start")?;
        Ok(player)
    }

    /// Decode a packet from the host and queue it.
    pub fn push(&mut self, packet: &[u8]) {
        match self.decoder.decode(packet) {
            Ok(pcm) => {
                if let Ok(mut j) = self.shared.lock() {
                    j.push(pcm);
                }
            }
            Err(e) => {
                self.errors += 1;
                if self.errors.is_power_of_two() {
                    log::warn!("audio: {e} ({} so far)", self.errors);
                }
            }
        }
    }

    /// (underruns, frames dropped) since the start.
    pub fn stats(&self) -> (u64, u64) {
        self.shared
            .lock()
            .map(|j| (j.underruns(), j.dropped_frames()))
            .unwrap_or_default()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Stop the unit before freeing what its callback reads.
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode PCM with AudioToolbox's own Opus encoder, the same codec the
    /// host's TailOpus speaks.
    fn encode(pcm: &[f32]) -> Vec<Vec<u8>> {
        struct Src<'a> {
            pcm: &'a [f32],
            pos: usize,
        }
        unsafe extern "C-unwind" fn give(
            _c: AudioConverterRef,
            packets: NonNull<u32>,
            list: NonNull<AudioBufferList>,
            _d: *mut *mut AudioStreamPacketDescription,
            user: *mut c_void,
        ) -> i32 {
            let src = unsafe { &mut *user.cast::<Src>() };
            let want = unsafe { *packets.as_ptr() } as usize;
            let left = (src.pcm.len() - src.pos) / 2;
            let n = want.min(left);
            unsafe {
                *packets.as_ptr() = n as u32;
                let b = &mut (*list.as_ptr()).mBuffers[0];
                b.mData = src.pcm[src.pos..].as_ptr() as *mut c_void;
                b.mDataByteSize = (n * 8) as u32;
                b.mNumberChannels = 2;
            }
            src.pos += n * 2;
            if n == 0 { NO_MORE_INPUT } else { 0 }
        }
        let (src_fmt, dst_fmt) = (pcm_format(), opus_format());
        let mut conv: AudioConverterRef = ptr::null_mut();
        let st = unsafe {
            AudioConverterNew(
                NonNull::from(&src_fmt),
                NonNull::from(&dst_fmt),
                NonNull::from(&mut conv),
            )
        };
        assert_eq!(st, 0, "encoder");
        let mut src = Src { pcm, pos: 0 };
        let mut packets = Vec::new();
        loop {
            let mut out = vec![0u8; 1500];
            let mut desc = AudioStreamPacketDescription {
                mStartOffset: 0,
                mVariableFramesInPacket: 0,
                mDataByteSize: 0,
            };
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [objc2_core_audio_types::AudioBuffer {
                    mNumberChannels: 2,
                    mDataByteSize: out.len() as u32,
                    mData: out.as_mut_ptr().cast(),
                }],
            };
            let mut n = 1u32;
            let st = unsafe {
                AudioConverterFillComplexBuffer(
                    conv,
                    Some(give),
                    (&mut src as *mut Src).cast(),
                    NonNull::from(&mut n),
                    NonNull::from(&mut list),
                    &mut desc,
                )
            };
            if n == 0 {
                break;
            }
            assert!(st == 0 || st == NO_MORE_INPUT, "encode status {st}");
            out.truncate(desc.mDataByteSize as usize);
            packets.push(out);
        }
        unsafe { AudioConverterDispose(conv) };
        packets
    }

    fn sine(frames: usize, hz: f32) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let v = 0.5 * (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
    }

    #[test]
    fn decodes_opus_back_to_the_same_tone() {
        let tone = sine(48_000, 440.0);
        let packets = encode(&tone);
        assert!(
            packets.len() >= 40,
            "1 s in 20 ms packets, got {}",
            packets.len()
        );
        let mut dec = Decoder::new().unwrap();
        let mut pcm = Vec::new();
        for p in &packets {
            pcm.extend_from_slice(dec.decode(p).unwrap());
        }
        assert!(
            pcm.len() >= tone.len() * 9 / 10,
            "decoded {} of {} samples",
            pcm.len(),
            tone.len()
        );
        // Steady state, past the codec's start up: same loudness as the input
        // (0.5 amplitude sine, rms 0.354) and both channels equal.
        let mid = &pcm[pcm.len() / 4..pcm.len() * 3 / 4];
        let level = rms(mid);
        assert!((0.25..0.45).contains(&level), "rms {level}");
        let worst = mid
            .chunks(2)
            .map(|f| (f[0] - f[1]).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.05, "channels differ by {worst}");
    }

    #[test]
    fn garbage_is_an_error_not_a_crash_and_decoding_goes_on() {
        let packets = encode(&sine(9600, 440.0));
        let mut dec = Decoder::new().unwrap();
        let _ = dec.decode(&[0xff; 7]);
        let _ = dec.decode(&[0u8; 1400]);
        assert!(dec.decode(&[]).unwrap().is_empty());
        let mut total = 0;
        for p in &packets {
            total += dec.decode(p).expect("valid packet after garbage").len();
        }
        assert!(total > 0);
    }

    #[test]
    fn a_lost_packet_just_skips_ahead() {
        let packets = encode(&sine(48_000, 440.0));
        let mut dec = Decoder::new().unwrap();
        let mut pcm = Vec::new();
        for (i, p) in packets.iter().enumerate() {
            if i % 5 == 3 {
                continue;
            }
            pcm.extend_from_slice(dec.decode(p).unwrap());
        }
        let level = rms(&pcm[pcm.len() / 4..pcm.len() * 3 / 4]);
        assert!(level > 0.2, "rms {level}");
    }
}
