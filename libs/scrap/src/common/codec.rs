use std::{
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

#[cfg(feature = "hwcodec")]
use crate::hwcodec::*;
#[cfg(feature = "mediacodec")]
use crate::mediacodec::{MediaCodecDecoder, H264_DECODER_SUPPORT, H265_DECODER_SUPPORT};
#[cfg(feature = "vram")]
use crate::vram::*;
use crate::{
    common::GoogleImage,
    vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId},
    CodecFormat, EncodeInput, EncodeYuvFormat, ImageRgb, ImageTexture,
};

#[cfg(any(
    feature = "hwcodec",
    feature = "mediacodec",
    feature = "vram",
    target_os = "windows"
))]
use hbb_common::config::{option2bool, Config};
use hbb_common::{
    anyhow::anyhow,
    bail,
    config::PeerConfig,
    lazy_static, log,
    message_proto::{
        supported_decoding::PreferCodec, video_frame, Chroma, CodecAbility, EncodedVideoFrames,
        SupportedDecoding, SupportedEncoding, VideoFrame,
    },
    sysinfo::System,
    ResultType,
};

lazy_static::lazy_static! {
    // The live video peers, ordered by when each last changed what it can decode.
    static ref PEER_DECODINGS: Arc<Mutex<Vec<PeerDeclaration>>> = Default::default();
    static ref ENCODE_CODEC_FORMAT: Arc<Mutex<CodecFormat>> = Arc::new(Mutex::new(CodecFormat::VP9));
    static ref THREAD_LOG_TIME: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    static ref USABLE_ENCODING: Arc<Mutex<Option<SupportedEncoding>>> = Arc::new(Mutex::new(None));
}

pub const ENCODE_NEED_SWITCH: &'static str = "ENCODE_NEED_SWITCH";

/// Maximum encoded bytes passed to an in-process native video decoder for one
/// post-key VideoFrame union. The outer session frame cap is 32 MiB; this
/// tighter decoder handoff cap is the length-bounded half of the Appendix C #2b
/// sandbox work and must stay below that outer cap.
pub const MAX_NATIVE_VIDEO_BATCH_BYTES: usize = 24 * 1024 * 1024;
/// Maximum encoded bytes for one compressed sub-frame handed to a native decoder.
pub const MAX_NATIVE_VIDEO_FRAME_BYTES: usize = 24 * 1024 * 1024;
/// Encoders normally emit one compressed frame per screen sample. Keep a high
/// but finite batch count so a hostile peer cannot drive unbounded decoder calls
/// within one protobuf message.
pub const MAX_NATIVE_VIDEO_SUBFRAMES: usize = 64;

fn validate_native_video_frame_lengths<I>(codec: &str, lengths: I) -> ResultType<usize>
where
    I: IntoIterator<Item = usize>,
{
    let mut count = 0usize;
    let mut total = 0usize;
    for len in lengths {
        count = count
            .checked_add(1)
            .ok_or_else(|| anyhow!("native {codec} decode frame count overflow"))?;
        if count > MAX_NATIVE_VIDEO_SUBFRAMES {
            bail!(
                "native {codec} decode batch has too many subframes: {count} > {MAX_NATIVE_VIDEO_SUBFRAMES}"
            );
        }
        if len > MAX_NATIVE_VIDEO_FRAME_BYTES {
            bail!(
                "native {codec} decode subframe too large: {len} > {MAX_NATIVE_VIDEO_FRAME_BYTES}"
            );
        }
        total = total
            .checked_add(len)
            .ok_or_else(|| anyhow!("native {codec} decode byte count overflow"))?;
        if total > MAX_NATIVE_VIDEO_BATCH_BYTES {
            bail!(
                "native {codec} decode batch too large: {total} > {MAX_NATIVE_VIDEO_BATCH_BYTES}"
            );
        }
    }
    Ok(total)
}

pub fn validate_native_video_frames(codec: &str, frames: &EncodedVideoFrames) -> ResultType<()> {
    validate_native_video_frame_lengths(codec, frames.frames.iter().map(|f| f.data.len()))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub enum EncoderCfg {
    VPX(VpxEncoderConfig),
    #[cfg(feature = "hwcodec")]
    HWRAM(HwRamEncoderConfig),
    #[cfg(feature = "vram")]
    VRAM(VRamEncoderConfig),
}

pub trait EncoderApi {
    fn new(cfg: EncoderCfg, i444: bool) -> ResultType<Self>
    where
        Self: Sized;

    /// A successful encode may produce no packet, for example during rate-control dropping.
    fn encode_to_message(&mut self, frame: EncodeInput, ms: i64) -> ResultType<Option<VideoFrame>>;

    fn yuvfmt(&self) -> EncodeYuvFormat;

    #[cfg(feature = "vram")]
    fn input_texture(&self) -> bool;

    fn set_quality(&mut self, ratio: f32) -> ResultType<()>;

    fn bitrate(&self) -> u32;

    fn support_changing_quality(&self) -> bool;

    fn latency_free(&self) -> bool;

    fn is_hardware(&self) -> bool;

    fn disable(&self);
}

pub struct Encoder {
    pub codec: Box<dyn EncoderApi>,
}

impl Deref for Encoder {
    type Target = Box<dyn EncoderApi>;

    fn deref(&self) -> &Self::Target {
        &self.codec
    }
}

impl DerefMut for Encoder {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.codec
    }
}

pub struct Decoder {
    vp8: Option<VpxDecoder>,
    vp9: Option<VpxDecoder>,
    #[cfg(feature = "hwcodec")]
    h264_ram: Option<HwRamDecoder>,
    #[cfg(feature = "hwcodec")]
    h265_ram: Option<HwRamDecoder>,
    #[cfg(feature = "vram")]
    h264_vram: Option<VRamDecoder>,
    #[cfg(feature = "vram")]
    h265_vram: Option<VRamDecoder>,
    #[cfg(feature = "mediacodec")]
    h264_media_codec: MediaCodecDecoder,
    #[cfg(feature = "mediacodec")]
    h265_media_codec: MediaCodecDecoder,
    format: CodecFormat,
    valid: bool,
    #[cfg(feature = "hwcodec")]
    i420: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum EncodingUpdate {
    /// The codecs this host can encode may have changed.
    Check,
}

struct PeerDeclaration {
    peer: u64,
    decoding: SupportedDecoding,
    /// Whether negotiation could take the peer into account.
    served: bool,
}

/// One video peer's place in codec negotiation. Only its owner can change what the peer declared,
/// and the declaration ends with it.
pub struct PeerDecoding {
    id: u64,
}

impl PeerDecoding {
    /// A peer that declares nothing decodes VP9.
    pub fn new(decoding: Option<SupportedDecoding>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let peer = Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        };
        peer.declare(decoding.unwrap_or_else(|| SupportedDecoding {
            ability_vp9: 1,
            ..Default::default()
        }));
        peer
    }

    /// Replaces the declaration. The peer keeps its place unless the codecs it decodes changed.
    pub fn declare(&self, decoding: SupportedDecoding) {
        log::info!(
            "video peer {} declares {}",
            self.id,
            decoding_for_log(&decoding)
        );
        let mut peers = PEER_DECODINGS.lock().unwrap();
        match peers
            .iter_mut()
            .find(|peer| peer.peer == self.id && decodes_the_same(&peer.decoding, &decoding))
        {
            Some(peer) => peer.decoding = decoding,
            None => {
                peers.retain(|peer| peer.peer != self.id);
                peers.push(PeerDeclaration {
                    peer: self.id,
                    decoding,
                    served: false,
                });
            }
        }
        Encoder::negotiate(&mut peers);
    }

    /// Whether the negotiated codec is one that the peer can decode.
    pub fn is_served(&self) -> bool {
        PEER_DECODINGS
            .lock()
            .unwrap()
            .iter()
            .any(|peer| peer.peer == self.id && peer.served)
    }
}

impl Drop for PeerDecoding {
    fn drop(&mut self) {
        let mut peers = PEER_DECODINGS.lock().unwrap();
        peers.retain(|peer| peer.peer != self.id);
        Encoder::negotiate(&mut peers);
    }
}

fn can_decode(decoding: &SupportedDecoding, format: CodecFormat) -> bool {
    match format {
        CodecFormat::VP8 => decoding.ability_vp8 > 0,
        CodecFormat::VP9 => decoding.ability_vp9 > 0,
        CodecFormat::AV1 => decoding.ability_av1 > 0,
        CodecFormat::H264 => decoding.ability_h264 > 0,
        CodecFormat::H265 => decoding.ability_h265 > 0,
        CodecFormat::Unknown => false,
    }
}

fn decodes_the_same(one: &SupportedDecoding, other: &SupportedDecoding) -> bool {
    [
        CodecFormat::VP8,
        CodecFormat::VP9,
        CodecFormat::AV1,
        CodecFormat::H264,
        CodecFormat::H265,
    ]
    .iter()
    .all(|format| can_decode(one, *format) == can_decode(other, *format))
}

/// Marks the peers that one encoder can serve and returns the `encodable` codecs that all of them
/// decode. A peer that shares no codec with the peers before it is left out: one encoder cannot serve
/// it together with them, and counting it would leave them without a codec too.
fn serve_peers(encodable: Vec<CodecFormat>, peers: &mut [PeerDeclaration]) -> Vec<CodecFormat> {
    let mut common = encodable;
    for peer in peers.iter_mut() {
        let shared: Vec<_> = common
            .iter()
            .copied()
            .filter(|format| can_decode(&peer.decoding, *format))
            .collect();
        peer.served = !shared.is_empty();
        if peer.served {
            common = shared;
        }
    }
    if !peers.iter().any(|peer| peer.served) {
        common.clear();
    }
    common
}

impl Encoder {
    pub fn new(config: EncoderCfg, i444: bool) -> ResultType<Encoder> {
        log::info!("new encoder: {config:?}, i444: {i444}");
        match config {
            EncoderCfg::VPX(_) => Ok(Encoder {
                codec: Box::new(VpxEncoder::new(config, i444)?),
            }),
            #[cfg(feature = "hwcodec")]
            EncoderCfg::HWRAM(_) => match HwRamEncoder::new(config, i444) {
                Ok(hw) => Ok(Encoder {
                    codec: Box::new(hw),
                }),
                Err(e) => {
                    log::error!("new hw encoder failed: {e:?}, clear config");
                    HwCodecConfig::clear(false, true);
                    Err(e)
                }
            },
            #[cfg(feature = "vram")]
            EncoderCfg::VRAM(_) => match VRamEncoder::new(config, i444) {
                Ok(tex) => Ok(Encoder {
                    codec: Box::new(tex),
                }),
                Err(e) => {
                    log::error!("new vram encoder failed: {e:?}, clear config");
                    HwCodecConfig::clear(true, true);
                    Err(e)
                }
            },
        }
    }

    pub fn update(update: EncodingUpdate) {
        match update {
            EncodingUpdate::Check => Self::negotiate(&mut PEER_DECODINGS.lock().unwrap()),
        }
    }

    /// Chooses the one codec that every video service encodes.
    fn negotiate(peers: &mut [PeerDeclaration]) {
        #[allow(unused_mut)]
        let mut encodable = vec![CodecFormat::VP8, CodecFormat::VP9];
        if av1_supported_by_policy() {
            encodable.push(CodecFormat::AV1);
        }
        #[cfg(feature = "vram")]
        if enable_vram_option(true) {
            for format in [CodecFormat::H264, CodecFormat::H265].iter() {
                if VRamEncoder::available(*format).len() > 0 {
                    encodable.push(*format);
                }
            }
        }
        #[cfg(feature = "hwcodec")]
        if enable_hwcodec_option() {
            for format in [CodecFormat::H264, CodecFormat::H265].iter() {
                if !encodable.contains(format) && HwRamEncoder::try_get(*format).is_some() {
                    encodable.push(*format);
                }
            }
        }
        let common = serve_peers(encodable, peers);
        let served: Vec<_> = peers
            .iter()
            .filter(|peer| peer.served)
            .map(|peer| &peer.decoding)
            .collect();
        let vp8_useable = common.contains(&CodecFormat::VP8);
        let vp9_useable = common.contains(&CodecFormat::VP9);
        let av1_useable = common.contains(&CodecFormat::AV1);
        let h264_useable = common.contains(&CodecFormat::H264);
        let h265_useable = common.contains(&CodecFormat::H265);
        let mut format = ENCODE_CODEC_FORMAT.lock().unwrap();
        let preferences: Vec<_> = served
            .iter()
            .filter(|s| {
                s.prefer == PreferCodec::VP9.into() && vp9_useable
                    || s.prefer == PreferCodec::VP8.into() && vp8_useable
                    || s.prefer == PreferCodec::AV1.into() && av1_useable
                    || s.prefer == PreferCodec::H264.into() && h264_useable
                    || s.prefer == PreferCodec::H265.into() && h265_useable
            })
            .map(|s| s.prefer)
            .collect();
        *USABLE_ENCODING.lock().unwrap() = Some(SupportedEncoding {
            vp8: vp8_useable,
            av1: av1_useable,
            h264: h264_useable,
            h265: h265_useable,
            ..Default::default()
        });
        // find the most frequent preference
        let mut counts = Vec::new();
        for pref in &preferences {
            match counts.iter_mut().find(|(p, _)| p == pref) {
                Some((_, count)) => *count += 1,
                None => counts.push((pref.clone(), 1)),
            }
        }
        let max_count = counts.iter().map(|(_, count)| *count).max().unwrap_or(0);
        let (most_frequent, _) = counts
            .into_iter()
            .find(|(_, count)| *count == max_count)
            .unwrap_or((PreferCodec::Auto.into(), 0));
        let preference = most_frequent.enum_value_or(PreferCodec::Auto);

        // auto: h265 > h264 > vp9/vp8. Unknown means that no live peer can decode anything this
        // host encodes, so there is nobody to encode for.
        let mut auto_codec = if vp9_useable {
            CodecFormat::VP9
        } else if vp8_useable {
            CodecFormat::VP8
        } else {
            CodecFormat::Unknown
        };
        if h264_useable {
            auto_codec = CodecFormat::H264;
        }
        if h265_useable {
            auto_codec = CodecFormat::H265;
        }
        if auto_codec == CodecFormat::VP9 {
            let mut system = System::new();
            system.refresh_memory();
            if vp8_useable && system.total_memory() <= 4 * 1024 * 1024 * 1024 {
                // 4 Gb
                auto_codec = CodecFormat::VP8
            }
        }

        *format = match preference {
            PreferCodec::VP8 => {
                if vp8_useable {
                    CodecFormat::VP8
                } else {
                    auto_codec
                }
            }
            PreferCodec::VP9 => {
                if vp9_useable {
                    CodecFormat::VP9
                } else {
                    auto_codec
                }
            }
            PreferCodec::AV1 => {
                auto_codec
            }
            PreferCodec::H264 => {
                if h264_useable {
                    CodecFormat::H264
                } else {
                    auto_codec
                }
            }
            PreferCodec::H265 => {
                if h265_useable {
                    CodecFormat::H265
                } else {
                    auto_codec
                }
            }
            PreferCodec::Auto => auto_codec,
        };
        if peers.len() > 0 {
            log::info!(
                "usable: vp8={vp8_useable}, vp9={vp9_useable}, av1={av1_useable}, h264={h264_useable}, h265={h265_useable}",
            );
            log::info!(
                "video peers: {}, served: {}, used preference: {:?}, encoder: {:?}",
                peers.len(),
                served.len(),
                preference,
                *format
            )
        }
    }

    #[inline]
    pub fn negotiated_codec() -> CodecFormat {
        ENCODE_CODEC_FORMAT.lock().unwrap().clone()
    }

    pub fn supported_encoding() -> SupportedEncoding {
        #[allow(unused_mut)]
        let mut encoding = SupportedEncoding {
            vp8: true,
            av1: false,
            i444: Some(CodecAbility {
                vp9: true,
                av1: false,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        };
        #[cfg(feature = "hwcodec")]
        if enable_hwcodec_option() {
            encoding.h264 |= HwRamEncoder::try_get(CodecFormat::H264).is_some();
            encoding.h265 |= HwRamEncoder::try_get(CodecFormat::H265).is_some();
        }
        #[cfg(feature = "vram")]
        if enable_vram_option(true) {
            encoding.h264 |= VRamEncoder::available(CodecFormat::H264).len() > 0;
            encoding.h265 |= VRamEncoder::available(CodecFormat::H265).len() > 0;
        }
        encoding
    }

    pub fn usable_encoding() -> Option<SupportedEncoding> {
        USABLE_ENCODING.lock().unwrap().clone()
    }

    /// Returns the codec that `config` encodes, and records it as the negotiated one if `config` was
    /// chosen for `negotiated` and that still stands. A newer negotiation wins.
    pub fn set_fallback(negotiated: CodecFormat, config: &EncoderCfg) -> CodecFormat {
        let format = match config {
            EncoderCfg::VPX(vpx) => match vpx.codec {
                VpxVideoCodecId::VP8 => CodecFormat::VP8,
                VpxVideoCodecId::VP9 => CodecFormat::VP9,
            },
            #[cfg(feature = "hwcodec")]
            EncoderCfg::HWRAM(hw) => {
                let name = hw.name.to_lowercase();
                if name.contains("vp8") {
                    CodecFormat::VP8
                } else if name.contains("vp9") {
                    CodecFormat::VP9
                } else if name.contains("h264") {
                    CodecFormat::H264
                } else {
                    CodecFormat::H265
                }
            }
            #[cfg(feature = "vram")]
            EncoderCfg::VRAM(vram) => match vram.feature.data_format {
                hwcodec::common::DataFormat::H264 => CodecFormat::H264,
                hwcodec::common::DataFormat::H265 => CodecFormat::H265,
                _ => {
                    log::error!(
                        "should not reach here, vram not support {:?}",
                        vram.feature.data_format
                    );
                    return negotiated;
                }
            },
        };
        let mut current = ENCODE_CODEC_FORMAT.lock().unwrap();
        if *current == negotiated && format != negotiated {
            log::info!("codec fallback: {:?} -> {:?}", negotiated, format);
            *current = format;
        }
        format
    }

    pub fn use_i444(config: &EncoderCfg) -> bool {
        let peers = PEER_DECODINGS.lock().unwrap();
        // Only VP9 carries I444, so a peer that cannot decode VP9 has no say in it.
        let viewers: Vec<_> = peers
            .iter()
            .map(|peer| &peer.decoding)
            .filter(|decoding| can_decode(decoding, CodecFormat::VP9))
            .collect();
        let prefer_i444 = viewers
            .iter()
            .all(|d| d.prefer_chroma == Chroma::I444.into());
        let i444_useable = match config {
            EncoderCfg::VPX(vpx) => match vpx.codec {
                VpxVideoCodecId::VP8 => false,
                VpxVideoCodecId::VP9 => viewers.iter().all(|d| d.i444.vp9),
            },
            #[cfg(feature = "hwcodec")]
            EncoderCfg::HWRAM(_) => false,
            #[cfg(feature = "vram")]
            EncoderCfg::VRAM(_) => false,
        };
        prefer_i444 && i444_useable && !viewers.is_empty()
    }
}

/// What a peer says it can decode, for the log. `{:?}` would also print its unknown fields.
pub fn decoding_for_log(decoding: &SupportedDecoding) -> String {
    format!(
        "vp8={} vp9={} av1={} h264={} h265={} prefer={:?} chroma={:?}",
        decoding.ability_vp8,
        decoding.ability_vp9,
        decoding.ability_av1,
        decoding.ability_h264,
        decoding.ability_h265,
        decoding.prefer,
        decoding.prefer_chroma
    )
}

impl Decoder {
    pub fn supported_decodings(
        id_for_perfer: Option<&str>,
        _use_texture_render: bool,
        _luid: Option<i64>,
        mark_unsupported: &Vec<CodecFormat>,
    ) -> SupportedDecoding {
        let (prefer, prefer_chroma) = Self::preference(id_for_perfer);

        #[allow(unused_mut)]
        let mut decoding = SupportedDecoding {
            ability_vp8: 1,
            ability_vp9: 1,
            ability_av1: 0,
            i444: Some(CodecAbility {
                vp9: true,
                av1: false,
                ..Default::default()
            })
            .into(),
            prefer: prefer.into(),
            prefer_chroma: prefer_chroma.into(),
            ..Default::default()
        };
        #[cfg(feature = "hwcodec")]
        {
            decoding.ability_h264 |= if HwRamDecoder::try_get(CodecFormat::H264).is_some() {
                1
            } else {
                0
            };
            decoding.ability_h265 |= if HwRamDecoder::try_get(CodecFormat::H265).is_some() {
                1
            } else {
                0
            };
        }
        #[cfg(feature = "vram")]
        if enable_vram_option(false) && _use_texture_render {
            decoding.ability_h264 |= if VRamDecoder::available(CodecFormat::H264, _luid).len() > 0 {
                1
            } else {
                0
            };
            decoding.ability_h265 |= if VRamDecoder::available(CodecFormat::H265, _luid).len() > 0 {
                1
            } else {
                0
            };
        }
        #[cfg(feature = "mediacodec")]
        if enable_hwcodec_option() {
            decoding.ability_h264 =
                if H264_DECODER_SUPPORT.load(std::sync::atomic::Ordering::SeqCst) {
                    1
                } else {
                    0
                };
            decoding.ability_h265 =
                if H265_DECODER_SUPPORT.load(std::sync::atomic::Ordering::SeqCst) {
                    1
                } else {
                    0
                };
        }
        for unsupported in mark_unsupported {
            match unsupported {
                CodecFormat::VP8 => decoding.ability_vp8 = 0,
                CodecFormat::VP9 => decoding.ability_vp9 = 0,
                CodecFormat::AV1 => decoding.ability_av1 = 0,
                CodecFormat::H264 => decoding.ability_h264 = 0,
                CodecFormat::H265 => decoding.ability_h265 = 0,
                _ => {}
            }
        }
        decoding
    }

    pub fn new(format: CodecFormat, _luid: Option<i64>) -> Decoder {
        log::info!("try create new decoder, format: {format:?}, _luid: {_luid:?}");
        let (mut vp8, mut vp9) = (None, None);
        #[cfg(feature = "hwcodec")]
        let (mut h264_ram, mut h265_ram) = (None, None);
        #[cfg(feature = "vram")]
        let (mut h264_vram, mut h265_vram) = (None, None);
        #[cfg(feature = "mediacodec")]
        let (mut h264_media_codec, mut h265_media_codec) = (None, None);
        let mut valid = false;

        match format {
            CodecFormat::VP8 => {
                match VpxDecoder::new(VpxDecoderConfig {
                    codec: VpxVideoCodecId::VP8,
                }) {
                    Ok(v) => vp8 = Some(v),
                    Err(e) => log::error!("create VP8 decoder failed: {}", e),
                }
                valid = vp8.is_some();
            }
            CodecFormat::VP9 => {
                match VpxDecoder::new(VpxDecoderConfig {
                    codec: VpxVideoCodecId::VP9,
                }) {
                    Ok(v) => vp9 = Some(v),
                    Err(e) => log::error!("create VP9 decoder failed: {}", e),
                }
                valid = vp9.is_some();
            }
            CodecFormat::AV1 => {
                log::warn!("AV1 decoding is disabled by hardened codec policy");
            }
            CodecFormat::H264 => {
                #[cfg(feature = "vram")]
                if !valid && enable_vram_option(false) && _luid.clone().unwrap_or_default() != 0 {
                    match VRamDecoder::new(format, _luid) {
                        Ok(v) => h264_vram = Some(v),
                        Err(e) => log::error!("create H264 vram decoder failed: {}", e),
                    }
                    valid = h264_vram.is_some();
                }
                #[cfg(feature = "hwcodec")]
                if !valid {
                    match HwRamDecoder::new(format) {
                        Ok(v) => h264_ram = Some(v),
                        Err(e) => log::error!("create H264 ram decoder failed: {}", e),
                    }
                    valid = h264_ram.is_some();
                }
                #[cfg(feature = "mediacodec")]
                if !valid && enable_hwcodec_option() {
                    h264_media_codec = MediaCodecDecoder::new(format);
                    if h264_media_codec.is_none() {
                        log::error!("create H264 media codec decoder failed");
                    }
                    valid = h264_media_codec.is_some();
                }
            }
            CodecFormat::H265 => {
                #[cfg(feature = "vram")]
                if !valid && enable_vram_option(false) && _luid.clone().unwrap_or_default() != 0 {
                    match VRamDecoder::new(format, _luid) {
                        Ok(v) => h265_vram = Some(v),
                        Err(e) => log::error!("create H265 vram decoder failed: {}", e),
                    }
                    valid = h265_vram.is_some();
                }
                #[cfg(feature = "hwcodec")]
                if !valid {
                    match HwRamDecoder::new(format) {
                        Ok(v) => h265_ram = Some(v),
                        Err(e) => log::error!("create H265 ram decoder failed: {}", e),
                    }
                    valid = h265_ram.is_some();
                }
                #[cfg(feature = "mediacodec")]
                if !valid && enable_hwcodec_option() {
                    h265_media_codec = MediaCodecDecoder::new(format);
                    if h265_media_codec.is_none() {
                        log::error!("create H265 media codec decoder failed");
                    }
                    valid = h265_media_codec.is_some();
                }
            }
            CodecFormat::Unknown => {
                log::error!("unknown codec format, cannot create decoder");
            }
        }
        if !valid {
            log::error!("failed to create {format:?} decoder");
        } else {
            log::info!("create {format:?} decoder success");
        }
        Decoder {
            vp8,
            vp9,
            #[cfg(feature = "hwcodec")]
            h264_ram,
            #[cfg(feature = "hwcodec")]
            h265_ram,
            #[cfg(feature = "vram")]
            h264_vram,
            #[cfg(feature = "vram")]
            h265_vram,
            #[cfg(feature = "mediacodec")]
            h264_media_codec,
            #[cfg(feature = "mediacodec")]
            h265_media_codec,
            format,
            valid,
            #[cfg(feature = "hwcodec")]
            i420: vec![],
        }
    }

    pub fn format(&self) -> CodecFormat {
        self.format
    }

    pub fn valid(&self) -> bool {
        self.valid
    }

    // rgb [in/out] fmt and stride must be set in ImageRgb
    pub fn handle_video_frame(
        &mut self,
        frame: &video_frame::Union,
        rgb: &mut ImageRgb,
        _texture: &mut ImageTexture,
        _pixelbuffer: &mut bool,
        chroma: &mut Option<Chroma>,
    ) -> ResultType<bool> {
        match frame {
            video_frame::Union::Vp8s(vp8s) => {
                if let Some(vp8) = &mut self.vp8 {
                    Decoder::handle_vpxs_video_frame(vp8, vp8s, rgb, chroma)
                } else {
                    bail!("vp8 decoder not available");
                }
            }
            video_frame::Union::Vp9s(vp9s) => {
                if let Some(vp9) = &mut self.vp9 {
                    Decoder::handle_vpxs_video_frame(vp9, vp9s, rgb, chroma)
                } else {
                    bail!("vp9 decoder not available");
                }
            }
            video_frame::Union::Av1s(av1s) => {
                validate_native_video_frames("av1", av1s)?;
                bail!("AV1 decoding is disabled by hardened codec policy");
            }
            #[cfg(any(feature = "hwcodec", feature = "vram"))]
            video_frame::Union::H264s(h264s) => {
                *chroma = Some(Chroma::I420);
                #[cfg(feature = "vram")]
                if let Some(decoder) = &mut self.h264_vram {
                    *_pixelbuffer = false;
                    return Decoder::handle_vram_video_frame(decoder, h264s, _texture);
                }
                #[cfg(feature = "hwcodec")]
                if let Some(decoder) = &mut self.h264_ram {
                    return Decoder::handle_hwram_video_frame(decoder, h264s, rgb, &mut self.i420);
                }
                Err(anyhow!("don't support h264!"))
            }
            #[cfg(any(feature = "hwcodec", feature = "vram"))]
            video_frame::Union::H265s(h265s) => {
                *chroma = Some(Chroma::I420);
                #[cfg(feature = "vram")]
                if let Some(decoder) = &mut self.h265_vram {
                    *_pixelbuffer = false;
                    return Decoder::handle_vram_video_frame(decoder, h265s, _texture);
                }
                #[cfg(feature = "hwcodec")]
                if let Some(decoder) = &mut self.h265_ram {
                    return Decoder::handle_hwram_video_frame(decoder, h265s, rgb, &mut self.i420);
                }
                Err(anyhow!("don't support h265!"))
            }
            #[cfg(feature = "mediacodec")]
            video_frame::Union::H264s(h264s) => {
                *chroma = Some(Chroma::I420);
                if let Some(decoder) = &mut self.h264_media_codec {
                    Decoder::handle_mediacodec_video_frame(decoder, h264s, rgb)
                } else {
                    Err(anyhow!("don't support h264!"))
                }
            }
            #[cfg(feature = "mediacodec")]
            video_frame::Union::H265s(h265s) => {
                *chroma = Some(Chroma::I420);
                if let Some(decoder) = &mut self.h265_media_codec {
                    Decoder::handle_mediacodec_video_frame(decoder, h265s, rgb)
                } else {
                    Err(anyhow!("don't support h265!"))
                }
            }
            _ => Err(anyhow!("unsupported video frame type!")),
        }
    }

    // rgb [in/out] fmt and stride must be set in ImageRgb
    fn handle_vpxs_video_frame(
        decoder: &mut VpxDecoder,
        vpxs: &EncodedVideoFrames,
        rgb: &mut ImageRgb,
        chroma: &mut Option<Chroma>,
    ) -> ResultType<bool> {
        validate_native_video_frames("vpx", vpxs)?;
        let mut rendered = false;
        for vpx in vpxs.frames.iter() {
            if let Some(frame) = decoder.decode(&vpx.data)? {
                *chroma = Some(frame.chroma());
                frame.to(rgb)?;
                rendered = true;
            }
        }
        if let Some(frame) = decoder.flush()? {
            *chroma = Some(frame.chroma());
            frame.to(rgb)?;
            rendered = true;
        }
        Ok(rendered)
    }

    // rgb [in/out] fmt and stride must be set in ImageRgb
    #[cfg(feature = "hwcodec")]
    fn handle_hwram_video_frame(
        decoder: &mut HwRamDecoder,
        frames: &EncodedVideoFrames,
        rgb: &mut ImageRgb,
        i420: &mut Vec<u8>,
    ) -> ResultType<bool> {
        let mut ret = false;
        for h264 in frames.frames.iter() {
            for image in decoder.decode(&h264.data)? {
                // TODO: just process the last frame
                if image.to_fmt(rgb, i420).is_ok() {
                    ret = true;
                }
            }
        }
        return Ok(ret);
    }

    #[cfg(feature = "vram")]
    fn handle_vram_video_frame(
        decoder: &mut VRamDecoder,
        frames: &EncodedVideoFrames,
        texture: &mut ImageTexture,
    ) -> ResultType<bool> {
        let mut ret = false;
        for h26x in frames.frames.iter() {
            for image in decoder.decode(&h26x.data)? {
                *texture = ImageTexture {
                    texture: image.frame.texture,
                    w: image.frame.width as _,
                    h: image.frame.height as _,
                };
                ret = true;
            }
        }
        return Ok(ret);
    }

    // rgb [in/out] fmt and stride must be set in ImageRgb
    #[cfg(feature = "mediacodec")]
    fn handle_mediacodec_video_frame(
        decoder: &mut MediaCodecDecoder,
        frames: &EncodedVideoFrames,
        rgb: &mut ImageRgb,
    ) -> ResultType<bool> {
        let mut ret = false;
        for h264 in frames.frames.iter() {
            return decoder.decode(&h264.data, rgb);
        }
        return Ok(false);
    }

    fn preference(id: Option<&str>) -> (PreferCodec, Chroma) {
        let id = id.unwrap_or_default();
        if id.is_empty() {
            return (PreferCodec::Auto, Chroma::I420);
        }
        let options = match PeerConfig::load(id) {
            Ok(config) => config.options,
            Err(err) => {
                log::error!("The codec preference could not be read: {err}");
                Default::default()
            }
        };
        let codec = match options.get("codec-preference").map(String::as_str) {
            Some("vp8") => PreferCodec::VP8,
            Some("vp9") => PreferCodec::VP9,
            _ => PreferCodec::Auto,
        };
        let chroma = if options.get("i444").map(String::as_str) == Some("Y") {
            Chroma::I444
        } else {
            Chroma::I420
        };
        (codec, chroma)
    }
}

#[cfg(any(feature = "hwcodec", feature = "mediacodec"))]
pub fn enable_hwcodec_option() -> bool {
    use hbb_common::config::keys::OPTION_ENABLE_HWCODEC;

    if !cfg!(target_os = "ios") {
        return option2bool(
            OPTION_ENABLE_HWCODEC,
            &Config::get_option(OPTION_ENABLE_HWCODEC),
        );
    }
    false
}
#[cfg(feature = "vram")]
pub fn enable_vram_option(encode: bool) -> bool {
    use hbb_common::config::keys::OPTION_ENABLE_HWCODEC;

    if cfg!(windows) {
        let enable = option2bool(
            OPTION_ENABLE_HWCODEC,
            &Config::get_option(OPTION_ENABLE_HWCODEC),
        );
        if encode {
            enable && enable_directx_capture()
        } else {
            enable && allow_d3d_render()
        }
    } else {
        false
    }
}

#[cfg(windows)]
pub fn enable_directx_capture() -> bool {
    use hbb_common::config::keys::OPTION_ENABLE_DIRECTX_CAPTURE as OPTION;
    option2bool(OPTION, &Config::get_option(OPTION))
}

#[cfg(windows)]
pub fn allow_d3d_render() -> bool {
    use hbb_common::config::keys::OPTION_ALLOW_D3D_RENDER as OPTION;
    option2bool(OPTION, &hbb_common::config::LocalConfig::get_option(OPTION))
}

mod quality;
pub use self::quality::{Quality, BR_BALANCED, BR_BEST, BR_SPEED};

pub fn base_bitrate(width: u32, height: u32) -> u32 {
    const RESOLUTION_PRESETS: &[(u32, u32, u32)] = &[
        (640, 480, 400),     // VGA, 307k pixels
        (800, 600, 500),     // SVGA, 480k pixels
        (1024, 768, 800),    // XGA, 786k pixels
        (1280, 720, 1000),   // 720p, 921k pixels
        (1366, 768, 1100),   // HD, 1049k pixels
        (1440, 900, 1300),   // WXGA+, 1296k pixels
        (1600, 900, 1500),   // HD+, 1440k pixels
        (1920, 1080, 2073),  // 1080p, 2073k pixels
        (2048, 1080, 2200),  // 2K DCI, 2211k pixels
        (2560, 1440, 3000),  // 2K QHD, 3686k pixels
        (3440, 1440, 4000),  // UWQHD, 4953k pixels
        (3840, 2160, 5000),  // 4K UHD, 8294k pixels
        (7680, 4320, 12000), // 8K UHD, 33177k pixels
    ];
    let pixels = u64::from(width) * u64::from(height);

    let (preset_pixels, preset_bitrate) = RESOLUTION_PRESETS
        .iter()
        .map(|(w, h, bitrate)| (u64::from(*w) * u64::from(*h), bitrate))
        .min_by_key(|(preset_pixels, _)| {
            if *preset_pixels >= pixels {
                preset_pixels - pixels
            } else {
                pixels - preset_pixels
            }
        })
        .unwrap_or((1920 * 1080, &2073)); // default 1080p

    let bitrate = (*preset_bitrate as f32 * (pixels as f32 / preset_pixels as f32)).round() as u32;

    bitrate
}

pub fn codec_thread_num(limit: usize) -> usize {
    let max: usize = num_cpus::get();
    let mut res;
    let info;
    let mut s = System::new();
    s.refresh_memory();
    let memory = s.available_memory() / 1024 / 1024 / 1024;
    #[cfg(windows)]
    {
        res = 0;
        let percent = hbb_common::platform::windows::cpu_uage_one_minute();
        info = format!("cpu usage: {:?}", percent);
        if let Some(pecent) = percent {
            if pecent < 100.0 {
                res = ((100.0 - pecent) * (max as f64) / 200.0).round() as usize;
            }
        }
    }
    #[cfg(not(windows))]
    {
        s.refresh_cpu_usage();
        // https://man7.org/linux/man-pages/man3/getloadavg.3.html
        let avg = s.load_average();
        info = format!("cpu loadavg: {}", avg.one);
        res = (((max as f64) - avg.one) * 0.5).round() as usize;
    }
    res = std::cmp::min(res, max / 2);
    res = std::cmp::min(res, memory as usize / 2);
    //  Use common thread count
    res = match res {
        _ if res >= 64 => 64,
        _ if res >= 32 => 32,
        _ if res >= 16 => 16,
        _ if res >= 8 => 8,
        _ if res >= 4 => 4,
        _ if res >= 2 => 2,
        _ => 1,
    };
    // https://chromium.googlesource.com/webm/libvpx/+/refs/heads/main/vp8/vp8_cx_iface.c#148
    // https://chromium.googlesource.com/webm/libvpx/+/refs/heads/main/vp9/vp9_cx_iface.c#190
    // https://github.com/FFmpeg/FFmpeg/blob/7c16bf0829802534004326c8e65fb6cdbdb634fa/libavcodec/pthread.c#L65
    // https://github.com/FFmpeg/FFmpeg/blob/7c16bf0829802534004326c8e65fb6cdbdb634fa/libavcodec/pthread_internal.h#L26
    // libvpx: MAX_NUM_THREADS = 64
    // ffmpeg: MAX_AUTO_THREADS = 16
    res = std::cmp::min(res, limit);
    // avoid frequent log
    let log = match THREAD_LOG_TIME.lock().unwrap().clone() {
        Some(instant) => instant.elapsed().as_secs() > 1,
        None => true,
    };
    if log {
        log::info!("cpu num: {max}, {info}, available memory: {memory}G, codec thread: {res}");
        *THREAD_LOG_TIME.lock().unwrap() = Some(Instant::now());
    }
    res
}

pub fn av1_supported_by_policy() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::{
        validate_native_video_frame_lengths, Decoder, Encoder, EncoderCfg, PeerDecoding,
        ENCODE_CODEC_FORMAT, MAX_NATIVE_VIDEO_BATCH_BYTES, MAX_NATIVE_VIDEO_FRAME_BYTES,
        MAX_NATIVE_VIDEO_SUBFRAMES, PEER_DECODINGS, USABLE_ENCODING,
    };
    use crate::{
        vpxcodec::{VpxEncoderConfig, VpxVideoCodecId},
        CodecFormat, ImageFormat, ImageRgb, ImageTexture, STRIDE_ALIGN,
    };
    use hbb_common::message_proto::{
        supported_decoding::PreferCodec, video_frame, Chroma, CodecAbility, EncodedVideoFrame,
        EncodedVideoFrames, SupportedDecoding,
    };
    use std::sync::Mutex;

    static ENCODER_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reset_encoder_state() {
        PEER_DECODINGS.lock().unwrap().clear();
        *ENCODE_CODEC_FORMAT.lock().unwrap() = CodecFormat::VP9;
        *USABLE_ENCODING.lock().unwrap() = None;
    }

    #[test]
    fn native_video_lengths_accept_normal_batch() {
        assert!(validate_native_video_frame_lengths("test", [1024usize, 2048]).is_ok());
    }

    #[test]
    fn native_video_lengths_reject_oversize_subframe() {
        assert!(
            validate_native_video_frame_lengths("test", [MAX_NATIVE_VIDEO_FRAME_BYTES + 1])
                .is_err()
        );
    }

    #[test]
    fn native_video_lengths_reject_oversize_batch() {
        assert!(validate_native_video_frame_lengths(
            "test",
            [
                MAX_NATIVE_VIDEO_BATCH_BYTES / 2,
                MAX_NATIVE_VIDEO_BATCH_BYTES / 2 + 1
            ],
        )
        .is_err());
    }

    #[test]
    fn native_video_lengths_reject_too_many_subframes() {
        let lengths = std::iter::repeat(1usize).take(MAX_NATIVE_VIDEO_SUBFRAMES + 1);
        assert!(validate_native_video_frame_lengths("test", lengths).is_err());
    }

    #[test]
    fn encoder_negotiation_rejects_explicit_no_decoder_advertisement() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();

        let _peer = PeerDecoding::new(Some(SupportedDecoding::default()));

        assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);
    }

    #[test]
    fn encoder_negotiation_keeps_legacy_vp9_when_peer_sends_no_advertisement() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();

        let _peer = PeerDecoding::new(None);

        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }

    fn only(format: CodecFormat) -> SupportedDecoding {
        SupportedDecoding {
            ability_vp8: (format == CodecFormat::VP8) as i32,
            ability_vp9: (format == CodecFormat::VP9) as i32,
            ability_av1: (format == CodecFormat::AV1) as i32,
            ..Default::default()
        }
    }

    #[test]
    fn encoder_negotiation_never_takes_the_codec_from_an_earlier_peer() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        for served in [CodecFormat::VP8, CodecFormat::VP9].iter().copied() {
            for other in [
                CodecFormat::Unknown,
                CodecFormat::VP8,
                CodecFormat::VP9,
                CodecFormat::AV1,
            ]
            .iter()
            .copied()
            {
                reset_encoder_state();
                let first = PeerDecoding::new(Some(only(served)));
                let second = PeerDecoding::new(Some(only(other)));
                assert_eq!(Encoder::negotiated_codec(), served, "joined by {:?}", other);
                assert!(first.is_served());
                assert_eq!(second.is_served(), other == served);
                second.declare(SupportedDecoding::default());
                second.declare(only(other));
                assert_eq!(
                    Encoder::negotiated_codec(),
                    served,
                    "updated to {:?}",
                    other
                );
                drop(second);
                assert_eq!(Encoder::negotiated_codec(), served);
                drop(first);
            }
        }
    }

    #[test]
    fn encoder_negotiation_moves_all_peers_to_a_codec_they_share() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();
        let both = SupportedDecoding {
            ability_vp8: 1,
            ability_vp9: 1,
            prefer: PreferCodec::VP9.into(),
            ..Default::default()
        };

        let _first = PeerDecoding::new(Some(both));
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
        let second = PeerDecoding::new(Some(only(CodecFormat::VP8)));
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP8);
        drop(second);
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }

    #[test]
    fn encoder_negotiation_keeps_a_place_while_the_decoders_stay_the_same() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();

        let first = PeerDecoding::new(Some(only(CodecFormat::VP8)));
        let second = PeerDecoding::new(Some(only(CodecFormat::VP9)));
        first.declare(SupportedDecoding {
            prefer: PreferCodec::VP8.into(),
            prefer_chroma: Chroma::I444.into(),
            ..only(CodecFormat::VP8)
        });
        assert!(first.is_served() && !second.is_served());
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP8);

        first.declare(SupportedDecoding::default());
        first.declare(only(CodecFormat::VP8));
        assert!(!first.is_served() && second.is_served());
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }

    #[test]
    fn encoder_negotiation_is_not_overwritten_by_an_older_fallback() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();
        let config = |codec| {
            EncoderCfg::VPX(VpxEncoderConfig {
                width: 64,
                height: 64,
                #[cfg(target_os = "android")]
                android_scale: 1,
                quality: 1.0,
                codec,
                keyframe_interval: None,
            })
        };

        let peer = PeerDecoding::new(None);
        let read = Encoder::negotiated_codec();
        peer.declare(only(CodecFormat::VP8));
        assert_eq!(
            Encoder::set_fallback(read, &config(VpxVideoCodecId::VP9)),
            CodecFormat::VP9
        );
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP8);

        assert_eq!(
            Encoder::set_fallback(CodecFormat::VP8, &config(VpxVideoCodecId::VP9)),
            CodecFormat::VP9
        );
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }

    #[test]
    fn encoder_negotiation_ends_a_declaration_with_its_owner() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();

        let peer = PeerDecoding::new(None);
        peer.declare(only(CodecFormat::VP8));
        assert_eq!(PEER_DECODINGS.lock().unwrap().len(), 1);
        drop(peer);

        assert!(PEER_DECODINGS.lock().unwrap().is_empty());
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);
    }

    #[test]
    fn i444_is_decided_by_the_peers_that_can_decode_it() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();
        let config = EncoderCfg::VPX(VpxEncoderConfig {
            width: 64,
            height: 64,
            #[cfg(target_os = "android")]
            android_scale: 1,
            quality: 1.0,
            codec: VpxVideoCodecId::VP9,
            keyframe_interval: None,
        });
        assert!(!Encoder::use_i444(&config));

        let mut i444 = only(CodecFormat::VP9);
        i444.prefer_chroma = Chroma::I444.into();
        i444.i444 = Some(CodecAbility {
            vp9: true,
            ..Default::default()
        })
        .into();
        let _viewer = PeerDecoding::new(Some(i444));
        assert!(Encoder::use_i444(&config));
        let _unserved = PeerDecoding::new(Some(SupportedDecoding::default()));
        assert!(Encoder::use_i444(&config));
        let _i420 = PeerDecoding::new(None);
        assert!(!Encoder::use_i444(&config));
    }

    #[test]
    fn av1_policy_is_not_advertised_or_negotiated() {
        let _guard = ENCODER_TEST_LOCK.lock().unwrap();
        reset_encoder_state();

        let encoding = Encoder::supported_encoding();
        assert!(!encoding.av1);
        assert!(!encoding.i444.av1);

        let decoding = Decoder::supported_decodings(None, false, None, &Vec::new());
        assert_eq!(decoding.ability_av1, 0);
        assert!(!decoding.i444.av1);

        let peer = PeerDecoding::new(Some(SupportedDecoding {
            ability_av1: 1,
            prefer: PreferCodec::AV1.into(),
            ..Default::default()
        }));
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);

        peer.declare(SupportedDecoding {
            ability_vp9: 1,
            ability_av1: 1,
            prefer: PreferCodec::AV1.into(),
            ..Default::default()
        });
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }

    #[test]
    fn av1_decoder_is_policy_disabled() {
        let mut decoder = Decoder::new(CodecFormat::AV1, None);
        assert!(!decoder.valid());

        let mut rgb = ImageRgb::new(ImageFormat::ARGB, STRIDE_ALIGN);
        let mut texture = ImageTexture::default();
        let mut pixelbuffer = false;
        let mut chroma = None;
        let frame = video_frame::Union::Av1s(EncodedVideoFrames {
            frames: vec![EncodedVideoFrame {
                data: vec![0; 8].into(),
                key: true,
                ..Default::default()
            }],
            ..Default::default()
        });

        assert!(decoder
            .handle_video_frame(&frame, &mut rgb, &mut texture, &mut pixelbuffer, &mut chroma)
            .is_err());
    }
}
