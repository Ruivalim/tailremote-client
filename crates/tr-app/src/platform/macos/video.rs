//! Video through `AVSampleBufferDisplayLayer`: it takes compressed H.264 /
//! H.265 samples and decodes them with VideoToolbox itself, so the app never
//! touches a pixel buffer.
//!
//! Per access unit: pull the parameter sets out (they become the
//! `CMVideoFormatDescription`), length prefix the rest, wrap it in a
//! `CMSampleBuffer` marked "display immediately", and enqueue it.

use std::ptr::{self, NonNull};

use objc2::rc::Retained;
use objc2_av_foundation::{
    AVLayerVideoGravityResizeAspect, AVQueuedSampleBufferRendering,
    AVQueuedSampleBufferRenderingStatus, AVSampleBufferDisplayLayer,
};
use objc2_core_foundation::{CFDictionary, CFMutableDictionary, CFRetained, kCFBooleanTrue};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, CMVideoFormatDescriptionGetDimensions,
    kCMBlockBufferAssureMemoryNowFlag, kCMSampleAttachmentKey_DisplayImmediately, kCMTimeInvalid,
};
use tr_core::{Codec, VideoFrame};

use crate::annexb;

/// What the caller should do after [`Video::push`].
#[derive(Debug, PartialEq, Eq)]
pub enum Push {
    Shown,
    /// Dropped while waiting for a keyframe (start, loss or decoder reset).
    Waiting,
    /// Ask the host for a keyframe: loss, decode failure or a bad unit.
    NeedKeyframe,
}

pub struct Video {
    layer: Retained<AVSampleBufferDisplayLayer>,
    format: Option<CFRetained<CMFormatDescription>>,
    /// The parameter sets `format` was built from, to notice changes.
    sets: Vec<Vec<u8>>,
    codec: Codec,
    waiting_keyframe: bool,
    dims: Option<(u32, u32)>,
}

impl Video {
    pub fn new() -> Self {
        let layer = unsafe { AVSampleBufferDisplayLayer::new() };
        unsafe {
            if let Some(g) = AVLayerVideoGravityResizeAspect {
                layer.setVideoGravity(g);
            }
        }
        Self {
            layer,
            format: None,
            sets: Vec::new(),
            codec: Codec::H264,
            waiting_keyframe: true,
            dims: None,
        }
    }

    pub fn layer(&self) -> &AVSampleBufferDisplayLayer {
        &self.layer
    }

    /// Coded size of the stream, once a keyframe has been seen.
    pub fn dims(&self) -> Option<(u32, u32)> {
        self.dims
    }

    /// Forget the stream (new session): clears the picture and waits for a
    /// keyframe again.
    pub fn reset(&mut self) {
        unsafe {
            self.layer
                .sampleBufferRenderer()
                .flushWithRemovalOfDisplayedImage_completionHandler(true, None)
        };
        self.format = None;
        self.sets.clear();
        self.waiting_keyframe = true;
        self.dims = None;
    }

    pub fn push(&mut self, f: &VideoFrame) -> Push {
        let renderer = unsafe { self.layer.sampleBufferRenderer() };
        let failed = unsafe { renderer.status() } == AVQueuedSampleBufferRenderingStatus::Failed;
        if failed || unsafe { renderer.requiresFlushToResumeDecoding() } {
            if failed {
                let err = unsafe { renderer.error() };
                log::warn!("decoder failed: {err:?}");
            }
            unsafe { renderer.flush() };
            self.waiting_keyframe = true;
            return Push::NeedKeyframe;
        }
        if !f.contiguous && !f.keyframe {
            // References are missing; showing this would smear.
            let was_waiting = self.waiting_keyframe;
            self.waiting_keyframe = true;
            return if was_waiting {
                Push::Waiting
            } else {
                Push::NeedKeyframe
            };
        }
        if self.waiting_keyframe && !f.keyframe {
            return Push::Waiting;
        }

        let au = annexb::parse_access_unit(f.codec, &f.data);
        if au.has_complete_parameter_sets(f.codec)
            && (f.codec != self.codec
                || self.sets.len() != au.parameter_sets.len()
                || self
                    .sets
                    .iter()
                    .zip(&au.parameter_sets)
                    .any(|(a, b)| a != b))
        {
            match make_format(f.codec, &au.parameter_sets) {
                Some(fmt) => {
                    let d = unsafe { CMVideoFormatDescriptionGetDimensions(&fmt) };
                    self.dims = Some((d.width.max(0) as u32, d.height.max(0) as u32));
                    log::info!("video format {:?} {}x{}", f.codec, d.width, d.height);
                    self.format = Some(fmt);
                    self.sets = au.parameter_sets.iter().map(|s| s.to_vec()).collect();
                    self.codec = f.codec;
                }
                None => {
                    self.waiting_keyframe = true;
                    return Push::NeedKeyframe;
                }
            }
        }
        let Some(format) = self.format.as_ref() else {
            // A keyframe without parameter sets and none cached.
            return Push::NeedKeyframe;
        };
        if au.avcc.is_empty() {
            return Push::Waiting;
        }
        let Some(sample) = make_sample(format, &au.avcc, f.rtp_time) else {
            return Push::NeedKeyframe;
        };
        unsafe { renderer.enqueueSampleBuffer(&sample) };
        self.waiting_keyframe = false;
        Push::Shown
    }
}

fn make_format(codec: Codec, sets: &[&[u8]]) -> Option<CFRetained<CMFormatDescription>> {
    let ptrs: Vec<NonNull<u8>> = sets
        .iter()
        .map(|s| NonNull::new(s.as_ptr().cast_mut()).expect("slice pointer"))
        .collect();
    let sizes: Vec<usize> = sets.iter().map(|s| s.len()).collect();
    let mut out: *const CMFormatDescription = ptr::null();
    let status = unsafe {
        let p = NonNull::new(ptrs.as_ptr().cast_mut()).expect("vec pointer");
        let s = NonNull::new(sizes.as_ptr().cast_mut()).expect("vec pointer");
        let o = NonNull::from(&mut out);
        match codec {
            Codec::H264 => {
                CMVideoFormatDescriptionCreateFromH264ParameterSets(None, sets.len(), p, s, 4, o)
            }
            Codec::H265 => CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                None,
                sets.len(),
                p,
                s,
                4,
                None,
                o,
            ),
        }
    };
    if status != 0 || out.is_null() {
        log::warn!("could not build format description: OSStatus {status}");
        return None;
    }
    // Created with a +1 retain count: take ownership.
    Some(unsafe { CFRetained::from_raw(NonNull::new_unchecked(out.cast_mut())) })
}

fn make_sample(
    format: &CMFormatDescription,
    avcc: &[u8],
    rtp_time: u64,
) -> Option<CFRetained<CMSampleBuffer>> {
    let len = avcc.len();
    let mut block: *mut CMBlockBuffer = ptr::null_mut();
    let status = unsafe {
        CMBlockBuffer::create_with_memory_block(
            None,
            ptr::null_mut(),
            len,
            None,
            ptr::null(),
            0,
            len,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        )
    };
    if status != 0 || block.is_null() {
        log::warn!("CMBlockBufferCreateWithMemoryBlock: {status}");
        return None;
    }
    let block = unsafe { CFRetained::from_raw(NonNull::new_unchecked(block)) };
    let status = unsafe {
        CMBlockBuffer::replace_data_bytes(
            NonNull::new(avcc.as_ptr().cast_mut().cast()).expect("slice pointer"),
            &block,
            0,
            len,
        )
    };
    if status != 0 {
        log::warn!("CMBlockBufferReplaceDataBytes: {status}");
        return None;
    }

    let timing = CMSampleTimingInfo {
        duration: unsafe { kCMTimeInvalid },
        presentationTimeStamp: unsafe { CMTime::new(rtp_time as i64, 90_000) },
        decodeTimeStamp: unsafe { kCMTimeInvalid },
    };
    let mut sample: *mut CMSampleBuffer = ptr::null_mut();
    let status = unsafe {
        CMSampleBuffer::create_ready(
            None,
            Some(&block),
            Some(format),
            1,
            1,
            &timing,
            1,
            &len,
            NonNull::from(&mut sample),
        )
    };
    if status != 0 || sample.is_null() {
        log::warn!("CMSampleBufferCreateReady: {status}");
        return None;
    }
    let sample = unsafe { CFRetained::from_raw(NonNull::new_unchecked(sample)) };

    // Show as soon as decoded instead of waiting on a timebase.
    unsafe {
        if let Some(arr) = sample.sample_attachments_array(true)
            && arr.count() > 0
        {
            let dict = arr.value_at_index(0) as *const CFDictionary as *mut CFMutableDictionary;
            if let (Some(dict), Some(yes)) = (dict.as_ref(), kCFBooleanTrue) {
                CFMutableDictionary::set_value(
                    Some(dict),
                    kCMSampleAttachmentKey_DisplayImmediately as *const _ as *const _,
                    yes as *const _ as *const _,
                );
            }
        }
    }
    Some(sample)
}
