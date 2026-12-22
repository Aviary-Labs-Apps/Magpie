//! Stream demuxer for the `scrcpy-server` 5.0.1 video and audio sockets.
//!
//! The reverse-mode wire layout (see `legacy/main.js`, lines 357-522) is:
//! - video stream header: 80 bytes (`[0..63]` device name, `[64..67]` codec
//!   id, `[68..71]` flags word, `[72..75]` width, `[76..79]` height)
//! - audio stream header: 68 bytes (64-byte device name + 4-byte codec id)
//! - frame packets: a 12-byte frame header (`[0..7]` pts/flags, `[8..11]`
//!   payload size) followed by `payload_size` payload bytes.
//!
//! The header layout is explicitly parameterized via [`StreamHeaderMode`]:
//! `include_device_meta` selects the 64-byte device name, `has_video_flags_word`
//! selects the 4-byte flags word in the video header, and `expect_dummy_byte`
//! skips one trailing byte after the header (forward mode).
//!
//! Design decision (config packets): config/parameter-set payloads (frame
//! headers with `is_config`, or video payloads with no VCL NAL) are cached
//! (see `cached_config` / `last_codec_config`) but not emitted as packets.
//! The cached parameter sets are prepended onto the data of the next slice
//! packet, which is then flagged `is_keyframe = true`. Audio config packets
//! (OpusHead / AAC AudioSpecificConfig) are preserved as
//! `AudioPacket { is_config: true }`.

use bytes::{Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::{AudioCodec, FrameMeta, ScrcpyError, VideoCodec, parse_frame_meta};

/// Maximum video frame payload size (32 MiB).
pub const MAX_VIDEO_PACKET_SIZE: u32 = 32 * 1024 * 1024;
/// Maximum audio frame payload size (4 MiB).
pub const MAX_AUDIO_PACKET_SIZE: u32 = 4 * 1024 * 1024;

/// Maximum accepted video dimension (0 is rejected).
const MAX_DIMENSION: u32 = 16384;

/// Frame header length: 8 bytes of pts/flags plus 4 bytes of payload size.
const FRAME_HEADER_LEN: usize = 12;

// ---------------------------------------------------------------------------
// Public wire types
// ---------------------------------------------------------------------------

/// Parsed video stream header (80-byte reverse-mode layout by default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoStreamHeader {
    /// NUL-padded UTF-8 device name, when the header includes the meta block.
    pub device_name: Option<String>,
    pub codec: VideoCodec,
    pub flags: u32,
    pub width: u32,
    pub height: u32,
}

/// Parsed audio stream header (68-byte reverse-mode layout by default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStreamHeader {
    /// NUL-padded UTF-8 device name, when the header includes the meta block.
    pub device_name: Option<String>,
    pub codec: AudioCodec,
}

/// Explicit parameterization of the scrcpy-server stream header layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamHeaderMode {
    /// Include the 64-byte NUL-padded device name before the codec id.
    pub include_device_meta: bool,
    /// Skip one trailing dummy byte after the header (forward mode).
    pub expect_dummy_byte: bool,
    /// For video headers, read the 4-byte flags word before width/height.
    pub has_video_flags_word: bool,
}

impl StreamHeaderMode {
    /// The verified `scrcpy-server 5.0.1` reverse-mode layout: device meta
    /// included, no dummy byte, and a video flags word.
    pub fn reverse() -> Self {
        Self {
            include_device_meta: true,
            expect_dummy_byte: false,
            has_video_flags_word: true,
        }
    }

    /// Total header byte count for the given stream (video when `is_video`).
    pub fn header_len(&self, is_video: bool) -> usize {
        if !self.include_device_meta {
            if is_video {
                if self.has_video_flags_word { 16 } else { 12 }
            } else {
                4
            }
        } else if is_video {
            if self.has_video_flags_word { 80 } else { 76 }
        } else {
            68
        }
    }
}

/// A demuxed video packet: one frame (or config) payload with its metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoPacket {
    pub data: Bytes,
    pub pts_us: u64,
    pub is_keyframe: bool,
    pub is_config: bool,
}

/// A demuxed audio packet: one frame payload with its metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioPacket {
    pub data: Bytes,
    pub pts_us: u64,
    pub is_config: bool,
}

// ---------------------------------------------------------------------------
// Shared parsing helpers
// ---------------------------------------------------------------------------

/// Stage of the incremental stream state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Waiting for the stream header bytes.
    Header,
    /// Waiting for the next 12-byte frame header.
    FrameHeader,
    /// Waiting for the payload of the frame whose frame header was consumed.
    FramePayload {
        size: usize,
        pts_us: u64,
        is_keyframe: bool,
        is_config: bool,
    },
}

/// Copies exactly `N` bytes from `buf[start..]` into a stack array.
fn take_array<const N: usize>(buf: &[u8], start: usize) -> Result<[u8; N], ScrcpyError> {
    if buf.len() < start + N {
        return Err(ScrcpyError::MalformedPacket(format!(
            "truncated header: need {N} bytes at offset {start}"
        )));
    }
    let mut out = [0_u8; N];
    out.copy_from_slice(&buf[start..start + N]);
    Ok(out)
}

/// Extracts the NUL-terminated codec id text from a 4-byte raw field.
fn codec_id_str(raw: &[u8; 4]) -> &str {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(4);
    std::str::from_utf8(&raw[..end]).unwrap_or("")
}

/// Decodes a NUL-padded 64-byte device name field.
fn decode_device_name(raw: &[u8; 64]) -> Option<String> {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(64);
    if end == 0 {
        None
    } else {
        Some(String::from_utf8_lossy(&raw[..end]).into_owned())
    }
}

/// Parses a raw 4-byte video codec id, accepting `"h264"`, `"h265"`/`"hevc"`,
/// and `"av1"`/`"av01"` (NUL-padded variants included).
pub fn parse_video_codec_id(raw: &[u8; 4]) -> Result<VideoCodec, ScrcpyError> {
    match codec_id_str(raw) {
        "h264" => Ok(VideoCodec::H264),
        "h265" | "hevc" => Ok(VideoCodec::H265),
        "av1" | "av01" => Ok(VideoCodec::Av1),
        other => Err(ScrcpyError::MalformedPacket(format!(
            "unknown video codec id: {other:?}"
        ))),
    }
}

/// Parses a raw 4-byte audio codec id, accepting `"opus"`, `"aac"`, and `"raw"`.
pub fn parse_audio_codec_id(raw: &[u8; 4]) -> Result<AudioCodec, ScrcpyError> {
    match codec_id_str(raw) {
        "opus" => Ok(AudioCodec::Opus),
        "aac" => Ok(AudioCodec::Aac),
        "raw" => Ok(AudioCodec::Raw),
        other => Err(ScrcpyError::MalformedPacket(format!(
            "unknown audio codec id: {other:?}"
        ))),
    }
}

fn parse_video_stream_header(
    bytes: &[u8],
    mode: &StreamHeaderMode,
) -> Result<VideoStreamHeader, ScrcpyError> {
    let mut offset = 0;
    let device_name = if mode.include_device_meta {
        let raw = take_array::<64>(bytes, offset)?;
        offset += 64;
        decode_device_name(&raw)
    } else {
        None
    };
    let raw_codec = take_array::<4>(bytes, offset)?;
    offset += 4;
    let codec = parse_video_codec_id(&raw_codec)?;
    let mut flags = 0;
    if mode.has_video_flags_word {
        let raw_flags = take_array::<4>(bytes, offset)?;
        flags = u32::from_be_bytes(raw_flags);
        offset += 4;
    }
    let raw_width = take_array::<4>(bytes, offset)?;
    let width = u32::from_be_bytes(raw_width);
    offset += 4;
    let raw_height = take_array::<4>(bytes, offset)?;
    let height = u32::from_be_bytes(raw_height);
    if width == 0 || width > MAX_DIMENSION || height == 0 || height > MAX_DIMENSION {
        return Err(ScrcpyError::MalformedPacket(format!(
            "invalid video dimensions {width}x{height}"
        )));
    }
    Ok(VideoStreamHeader {
        device_name,
        codec,
        flags,
        width,
        height,
    })
}

fn parse_audio_stream_header(
    bytes: &[u8],
    mode: &StreamHeaderMode,
) -> Result<AudioStreamHeader, ScrcpyError> {
    let mut offset = 0;
    let device_name = if mode.include_device_meta {
        let raw = take_array::<64>(bytes, offset)?;
        offset += 64;
        decode_device_name(&raw)
    } else {
        None
    };
    let raw_codec = take_array::<4>(bytes, offset)?;
    let codec = parse_audio_codec_id(&raw_codec)?;
    Ok(AudioStreamHeader { device_name, codec })
}

/// Parses a consumed 12-byte frame header (caller guarantees 12 bytes).
fn parse_frame_header(bytes: &[u8]) -> FrameMeta {
    let mut arr = [0_u8; FRAME_HEADER_LEN];
    arr.copy_from_slice(&bytes[..FRAME_HEADER_LEN]);
    parse_frame_meta(&arr)
}

/// Scans Annex-B NAL units and returns true when any NAL matches `is_vcl`.
fn has_nal_with_type(payload: &[u8], is_vcl: fn(u8) -> bool) -> bool {
    let mut i = 0;
    while i + 2 < payload.len() {
        if payload[i] == 0 && payload[i + 1] == 0 && payload[i + 2] == 1 {
            if i + 3 < payload.len() && is_vcl(payload[i + 3]) {
                return true;
            }
            i += 3;
        } else if i + 3 < payload.len()
            && payload[i] == 0
            && payload[i + 1] == 0
            && payload[i + 2] == 0
            && payload[i + 3] == 1
        {
            if i + 4 < payload.len() && is_vcl(payload[i + 4]) {
                return true;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    false
}

/// Returns true when the payload contains a slice NAL for the codec:
/// H.264: NAL types 1 (non-IDR) and 5 (IDR); H.265: VCL types 0..=21;
/// AV1: NAL types 1..=5.
pub fn contains_video_slice_nal(codec: VideoCodec, payload: &[u8]) -> bool {
    match codec {
        VideoCodec::H264 => has_nal_with_type(payload, |nal| {
            let nal_type = nal & 0x1F;
            nal_type == 1 || nal_type == 5
        }),
        VideoCodec::H265 => has_nal_with_type(payload, |nal| {
            let nal_type = (nal >> 1) & 0x3F;
            nal_type <= 21
        }),
        VideoCodec::Av1 => has_nal_with_type(payload, |nal| {
            let nal_type = nal & 0x1F;
            (1..=5).contains(&nal_type)
        }),
    }
}

/// Concatenates two `Bytes` values into a single owned `Bytes`.
fn concat_bytes(prefix: &Bytes, suffix: &Bytes) -> Bytes {
    let mut out = Vec::with_capacity(prefix.len() + suffix.len());
    out.extend_from_slice(prefix);
    out.extend_from_slice(suffix);
    Bytes::from(out)
}

// ---------------------------------------------------------------------------
// VideoDemuxer
// ---------------------------------------------------------------------------

/// Incremental demuxer for one scrcpy-server video socket.
pub struct VideoDemuxer {
    mode: StreamHeaderMode,
    buf: BytesMut,
    stage: Stage,
    header: Option<VideoStreamHeader>,
    cached_config: Option<Bytes>,
    last_codec_config: Option<Bytes>,
    config_pending: bool,
}

impl VideoDemuxer {
    /// Creates a demuxer parameterized by `mode`.
    pub fn new(mode: StreamHeaderMode) -> Self {
        Self {
            mode,
            buf: BytesMut::with_capacity(64 * 1024),
            stage: Stage::Header,
            header: None,
            cached_config: None,
            last_codec_config: None,
            config_pending: false,
        }
    }

    /// Feeds raw socket bytes and returns every video packet that became
    /// complete during this call.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<VideoPacket>, ScrcpyError> {
        self.buf.extend_from_slice(bytes);
        let mut packets = Vec::new();
        while let Some(packet) = self.try_extract()? {
            packets.push(packet);
        }
        Ok(packets)
    }

    /// Returns the parsed stream header, if the header was consumed.
    pub fn header(&self) -> Option<&VideoStreamHeader> {
        self.header.as_ref()
    }

    /// Returns the cached codec parameter set bytes (concatenated configs).
    pub fn cached_config(&self) -> Option<&Bytes> {
        self.cached_config.as_ref()
    }

    /// Returns the most recent single config payload.
    pub fn last_codec_config(&self) -> Option<&Bytes> {
        self.last_codec_config.as_ref()
    }

    fn header_total_len(&self) -> usize {
        self.mode.header_len(true) + usize::from(self.mode.expect_dummy_byte)
    }

    fn is_clean_stream_state(&self) -> bool {
        self.buf.is_empty() && matches!(self.stage, Stage::Header | Stage::FrameHeader)
    }

    /// Advances the state machine over buffered bytes until a packet is
    /// available or more bytes are required.
    fn try_extract(&mut self) -> Result<Option<VideoPacket>, ScrcpyError> {
        loop {
            match self.stage {
                Stage::Header => {
                    let need = self.header_total_len();
                    if self.buf.len() < need {
                        return Ok(None);
                    }
                    let hdr = self.buf.split_to(need);
                    let header = parse_video_stream_header(&hdr, &self.mode)?;
                    tracing::debug!(
                        "parsed scrcpy video stream header for codec {:?}",
                        header.codec
                    );
                    self.header = Some(header);
                    self.stage = Stage::FrameHeader;
                }
                Stage::FrameHeader => {
                    if self.buf.len() < FRAME_HEADER_LEN {
                        return Ok(None);
                    }
                    let hdr = self.buf.split_to(FRAME_HEADER_LEN);
                    let meta = parse_frame_header(&hdr);
                    if meta.payload_size > MAX_VIDEO_PACKET_SIZE {
                        return Err(ScrcpyError::MalformedPacket(format!(
                            "video payload size {} exceeds maximum {}",
                            meta.payload_size, MAX_VIDEO_PACKET_SIZE
                        )));
                    }
                    if meta.payload_size == 0 {
                        // Empty payloads are ignored without stalling.
                        continue;
                    }
                    self.stage = Stage::FramePayload {
                        size: meta.payload_size as usize,
                        pts_us: meta.pts_us,
                        is_keyframe: meta.is_keyframe,
                        is_config: meta.is_config,
                    };
                }
                Stage::FramePayload {
                    size,
                    pts_us,
                    is_keyframe,
                    is_config,
                } => {
                    if self.buf.len() < size {
                        return Ok(None);
                    }
                    let data: Bytes = self.buf.split_to(size).freeze();
                    let has_slice = if is_config {
                        false
                    } else {
                        match &self.header {
                            Some(header) => contains_video_slice_nal(header.codec, &data),
                            None => {
                                return Err(ScrcpyError::MalformedPacket(
                                    "video frame payload before stream header".into(),
                                ));
                            }
                        }
                    };
                    if is_config || !has_slice {
                        // Config / parameter-set packet: cache it and wait
                        // for the next slice packet.
                        self.cache_config(data);
                        self.stage = Stage::FrameHeader;
                        continue;
                    }
                    // Slice packet: prepend any cached config bytes and
                    // force the keyframe flag for the first slice after a
                    // config.
                    let mut data = data;
                    let mut is_keyframe = is_keyframe;
                    if self.config_pending {
                        if let Some(config) = self.cached_config.clone() {
                            data = concat_bytes(&config, &data);
                        }
                        self.config_pending = false;
                        is_keyframe = true;
                    }
                    self.stage = Stage::FrameHeader;
                    return Ok(Some(VideoPacket {
                        data,
                        pts_us,
                        is_keyframe,
                        is_config: false,
                    }));
                }
            }
        }
    }

    fn cache_config(&mut self, data: Bytes) {
        self.last_codec_config = Some(data.clone());
        tracing::debug!("cached scrcpy video codec config ({} bytes)", data.len());
        match self.cached_config.as_ref() {
            Some(cached) => {
                self.cached_config = Some(concat_bytes(cached, &data));
            }
            None => {
                self.cached_config = Some(data);
            }
        }
        self.config_pending = true;
    }

    /// Reads the next video packet, blocking for more socket bytes when
    /// needed. Returns `Ok(None)` on a clean EOF.
    pub async fn read_next<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> Result<Option<VideoPacket>, ScrcpyError> {
        loop {
            match self.try_extract()? {
                Some(packet) => return Ok(Some(packet)),
                None => {
                    let mut scratch = BytesMut::new();
                    let read = reader.read_buf(&mut scratch).await?;
                    if read == 0 {
                        if !self.is_clean_stream_state() {
                            return Err(ScrcpyError::MalformedPacket(
                                "truncated scrcpy video stream".into(),
                            ));
                        }
                        return Ok(None);
                    }
                    self.buf.extend_from_slice(&scratch);
                }
            }
        }
    }

    /// Reads the stream header from the reader (unless already parsed).
    pub async fn read_header<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> Result<VideoStreamHeader, ScrcpyError> {
        if self.header.is_none() {
            loop {
                let need = self.header_total_len();
                if self.buf.len() >= need {
                    let hdr = self.buf.split_to(need);
                    let header = parse_video_stream_header(&hdr, &self.mode)?;
                    tracing::debug!(
                        "parsed scrcpy video stream header for codec {:?}",
                        header.codec
                    );
                    self.header = Some(header);
                    self.stage = Stage::FrameHeader;
                    break;
                }
                let mut scratch = BytesMut::new();
                let read = reader.read_buf(&mut scratch).await?;
                if read == 0 {
                    return Err(ScrcpyError::MalformedPacket(
                        "unexpected EOF while reading video stream header".into(),
                    ));
                }
                self.buf.extend_from_slice(&scratch);
            }
        }
        match self.header.as_ref() {
            Some(header) => Ok(header.clone()),
            None => Err(ScrcpyError::MalformedPacket(
                "video stream header was not parsed".into(),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// AudioDemuxer
// ---------------------------------------------------------------------------

/// Incremental demuxer for one scrcpy-server audio socket.
pub struct AudioDemuxer {
    mode: StreamHeaderMode,
    buf: BytesMut,
    stage: Stage,
    header: Option<AudioStreamHeader>,
}

impl AudioDemuxer {
    /// Creates an audio demuxer parameterized by `mode`.
    pub fn new(mode: StreamHeaderMode) -> Self {
        Self {
            mode,
            buf: BytesMut::with_capacity(16 * 1024),
            stage: Stage::Header,
            header: None,
        }
    }

    /// Feeds raw socket bytes and returns every audio packet that became
    /// complete during this call.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<AudioPacket>, ScrcpyError> {
        self.buf.extend_from_slice(bytes);
        let mut packets = Vec::new();
        while let Some(packet) = self.try_extract()? {
            packets.push(packet);
        }
        Ok(packets)
    }

    /// Returns the parsed audio stream header, if the header was consumed.
    pub fn header(&self) -> Option<&AudioStreamHeader> {
        self.header.as_ref()
    }

    fn header_total_len(&self) -> usize {
        self.mode.header_len(false) + usize::from(self.mode.expect_dummy_byte)
    }

    fn is_clean_stream_state(&self) -> bool {
        self.buf.is_empty() && matches!(self.stage, Stage::Header | Stage::FrameHeader)
    }

    /// Advances the state machine over buffered bytes until a packet is
    /// available or more bytes are required.
    fn try_extract(&mut self) -> Result<Option<AudioPacket>, ScrcpyError> {
        loop {
            match self.stage {
                Stage::Header => {
                    let need = self.header_total_len();
                    if self.buf.len() < need {
                        return Ok(None);
                    }
                    let hdr = self.buf.split_to(need);
                    let header = parse_audio_stream_header(&hdr, &self.mode)?;
                    tracing::debug!(
                        "parsed scrcpy audio stream header for codec {:?}",
                        header.codec
                    );
                    self.header = Some(header);
                    self.stage = Stage::FrameHeader;
                }
                Stage::FrameHeader => {
                    if self.buf.len() < FRAME_HEADER_LEN {
                        return Ok(None);
                    }
                    let hdr = self.buf.split_to(FRAME_HEADER_LEN);
                    let meta = parse_frame_header(&hdr);
                    if meta.payload_size > MAX_AUDIO_PACKET_SIZE {
                        return Err(ScrcpyError::MalformedPacket(format!(
                            "audio payload size {} exceeds maximum {}",
                            meta.payload_size, MAX_AUDIO_PACKET_SIZE
                        )));
                    }
                    if meta.payload_size == 0 {
                        // Empty payloads are ignored without stalling.
                        continue;
                    }
                    self.stage = Stage::FramePayload {
                        size: meta.payload_size as usize,
                        pts_us: meta.pts_us,
                        is_keyframe: meta.is_keyframe,
                        is_config: meta.is_config,
                    };
                }
                Stage::FramePayload {
                    size,
                    pts_us,
                    is_config,
                    ..
                } => {
                    if self.buf.len() < size {
                        return Ok(None);
                    }
                    let data: Bytes = self.buf.split_to(size).freeze();
                    self.stage = Stage::FrameHeader;
                    return Ok(Some(AudioPacket {
                        data,
                        pts_us,
                        is_config,
                    }));
                }
            }
        }
    }

    /// Reads the next audio packet, blocking for more socket bytes when
    /// needed. Returns `Ok(None)` on a clean EOF.
    pub async fn read_next<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> Result<Option<AudioPacket>, ScrcpyError> {
        loop {
            match self.try_extract()? {
                Some(packet) => return Ok(Some(packet)),
                None => {
                    let mut scratch = BytesMut::new();
                    let read = reader.read_buf(&mut scratch).await?;
                    if read == 0 {
                        if !self.is_clean_stream_state() {
                            return Err(ScrcpyError::MalformedPacket(
                                "truncated scrcpy audio stream".into(),
                            ));
                        }
                        return Ok(None);
                    }
                    self.buf.extend_from_slice(&scratch);
                }
            }
        }
    }

    /// Reads the audio stream header from the reader (unless already parsed).
    pub async fn read_header<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
    ) -> Result<AudioStreamHeader, ScrcpyError> {
        if self.header.is_none() {
            loop {
                let need = self.header_total_len();
                if self.buf.len() >= need {
                    let hdr = self.buf.split_to(need);
                    let header = parse_audio_stream_header(&hdr, &self.mode)?;
                    tracing::debug!(
                        "parsed scrcpy audio stream header for codec {:?}",
                        header.codec
                    );
                    self.header = Some(header);
                    self.stage = Stage::FrameHeader;
                    break;
                }
                let mut scratch = BytesMut::new();
                let read = reader.read_buf(&mut scratch).await?;
                if read == 0 {
                    return Err(ScrcpyError::MalformedPacket(
                        "unexpected EOF while reading audio stream header".into(),
                    ));
                }
                self.buf.extend_from_slice(&scratch);
            }
        }
        match self.header.as_ref() {
            Some(header) => Ok(header.clone()),
            None => Err(ScrcpyError::MalformedPacket(
                "audio stream header was not parsed".into(),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn name_field(name: &str) -> [u8; 64] {
        let mut buf = [0_u8; 64];
        let bytes = name.as_bytes();
        buf[..bytes.len()].copy_from_slice(bytes);
        buf
    }

    fn video_header_wire(
        device: &str,
        codec: &[u8; 4],
        flags: u32,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&name_field(device));
        v.extend_from_slice(codec);
        v.extend_from_slice(&flags.to_be_bytes());
        v.extend_from_slice(&width.to_be_bytes());
        v.extend_from_slice(&height.to_be_bytes());
        v
    }

    fn audio_header_wire(device: &str, codec: &[u8; 4]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&name_field(device));
        v.extend_from_slice(codec);
        v
    }

    fn frame_header_wire(
        is_config: bool,
        is_keyframe: bool,
        pts_us: u64,
        payload_size: u32,
    ) -> [u8; 12] {
        let mut pts_and_flags = pts_us & ((1_u64 << 62) - 1);
        if is_config {
            pts_and_flags |= 1_u64 << 63;
        }
        if is_keyframe {
            pts_and_flags |= 1_u64 << 62;
        }
        let mut h = [0_u8; 12];
        h[..8].copy_from_slice(&pts_and_flags.to_be_bytes());
        h[8..12].copy_from_slice(&payload_size.to_be_bytes());
        h
    }

    fn annexb_nal(nal: u8) -> Vec<u8> {
        vec![0, 0, 0, 1, nal]
    }

    fn annexb_nal_3(nal: u8) -> Vec<u8> {
        vec![0, 0, 1, nal]
    }

    // 1. 80-byte video header parse (device name, h264, flags, 1080x2400).
    #[test]
    fn video_header_parse_80_bytes() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let wire = video_header_wire("pixel-7", b"h264", 0x80000000, 1080, 2400);
        demux.feed(&wire).unwrap();
        let header = demux.header().unwrap();
        assert_eq!(header.device_name, Some("pixel-7".to_string()));
        assert_eq!(header.codec, VideoCodec::H264);
        assert_eq!(header.flags, 0x80000000);
        assert_eq!(header.width, 1080);
        assert_eq!(header.height, 2400);
    }

    // 2. CodecOnly video header parse and optional dummy byte stripping.
    #[test]
    fn codec_only_header_parse_and_dummy_byte_stripping() {
        let mode = StreamHeaderMode {
            include_device_meta: false,
            expect_dummy_byte: true,
            has_video_flags_word: true,
        };
        let mut demux = VideoDemuxer::new(mode);
        let mut wire = Vec::new();
        wire.extend_from_slice(b"h264");
        wire.extend_from_slice(&0x80000000u32.to_be_bytes());
        wire.extend_from_slice(&1280u32.to_be_bytes());
        wire.extend_from_slice(&720u32.to_be_bytes());
        wire.push(0x00);
        let frame_payload = annexb_nal(0x65);
        wire.extend_from_slice(&frame_header_wire(
            false,
            true,
            5,
            frame_payload.len() as u32,
        ));
        wire.extend_from_slice(&frame_payload);
        let packets = demux.feed(&wire).unwrap();
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].pts_us, 5);
        assert!(packets[0].is_keyframe);
        assert_eq!(packets[0].data.to_vec(), frame_payload);
        let header = demux.header().unwrap();
        assert_eq!(header.device_name, None);
        assert_eq!(header.codec, VideoCodec::H264);
        assert_eq!(header.flags, 0x80000000);
        assert_eq!(header.width, 1280);
        assert_eq!(header.height, 720);
    }

    // 3. 68-byte and 4-byte audio header parses (opus, aac, raw), unknown error.
    #[test]
    fn audio_header_parse_and_codec_ids() {
        assert_eq!(parse_audio_codec_id(b"opus").unwrap(), AudioCodec::Opus);
        assert_eq!(parse_audio_codec_id(b"aac\0").unwrap(), AudioCodec::Aac);
        assert_eq!(parse_audio_codec_id(b"raw\0").unwrap(), AudioCodec::Raw);
        assert!(parse_audio_codec_id(b"xxxx").is_err());
        assert_eq!(parse_video_codec_id(b"hevc").unwrap(), VideoCodec::H265);
        assert_eq!(parse_video_codec_id(b"av01").unwrap(), VideoCodec::Av1);
        assert!(parse_video_codec_id(b"xxxx").is_err());

        let mut demux = AudioDemuxer::new(StreamHeaderMode::reverse());
        let wire = audio_header_wire("phone-a", b"opus");
        demux.feed(&wire).unwrap();
        let header = demux.header().unwrap();
        assert_eq!(header.device_name, Some("phone-a".to_string()));
        assert_eq!(header.codec, AudioCodec::Opus);
    }

    // 4. Byte-at-a-time and split-chunk feeding across header/frame boundaries.
    fn simple_stream() -> Vec<u8> {
        let mut wire = Vec::new();
        wire.extend_from_slice(&video_header_wire(
            "pixel-1", b"h264", 0x80000000, 1280, 720,
        ));
        let frame_payload = annexb_nal(0x65);
        let frame_header = frame_header_wire(false, true, 1234, frame_payload.len() as u32);
        wire.extend_from_slice(&frame_header);
        wire.extend_from_slice(&frame_payload);
        wire
    }

    #[test]
    fn byte_at_a_time_feeding_preserves_stream() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let wire = simple_stream();
        let mut packets = Vec::new();
        for byte in wire {
            packets.extend(demux.feed(&[byte]).unwrap());
        }
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].pts_us, 1234);
        assert!(packets[0].is_keyframe);
        assert!(!packets[0].is_config);
        assert_eq!(packets[0].data.to_vec(), annexb_nal(0x65));
    }

    #[test]
    fn split_chunks_feeding_preserves_stream() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let wire = simple_stream();
        let mut packets = Vec::new();
        for chunk in wire.chunks(3) {
            packets.extend(demux.feed(chunk).unwrap());
        }
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0].pts_us, 1234);
        assert_eq!(packets[0].data.to_vec(), annexb_nal(0x65));
    }

    // 5. H.264 SPS/PPS config caching and prepending to the first IDR slice.
    #[test]
    fn h264_config_cached_and_prepended_to_first_idr() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let mut wire = Vec::new();
        wire.extend_from_slice(&video_header_wire(
            "pixel-2", b"h264", 0x80000000, 1920, 1080,
        ));
        let sps = annexb_nal(0x67);
        let pps = annexb_nal_3(0x68);
        let config_payload = [sps.clone(), pps.clone()].concat();
        wire.extend_from_slice(&frame_header_wire(
            true,
            false,
            0,
            config_payload.len() as u32,
        ));
        wire.extend_from_slice(&config_payload);
        let idr = annexb_nal(0x65);
        wire.extend_from_slice(&frame_header_wire(false, true, 1666666, idr.len() as u32));
        wire.extend_from_slice(&idr);
        let packets = demux.feed(&wire).unwrap();
        assert_eq!(packets.len(), 1);
        let packet = &packets[0];
        assert!(!packet.is_config);
        assert!(packet.is_keyframe);
        assert_eq!(packet.pts_us, 1666666);
        assert_eq!(
            packet.data.to_vec(),
            [config_payload.clone(), idr.clone()].concat()
        );
        assert_eq!(demux.cached_config().unwrap().to_vec(), config_payload);
        assert_eq!(demux.last_codec_config().unwrap().to_vec(), config_payload);
    }

    // 6. H.265 VPS/SPS/PPS detection (contains_video_slice_nal).
    #[test]
    fn contains_video_slice_nal_h264_h265_av1() {
        let h264_config = [annexb_nal(0x67), annexb_nal_3(0x68)].concat();
        assert!(!contains_video_slice_nal(VideoCodec::H264, &h264_config));
        assert!(contains_video_slice_nal(
            VideoCodec::H264,
            &annexb_nal(0x65)
        ));
        assert!(contains_video_slice_nal(
            VideoCodec::H264,
            &annexb_nal(0x41)
        ));
        let h265_config = [
            vec![0, 0, 0, 1, 0x40],
            vec![0, 0, 1, 0x42],
            vec![0, 0, 1, 0x44],
        ]
        .concat();
        assert!(!contains_video_slice_nal(VideoCodec::H265, &h265_config));
        assert!(contains_video_slice_nal(
            VideoCodec::H265,
            &annexb_nal(0x02)
        ));
        assert!(!contains_video_slice_nal(VideoCodec::Av1, &h264_config));
        assert!(contains_video_slice_nal(VideoCodec::Av1, &annexb_nal(0x01)));
    }

    // 7. AV1 config flag packet handling.
    #[test]
    fn av1_config_flag_packet_handling() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let mut wire = Vec::new();
        wire.extend_from_slice(&video_header_wire(
            "pixel-3", b"av1\0", 0x80000000, 1280, 720,
        ));
        let av1_config = vec![0x09, 0x10, 0x20];
        wire.extend_from_slice(&frame_header_wire(true, false, 0, av1_config.len() as u32));
        wire.extend_from_slice(&av1_config);
        let av1_slice = annexb_nal(0x01);
        wire.extend_from_slice(&frame_header_wire(
            false,
            true,
            5000,
            av1_slice.len() as u32,
        ));
        wire.extend_from_slice(&av1_slice);
        let packets = demux.feed(&wire).unwrap();
        assert_eq!(packets.len(), 1);
        assert!(!packets[0].is_config);
        assert!(packets[0].is_keyframe);
        assert_eq!(packets[0].pts_us, 5000);
        assert_eq!(
            packets[0].data.to_vec(),
            [av1_config.clone(), av1_slice.clone()].concat()
        );
        assert!(demux.cached_config().is_some());
    }

    // 8. Oversized payload_size rejected.
    #[test]
    fn oversized_payload_size_rejected() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        demux
            .feed(&video_header_wire(
                "pixel-4", b"h264", 0x80000000, 1280, 720,
            ))
            .unwrap();
        let bad = frame_header_wire(false, false, 0, MAX_VIDEO_PACKET_SIZE + 1);
        assert!(matches!(
            demux.feed(&bad),
            Err(ScrcpyError::MalformedPacket(_))
        ));

        let mut ademux = AudioDemuxer::new(StreamHeaderMode::reverse());
        ademux.feed(&audio_header_wire("phone-b", b"opus")).unwrap();
        let bad_audio = frame_header_wire(false, false, 0, MAX_AUDIO_PACKET_SIZE + 1);
        assert!(matches!(
            ademux.feed(&bad_audio),
            Err(ScrcpyError::MalformedPacket(_))
        ));
    }

    // 9. Zero/out-of-range video dimensions rejected.
    #[test]
    fn invalid_dimensions_rejected() {
        let mut demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        assert!(matches!(
            demux.feed(&video_header_wire("x", b"h264", 0x80000000, 0, 720)),
            Err(ScrcpyError::MalformedPacket(_))
        ));
        assert!(matches!(
            demux.feed(&video_header_wire("x", b"h264", 0x80000000, 16385, 720)),
            Err(ScrcpyError::MalformedPacket(_))
        ));
        assert!(matches!(
            demux.feed(&video_header_wire("x", b"h264", 0x80000000, 1280, 0)),
            Err(ScrcpyError::MalformedPacket(_))
        ));
        let mut ok_demux = VideoDemuxer::new(StreamHeaderMode::reverse());
        ok_demux
            .feed(&video_header_wire("x", b"h264", 0x80000000, 16384, 16384))
            .unwrap();
        assert!(ok_demux.header().is_some());
    }

    // 10. Async duplex end-to-end: header + multiple video/audio packets.
    #[tokio::test]
    async fn duplex_end_to_end_video_and_audio() {
        let (mut video_tx, mut video_rx) = tokio::io::duplex(1024 * 1024);
        let (mut audio_tx, mut audio_rx) = tokio::io::duplex(1024 * 1024);

        let idr = annexb_nal(0x65);
        let pframe = annexb_nal(0x41);
        let mut vwire = Vec::new();
        vwire.extend_from_slice(&video_header_wire(
            "pixel-9", b"h264", 0x80000000, 1280, 720,
        ));
        vwire.extend_from_slice(&frame_header_wire(false, true, 1000, idr.len() as u32));
        vwire.extend_from_slice(&idr);
        vwire.extend_from_slice(&frame_header_wire(false, false, 2000, pframe.len() as u32));
        vwire.extend_from_slice(&pframe);

        let mut awire = Vec::new();
        awire.extend_from_slice(&audio_header_wire("phone-9", b"opus"));
        awire.extend_from_slice(&frame_header_wire(false, false, 5000, 2));
        awire.extend_from_slice(&[0xAA, 0xBB]);
        awire.extend_from_slice(&frame_header_wire(false, false, 6000, 3));
        awire.extend_from_slice(&[1, 2, 3]);

        tokio::spawn(async move {
            let _ = video_tx.write_all(&vwire).await;
            let _ = audio_tx.write_all(&awire).await;
        });

        let mut vdemux = VideoDemuxer::new(StreamHeaderMode::reverse());
        let header = vdemux.read_header(&mut video_rx).await.unwrap();
        assert_eq!(header.width, 1280);
        let p1 = vdemux.read_next(&mut video_rx).await.unwrap().unwrap();
        assert_eq!(p1.pts_us, 1000);
        assert!(p1.is_keyframe);
        assert_eq!(p1.data.to_vec(), idr);
        let p2 = vdemux.read_next(&mut video_rx).await.unwrap().unwrap();
        assert_eq!(p2.pts_us, 2000);
        assert!(!p2.is_keyframe);
        assert!(vdemux.read_next(&mut video_rx).await.unwrap().is_none());

        let mut ademux = AudioDemuxer::new(StreamHeaderMode::reverse());
        let aheader = ademux.read_header(&mut audio_rx).await.unwrap();
        assert_eq!(aheader.codec, AudioCodec::Opus);
        let a1 = ademux.read_next(&mut audio_rx).await.unwrap().unwrap();
        assert_eq!(a1.pts_us, 5000);
        assert!(!a1.is_config);
        assert_eq!(a1.data.to_vec(), vec![0xAA, 0xBB]);
        let a2 = ademux.read_next(&mut audio_rx).await.unwrap().unwrap();
        assert_eq!(a2.pts_us, 6000);
        assert!(ademux.read_next(&mut audio_rx).await.unwrap().is_none());
    }

    // Extra: audio config packets are preserved with is_config = true.
    #[test]
    fn audio_config_packet_preserved_with_is_config_flag() {
        let mut demux = AudioDemuxer::new(StreamHeaderMode::reverse());
        let mut wire = Vec::new();
        wire.extend_from_slice(&audio_header_wire("phone-c", b"opus"));
        let cfg = vec![0x01, 0x02, 0x03, 0x04, 0x05];
        wire.extend_from_slice(&frame_header_wire(true, false, 0, cfg.len() as u32));
        wire.extend_from_slice(&cfg);
        let frame = vec![0xAA, 0xBB];
        wire.extend_from_slice(&frame_header_wire(false, false, 777, frame.len() as u32));
        wire.extend_from_slice(&frame);
        let packets = demux.feed(&wire).unwrap();
        assert_eq!(packets.len(), 2);
        assert!(packets[0].is_config);
        assert!(!packets[1].is_config);
        assert_eq!(packets[0].pts_us, 0);
        assert_eq!(packets[1].pts_us, 777);
    }

    // 3b. 4-byte audio header (CodecOnly mode) and 68-byte aac/raw variants.
    #[test]
    fn audio_header_variants() {
        let mode = StreamHeaderMode {
            include_device_meta: false,
            expect_dummy_byte: false,
            has_video_flags_word: false,
        };
        let mut demux = AudioDemuxer::new(mode);
        demux.feed(b"opus").unwrap();
        let header = demux.header().unwrap();
        assert_eq!(header.device_name, None);
        assert_eq!(header.codec, AudioCodec::Opus);

        for codec in [b"aac\0", b"raw\0"] {
            let mut demux = AudioDemuxer::new(StreamHeaderMode::reverse());
            demux.feed(&audio_header_wire("phone-d", codec)).unwrap();
            let header = demux.header().unwrap();
            assert_eq!(header.device_name, Some("phone-d".to_string()));
            assert_eq!(
                header.codec,
                match codec {
                    b"aac\0" => AudioCodec::Aac,
                    _ => AudioCodec::Raw,
                }
            );
        }
    }
}
