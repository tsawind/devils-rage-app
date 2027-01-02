//! 7 Dec (Tsa: "migrating to something stronger using the GPU, probably to h.265? with h.264 as an
//! option?"): recordings as MP4 files through Windows' own Media Foundation. Its H.265 (HEVC) or
//! H.264 encoder runs on the graphics card when there is one that can (NVIDIA NVENC, AMD, Intel
//! Quick Sync: `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS`); sound is AAC. Nothing new to install:
//! Windows 10 and 11 have it all (H.265 needs the card's encoder or Microsoft's HEVC extension).
//!
//! Pictures come in as BGRA rows (capture.rs), sound as 16-bit stereo 48 kHz (clientaudio.rs).
//! A file that can't be made with H.265 is tried with H.264; one that can't be made at all falls
//! back to the old Motion-JPEG AVI (camrec.rs).

use std::path::Path;

/// The video formats a recording can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Hevc,
    H264,
}

impl Codec {
    pub fn from_name(name: &str) -> Option<Codec> {
        match name {
            "hevc" | "h265" | "h.265" => Some(Codec::Hevc),
            "h264" | "h.264" | "avc" => Some(Codec::H264),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Codec::Hevc => "H.265",
            Codec::H264 => "H.264",
        }
    }
}

/// Bits a second for a picture size and rate: H.265 needs about two thirds of H.264 for the same
/// look. Between 1.5 and 40 Mbit/s.
pub fn bitrate(codec: Codec, w: u32, h: u32, fps: u32) -> u32 {
    let per_pixel = match codec {
        Codec::Hevc => 0.07,
        Codec::H264 => 0.1,
    };
    let bits = w as f64 * h as f64 * fps.max(1) as f64 * per_pixel;
    bits.clamp(1_500_000.0, 40_000_000.0) as u32
}

/// Width and height the encoders take: even numbers (cut off the last row / column if odd).
pub fn even(w: u32, h: u32) -> (u32, u32) {
    (w & !1, h & !1)
}

/// 100 ns units (Media Foundation's clock) for `n` pictures at `fps`.
pub fn picture_time(n: u64, fps: u32) -> i64 {
    (n as i128 * 10_000_000 / fps.max(1) as i128) as i64
}

/// 100 ns units for `bytes` of 16-bit stereo 48 kHz sound.
pub fn sound_time(bytes: u64) -> i64 {
    (bytes as i128 * 10_000_000 / (48_000 * 4) as i128) as i64
}

#[cfg(windows)]
pub use imp::{started as start_media_foundation, Mp4};

#[cfg(windows)]
mod imp {
    use super::{bitrate, even, picture_time, sound_time, Codec, Path};
    use windows::core::{GUID, HSTRING};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    /// Media Foundation's version for MFStartup (MF_SDK_VERSION 2, MF_API_VERSION 0x70).
    const MF_VERSION_NUMBER: u32 = 0x0002_0070;

    pub struct Mp4 {
        writer: IMFSinkWriter,
        video: u32,
        audio: Option<u32>,
        pub w: u32,
        pub h: u32,
        fps: u32,
        pictures: u64,
        sound_bytes: u64,
        pub codec: Codec,
        written: u64,
    }

    pub fn started() -> windows::core::Result<()> {
        static STARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // SAFETY: COM for this thread (recording threads are their own) and Media Foundation for
        // the program, once.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let ok = *STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION_NUMBER, MFSTARTUP_FULL).is_ok() });
        if ok {
            Ok(())
        } else {
            Err(windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005u32 as i32)))
        }
    }

    fn size64(a: u32, b: u32) -> u64 {
        ((a as u64) << 32) | b as u64
    }

    impl Mp4 {
        /// A new MP4 at `path`: pictures `w`×`h` (made even) at `fps`, with sound if `audio`.
        pub fn create(path: &Path, w: u32, h: u32, fps: u32, codec: Codec, audio: bool) -> Result<Mp4, String> {
            let (w, h) = even(w, h);
            if w < 64 || h < 64 {
                return Err("picture too small".into());
            }
            Self::make(path, w, h, fps, codec, audio).map_err(|e| format!("{} file couldn't be made: {e}", codec.label()))
        }

        fn make(path: &Path, w: u32, h: u32, fps: u32, codec: Codec, audio: bool) -> windows::core::Result<Mp4> {
            started()?;
            // SAFETY: Media Foundation calls on objects this function owns; every out-pointer is a
            // local that lives through the call.
            unsafe {
                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 2)?;
                let attrs = attrs.ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005u32 as i32)))?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
                let url = HSTRING::from(path.as_os_str());
                let writer = MFCreateSinkWriterFromURL(&url, None::<&IMFByteStream>, &attrs)?;

                let subtype: GUID = match codec {
                    Codec::Hevc => MFVideoFormat_HEVC,
                    Codec::H264 => MFVideoFormat_H264,
                };
                let out = MFCreateMediaType()?;
                out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                out.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(codec, w, h, fps))?;
                out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                out.SetUINT64(&MF_MT_FRAME_SIZE, size64(w, h))?;
                out.SetUINT64(&MF_MT_FRAME_RATE, size64(fps, 1))?;
                out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, size64(1, 1))?;
                let video = writer.AddStream(&out)?;

                let input = MFCreateMediaType()?;
                input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
                input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                input.SetUINT64(&MF_MT_FRAME_SIZE, size64(w, h))?;
                input.SetUINT64(&MF_MT_FRAME_RATE, size64(fps, 1))?;
                input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, size64(1, 1))?;
                // Rows top to bottom (a positive stride), as the capture gives them.
                input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
                writer.SetInputMediaType(video, &input, None::<&IMFAttributes>)?;

                let audio = if audio {
                    let aac = MFCreateMediaType()?;
                    aac.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    aac.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
                    aac.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    aac.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                    aac.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24_000)?;
                    let stream = writer.AddStream(&aac)?;
                    let pcm = MFCreateMediaType()?;
                    pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
                    pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
                    pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                    pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
                    writer.SetInputMediaType(stream, &pcm, None::<&IMFAttributes>)?;
                    Some(stream)
                } else {
                    None
                };
                writer.BeginWriting()?;
                Ok(Mp4 { writer, video, audio, w, h, fps, pictures: 0, sound_bytes: 0, codec, written: 0 })
            }
        }

        fn sample(&self, len: usize, fill: impl FnOnce(&mut [u8]), time: i64, duration: i64) -> windows::core::Result<IMFSample> {
            // SAFETY: a buffer of exactly `len` bytes, locked while it's filled.
            unsafe {
                let len = len as u32;
                let buffer = MFCreateMemoryBuffer(len)?;
                let mut ptr: *mut u8 = std::ptr::null_mut();
                buffer.Lock(&mut ptr, None, None)?;
                fill(std::slice::from_raw_parts_mut(ptr, len as usize));
                buffer.Unlock()?;
                buffer.SetCurrentLength(len)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(time)?;
                sample.SetSampleDuration(duration)?;
                Ok(sample)
            }
        }

        /// One picture (BGRA rows `src_w` wide, at least `h` rows), the next in time.
        pub fn picture(&mut self, bgra: &[u8], src_w: u32) -> Result<(), String> {
            let (w, h) = (self.w as usize, self.h as usize);
            let src_stride = src_w as usize * 4;
            if src_w < self.w || bgra.len() < src_stride * h {
                return Err("picture smaller than the file".into());
            }
            let time = picture_time(self.pictures, self.fps);
            let duration = picture_time(self.pictures + 1, self.fps) - time;
            let sample = self
                .sample(
                    w * h * 4,
                    |out| {
                        for row in 0..h {
                            out[row * w * 4..(row + 1) * w * 4].copy_from_slice(&bgra[row * src_stride..row * src_stride + w * 4]);
                        }
                    },
                    time,
                    duration,
                )
                .map_err(|e| e.to_string())?;
            // SAFETY: writes a sample we made to our own writer.
            unsafe { self.writer.WriteSample(self.video, &sample) }.map_err(|e| e.to_string())?;
            self.pictures += 1;
            self.written += (bitrate(self.codec, self.w, self.h, self.fps) as u64 / 8) / self.fps.max(1) as u64;
            Ok(())
        }

        /// Sound (16-bit stereo 48 kHz), following on from the last.
        pub fn sound(&mut self, pcm: &[u8]) -> Result<(), String> {
            let Some(stream) = self.audio else { return Ok(()) };
            let pcm = &pcm[..pcm.len() / 4 * 4];
            if pcm.is_empty() {
                return Ok(());
            }
            let time = sound_time(self.sound_bytes);
            let duration = sound_time(self.sound_bytes + pcm.len() as u64) - time;
            let sample = self.sample(pcm.len(), |out| out.copy_from_slice(pcm), time, duration).map_err(|e| e.to_string())?;
            // SAFETY: as in `picture`.
            unsafe { self.writer.WriteSample(stream, &sample) }.map_err(|e| e.to_string())?;
            self.sound_bytes += pcm.len() as u64;
            self.written += 24_000 * pcm.len() as u64 / 192_000;
            Ok(())
        }

        /// About how many bytes the file has (for the bar's MB and the 900 MB split).
        pub fn bytes(&self) -> u64 {
            self.written
        }

        pub fn has_sound(&self) -> bool {
            self.audio.is_some()
        }

        /// Finish the file (it plays only once this has run).
        pub fn finish(self) -> Result<(), String> {
            // SAFETY: finalises our own writer.
            unsafe { self.writer.Finalize() }.map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_sizes_and_clocks() {
        assert_eq!(even(1919, 1025), (1918, 1024));
        assert_eq!(picture_time(30, 30), 10_000_000);
        assert_eq!(picture_time(1, 3), 3_333_333);
        assert_eq!(sound_time(192_000), 10_000_000);
        // 1080p at 30: H.265 below H.264; slow intel watches at the floor.
        assert!(bitrate(Codec::Hevc, 1920, 1080, 30) < bitrate(Codec::H264, 1920, 1080, 30));
        assert_eq!(bitrate(Codec::Hevc, 1920, 1080, 2), 1_500_000);
        assert_eq!(bitrate(Codec::H264, 3840, 2160, 60), 40_000_000);
        assert_eq!(Codec::from_name("h265"), Some(Codec::Hevc));
        assert_eq!(Codec::from_name("mjpeg"), None);
    }
}
