//! One client's picture for another PC: H.264 from the graphics card's encoder (Windows' Media
//! Foundation, as the recordings use), handed on piece by piece instead of into a file.

/// One encoded picture (H.264 as a stream: start codes, and on a key picture all a decoder needs).
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub key: bool,
    /// Microseconds since the first picture.
    pub at: u64,
    pub data: Vec<u8>,
}

/// Bits a second for watching live: a cable in the house has room, so more than a recording.
pub fn bitrate(w: u32, h: u32, fps: u32) -> u32 {
    (w as f64 * h as f64 * fps.max(1) as f64 * 0.13).clamp(3_000_000.0, 80_000_000.0) as u32
}

/// Whether an H.264 piece starts with (or has) a key picture.
pub fn has_key(data: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            if data[i + 3] & 0x1f == 5 {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

#[cfg(windows)]
pub use imp::Encoder;

#[cfg(windows)]
mod imp {
    use super::{bitrate, has_key, Packet};
    use std::sync::mpsc::{SyncSender, TrySendError};
    use std::sync::Mutex;
    use windows::core::{implement, GUID};
    use windows::Win32::Media::MediaFoundation::*;

    pub struct Encoder {
        writer: IMFSinkWriter,
        sink: IMFMediaSink,
        pub w: u32,
        pub h: u32,
        started: std::time::Instant,
        last: i64,
    }

    struct Out {
        to: SyncSender<Packet>,
        /// Something was lost: nothing makes sense until the next key picture.
        lost: bool,
    }

    #[implement(IMFSampleGrabberSinkCallback)]
    struct Grab {
        out: Mutex<Out>,
    }

    impl IMFClockStateSink_Impl for Grab_Impl {
        fn OnClockStart(&self, _: i64, _: i64) -> windows::core::Result<()> {
            Ok(())
        }
        fn OnClockStop(&self, _: i64) -> windows::core::Result<()> {
            Ok(())
        }
        fn OnClockPause(&self, _: i64) -> windows::core::Result<()> {
            Ok(())
        }
        fn OnClockRestart(&self, _: i64) -> windows::core::Result<()> {
            Ok(())
        }
        fn OnClockSetRate(&self, _: i64, _: f32) -> windows::core::Result<()> {
            Ok(())
        }
    }

    impl IMFSampleGrabberSinkCallback_Impl for Grab_Impl {
        fn OnSetPresentationClock(&self, _: windows::core::Ref<IMFPresentationClock>) -> windows::core::Result<()> {
            Ok(())
        }
        fn OnProcessSample(&self, _: *const GUID, _: u32, time: i64, _: i64, data: *const u8, size: u32) -> windows::core::Result<()> {
            if data.is_null() || size == 0 {
                return Ok(());
            }
            // SAFETY: Media Foundation gives `size` readable bytes for the length of this call.
            let data = unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec();
            let key = has_key(&data);
            let mut out = self.out.lock().unwrap();
            if out.lost && !key {
                return Ok(());
            }
            out.lost = matches!(out.to.try_send(Packet { key, at: (time.max(0) / 10) as u64, data }), Err(TrySendError::Full(_)));
            Ok(())
        }
        fn OnShutdown(&self) -> windows::core::Result<()> {
            Ok(())
        }
    }

    fn size64(a: u32, b: u32) -> u64 {
        ((a as u64) << 32) | b as u64
    }

    impl Encoder {
        pub fn new(w: u32, h: u32, fps: u32, to: SyncSender<Packet>) -> Result<Encoder, String> {
            let (w, h) = crate::mfrec::even(w, h);
            if w < 64 || h < 64 {
                return Err("picture too small".into());
            }
            Self::make(w, h, fps, to).map_err(|e| format!("the picture couldn't be encoded: {e}"))
        }

        fn make(w: u32, h: u32, fps: u32, to: SyncSender<Packet>) -> windows::core::Result<Encoder> {
            crate::mfrec::start_media_foundation()?;
            // SAFETY: Media Foundation calls on objects this function owns; every out-pointer is a
            // local that lives through the call.
            unsafe {
                let video = |subtype: &GUID| -> windows::core::Result<IMFMediaType> {
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                    t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                    t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                    t.SetUINT64(&MF_MT_FRAME_SIZE, size64(w, h))?;
                    t.SetUINT64(&MF_MT_FRAME_RATE, size64(fps, 1))?;
                    t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, size64(1, 1))?;
                    Ok(t)
                };
                let out = video(&MFVideoFormat_H264)?;
                out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(w, h, fps))?;
                out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
                let grab: IMFSampleGrabberSinkCallback = Grab { out: Mutex::new(Out { to, lost: false }) }.into();
                let activate = MFCreateSampleGrabberSinkActivate(&out, &grab)?;
                activate.SetUINT32(&MF_SAMPLEGRABBERSINK_IGNORE_CLOCK, 1)?;
                let sink: IMFMediaSink = activate.ActivateObject()?;

                let mut attrs: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut attrs, 3)?;
                let attrs = attrs.ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005u32 as i32)))?;
                attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
                attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
                attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
                let writer = MFCreateSinkWriterFromMediaSink(&sink, &attrs)?;

                let input = video(&MFVideoFormat_RGB32)?;
                input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
                let mut how: Option<IMFAttributes> = None;
                MFCreateAttributes(&mut how, 4)?;
                if let Some(how) = &how {
                    how.SetUINT32(&CODECAPI_AVLowLatencyMode, 1)?;
                    how.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
                    how.SetUINT32(&CODECAPI_AVEncMPVGOPSize, fps.max(1) * 2)?;
                }
                // An encoder that doesn't know one of these still works without them.
                if writer.SetInputMediaType(0, &input, how.as_ref()).is_err() {
                    writer.SetInputMediaType(0, &input, None::<&IMFAttributes>)?;
                }
                writer.BeginWriting()?;
                Ok(Encoder { writer, sink, w, h, started: std::time::Instant::now(), last: -1 })
            }
        }

        /// The picture as it is now (BGRA rows `src_w` wide, at least as high as the video).
        pub fn picture(&mut self, bgra: &[u8], src_w: u32) -> Result<(), String> {
            let (w, h) = (self.w as usize, self.h as usize);
            let stride = src_w as usize * 4;
            if src_w < self.w || bgra.len() < stride * h {
                return Err("the client got smaller".into());
            }
            let time = ((self.started.elapsed().as_nanos() / 100) as i64).max(self.last + 1);
            let duration = if self.last < 0 { 166_667 } else { time - self.last };
            self.last = time;
            (|| -> windows::core::Result<()> {
                // SAFETY: a buffer of exactly this size, locked while it's filled.
                unsafe {
                    let len = (w * h * 4) as u32;
                    let buffer = MFCreateMemoryBuffer(len)?;
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    buffer.Lock(&mut ptr, None, None)?;
                    let out = std::slice::from_raw_parts_mut(ptr, len as usize);
                    for row in 0..h {
                        out[row * w * 4..(row + 1) * w * 4].copy_from_slice(&bgra[row * stride..row * stride + w * 4]);
                    }
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(len)?;
                    let sample = MFCreateSample()?;
                    sample.AddBuffer(&buffer)?;
                    sample.SetSampleTime(time)?;
                    sample.SetSampleDuration(duration)?;
                    self.writer.WriteSample(0, &sample)
                }
            })()
            .map_err(|e| e.to_string())
        }
    }

    impl Drop for Encoder {
        fn drop(&mut self) {
            // SAFETY: ends our own writer and sink.
            unsafe {
                let _ = self.writer.Finalize();
                let _ = self.sink.Shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_pictures_are_recognised() {
        assert!(has_key(&[0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 1, 0, 0, 1, 0x65, 9]));
        assert!(!has_key(&[0, 0, 0, 1, 0x41, 9, 9, 9]));
        assert!(!has_key(&[]));
    }

    /// A moving picture goes in, H.264 a browser can decode comes out, starting with a key picture.
    #[cfg(windows)]
    #[test]
    fn pictures_come_out_as_h264() {
        let (to, from) = std::sync::mpsc::sync_channel(64);
        let (w, h) = (640u32, 360u32);
        let mut encoder = Encoder::new(w, h, 30, to).expect("an encoder");
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for n in 0..45u32 {
            for (i, p) in bgra.chunks_exact_mut(4).enumerate() {
                let x = (i as u32 % w + n * 4) % 255;
                // Redder below than above: upside down shows.
                p.copy_from_slice(&[x as u8, (n * 5) as u8, if (i as u32 / w) < h / 2 { 40 } else { 200 }, 255]);
            }
            encoder.picture(&bgra, w).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(33));
        }
        // Live: they're there before the end, not only once it's finished.
        let early: Vec<Packet> = from.try_iter().collect();
        drop(encoder);
        let all: Vec<Packet> = early.iter().cloned().chain(from.try_iter()).collect();
        println!("{} of {} pictures came out live", early.len(), all.len());
        assert!(early.len() >= 25, "only {} came out live of {}", early.len(), all.len());
        assert!(all[0].key, "starts with {:?}", &all[0].data[..all[0].data.len().min(40)]);
        // Parameter sets (7, 8) in front of the first picture.
        let kinds: Vec<u8> = all[0].data.windows(4).filter(|w| w[..3] == [0, 0, 1]).map(|w| w[3] & 0x1f).collect();
        assert!(kinds.contains(&7) && kinds.contains(&8) && kinds.contains(&5), "{kinds:?}");
        assert!(all.windows(2).all(|p| p[1].at > p[0].at));
        // For the page that shows it (tools/linkview-test.mjs, in Edge).
        if let Some(file) = std::env::var_os("LINK_OUT") {
            let mut out = Vec::new();
            for p in &all {
                let piece = crate::link::wrap(1, w, h, p);
                out.extend_from_slice(&(piece.len() as u32).to_le_bytes());
                out.extend_from_slice(&piece);
            }
            std::fs::write(file, out).unwrap();
        }
    }
}
