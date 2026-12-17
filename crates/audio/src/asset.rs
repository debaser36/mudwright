//! The sound asset kind (ENG-AUD, Sound asset kind): the cooker decodes WAV, FLAC, and Ogg
//! Vorbis sources and writes resident 16-bit PCM or streamed Vorbis; the load function turns
//! the base part into a [`SoundAsset`] and each streamed detail part into a PCM block.
//!
//! A streamed sound's detail parts are each about [`STREAM_PART_SECONDS`] long and decode on
//! their own: each holds the Vorbis headers and, after the first, the packet before its own,
//! which the decoder needs to overlap with (a one-packet pre-roll).

use std::io::Cursor;
use std::num::{NonZeroU8, NonZeroU32};
use std::sync::Arc;

use mudwright_assets::{AssetKind, CookFn, CookOutput, CookedPart, LoadFn, Setting};
use symphonia::core::codecs::audio::well_known::CODEC_ID_VORBIS;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration, Timestamp};
use symphonia::default::codecs::VorbisDecoder;
use vorbis_enc::{BitrateManagementStrategy, EncoderBuilder};

use crate::sound::{Sound, SoundData};

/// The sound kind's name.
pub const SOUND_KIND: &str = "sound";
/// The sound kind's cook version.
pub const SOUND_COOK_VERSION: u32 = 1;
/// The import setting choosing the cooked form: `auto`, `resident`, or `streamed`.
pub const FORM_SETTING: &str = "form";
/// Under `auto`, sources up to this long, in seconds, cook resident and longer ones streamed.
pub const RESIDENT_THRESHOLD: f64 = 10.0;
/// About how long, in seconds, each detail part of a streamed sound plays.
pub const STREAM_PART_SECONDS: u32 = 2;
/// The most samples a source may decode to, over its channels together: about 23 minutes of
/// stereo at 48 kHz (ENG-MOD-034).
pub const MAX_SAMPLES: usize = 1 << 27;
/// The Vorbis quality streamed sounds encode at, from −0.2 to 1.0.
const VORBIS_QUALITY: f32 = 0.5;
/// The fixed Ogg serial, so the same source always cooks to the same bytes.
const OGG_SERIAL: i32 = 0x4d57_534e;
const MAGIC: &[u8; 4] = b"MWSN";
const PART_MAGIC: &[u8; 4] = b"MWSP";

/// The form a sound cooks to (ENG-AUD, Sound asset kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundForm {
    /// 16-bit PCM in the base part, kept in memory.
    Resident,
    /// Vorbis in detail parts, decoded to PCM blocks as they load.
    Streamed,
}

/// The span of one streamed detail part: its first frame and its length in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamPart {
    /// The first frame it plays.
    pub first: u64,
    /// How many frames it plays.
    pub frames: u32,
}

/// The base part of a cooked sound: its length, rate, and channels, and its PCM when resident.
#[derive(Debug)]
pub struct SoundAsset {
    rate: u32,
    channels: u16,
    frames: u64,
    body: Body,
}

#[derive(Debug)]
enum Body {
    Resident(Sound),
    Streamed(Box<[StreamPart]>),
}

impl SoundAsset {
    /// The placeholder of a failed sound: silence of zero length (ENG-ASSET, Failure handling).
    pub fn silence() -> Self {
        Self {
            rate: SoundData::EMPTY_RATE,
            channels: 1,
            frames: 0,
            body: Body::Resident(Arc::new(SoundData::empty())),
        }
    }

    /// Which form it cooked to.
    pub fn form(&self) -> SoundForm {
        match self.body {
            Body::Resident(_) => SoundForm::Resident,
            Body::Streamed(_) => SoundForm::Streamed,
        }
    }

    /// Sample rate in Hz.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// 1 for mono, 2 for stereo.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Length in frames.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The cooked length in seconds, which paces a voiced line (ENG-AUD, Overview).
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate)
    }

    /// The PCM of a resident sound.
    pub fn resident(&self) -> Option<&Sound> {
        match &self.body {
            Body::Resident(sound) => Some(sound),
            Body::Streamed(_) => None,
        }
    }

    /// The detail parts of a streamed sound, in order; none for a resident one. Detail part
    /// `i` of the asset is `stream_parts()[i - 1]`.
    pub fn stream_parts(&self) -> &[StreamPart] {
        match &self.body {
            Body::Resident(_) => &[],
            Body::Streamed(parts) => parts,
        }
    }

    /// The asset part, from 1, that holds `frame` of a streamed sound.
    pub fn part_at(&self, frame: u64) -> Option<usize> {
        let parts = self.stream_parts();
        let i = parts.partition_point(|p| p.first + u64::from(p.frames) <= frame);
        (i < parts.len()).then_some(i + 1)
    }

    fn decode(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader(bytes);
        if r.take(4)? != MAGIC {
            return Err("not a cooked sound".to_owned());
        }
        let form = r.u8()?;
        let (rate, channels, frames) = (r.u32()?, r.u16()?, r.u64()?);
        let body = match form {
            0 => {
                let count = usize::try_from(frames)
                    .ok()
                    .and_then(|f| f.checked_mul(usize::from(channels)))
                    .ok_or("a cooked sound's length is out of range")?;
                let samples = r.samples(count)?;
                let data = SoundData::new(rate, channels, samples)
                    .ok_or("a cooked sound has a bad rate or channel count")?;
                Body::Resident(Arc::new(data))
            }
            1 => {
                let count = r.u32()?;
                let parts = (0..count)
                    .map(|_| {
                        Ok(StreamPart {
                            first: r.u64()?,
                            frames: r.u32()?,
                        })
                    })
                    .collect::<Result<_, String>>()?;
                Body::Streamed(parts)
            }
            _ => return Err("a cooked sound has an unknown form".to_owned()),
        };
        Ok(Self {
            rate,
            channels,
            frames,
            body,
        })
    }
}

/// Interleaved PCM decoded from a source.
struct Pcm {
    rate: u32,
    channels: u16,
    samples: Vec<f32>,
}

impl Pcm {
    fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels)
    }
}

/// The sound asset kind, cooking `.wav`, `.flac`, and `.ogg` files, for registering with the
/// assets crate. A failed sound has a placeholder, [`SoundAsset::silence`]; the load function
/// gives a [`SoundAsset`] for the base part and a [`SoundData`] block for each detail part.
pub fn sound_kind() -> AssetKind {
    let cook: CookFn = Box::new(|input, _read| {
        let form = match input.settings.get(FORM_SETTING).map(Setting::as_str) {
            None | Some(Some("auto")) => None,
            Some(Some("resident")) => Some(SoundForm::Resident),
            Some(Some("streamed")) => Some(SoundForm::Streamed),
            Some(_) => {
                return Err(
                    "the `form` import setting must be \"auto\", \"resident\", or \"streamed\""
                        .to_owned(),
                );
            }
        };
        let ext = input.file.extension().and_then(|e| e.to_str());
        let parts = cook_sound(input.bytes, ext, form)?;
        Ok(CookOutput {
            assets: vec![CookedPart {
                sub_asset: None,
                parts,
                references: Vec::new(),
                kind: None,
            }],
            other_files: Vec::new(),
            warnings: Vec::new(),
        })
    });
    let load: LoadFn = Arc::new(|part, bytes| {
        let bytes = bytes.into_vec();
        let value: Arc<dyn std::any::Any + Send + Sync> = if part == 0 {
            Arc::new(SoundAsset::decode(&bytes)?)
        } else {
            Arc::new(decode_part(&bytes)?)
        };
        Ok(value)
    });
    AssetKind {
        name: SOUND_KIND.to_owned(),
        extensions: ["wav", "flac", "ogg"].map(str::to_owned).to_vec(),
        cook_version: SOUND_COOK_VERSION,
        settings: [(FORM_SETTING.to_owned(), Setting::String("auto".to_owned()))].into(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: None,
    }
}

/// Cooks a source's bytes to its parts, base first. `form` is `None` for `auto`.
pub(crate) fn cook_sound(
    bytes: &[u8],
    ext: Option<&str>,
    form: Option<SoundForm>,
) -> Result<Vec<Vec<u8>>, String> {
    let pcm = decode_source(bytes, ext)?;
    let seconds = pcm.frames() as f64 / f64::from(pcm.rate);
    let form = form.unwrap_or(if seconds > RESIDENT_THRESHOLD {
        SoundForm::Streamed
    } else {
        SoundForm::Resident
    });
    match form {
        SoundForm::Resident => {
            let mut base = header(0, &pcm, pcm.frames() as u64);
            base.reserve(pcm.samples.len() * 2);
            for &s in &pcm.samples {
                base.extend_from_slice(&to_i16(s).to_le_bytes());
            }
            Ok(vec![base])
        }
        SoundForm::Streamed => cook_streamed(&pcm),
    }
}

fn header(form: u8, pcm: &Pcm, frames: u64) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.push(form);
    out.extend_from_slice(&pcm.rate.to_le_bytes());
    out.extend_from_slice(&pcm.channels.to_le_bytes());
    out.extend_from_slice(&frames.to_le_bytes());
    out
}

fn to_i16(s: f32) -> i16 {
    // Saturating: NaN becomes 0, and anything out of range clips.
    (s * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

fn decode_error(e: &DecodeError) -> String {
    format!("the audio can't be decoded: {e}")
}

fn open<'a>(bytes: &'a [u8], ext: Option<&str>) -> Result<Box<dyn FormatReader + 'a>, String> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = ext {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| decode_error(&e))
}

/// Decodes a WAV, FLAC, or Ogg Vorbis source to interleaved PCM. A source that ends before
/// the length its header gives, or that holds no audio, fails.
fn decode_source(bytes: &[u8], ext: Option<&str>) -> Result<Pcm, String> {
    let mut reader = open(bytes, ext)?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or("the file holds no audio track")?;
    let (id, expected) = (track.id, track.num_frames);
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("the file holds no audio track")?
        .clone();
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| decode_error(&e))?;
    let too_long = || {
        Err(format!(
            "the audio is longer than {MAX_SAMPLES} samples over its channels"
        ))
    };
    let declared = params.channels.as_ref().map_or(1, |c| c.count().max(1));
    if expected.is_some_and(|n| n > (MAX_SAMPLES / declared) as u64) {
        return too_long();
    }
    let (mut rate, mut channels, mut samples) = (0, 0, Vec::new());
    let mut block = Vec::new();
    loop {
        let packet = match reader.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(decode_error(&e)),
        };
        if packet.track_id != id {
            continue;
        }
        let buf = decoder.decode(&packet).map_err(|e| decode_error(&e))?;
        rate = buf.spec().rate();
        channels = buf.spec().channels().count();
        buf.copy_to_vec_interleaved(&mut block);
        if samples.len() + block.len() > MAX_SAMPLES {
            return too_long();
        }
        samples.extend_from_slice(&block);
    }
    let channels = match channels {
        0 => return Err("the file holds no audio".to_owned()),
        1 | 2 => channels as u16,
        n => {
            return Err(format!(
                "sounds are mono or stereo, and this one has {n} channels"
            ));
        }
    };
    let pcm = Pcm {
        rate,
        channels,
        samples,
    };
    match expected {
        Some(n) if (pcm.frames() as u64) < n => Err(format!(
            "the file ends early: {} of its {n} frames are there",
            pcm.frames()
        )),
        _ => Ok(pcm),
    }
}

/// One Vorbis packet with the trim the demuxer gave it.
struct Coded {
    first: u64,
    trim_start: u32,
    trim_end: u32,
    data: Box<[u8]>,
}

/// Encodes PCM as Vorbis and splits its packets into detail parts.
fn cook_streamed(pcm: &Pcm) -> Result<Vec<Vec<u8>>, String> {
    let encode = |e: vorbis_enc::Error| format!("the audio can't be encoded as Vorbis: {e}");
    let rate = NonZeroU32::new(pcm.rate).ok_or("the sample rate is 0")?;
    let channels = NonZeroU8::new(pcm.channels as u8).ok_or("the file holds no audio")?;
    let mut encoder = EncoderBuilder::new(rate, channels, Vec::new())
        .bitrate_management_strategy(BitrateManagementStrategy::QualityVbr {
            target_quality: VORBIS_QUALITY,
        })
        .stream_serial(OGG_SERIAL)
        .build()
        .map_err(encode)?;
    let n = usize::from(pcm.channels);
    let planar: Vec<Vec<f32>> = (0..n)
        .map(|c| pcm.samples.iter().skip(c).step_by(n).copied().collect())
        .collect();
    encoder.encode_audio_block(&planar).map_err(encode)?;
    let ogg = encoder.finish().map_err(encode)?;

    let mut reader = open(&ogg, Some("ogg"))?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or("the encoded stream has no track")?;
    let headers = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .and_then(|p| p.extra_data.clone())
        .ok_or("the encoded stream has no headers")?;
    let mut packets = Vec::new();
    while let Some(p) = reader.next_packet().map_err(|e| decode_error(&e))? {
        let trim = |d: Duration| u32::try_from(d.get()).unwrap_or(u32::MAX);
        packets.push(Coded {
            first: u64::try_from(p.pts.get()).unwrap_or(0),
            trim_start: trim(p.trim_start),
            trim_end: trim(p.trim_end),
            data: p.data,
        });
    }

    // Part k takes the packets that start in its span; each after the first also repeats the
    // packet before its own as pre-roll.
    let span = u64::from(pcm.rate) * u64::from(STREAM_PART_SECONDS);
    let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, p) in packets.iter().enumerate() {
        let (k, n) = ((p.first / span) as usize, groups.len());
        match groups.last_mut() {
            Some(g) if k < n => g.end = i + 1,
            _ => groups.push(i..i + 1),
        }
    }
    let total = pcm.frames() as u64;
    let (mut parts, mut spans, mut at) = (Vec::new(), Vec::new(), 0u64);
    for g in groups {
        let pre = g.start.checked_sub(1);
        let mut bytes = part_bytes(&headers, pre.map(|i| &packets[i]), &packets[g], u32::MAX);
        // Decode it as the load function will, to learn its exact length.
        let decoded = decode_part(&bytes)?.frames() as u64;
        let frames = decoded.min(total.saturating_sub(at));
        if frames == 0 {
            continue;
        }
        let frames32 = u32::try_from(frames).map_err(|_| "a detail part is too long")?;
        bytes[PART_MAGIC.len()..PART_MAGIC.len() + 4].copy_from_slice(&frames32.to_le_bytes());
        spans.push(StreamPart {
            first: at,
            frames: frames32,
        });
        parts.push(bytes);
        at += frames;
    }
    let mut base = header(1, pcm, at);
    base.extend_from_slice(&(spans.len() as u32).to_le_bytes());
    for s in &spans {
        base.extend_from_slice(&s.first.to_le_bytes());
        base.extend_from_slice(&s.frames.to_le_bytes());
    }
    parts.insert(0, base);
    Ok(parts)
}

fn part_bytes(headers: &[u8], pre: Option<&Coded>, packets: &[Coded], frames: u32) -> Vec<u8> {
    let mut out = PART_MAGIC.to_vec();
    out.extend_from_slice(&frames.to_le_bytes());
    out.extend_from_slice(&(headers.len() as u32).to_le_bytes());
    out.extend_from_slice(headers);
    out.push(u8::from(pre.is_some()));
    out.extend_from_slice(&((packets.len() + usize::from(pre.is_some())) as u32).to_le_bytes());
    for p in pre.into_iter().chain(packets) {
        out.extend_from_slice(&p.trim_start.to_le_bytes());
        out.extend_from_slice(&p.trim_end.to_le_bytes());
        out.extend_from_slice(&(p.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&p.data);
    }
    out
}

/// Decodes a streamed sound's detail part to a PCM block (ENG-AUD, Sound asset kind).
fn decode_part(bytes: &[u8]) -> Result<SoundData, String> {
    let mut r = Reader(bytes);
    if r.take(4)? != PART_MAGIC {
        return Err("not a cooked sound part".to_owned());
    }
    let frames = r.u32()? as usize;
    let len = r.u32()? as usize;
    let mut params = AudioCodecParameters::new();
    params
        .for_codec(CODEC_ID_VORBIS)
        .with_extra_data(r.take(len)?.into());
    let mut decoder = VorbisDecoder::try_new(&params, &AudioDecoderOptions::default())
        .map_err(|e| decode_error(&e))?;
    let preroll = r.u8()? != 0;
    let count = r.u32()?;
    let (mut samples, mut block, mut rate, mut channels) = (Vec::new(), Vec::new(), 0, 0);
    for i in 0..count {
        let (trim_start, trim_end) = (r.u32()?, r.u32()?);
        let len = r.u32()? as usize;
        let mut packet = Packet::new(0, Timestamp::new(0), Duration::new(0), r.take(len)?);
        packet.trim_start = Duration::new(u64::from(trim_start));
        packet.trim_end = Duration::new(u64::from(trim_end));
        let buf = decoder.decode(&packet).map_err(|e| decode_error(&e))?;
        if preroll && i == 0 {
            continue;
        }
        rate = buf.spec().rate();
        channels = buf.spec().channels().count() as u16;
        buf.copy_to_vec_interleaved::<f32>(&mut block);
        samples.extend(block.iter().map(|&s| to_i16(s)));
    }
    samples.truncate(frames.saturating_mul(usize::from(channels)));
    if samples.is_empty() {
        return Ok(SoundData::empty());
    }
    SoundData::new(rate, channels, samples).ok_or_else(|| "a bad sound part".to_owned())
}

/// A streamed sound's cooked parts decoded and joined, as one resident sound that plays the same.
#[cfg(test)]
pub(crate) fn join_parts(parts: &[Vec<u8>]) -> Result<Sound, String> {
    let base = SoundAsset::decode(parts.first().ok_or("no base part")?)?;
    let mut samples = Vec::new();
    for (span, bytes) in base.stream_parts().iter().zip(&parts[1..]) {
        let block = decode_part(bytes)?;
        let n = span.frames as usize * usize::from(base.channels());
        samples.extend((0..n).map(|i| block.sample(i)));
    }
    SoundData::new(base.rate(), base.channels(), samples)
        .map(Arc::new)
        .ok_or_else(|| "a bad sound".to_owned())
}

/// Reads little-endian fields, failing on truncated bytes.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("a cooked sound is truncated".to_owned());
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, String> {
        self.array().map(u64::from_le_bytes)
    }

    fn samples(&mut self, n: usize) -> Result<Vec<i16>, String> {
        let bytes = self.take(n.checked_mul(2).ok_or("a cooked sound is truncated")?)?;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| i16::from_le_bytes(b))
            .collect())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod memory_tests;
