// https://github.com/astraw/vpx-encode
// https://github.com/astraw/env-libvpx-sys
// https://github.com/rust-av/vpx-rs/blob/master/src/decoder.rs
// https://github.com/chromium/chromium/blob/e7b24573bc2e06fed4749dd6b6abfce67f29052f/media/video/vpx_video_encoder.cc#L522

use hbb_common::anyhow::{anyhow, Context};
use hbb_common::log;
use hbb_common::message_proto::{Chroma, EncodedVideoFrame, EncodedVideoFrames, VideoFrame};
use hbb_common::ResultType;

use crate::codec::{self, base_bitrate, codec_thread_num, EncoderApi, Part};
use crate::{EncodeInput, EncodeYuvFormat, GoogleImage, Pixfmt, STRIDE_ALIGN};

use super::blocks::{self, Blocks};
use super::picture_memory::Held;
use super::vpx::{vp8e_enc_control_id::*, vpx_codec_err_t::*, *};
use crate::{generate_call_macro, generate_call_ptr_macro, Error, Result};
use hbb_common::bytes::Bytes;
use std::os::raw::{c_int, c_uint, c_void};
use std::time::{Duration, Instant};
use std::{ptr, slice};

generate_call_macro!(call_vpx, false);
generate_call_ptr_macro!(call_vpx_ptr);

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum VpxVideoCodecId {
    VP8,
    VP9,
}

impl Default for VpxVideoCodecId {
    fn default() -> VpxVideoCodecId {
        VpxVideoCodecId::VP9
    }
}

pub struct VpxEncoder {
    ctx: vpx_codec_ctx_t,
    width: usize,
    height: usize,
    #[cfg(target_os = "android")]
    android_scale: u16,
    id: VpxVideoCodecId,
    i444: bool,
    yuvfmt: EncodeYuvFormat,
    needs_keyframe: bool,
    effort: Effort,
    /// The settings for a screen that changes. A picture that rests is encoded with others.
    usual: vpx_codec_enc_cfg_t,
    is_usual: bool,
    /// Since when the viewers have got no picture, by the time stamps, because of the bitrate or the size.
    left_out_since: Option<i64>,
    was_too_large: bool,
    is_behind: bool,
    /// How many pictures the encoder has seen since the last key frame.
    since_key: usize,
    budget: Budget,
    /// How many usual pictures there were since the last part, while `is_usual` is not set.
    followers: u32,
    /// The quantizer of the last usual pictures, on average.
    ordinary: f64,
    blocks: Blocks,
}

/// How hard VP9 searches for what has only moved. With less effort a scrolled page takes about a third of the time, and a film costs
/// more bytes and is a little less sharp. So a computer that is too slow for the usual effort still shows a page move.
#[derive(Default)]
struct Effort {
    is_low: bool,
    /// How many pictures in a row were a reason to change that.
    reasons: u32,
}

impl Effort {
    /// Below 9, an area of one color becomes uneven without our patch 0015-vp9-flat-blocks.patch, and the libvpx of a distribution
    /// does not have that.
    const USUAL: c_int = if cfg!(feature = "linux-pkg-config") { Self::LOW } else { 7 };
    const LOW: c_int = 9;
    /// At 30 pictures a second each one has 33 ms, and its capture and conversion need some of that.
    const TOO_LONG: Duration = Duration::from_millis(22);
    /// With the usual effort it takes up to three times as long.
    const SHORT: Duration = Duration::from_millis(7);
    /// A turned page alone is no reason, it is over at once.
    const SOON: u32 = 3;
    const LATER: u32 = 90;

    /// The new speed for the encoder, if it has to change after a picture that took so long.
    fn after(&mut self, took: Duration) -> Option<c_int> {
        let (is_reason, enough) = match self.is_low {
            false => (took > Self::TOO_LONG, Self::SOON),
            true => (took < Self::SHORT, Self::LATER),
        };
        self.reasons = if is_reason { self.reasons + 1 } else { 0 };
        if self.reasons < enough {
            return None;
        }
        *self = Self { is_low: !self.is_low, reasons: 0 };
        Some(if self.is_low { Self::LOW } else { Self::USUAL })
    }
}

/// What the usual pictures have not used of their bitrate, counted as libvpx does it. It leaves pictures out if this is small. A part of a
/// resting picture is encoded with another bitrate, and on the way back libvpx fills it up to five seconds of the bitrate. A film
/// took twice as much then.
struct Budget {
    bits: f64,
    at: i64,
}

impl Budget {
    /// Time passes.
    fn earns(&mut self, usual: &vpx_codec_enc_cfg_t, ms: i64) {
        let most = f64::from(usual.rc_target_bitrate) * f64::from(usual.rc_buf_sz);
        self.bits = (self.bits + f64::from(usual.rc_target_bitrate) * (ms - self.at).max(0) as f64).min(most);
        self.at = ms;
    }

    /// The settings that take libvpx back to the usual bitrate with this budget, for one picture.
    fn returns(&self, usual: &vpx_codec_enc_cfg_t) -> vpx_codec_enc_cfg_t {
        let mut c = *usual;
        c.rc_buf_sz = (self.bits / f64::from(usual.rc_target_bitrate.max(1))).clamp(1.0, f64::from(usual.rc_buf_sz)) as _;
        c.rc_buf_optimal_sz = c.rc_buf_sz;
        c.rc_buf_initial_sz = c.rc_buf_sz;
        c
    }
}

struct Encoded {
    frame: VideoFrame,
    is_key: bool,
    bytes: usize,
}

/// After a part, so many usual pictures are no finer than those before it. Then libvpx knows again what they cost.
const FOLLOWERS: u32 = 10;
/// So long pictures may be left out.
const LEFT_OUT_MS: i64 = 1_000;
/// So many pictures before a regular key frame no part begins. The encoders do not count alike.
const KEY_FRAME_NEAR: usize = 10;

pub struct VpxDecoder {
    ctx: vpx_codec_ctx_t,
    memory: DecoderMemory,
}

/// What a decoder may allocate for its pictures.
enum DecoderMemory {
    /// VP8 allocates by itself, and all at once when a key frame has another size.
    Vp8(Held),
    /// VP9 asks us for each picture. It has this pointer until it is destroyed.
    Vp9(*mut FramePool),
}

/// The pictures of one VP9 decoder: those that later frames refer to, and those that are free again.
#[derive(Default)]
struct FramePool {
    buffers: Vec<FrameBuffer>,
    /// For those that come with the next frames. Otherwise another display could take their place, and this one would have to end
    /// again when it needs them.
    ahead: Held,
    /// Why the last request failed. libvpx passes on only that it did.
    missing: usize,
}

struct FrameBuffer {
    data: Vec<u8>,
    in_use: bool,
    _held: Held,
}

impl FramePool {
    /// The new picture and the three that it can refer to.
    const USUAL: usize = 4;

    fn take(&mut self, size: usize) -> Result<&mut FrameBuffer> {
        // Those of another size will not be used again.
        self.buffers.retain(|buffer| buffer.in_use || buffer.data.len() == size);
        let free = match self.buffers.iter().position(|buffer| !buffer.in_use) {
            Some(free) => free,
            None => {
                let mut held = Held::default();
                // For each picture libvpx also keeps the motion vectors, and for all together the modes of the blocks.
                let each = size.saturating_add(size / 4);
                let later = Self::USUAL.saturating_sub(self.buffers.len() + 1);
                self.ahead.resize(0)?;
                held.resize(each)?;
                self.ahead.resize(each.saturating_mul(later))?;
                let mut data = Vec::new();
                data.try_reserve_exact(size).map_err(|_| Error::NoMemory { missing: size })?;
                data.resize(size, 0);
                self.buffers.push(FrameBuffer { data, in_use: false, _held: held });
                self.buffers.len() - 1
            }
        };
        let buffer = &mut self.buffers[free];
        buffer.in_use = true;
        Ok(buffer)
    }

    unsafe extern "C" fn get(pool: *mut c_void, size: usize, to: *mut vpx_codec_frame_buffer_t) -> c_int {
        let pool = &mut *(pool as *mut FramePool);
        match pool.take(size) {
            Ok(buffer) => {
                (*to).data = buffer.data.as_mut_ptr();
                (*to).size = size;
                // Without our patch 0007, libvpx never releases a buffer that has none.
                (*to).priv_ = (*to).data as _;
                0
            }
            Err(error) => {
                if let Error::NoMemory { missing } = error {
                    pool.missing = missing;
                }
                -1
            }
        }
    }

    unsafe extern "C" fn release(pool: *mut c_void, from: *mut vpx_codec_frame_buffer_t) -> c_int {
        let pool = &mut *(pool as *mut FramePool);
        if let Some(buffer) = pool.buffers.iter_mut().find(|buffer| buffer.data.as_ptr() == (*from).data) {
            buffer.in_use = false;
        }
        0
    }
}

struct VpxImageLayout {
    w: usize,
    h: usize,
    stride: [usize; 4],
    u: usize,
    v: usize,
    len: usize,
}

impl EncoderApi for VpxEncoder {
    fn new(cfg: crate::codec::EncoderCfg, i444: bool) -> ResultType<Self>
    where
        Self: Sized,
    {
        match cfg {
            crate::codec::EncoderCfg::VPX(config) => {
                #[cfg(target_os = "android")]
                if !matches!(config.android_scale, 1 | 2) {
                    return Err(anyhow!("invalid Android screen scale"));
                }
                let layout = Self::yuv_layout(
                    config.width as _,
                    config.height as _,
                    i444,
                    STRIDE_ALIGN,
                )?;
                let i = match config.codec {
                    VpxVideoCodecId::VP8 => call_vpx_ptr!(vpx_codec_vp8_cx()),
                    VpxVideoCodecId::VP9 => call_vpx_ptr!(vpx_codec_vp9_cx()),
                };
                let mut c = std::mem::MaybeUninit::<vpx_codec_enc_cfg_t>::zeroed();
                call_vpx!(vpx_codec_enc_config_default(i, c.as_mut_ptr(), 0));
                // Only libvpx's defaults make this a valid value: `g_bit_depth` has no variant for zero.
                let mut c = unsafe { c.assume_init() };

                // https://www.webmproject.org/docs/encoder-parameters/
                // default: c.rc_min_quantizer = 0, c.rc_max_quantizer = 63
                // try rc_resize_allowed later

                c.g_w = config.width;
                c.g_h = config.height;
                c.g_timebase.num = 1;
                c.g_timebase.den = 1000; // Output timestamp precision
                c.g_lag_in_frames = 0;
                c.rc_undershoot_pct = 95;
                // When the data buffer falls below this percentage of fullness, a dropped frame is indicated. Set the threshold to zero (0) to disable this feature.
                // In dynamic scenes, low bitrate gets low fps while high bitrate gets high fps.
                c.rc_dropframe_thresh = 25;
                c.g_threads = match config.codec {
                    // Several threads of VP8 wait for each other without sleeping. On a busy computer that takes the very cores
                    // that the others need: 300 ms for a picture instead of 12.
                    VpxVideoCodecId::VP8 => 1,
                    VpxVideoCodecId::VP9 => {
                        codec_thread_num(config.width as usize * config.height as usize) as _
                    }
                };
                c.g_error_resilient = VPX_ERROR_RESILIENT_DEFAULT;
                // https://developers.google.com/media/vp9/bitrate-modes/
                // Constant Bitrate mode (CBR) is recommended for live streaming with VP9.
                c.rc_end_usage = vpx_rc_mode::VPX_CBR;
                if let Some(keyframe_interval) = config.keyframe_interval {
                    c.kf_min_dist = 0;
                    c.kf_max_dist = keyframe_interval as _;
                } else {
                    c.kf_mode = vpx_kf_mode::VPX_KF_DISABLED; // reduce bandwidth a lot
                }

                let (q_min, q_max) = Self::calc_q_values(config.quality);
                c.rc_min_quantizer = q_min;
                c.rc_max_quantizer = q_max;
                c.rc_target_bitrate = Self::bitrate(
                    config.width as _,
                    config.height as _,
                    config.quality,
                    #[cfg(target_os = "android")]
                    config.android_scale,
                );
                // https://chromium.googlesource.com/webm/libvpx/+/refs/heads/main/vp9/common/vp9_enums.h#29
                // https://chromium.googlesource.com/webm/libvpx/+/refs/heads/main/vp8/vp8_cx_iface.c#282
                c.g_profile = if i444 && config.codec == VpxVideoCodecId::VP9 {
                    1
                } else {
                    0
                };

                /*
                The VPX encoder supports two-pass encoding for rate control purposes.
                In two-pass encoding, the entire encoding process is performed twice.
                The first pass generates new control parameters for the second pass.

                This approach enables the best PSNR at the same bit rate.
                */

                let mut ctx = Default::default();
                call_vpx!(vpx_codec_enc_init_ver(
                    &mut ctx,
                    i,
                    &c,
                    0,
                    VPX_ENCODER_ABI_VERSION as _
                ));

                if config.codec == VpxVideoCodecId::VP9 {
                    // set encoder internal speed settings
                    // in ffmpeg, it is --speed option
                    /*
                    set to 0 or a positive value 1-16, the codec will try to adapt its
                    complexity depending on the time it spends encoding. Increasing this
                    number will make the speed go up and the quality go down.
                    Negative values mean strict enforcement of this
                    while positive values are adaptive
                    */
                    /* https://developers.google.com/media/vp9/live-encoding
                    Speed 5 to 8 should be used for live / real-time encoding.
                    Lower numbers (5 or 6) are higher quality but require more CPU power.
                    Higher numbers (7 or 8) will be lower quality but more manageable for lower latency
                    use cases and also for lower CPU power devices such as mobile.
                    */
                    call_vpx!(vpx_codec_control_(&mut ctx, VP8E_SET_CPUUSED as _, Effort::USUAL,));
                    // Text that scrolls is searched for farther away. Without this, nearly each step of a wheel costs a whole
                    // page, and most of them do not fit into the bitrate.
                    call_vpx!(vpx_codec_control_(
                        &mut ctx,
                        VP9E_SET_TUNE_CONTENT as _,
                        vp9e_tune_content::VP9E_CONTENT_SCREEN as c_int
                    ));
                    // Otherwise it takes the lowest quality for a picture that is new as a whole.
                    call_vpx!(vpx_codec_control_(&mut ctx, VP9E_SET_DISABLE_OVERSHOOT_MAXQ_CBR as _, 1 as c_int,));
                    // set row level multi-threading
                    /*
                    as some people in comments and below have already commented,
                    more recent versions of libvpx support -row-mt 1 to enable tile row
                    multi-threading. This can increase the number of tiles by up to 4x in VP9
                    (since the max number of tile rows is 4, regardless of video height).
                    To enable this, use -tile-rows N where N is the number of tile rows in
                    log2 units (so -tile-rows 1 means 2 tile rows and -tile-rows 2 means 4 tile
                    rows). The total number of active threads will then be equal to
                    $tile_rows * $tile_columns
                    */
                    call_vpx!(vpx_codec_control_(
                        &mut ctx,
                        VP9E_SET_ROW_MT as _,
                        1 as c_int
                    ));

                    call_vpx!(vpx_codec_control_(
                        &mut ctx,
                        VP9E_SET_TILE_COLUMNS as _,
                        4 as c_int
                    ));
                } else if config.codec == VpxVideoCodecId::VP8 {
                    // https://github.com/webmproject/libvpx/blob/972149cafeb71d6f08df89e91a0130d6a38c4b15/vpx/vp8cx.h#L172
                    // https://groups.google.com/a/webmproject.org/g/webm-discuss/c/DJhSrmfQ61M
                    call_vpx!(vpx_codec_control_(&mut ctx, VP8E_SET_CPUUSED as _, 12,));
                }

                Ok(Self {
                    ctx,
                    width: config.width as _,
                    height: config.height as _,
                    #[cfg(target_os = "android")]
                    android_scale: config.android_scale,
                    id: config.codec,
                    i444,
                    yuvfmt: EncodeYuvFormat {
                        pixfmt: if i444 { Pixfmt::I444 } else { Pixfmt::I420 },
                        w: config.width as _,
                        h: config.height as _,
                        stride: [layout.stride[0], layout.stride[1], layout.stride[2]],
                        u: layout.u,
                        v: layout.v,
                        buffer_len: layout.len,
                    },
                    needs_keyframe: false,
                    effort: Effort::default(),
                    usual: c,
                    is_usual: true,
                    left_out_since: None,
                    was_too_large: false,
                    is_behind: false,
                    since_key: 0,
                    budget: Budget { bits: f64::from(c.rc_target_bitrate * c.rc_buf_initial_sz), at: 0 },
                    followers: 0,
                    ordinary: 0.0,
                    blocks: Blocks::new(config.width as _, config.height as _),
                })
            }
            _ => Err(anyhow!("encoder type mismatch")),
        }
    }

    fn encode_to_message(&mut self, input: EncodeInput, ms: i64) -> ResultType<Option<VideoFrame>> {
        let picture = input.yuv()?;
        // After something very large, the encoder would leave out every picture until that is paid for, which can take many seconds.
        let is_overdue = self.left_out_since.map_or(false, |since| ms >= since + LEFT_OUT_MS);
        match input {
            EncodeInput::Resting(_, part) => self.encode_resting(picture, ms, part),
            _ if is_overdue || self.was_too_large => self.encode_whole(picture, ms),
            _ => self.encode_usual(picture, ms),
        }
    }

    fn is_unfinished(&self, part: &Part, ms: i64) -> bool {
        // A film that needs the whole bitrate loses three of four pictures once the budget is low, and a part would keep it there.
        let has_room = part.is_still || self.budget.bits >= f64::from(self.usual.rc_target_bitrate) * f64::from(self.usual.rc_buf_optimal_sz) / 2.0;
        match self.left_out_since {
            Some(_) => part.is_still || self.was_too_large,
            None => has_room && self.blocks.is_coarse(Self::finest(part.quality), ms),
        }
    }

    fn is_behind(&self) -> bool {
        self.is_behind
    }

    fn force_key_frame(&mut self) -> bool {
        self.needs_keyframe = true;
        true
    }

    fn yuvfmt(&self) -> crate::EncodeYuvFormat {
        self.yuvfmt
    }

    fn set_quality(&mut self, ratio: f32) -> ResultType<()> {
        let mut c = self.usual;
        let (q_min, q_max) = Self::calc_q_values(ratio);
        c.rc_min_quantizer = q_min;
        c.rc_max_quantizer = q_max;
        c.rc_target_bitrate = Self::bitrate(
            self.width as _,
            self.height as _,
            ratio,
            #[cfg(target_os = "android")]
            self.android_scale,
        );
        let (before, after) = (f64::from(self.usual.rc_target_bitrate), f64::from(c.rc_target_bitrate));
        if self.id == VpxVideoCodecId::VP9 && (after / 3.0 > before / 2.0 || after < before / 2.0) {
            self.budget.bits = after * f64::from(c.rc_buf_optimal_sz);
        }
        // After a part, the next usual picture sets it.
        if self.is_usual {
            self.configure(&c)?;
        }
        self.usual = c;
        Ok(())
    }

    fn bitrate(&self) -> u32 {
        self.usual.rc_target_bitrate
    }

    fn support_changing_quality(&self) -> bool {
        true
    }
}

impl VpxEncoder {
    /// With the bitrate and the quality of a screen that changes. This is the only place where a part ends.
    fn encode_usual(&mut self, picture: &[u8], ms: i64) -> ResultType<Option<VideoFrame>> {
        let usual = self.usual;
        self.budget.earns(&usual, ms);
        if !self.is_usual {
            // From the part libvpx has learned that a fine picture costs little. The next ones would be far too fine and too large, and
            // many after them left out.
            let mut c = usual;
            c.rc_min_quantizer = c.rc_min_quantizer.max((self.ordinary - 1.0).max(0.0) as _).min(c.rc_max_quantizer);
            match self.followers {
                0 => {
                    self.set_active(None)?;
                    self.configure(&self.budget.returns(&c))?;
                }
                1 => self.configure(&c)?,
                _ => {}
            }
        }
        let begun = Instant::now();
        let encoded = self.encode_frame(picture, ms)?;
        if !self.is_usual {
            self.followers += 1;
            if self.followers >= FOLLOWERS {
                self.configure(&usual)?;
                self.is_usual = true;
            }
        }
        let Some(encoded) = encoded else {
            self.left_out_since.get_or_insert(ms);
            return Ok(None);
        };
        self.budget.bits -= encoded.bytes as f64 * 8.0;
        // One that is left out takes no time.
        if self.id == VpxVideoCodecId::VP9 && Effort::USUAL != Effort::LOW {
            if let Some(speed) = self.effort.after(begun.elapsed()) {
                log::info!("VP9 encodes with speed {speed} from now on");
                call_vpx!(vpx_codec_control_(&mut self.ctx, VP8E_SET_CPUUSED as _, speed,));
            }
        }
        let mut quantizer: c_int = 0;
        call_vpx!(vpx_codec_control_(&mut self.ctx, VP8E_GET_LAST_QUANTIZER_64 as _, &mut quantizer,));
        self.ordinary = if self.ordinary == 0.0 { quantizer.into() } else { self.ordinary * 0.9 + f64::from(quantizer) * 0.1 };
        Ok(Some(self.sent_whole(encoded, picture, quantizer as _, ms)))
    }

    /// The quantizer of what rests. Zero would be without any loss, and that can be larger than a viewer takes.
    fn finest(quality: f32) -> u8 {
        Self::calc_q_values(quality).0.max(4) as _
    }

    fn encode_resting(&mut self, picture: &[u8], ms: i64, part: Part) -> ResultType<Option<VideoFrame>> {
        // A part of a picture that the viewers have not seen would be a mix of two.
        if self.left_out_since.is_some() {
            return self.encode_whole(picture, ms);
        }
        let contents = self.blocks.contents(picture, &self.yuvfmt);
        let changed = self.blocks.changed(&contents);
        let finest = Self::finest(part.quality);
        let chosen = self.blocks.part(finest, part.bytes, &changed, ms);
        // A key frame has the whole picture, and it would be as fine as the part.
        let is_key_near = self.needs_keyframe
            || self.usual.kf_mode != vpx_kf_mode::VPX_KF_DISABLED && self.since_key + KEY_FRAME_NEAR >= self.usual.kf_max_dist as usize;
        let chosen = match chosen {
            Some(chosen) if !is_key_near => chosen,
            None if changed.is_empty() && !is_key_near => return Ok(None),
            _ => return self.encode_usual(picture, ms),
        };
        let Some(encoded) = self.encode_at_once(picture, ms, finest.into(), Some(&chosen))? else {
            return Ok(None);
        };
        self.blocks.sent_part(&chosen, &contents, finest, encoded.bytes, ms);
        self.is_behind = chosen.is_behind;
        Ok(Some(encoded.frame))
    }

    /// As coarse as it can be, but now.
    fn encode_whole(&mut self, picture: &[u8], ms: i64) -> ResultType<Option<VideoFrame>> {
        let coarsest = if self.was_too_large { 63 } else { self.usual.rc_max_quantizer };
        let encoded = self.encode_at_once(picture, ms, coarsest, None)?;
        // The debts are forgotten, or the next ones would be left out as well.
        self.budget.bits = f64::from(self.usual.rc_target_bitrate) * f64::from(self.usual.rc_buf_optimal_sz);
        Ok(encoded.map(|encoded| self.sent_whole(encoded, picture, coarsest as _, ms)))
    }

    fn sent_whole(&mut self, encoded: Encoded, picture: &[u8], quantizer: u8, ms: i64) -> VideoFrame {
        self.left_out_since = None;
        self.was_too_large = false;
        self.is_behind = false;
        let contents = self.blocks.contents(picture, &self.yuvfmt);
        self.blocks.sent(contents, quantizer, encoded.is_key, ms);
        encoded.frame
    }

    /// The bitrate has no say in this.
    fn encode_at_once(&mut self, picture: &[u8], ms: i64, quantizer: c_uint, part: Option<&blocks::Part>) -> ResultType<Option<Encoded>> {
        let mut c = self.usual;
        c.rc_min_quantizer = quantizer;
        c.rc_max_quantizer = quantizer;
        // With the usual bitrate, letters that are typed afterwards would be left out until this is paid for. A higher number than this
        // does not fit into those of libvpx.
        c.rc_dropframe_thresh = 0;
        c.rc_target_bitrate = c.rc_target_bitrate.max(200_000);
        self.is_usual = false;
        self.followers = 0;
        self.set_active(part)?;
        self.configure(&c)?;
        self.encode_frame(picture, ms)
    }

    fn encode_frame(&mut self, picture: &[u8], ms: i64) -> ResultType<Option<Encoded>> {
        self.since_key += 1;
        let frames = self
            .encode(ms, picture, STRIDE_ALIGN)
            .with_context(|| "Failed to encode")
            .and_then(Self::collect_frames);
        let frames = match frames {
            Ok(frames) => frames,
            Err(error) => {
                // Native references advanced without delivering their packet. No part goes before the key frame.
                self.needs_keyframe = true;
                return Err(error);
            }
        };
        let bytes = frames.iter().map(|frame| frame.data.len()).sum();
        if bytes > codec::MAX_NATIVE_VIDEO_BATCH_BYTES {
            log::warn!("A picture is too large for the viewers, and a coarser one replaces it");
            self.needs_keyframe = true;
            self.was_too_large = true;
            self.left_out_since.get_or_insert(ms);
            return Ok(None);
        }
        let is_key = frames.iter().any(|frame| frame.key);
        if is_key {
            self.since_key = 0;
        }
        Ok((!frames.is_empty()).then(|| Encoded { frame: VpxEncoder::create_video_frame(self.id, frames), is_key, bytes }))
    }

    /// Only this part is encoded, and the rest of the picture stays as it is.
    fn set_active(&mut self, part: Option<&blocks::Part>) -> ResultType<()> {
        let (mut map, rows, columns) = match part {
            Some(part) => part.map(self.width, self.height),
            None => (Vec::new(), self.height.div_ceil(16), self.width.div_ceil(16)),
        };
        let mut active = vpx_active_map_t {
            active_map: if map.is_empty() { ptr::null_mut() } else { map.as_mut_ptr() },
            rows: rows as _,
            cols: columns as _,
        };
        // libvpx copies the map.
        call_vpx!(vpx_codec_control_(&mut self.ctx, VP8E_SET_ACTIVEMAP as _, &mut active,));
        Ok(())
    }

    /// Changes a running encoder, but never its size: a VP9 encoder that grows writes outside of its memory
    /// (docs/NATIVE-CODEC-WATCH.md). Another size needs a new encoder.
    fn configure(&mut self, config: &vpx_codec_enc_cfg_t) -> ResultType<()> {
        if (config.g_w as usize, config.g_h as usize) != (self.width, self.height) {
            return Err(anyhow!("a running encoder cannot change its size from {}x{} to {}x{}", self.width, self.height, config.g_w, config.g_h));
        }
        call_vpx!(vpx_codec_enc_config_set(&mut self.ctx, config));
        Ok(())
    }

    pub fn encode<'a>(&'a mut self, pts: i64, data: &[u8], stride_align: usize) -> Result<EncodeFrames<'a>> {
        let layout = Self::yuv_layout(self.width, self.height, self.i444, stride_align)?;
        if data.len() < layout.len {
            return Err(Error::FailedCall(format!(
                "VPX input buffer too short: {} < {}",
                data.len(),
                layout.len,
            )));
        }
        let fmt = if self.i444 {
            vpx_img_fmt::VPX_IMG_FMT_I444
        } else {
            vpx_img_fmt::VPX_IMG_FMT_I420
        };

        let mut image = Default::default();
        call_vpx_ptr!(vpx_img_wrap(
            &mut image,
            fmt,
            layout.w as _,
            layout.h as _,
            stride_align as _,
            data.as_ptr() as _,
        ));
        call_vpx!(vpx_img_set_rect(
            &mut image,
            0,
            0,
            self.width as _,
            self.height as _,
        ));

        call_vpx!(vpx_codec_encode(
            &mut self.ctx,
            &image,
            pts as _,
            1, // Duration
            if self.needs_keyframe { VPX_EFLAG_FORCE_KF as _ } else { 0 },
            VPX_DL_REALTIME as _,
        ));

        Ok(EncodeFrames {
            ctx: &mut self.ctx,
            needs_keyframe: &mut self.needs_keyframe,
            iter: ptr::null(),
        })
    }

    /// Notify the encoder to return any pending packets
    pub fn flush<'a>(&'a mut self) -> Result<EncodeFrames<'a>> {
        call_vpx!(vpx_codec_encode(
            &mut self.ctx,
            ptr::null(),
            -1, // PTS
            1,  // Duration
            0,  // Flags
            VPX_DL_REALTIME as _,
        ));

        Ok(EncodeFrames {
            ctx: &mut self.ctx,
            needs_keyframe: &mut self.needs_keyframe,
            iter: ptr::null(),
        })
    }

    #[inline]
    pub fn create_video_frame(
        codec_id: VpxVideoCodecId,
        frames: Vec<EncodedVideoFrame>,
    ) -> VideoFrame {
        let mut vf = VideoFrame::new();
        let vpxs = EncodedVideoFrames {
            frames: frames.into(),
            ..Default::default()
        };
        match codec_id {
            VpxVideoCodecId::VP8 => vf.set_vp8s(vpxs),
            VpxVideoCodecId::VP9 => vf.set_vp9s(vpxs),
        }
        vf
    }

    #[inline]
    fn collect_frames(encoded: EncodeFrames<'_>) -> ResultType<Vec<EncodedVideoFrame>> {
        let mut frames = Vec::new();
        for frame in encoded {
            let mut data = Vec::new();
            data.try_reserve_exact(frame.data.len())?;
            data.extend_from_slice(frame.data);
            frames.try_reserve(1)?;
            frames.push(EncodedVideoFrame {
                data: Bytes::from(data),
                key: frame.key,
                pts: frame.pts,
                ..Default::default()
            });
        }
        Ok(frames)
    }

    fn bitrate(
        width: u32,
        height: u32,
        ratio: f32,
        #[cfg(target_os = "android")] android_scale: u16,
    ) -> u32 {
        let bitrate = base_bitrate(width, height);
        #[cfg(target_os = "android")]
        let bitrate = bitrate.saturating_mul(u32::from(android_scale).pow(2));
        let bitrate = bitrate as f32;
        ((bitrate * ratio) as u32).max(1)
    }

    #[inline]
    fn calc_q_values(ratio: f32) -> (u32, u32) {
        let b = (ratio * 100.0) as u32;
        let b = std::cmp::min(b, 200);
        let q_min1 = 36;
        let q_min2 = 0;
        let q_max1 = 56;
        let q_max2 = 37;

        let t = b as f32 / 200.0;

        let mut q_min: u32 = ((1.0 - t) * q_min1 as f32 + t * q_min2 as f32).round() as u32;
        let mut q_max = ((1.0 - t) * q_max1 as f32 + t * q_max2 as f32).round() as u32;

        q_min = q_min.clamp(q_min2, q_min1);
        q_max = q_max.clamp(q_max2, q_max1);

        (q_min, q_max)
    }

    fn yuv_layout(
        width: usize,
        height: usize,
        i444: bool,
        stride_align: usize,
    ) -> Result<VpxImageLayout> {
        let invalid = || Error::FailedCall("invalid VPX input layout".to_string());
        // Match libvpx's image limits before narrowing any argument for the FFI.
        let align = stride_align.max(1);
        if width == 0
            || height == 0
            || width > 0x08000000
            || height > 0x08000000
            || align > 65536
            || !align.is_power_of_two()
        {
            return Err(invalid());
        }
        let shift = usize::from(!i444);
        // I420 needs complete chroma samples even for an odd display rectangle.
        let w = width.checked_add(shift).ok_or_else(invalid)? & !shift;
        let h = height.checked_add(shift).ok_or_else(invalid)? & !shift;
        let stride = w.checked_add(align - 1).ok_or_else(invalid)? & !(align - 1);
        let chroma_stride = stride >> shift;
        let u = stride.checked_mul(h).ok_or_else(invalid)?;
        let chroma_bytes = chroma_stride.checked_mul(h >> shift).ok_or_else(invalid)?;
        let v = u.checked_add(chroma_bytes).ok_or_else(invalid)?;
        let required = v
            .checked_add(chroma_bytes)
            .filter(|size| *size <= isize::MAX as usize)
            .ok_or_else(invalid)?;
        Ok(VpxImageLayout {
            w,
            h,
            stride: [stride, chroma_stride, chroma_stride, stride],
            u,
            v,
            len: required,
        })
    }
}

impl Drop for VpxEncoder {
    fn drop(&mut self) {
        unsafe {
            let result = vpx_codec_destroy(&mut self.ctx);
            if result != VPX_CODEC_OK {
                panic!("failed to destroy vpx codec");
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EncodeFrame<'a> {
    /// Compressed data.
    pub data: &'a [u8],
    /// Whether the frame is a keyframe.
    pub key: bool,
    /// Presentation timestamp (in timebase units).
    pub pts: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct VpxEncoderConfig {
    /// The width (in pixels).
    pub width: c_uint,
    /// The height (in pixels).
    pub height: c_uint,
    /// The exact captured Android display scale used to derive the encoded dimensions.
    #[cfg(target_os = "android")]
    pub android_scale: u16,
    /// The bitrate ratio
    pub quality: f32,
    /// The codec
    pub codec: VpxVideoCodecId,
    /// keyframe interval
    pub keyframe_interval: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct VpxDecoderConfig {
    pub codec: VpxVideoCodecId,
}

pub struct EncodeFrames<'a> {
    ctx: &'a mut vpx_codec_ctx_t,
    needs_keyframe: &'a mut bool,
    iter: vpx_codec_iter_t,
}

impl<'a> Iterator for EncodeFrames<'a> {
    type Item = EncodeFrame<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            unsafe {
                let pkt = vpx_codec_get_cx_data(self.ctx, &mut self.iter);
                if pkt.is_null() {
                    return None;
                } else if (*pkt).kind == vpx_codec_cx_pkt_kind::VPX_CODEC_CX_FRAME_PKT {
                    let f = &(*pkt).data.frame;
                    let key = (f.flags & VPX_FRAME_IS_KEY) != 0;
                    if *self.needs_keyframe && !key {
                        continue;
                    }
                    if key {
                        *self.needs_keyframe = false;
                    }
                    return Some(Self::Item {
                        data: slice::from_raw_parts(f.buf as _, f.sz as _),
                        key,
                        pts: f.pts,
                    });
                } else {
                    // Ignore the packet.
                }
            }
        }
    }
}

impl VpxDecoder {
    /// Create a new decoder
    ///
    /// # Errors
    ///
    /// The function may fail if the underlying libvpx does not provide
    /// the VP9 decoder.
    pub fn new(config: VpxDecoderConfig) -> Result<Self> {
        // This is sound because `vpx_codec_ctx` is a repr(C) struct without any field that can
        // cause UB if uninitialized.
        let i = match config.codec {
            VpxVideoCodecId::VP8 => call_vpx_ptr!(vpx_codec_vp8_dx()),
            VpxVideoCodecId::VP9 => call_vpx_ptr!(vpx_codec_vp9_dx()),
        };
        let mut ctx = Default::default();
        let cfg = vpx_codec_dec_cfg_t {
            threads: match config.codec {
                // The encoder writes VP8 in one part, and libvpx decodes one part in one thread.
                VpxVideoCodecId::VP8 => 1,
                // The size is not known yet. A small picture has fewer tiles, and the threads without one sleep.
                VpxVideoCodecId::VP9 => codec_thread_num(usize::MAX) as _,
            },
            w: 0,
            h: 0,
        };
        /*
        unsafe {
            println!("{}", vpx_codec_get_caps(i));
        }
        */
        call_vpx!(vpx_codec_dec_init_ver(
            &mut ctx,
            i,
            &cfg,
            0,
            VPX_DECODER_ABI_VERSION as _,
        ));
        let mut decoder = Self { ctx, memory: DecoderMemory::Vp8(Held::default()) };
        if config.codec == VpxVideoCodecId::VP9 {
            let pool = Box::into_raw(Box::<FramePool>::default());
            decoder.memory = DecoderMemory::Vp9(pool);
            call_vpx!(vpx_codec_set_frame_buffer_functions(
                &mut decoder.ctx,
                Some(FramePool::get),
                Some(FramePool::release),
                pool as _,
            ));
        }
        Ok(decoder)
    }

    /// Makes room for the pictures of a VP8 decoder before it allocates them.
    fn hold_vp8(&mut self, data: &[u8]) -> Result<()> {
        if let DecoderMemory::Vp8(held) = &mut self.memory {
            let size = std::mem::size_of::<vpx_codec_stream_info_t>();
            let mut info = vpx_codec_stream_info_t { sz: size as _, w: 0, h: 0, is_kf: 0 };
            // A failure means that this packet has no size. The decoder judges it.
            unsafe { vpx_codec_peek_stream_info(vpx_codec_vp8_dx(), data.as_ptr(), data.len() as _, &mut info) };
            let pixels = info.w as usize * info.h as usize;
            // libvpx refuses a larger one.
            if info.is_kf != 0 && (1..=super::MAX_NATIVE_VIDEO_DECODED_BYTES / 4).contains(&pixels) {
                // Four pictures of one and a half bytes per pixel, their borders, and the modes of the blocks.
                held.resize(pixels * 8)?;
            }
        }
        Ok(())
    }

    /// Feed compressed data to the decoder and borrow its last displayed image.
    ///
    /// The `data` slice is sent to the decoder
    ///
    /// It matches a call to `vpx_codec_decode`.
    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Image<'_>>> {
        self.hold_vp8(data)?;
        let result = unsafe {
            vpx_codec_decode(&mut self.ctx, data.as_ptr(), data.len() as _, ptr::null_mut(), 0)
        };
        match result {
            VPX_CODEC_OK => self.last_image(),
            // The pinned libvpx reports nothing else with this code.
            VPX_CODEC_UNSUP_FEATURE => Err(Error::FrameTooLarge),
            VPX_CODEC_MEM_ERROR => {
                let missing = match self.memory {
                    DecoderMemory::Vp8(_) => 0,
                    DecoderMemory::Vp9(pool) => unsafe { std::mem::take(&mut (*pool).missing) },
                };
                // Without a request of ours, the system itself has none left.
                Err(Error::NoMemory { missing: missing.max(1) })
            }
            error => Err(Error::FailedCall(format!("vpx_codec_decode: {error:?}"))),
        }
    }

    /// Notify the decoder to return any pending frame
    pub fn flush(&mut self) -> Result<Option<Image<'_>>> {
        call_vpx!(vpx_codec_decode(
            &mut self.ctx,
            ptr::null(),
            0,
            ptr::null_mut(),
            0
        ));
        self.last_image()
    }

    fn last_image(&mut self) -> Result<Option<Image<'_>>> {
        let mut iter = ptr::null();
        let mut last = ptr::null_mut();
        loop {
            let image = unsafe { vpx_codec_get_frame(&mut self.ctx, &mut iter) };
            if image.is_null() {
                break;
            }
            last = image;
        }
        // libvpx owns the image until the next decode call. Borrowing the decoder
        // keeps that call, and decoder destruction, after the image's final use.
        unsafe { last.as_ref() }.map(Image::new).transpose()
    }
}

impl Drop for VpxDecoder {
    fn drop(&mut self) {
        unsafe {
            let result = vpx_codec_destroy(&mut self.ctx);
            if result != VPX_CODEC_OK {
                panic!("failed to destroy vpx codec");
            }
            if let DecoderMemory::Vp9(pool) = self.memory {
                drop(Box::from_raw(pool));
            }
        }
    }
}

pub struct Image<'a> {
    inner: &'a vpx_image_t,
    chroma: Chroma,
}

impl<'a> Image<'a> {
    fn new(inner: &'a vpx_image_t) -> Result<Self> {
        let chroma = match (inner.fmt, inner.bit_depth) {
            (vpx_img_fmt::VPX_IMG_FMT_I420, 8) => Chroma::I420,
            (vpx_img_fmt::VPX_IMG_FMT_I444, 8) => Chroma::I444,
            _ => return Err(Error::UnsupportedImage {
                format: inner.fmt as u32,
                bit_depth: inner.bit_depth,
            }),
        };
        Ok(Self { inner, chroma })
    }

    #[inline]
    pub fn format(&self) -> vpx_img_fmt_t {
        self.inner().fmt
    }

    #[inline]
    pub fn inner(&self) -> &vpx_image_t {
        self.inner
    }
}

impl GoogleImage for Image<'_> {
    #[inline]
    fn width(&self) -> usize {
        self.inner().d_w as _
    }

    #[inline]
    fn height(&self) -> usize {
        self.inner().d_h as _
    }

    #[inline]
    fn stride(&self) -> [i32; 4] {
        self.inner().stride
    }

    #[inline]
    fn planes(&self) -> [*mut u8; 4] {
        self.inner().planes
    }

    fn chroma(&self) -> Chroma {
        self.chroma
    }
}

unsafe impl Send for vpx_codec_ctx_t {}

#[cfg(all(test, target_os = "linux"))]
#[path = "encoded_video_tests.rs"]
mod encoded_video_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn encoder(codec: VpxVideoCodecId, i444: bool, width: u32, height: u32) -> VpxEncoder {
        VpxEncoder::new(
            crate::codec::EncoderCfg::VPX(VpxEncoderConfig {
                width,
                height,
                #[cfg(target_os = "android")]
                android_scale: 1,
                quality: 1.0,
                codec,
                keyframe_interval: Some(1),
            }),
            i444,
        )
        .unwrap()
    }

    fn roundtrip(encoder: &mut VpxEncoder, data: &[u8], alignment: usize) {
        let mut packets: Vec<Vec<u8>> = encoder
            .encode(1, data, alignment)
            .unwrap()
            .map(|frame| frame.data.to_vec())
            .collect();
        packets.extend(encoder.flush().unwrap().map(|frame| frame.data.to_vec()));
        assert!(!packets.is_empty());
        let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec: encoder.id }).unwrap();
        let mut decoded = 0;
        for packet in packets {
            if let Some(image) = decoder.decode(&packet).unwrap() {
                assert_eq!((image.width(), image.height()), (encoder.width, encoder.height));
                assert_eq!(image.chroma(), if encoder.i444 { Chroma::I444 } else { Chroma::I420 });
                decoded += 1;
            }
        }
        assert!(decoded > 0);
    }

    #[test]
    fn large_geometry_bitrate_and_native_rejection_do_not_panic() {
        let mut failures = 0;
        let mut panics = 0;
        let mut calculations = 0;
        for (width, height, expected) in [
            (0, 1080, 0), (640, 480, 400), (1920, 1080, 2073),
            (3840, 2160, 5000), (7680, 4320, 12000),
        ] {
            let actual = base_bitrate(width, height);
            failures += usize::from(actual != expected);
            calculations += 1;
            println!("VIDEO_VPX_BITRATE_CASE=preset width={width} height={height} actual={actual} expected={expected}");
        }
        for (width, height) in [
            (65536u32, 65536u32), (65537, 65537),
            (131072, 65536), (u32::MAX, u32::MAX),
        ] {
            // Above the largest preset, compare with an independent integer calculation.
            let denominator = 7680u128 * 4320;
            let expected = ((u128::from(width) * u128::from(height) * 12000
                + denominator / 2) / denominator).min(u128::from(u32::MAX)) as u32;
            let actual = std::panic::catch_unwind(|| base_bitrate(width, height));
            let correct = actual.as_ref().is_ok_and(|value| value.abs_diff(expected) <= 1);
            panics += usize::from(actual.is_err());
            failures += usize::from(!correct);
            calculations += 1;
            println!("VIDEO_VPX_BITRATE_CASE=large width={width} height={height} actual={:?} expected={expected} correct={correct}", actual.ok());
        }
        let mut native_refusals = 0;
        let mut retries = 0;
        for (codec, i444) in [
            (VpxVideoCodecId::VP8, false),
            (VpxVideoCodecId::VP9, false),
            (VpxVideoCodecId::VP9, true),
        ] {
            // Both rectangles exceed libvpx's limits; no giant image is allocated.
            for (width, height) in [(65537, 65537), (131072, 65536)] {
                let result = std::panic::catch_unwind(|| VpxEncoder::new(
                    crate::codec::EncoderCfg::VPX(VpxEncoderConfig {
                        width, height,
                        #[cfg(target_os = "android")]
                        android_scale: 1,
                        quality: 1.0, codec, keyframe_interval: Some(1),
                    }), i444,
                ));
                let refused = result.as_ref().is_ok_and(|value| value.is_err());
                let panicked = result.is_err();
                panics += usize::from(panicked);
                failures += usize::from(!refused);
                native_refusals += usize::from(refused);
                let mut valid = encoder(codec, i444, 32, 32);
                let data = vec![128; if i444 { 64 * 32 * 3 } else { 64 * 32 * 3 / 2 }];
                roundtrip(&mut valid, &data, 64);
                retries += 1;
                println!("VIDEO_VPX_BITRATE_CASE=native codec={codec:?} i444={i444} width={width} height={height} panicked={panicked} refused={refused} retry=true");
            }
        }
        println!("VIDEO_VPX_BITRATE_NATIVE=complete calculations={calculations} panics={panics} native_refusals={native_refusals} retries={retries} failures={failures}");
        assert_eq!((calculations, panics, native_refusals, retries, failures), (9, 0, 6, 6, 0));
    }

    #[test]
    fn padded_i420_short_inputs_are_refused_and_valid_frames_roundtrip() {
        let mut refused = Vec::new();
        for codec in [VpxVideoCodecId::VP8, VpxVideoCodecId::VP9] {
            let mut encoder = encoder(codec, false, 34, 32);
            // Keep the entire allocation initialized so the unchanged encoder can
            // demonstrate false acceptance without reading inaccessible memory.
            let data = vec![128; 64 * 32 * 3 / 2];
            for length in [34 * 32 * 3 / 2, data.len() - 1] {
                let rejected = encoder.encode(0, &data[..length], 64).is_err();
                println!("VIDEO_VPX_CASE=short codec={codec:?} chroma=420 bytes={length} required={} refused={rejected}", data.len());
                refused.push(rejected);
            }
            roundtrip(&mut encoder, &data, 64);
        }
        assert!(refused.into_iter().all(|value| value));
    }

    #[test]
    fn padded_i444_short_inputs_are_refused_and_valid_frames_roundtrip() {
        let mut encoder = encoder(VpxVideoCodecId::VP9, true, 34, 32);
        let data = vec![128; 64 * 32 * 3];
        let mut refused = Vec::new();
        for length in [34 * 32 * 3, data.len() - 1] {
            let rejected = encoder.encode(0, &data[..length], 64).is_err();
            println!("VIDEO_VPX_CASE=short codec=VP9 chroma=444 bytes={length} required={} refused={rejected}", data.len());
            refused.push(rejected);
        }
        roundtrip(&mut encoder, &data, 64);
        assert!(refused.into_iter().all(|value| value));
    }

    #[test]
    fn odd_i420_storage_is_disjoint_and_roundtrips_at_supported_alignments() {
        let mut layouts = Vec::new();
        for codec in [VpxVideoCodecId::VP8, VpxVideoCodecId::VP9] {
            for (width, height) in [(33, 31), (34, 31), (33, 32)] {
                let mut encoder = encoder(codec, false, width, height);
                let format = encoder.yuvfmt();
                let storage_width = (width as usize + 1) & !1;
                let storage_height = (height as usize + 1) & !1;
                let correct = format.w == width as usize && format.h == height as usize
                    && format.stride[0] == 64 && format.stride[1] == 32
                    && format.u == 64 * storage_height
                    && format.v == format.u + 32 * storage_height / 2;
                println!("VIDEO_VPX_CASE=odd codec={codec:?} width={width} height={height} disjoint={correct}");
                layouts.push(correct);
                for alignment in [0, 1, 2, 64] {
                    let align = alignment.max(1);
                    let stride = (storage_width + align - 1) & !(align - 1);
                    let data = vec![128; stride * storage_height * 3 / 2];
                    roundtrip(&mut encoder, &data, alignment);
                }
            }
        }
        assert!(layouts.into_iter().all(|value| value));
    }

    #[test]
    fn invalid_alignment_is_refused_before_a_valid_retry() {
        let mut encoder = encoder(VpxVideoCodecId::VP9, false, 32, 32);
        let data = vec![128; 64 * 32 * 3 / 2];
        let mut alignments = vec![3, 65537, usize::MAX];
        if let Some(truncated) = (u32::MAX as usize).checked_add(2) {
            alignments.push(truncated);
        }
        let mut refused = Vec::new();
        for alignment in alignments {
            let rejected = encoder.encode(0, &data, alignment).is_err();
            println!("VIDEO_VPX_CASE=alignment value={alignment} refused={rejected}");
            refused.push(rejected);
        }
        roundtrip(&mut encoder, &data, 64);
        assert!(refused.into_iter().all(|value| value));
    }

    #[test]
    fn realtime_encoders_deliver_current_pixels_without_end_of_stream_flush() {
        let levels = [32u8, 64, 96, 128, 160, 192, 224, 80];
        let mut immediate_cases = Vec::new();
        let mut sequence_cases = Vec::new();
        for (codec, i444) in [(VpxVideoCodecId::VP8, false),
                              (VpxVideoCodecId::VP9, false),
                              (VpxVideoCodecId::VP9, true)] {
            for message_path in [false, true] {
                let mut encoder = VpxEncoder::new(
                    crate::codec::EncoderCfg::VPX(VpxEncoderConfig {
                        width: 32,
                        height: 32,
                        quality: 1.0,
                        codec,
                        keyframe_interval: None,
                    }), i444,
                ).unwrap();
                let initial_lag = unsafe { (*encoder.ctx.config.enc).g_lag_in_frames };
                let format = encoder.yuvfmt();
                let chroma_rows = if i444 { format.h } else { format.h / 2 };
                let mut data = vec![128; format.v + format.stride[2] * chroma_rows];
                let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec }).unwrap();
                let mut delivered = 0;
                let mut current = 0;
                let mut pixels_and_order = true;
                let mut max_rgb_error = 0;
                let mut inspect = |packet: &[u8], pts: i64| {
                    pixels_and_order &= pts == delivered as i64 * 1000;
                    let image = decoder.decode(packet).unwrap().unwrap();
                    assert_eq!((image.width(), image.height()), (32, 32));
                    assert_eq!(image.chroma(), if i444 { Chroma::I444 } else { Chroma::I420 });
                    let mut rgb = crate::ImageRgb::new(crate::ImageFormat::ARGB, 0);
                    image.to(&mut rgb).unwrap();
                    let level = levels.get(delivered).copied().unwrap_or(0);
                    let expected = (298 * (i32::from(level) - 16) + 128) >> 8;
                    assert_eq!(rgb.raw.len(), 32 * 32 * 4);
                    for pixel in rgb.raw.chunks_exact(4) {
                        pixels_and_order &= pixel[3] == 255;
                        for channel in &pixel[..3] {
                            let error = (i32::from(*channel) - expected).abs();
                            max_rgb_error = max_rgb_error.max(error);
                            // The closest expected greys are 18 levels apart; this
                            // allows lossy quantization without ambiguous frame identity.
                            pixels_and_order &= error <= 8;
                        }
                    }
                    delivered += 1;
                };
                for (ordinal, level) in levels.iter().enumerate() {
                    if ordinal == 4 { encoder.set_quality(0.5).unwrap(); }
                    if ordinal == 6 { encoder.set_quality(1.5).unwrap(); }
                    data[..format.u].fill(*level);
                    let packets: Vec<_> = if message_path {
                        match encoder.encode_to_message(EncodeInput::YUV(&data), ordinal as i64 * 1000) {
                            Ok(Some(message)) => {
                                let frames = match message.union.unwrap() {
                                    hbb_common::message_proto::video_frame::Union::Vp8s(frames) => frames,
                                    hbb_common::message_proto::video_frame::Union::Vp9s(frames) => frames,
                                    _ => panic!("VPX encoder returned another codec"),
                                };
                                frames.frames.into_iter().map(|frame| (frame.pts, frame.data.to_vec())).collect()
                            }
                            Ok(None) => Vec::new(),
                            Err(error) => {
                                println!("VIDEO_VPX_REALTIME_ERROR=observed codec={codec:?} i444={i444} ordinal={ordinal} error={error}");
                                Vec::new()
                            }
                        }
                    } else {
                        encoder.encode(ordinal as i64 * 1000, &data, 64).unwrap()
                            .map(|frame| (frame.pts, frame.data.to_vec())).collect()
                    };
                    println!("VIDEO_VPX_REALTIME_INPUT=observed codec={codec:?} i444={i444} message_path={message_path} ordinal={ordinal} bitrate={} packets={} pts={:?}", encoder.bitrate(), packets.len(), packets.iter().map(|packet| packet.0).collect::<Vec<_>>());
                    let is_current = packets.len() == 1 && packets[0].0 == ordinal as i64 * 1000;
                    current += usize::from(is_current);
                    immediate_cases.push(is_current);
                    for (pts, packet) in packets { inspect(&packet, pts); }
                }
                let tail: Vec<_> = encoder.flush().unwrap()
                    .map(|frame| (frame.pts, frame.data.to_vec())).collect();
                for (pts, packet) in &tail { inspect(packet, *pts); }
                sequence_cases.push(delivered == levels.len() && pixels_and_order);
                println!("VIDEO_VPX_REALTIME_CASE=observed codec={codec:?} i444={i444} message_path={message_path} configured_lag={initial_lag} inputs=8 current={current} tail={} decoded={delivered} pixels_and_order={pixels_and_order} quality_changes=2 max_rgb_error={max_rgb_error}", tail.len());
            }
        }
        assert_eq!(immediate_cases.len(), 48);
        assert!(immediate_cases.into_iter().all(|current| current));
        assert!(sequence_cases.into_iter().all(|exact| exact));
        println!("VIDEO_VPX_REALTIME_NATIVE=pass combinations=6 inputs=48 current=48 tail=0 pixels=checked quality_changes=12");
    }

    #[test]
    fn a_slow_computer_encodes_with_less_effort_until_it_has_time_again() {
        let (long, usual, short) = (Effort::TOO_LONG * 2, Effort::TOO_LONG / 2, Effort::SHORT / 2);
        let mut effort = Effort::default();
        // A page that is turned now and then.
        for picture in 0..100 {
            assert_eq!(effort.after(if picture % 3 == 0 { long } else { short }), None);
        }
        effort = Effort::default();
        assert_eq!([long; 3].map(|took| effort.after(took)), [None, None, Some(Effort::LOW)]);
        // Neither what fits with less effort only, nor a short rest, is a reason to go back.
        for picture in 0..1_000 {
            assert_eq!(effort.after(if picture % 50 == 0 { usual } else { short }), None);
        }
        let back = (1..).find(|_| effort.after(short) == Some(Effort::USUAL));
        assert!(back <= Some(Effort::LATER), "{:?}", back);
        assert_eq!(effort.after(long), None);
    }

    #[test]
    fn a_running_encoder_refuses_another_size_and_goes_on() {
        for codec in [VpxVideoCodecId::VP8, VpxVideoCodecId::VP9] {
            let mut encoder = VpxEncoder::new(
                crate::codec::EncoderCfg::VPX(VpxEncoderConfig {
                    width: 160, height: 96, quality: 1.0, codec,
                    #[cfg(target_os = "android")]
                    android_scale: 1,
                    keyframe_interval: None,
                }), false,
            ).unwrap();
            let picture = vec![128; encoder.yuvfmt().buffer_len];
            for (step, (width, height)) in [(208, 96), (160, 128), (80, 48), (160, 96)].iter().copied().enumerate() {
                let mut config = unsafe { *encoder.ctx.config.enc };
                config.g_w = width;
                config.g_h = height;
                assert_eq!(encoder.configure(&config).is_ok(), (width, height) == (160, 96), "{}x{}", width, height);
                let kept = unsafe { *encoder.ctx.config.enc };
                assert_eq!((kept.g_w, kept.g_h), (160, 96));
                assert!(encoder.encode(step as i64 * 1000, &picture, STRIDE_ALIGN).unwrap().count() > 0);
            }
        }
    }

    #[test]
    fn realtime_rate_control_drops_are_distinct_from_failed_encoding() {
        let version = unsafe { std::ffi::CStr::from_ptr(vpx_codec_version_str()) };
        println!("VIDEO_VPX_RATE_CONTROL_VERSION={}", version.to_str().unwrap());
        let mut combinations = 0;
        for (codec, i444) in [(VpxVideoCodecId::VP8, false),
                              (VpxVideoCodecId::VP9, false),
                              (VpxVideoCodecId::VP9, true)] {
            for threshold in [25, 0] {
                let mut outcomes = Vec::new();
                for message_path in [false, true] {
                    let mut encoder = VpxEncoder::new(
                        crate::codec::EncoderCfg::VPX(VpxEncoderConfig {
                            width: 160, height: 96, quality: 0.05, codec,
                            #[cfg(target_os = "android")]
                            android_scale: 1,
                            keyframe_interval: None,
                        }), i444,
                    ).unwrap();
                    let mut config = unsafe { *encoder.ctx.config.enc };
                    assert_eq!((config.g_lag_in_frames, config.rc_dropframe_thresh), (0, 25));
                    assert_eq!(config.rc_end_usage, vpx_rc_mode::VPX_CBR);
                    // The sole changed native setting is the documented drop control.
                    config.rc_dropframe_thresh = threshold;
                    assert_eq!(unsafe {
                        vpx_codec_enc_config_set(&mut encoder.ctx, &config)
                    }, VPX_CODEC_OK);
                    let format = encoder.yuvfmt();
                    let mut data = vec![128; format.buffer_len];
                    let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec }).unwrap();
                    let mut random = 0x13579bdfu32;
                    let mut empty = Vec::new();
                    let mut decoded = 0;
                    let mut recovered = 0;
                    // A genuine rejected input must remain an error on both paths.
                    if message_path {
                        let error = encoder.encode_to_message(EncodeInput::YUV(&data[..1]), 0)
                            .unwrap_err();
                        assert!(format!("{error:#}").contains("VPX input buffer too short"));
                    } else {
                        assert!(encoder.encode(0, &data[..1], STRIDE_ALIGN).is_err());
                    }
                    for ordinal in 0..128 {
                        let recovery = ordinal >= 120;
                        let pts = if recovery { 30_000 + (ordinal - 120) * 1000 }
                            else { ordinal * 33 };
                        if ordinal == 120 {
                            encoder.set_quality(1.0).unwrap();
                            // Explicitly disable dropping for the same-context pixel
                            // controls; bitrate changes alone can retain rate-control debt.
                            let mut resumed = unsafe { *encoder.ctx.config.enc };
                            resumed.rc_dropframe_thresh = 0;
                            assert_eq!(unsafe {
                                vpx_codec_enc_config_set(&mut encoder.ctx, &resumed)
                            }, VPX_CODEC_OK);
                        }
                        if recovery {
                            data[..format.u].fill(if ordinal % 2 == 0 { 16 } else { 235 });
                        } else {
                            for sample in &mut data[..format.u] {
                                random ^= random << 13;
                                random ^= random >> 17;
                                random ^= random << 5;
                                *sample = 16 + (random % 220) as u8;
                            }
                        }
                        let packets: Vec<_> = if message_path {
                            match encoder.encode_to_message(EncodeInput::YUV(&data), pts) {
                                Ok(Some(message)) => {
                                    use hbb_common::message_proto::video_frame::Union;
                                    let frames = match (codec, message.union.unwrap()) {
                                        (VpxVideoCodecId::VP8, Union::Vp8s(frames))
                                        | (VpxVideoCodecId::VP9, Union::Vp9s(frames)) => frames,
                                        _ => panic!("unexpected encoded message codec"),
                                    };
                                    frames.frames.into_iter()
                                        .map(|frame| (frame.pts, frame.data.to_vec())).collect()
                                }
                                Ok(None) => Vec::new(),
                                Err(error) => panic!("valid rate-control input failed: {error:#}"),
                            }
                        } else {
                            // Success with no packet is observed at the native boundary.
                            encoder.encode(pts, &data, STRIDE_ALIGN).unwrap()
                                .map(|frame| (frame.pts, frame.data.to_vec())).collect()
                        };
                        assert_eq!(encoder.ctx.err, VPX_CODEC_OK);
                        assert!(!encoder.needs_keyframe);
                        if packets.is_empty() { empty.push(ordinal); }
                        else { assert_eq!(packets.len(), 1); }
                        if recovery { assert_eq!(packets.len(), 1); }
                        for (packet_pts, packet) in packets {
                            assert_eq!(packet_pts, pts);
                            let image = decoder.decode(&packet).unwrap().unwrap();
                            assert_eq!((image.width(), image.height()), (160, 96));
                            assert_eq!(image.chroma(), if i444 { Chroma::I444 } else { Chroma::I420 });
                            decoded += 1;
                            if recovery {
                                let mut rgb = crate::ImageRgb::new(crate::ImageFormat::ARGB, 0);
                                image.to(&mut rgb).unwrap();
                                assert_eq!(rgb.raw.len(), 160 * 96 * 4);
                                let expected = if ordinal % 2 == 0 { 0i32 } else { 255 };
                                for pixel in rgb.raw.chunks_exact(4) {
                                    assert_eq!(pixel[3], 255);
                                    assert!(pixel[..3].iter().all(|value|
                                        (i32::from(*value) - expected).abs() <= 8));
                                }
                                recovered += 1;
                            }
                        }
                    }
                    assert_eq!(decoded + empty.len(), 128);
                    assert_eq!(recovered, 8);
                    assert_eq!(encoder.flush().unwrap().count(), 0);
                    if threshold == 0 { assert!(empty.is_empty()); }
                    else { assert!(!empty.is_empty()); }
                    println!("VIDEO_VPX_RATE_CONTROL_CASE=pass codec={codec:?} i444={i444} threshold={threshold} message_path={message_path} inputs=128 empty={} decoded={decoded} recovered={recovered} resume_drop_threshold=0 invalid_input=refused tail=0", empty.len());
                    outcomes.push(empty);
                }
                // The program leaves out what the encoder leaves out, but never for longer than a second: that is 31 pictures.
                assert!(outcomes[1].iter().all(|ordinal| outcomes[0].contains(ordinal)));
                assert!(outcomes[1].windows(32).all(|run| run[31] - run[0] > 31), "{:?}", outcomes[1]);
                combinations += 1;
            }
        }
        assert_eq!(combinations, 6);
        println!("VIDEO_VPX_RATE_CONTROL_NATIVE=pass combinations=6 paths=12 drop_control=checked empty_ordinals=within_a_second invalid_inputs=12 forced_resume_pixels=96 tail=0");
    }

    fn native_format_packet(format: vpx_img_fmt_t) -> Vec<u8> {
        let mut encoder = encoder(VpxVideoCodecId::VP9, true, 32, 32);
        let mut source = vec![128; 64 * 32 * 3 * 2];
        let mut image = vpx_image_t::default();
        assert!(!unsafe {
            vpx_img_wrap(&mut image, format, 32, 32, 64, source.as_mut_ptr())
        }.is_null());
        assert_eq!(image.fmt, format);
        assert_eq!(image.bit_depth, 8);
        assert_eq!(unsafe {
            vpx_codec_encode(&mut encoder.ctx, &image, 0, 1, 0, VPX_DL_REALTIME as _)
        }, VPX_CODEC_OK);
        let mut packets: Vec<Vec<u8>> = EncodeFrames {
            ctx: &mut encoder.ctx,
            needs_keyframe: &mut encoder.needs_keyframe,
            iter: ptr::null(),
        }.map(|frame| frame.data.to_vec()).collect();
        packets.extend(encoder.flush().unwrap().map(|frame| frame.data.to_vec()));
        assert_eq!(packets.len(), 1);
        packets.remove(0)
    }

    #[test]
    fn unsupported_vp9_chroma_is_refused_before_supported_retry() {
        let mut refused = Vec::new();
        let mut retries = 0;
        for (name, format) in [
            ("I422", vpx_img_fmt::VPX_IMG_FMT_I422),
            ("I440", vpx_img_fmt::VPX_IMG_FMT_I440),
        ] {
            let packet = native_format_packet(format);
            assert!(packet.len() < 4096);
            let mut packet_hex = String::with_capacity(packet.len() * 2);
            for byte in &packet {
                use std::fmt::Write;
                write!(&mut packet_hex, "{byte:02x}").unwrap();
            }
            println!("VIDEO_VPX_FORMAT_PACKET=hex format={name} bytes={} data={packet_hex}", packet.len());
            let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec: VpxVideoCodecId::VP9 }).unwrap();
            let rejected = match decoder.decode(&packet) {
                Err(Error::UnsupportedImage { format: found, bit_depth }) => {
                    assert_eq!((found, bit_depth), (format as u32, 8));
                    true
                }
                Ok(Some(image)) => {
                    assert_eq!((image.format(), image.inner().bit_depth), (format, 8));
                    false
                }
                _ => panic!("native VP9 packet did not reach decoded-image admission"),
            };
            println!("VIDEO_VPX_FORMAT_CASE=bitstream format={name} bits=8 refused={rejected} packet_bytes={}", packet.len());
            refused.push(rejected);
            for i444 in [false, true] {
                let mut producer = encoder(VpxVideoCodecId::VP9, i444, 32, 32);
                let layout = producer.yuvfmt();
                let rows = if i444 { layout.h } else { layout.h / 2 };
                let source = vec![128; layout.v + layout.stride[2] * rows];
                let mut packets: Vec<Vec<u8>> = producer.encode(0, &source, 64).unwrap()
                    .map(|frame| frame.data.to_vec()).collect();
                packets.extend(producer.flush().unwrap().map(|frame| frame.data.to_vec()));
                assert_eq!(packets.len(), 1);
                let image = decoder.decode(&packets[0]).unwrap().unwrap();
                assert_eq!(image.chroma(), if i444 { Chroma::I444 } else { Chroma::I420 });
                let mut rgb = crate::ImageRgb::new(crate::ImageFormat::ARGB, 64);
                image.to(&mut rgb).unwrap();
                assert_eq!((rgb.w, rgb.h, rgb.raw.len()), (32, 32, 32 * 32 * 4));
                assert!(rgb.raw.chunks_exact(4).all(|pixel| pixel == [130, 130, 130, 255]));
                retries += 1;
                println!("VIDEO_VPX_FORMAT_CASE=retry after={name} i444={i444} pixels=exact");
            }
            if let Some(image) = decoder.flush().unwrap() {
                assert_eq!(image.chroma(), Chroma::I444);
            }
        }
        assert_eq!(retries, 4);
        assert!(refused.into_iter().all(|value| value));
        println!("VIDEO_VPX_FORMAT_NATIVE=pass bitstreams=2 refused=2 retries=4 pixels=exact");
    }

    #[test]
    fn native_image_descriptor_admission_is_exact() {
        let mut source = vec![128; 64 * 32 * 3 * 2];
        let mut correct = Vec::new();
        let mut allowed = 0;
        for (name, format, supported) in [
            ("I420", vpx_img_fmt::VPX_IMG_FMT_I420, true),
            ("I444", vpx_img_fmt::VPX_IMG_FMT_I444, true),
            ("I422", vpx_img_fmt::VPX_IMG_FMT_I422, false),
            ("I440", vpx_img_fmt::VPX_IMG_FMT_I440, false),
            ("I42016", vpx_img_fmt::VPX_IMG_FMT_I42016, false),
            ("I44416", vpx_img_fmt::VPX_IMG_FMT_I44416, false),
            ("I42216", vpx_img_fmt::VPX_IMG_FMT_I42216, false),
            ("I44016", vpx_img_fmt::VPX_IMG_FMT_I44016, false),
        ] {
            let mut image = vpx_image_t::default();
            assert!(!unsafe {
                vpx_img_wrap(&mut image, format, 32, 32, 64, source.as_mut_ptr())
            }.is_null());
            let admitted = Image::new(&image).is_ok();
            allowed += usize::from(admitted);
            correct.push(admitted == supported);
            println!("VIDEO_VPX_FORMAT_CASE=descriptor format={name} bits={} allowed={admitted} correct={}", image.bit_depth, admitted == supported);
        }
        for depth in [0, 10, 12, 16] {
            let mut image = vpx_image_t::default();
            assert!(!unsafe {
                vpx_img_wrap(&mut image, vpx_img_fmt::VPX_IMG_FMT_I420, 32, 32, 64, source.as_mut_ptr())
            }.is_null());
            // Fault the sample-depth metadata on an actual native descriptor.
            // This is supplementary to the real compressed VP9 packet cases.
            image.bit_depth = depth;
            let admitted = Image::new(&image).is_ok();
            allowed += usize::from(admitted);
            correct.push(!admitted);
            println!("VIDEO_VPX_FORMAT_CASE=descriptor format=I420 bits={depth} allowed={admitted} correct={}", !admitted);
        }
        assert_eq!(correct.len(), 12);
        assert!(correct.into_iter().all(|value| value));
        assert_eq!(allowed, 2);
        println!("VIDEO_VPX_FORMAT_NATIVE=pass descriptors=12 allowed=2 refused=10");
    }
}
