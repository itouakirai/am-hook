//! 压缩包 → 平面立体声 f32：ALAC（与 FLAC 转码相同的解码器与帧尾修复）与 AAC-LC。

use symphonia_codec_aac::AacDecoder;
use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_AAC;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

pub enum Source {
    Alac { decoder: alac::Decoder, repair: am_alac::Config, pcm: Vec<i32>, repaired: Vec<u8>, channels: usize, rate: u32 },
    Aac { decoder: Box<AacDecoder>, rate: u32 },
}

impl Source {
    /// `cookie`：ALACSpecificConfig，前面可以带 `alac` atom 头
    pub fn alac(cookie: &[u8]) -> Result<Self, String> {
        let info = alac::StreamInfo::from_cookie(cookie).map_err(|e| e.to_string())?;
        let (channels, rate, bits) = (info.channels() as usize, info.sample_rate(), info.bit_depth());
        let capacity = info.max_samples_per_packet() as usize;
        if !(1..=2).contains(&channels) || !matches!(bits, 16 | 20 | 24 | 32) || !valid_rate(rate) || !(1..=2 * 65535).contains(&capacity) {
            return Err(format!("unsupported ALAC stream: {channels} channels, {rate} Hz, {bits} bit"));
        }
        let repair = am_alac::Config { channels, bits, max_block: info.max_frames_per_packet() };
        Ok(Self::Alac { decoder: alac::Decoder::new(info), repair, pcm: vec![0; capacity], repaired: Vec::new(), channels, rate })
    }

    /// `config`：esds 中的 AudioSpecificConfig
    pub fn aac(config: &[u8]) -> Result<Self, String> {
        let mut params = AudioCodecParameters::new();
        params.for_codec(CODEC_ID_AAC).with_extra_data(config.into());
        let decoder = AacDecoder::try_new(&params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?;
        let rate = decoder.codec_params().sample_rate.unwrap_or(0);
        if !valid_rate(rate) {
            return Err(format!("unsupported AAC sample rate {rate}"));
        }
        Ok(Self::Aac { decoder: Box::new(decoder), rate })
    }

    pub fn rate(&self) -> u32 {
        match self {
            Self::Alac { rate, .. } | Self::Aac { rate, .. } => *rate,
        }
    }

    /// 从新的位置开始：`previous` 为紧接在前面的一个包，解码后丢弃，恢复 AAC 的重叠相加状态（ALAC 各包独立）
    pub fn restart(&mut self, previous: Option<&[u8]>) {
        if let Self::Aac { decoder, .. } = self {
            decoder.reset();
            if let Some(packet) = previous {
                let _ = decoder.decode_ref(&aac_packet(packet));
            }
        }
    }

    /// 解码一个包，写入 `out`（先清空）；单声道复制到两边
    pub fn decode(&mut self, packet: &[u8], out: &mut [Vec<f32>; 2]) -> Result<(), String> {
        out[0].clear();
        out[1].clear();
        match self {
            Self::Alac { decoder, repair, pcm, repaired, channels, .. } => {
                let decoded = match decoder.decode_packet(packet, pcm) {
                    Ok(decoded) => decoded.len(),
                    Err(_) if repair.repair_copy(packet, repaired) => {
                        decoder.decode_packet(repaired, pcm).map_err(|e| e.to_string())?.len()
                    }
                    Err(error) => return Err(error.to_string()),
                };
                const SCALE: f32 = 1.0 / 2_147_483_648.0;
                for frame in pcm[..decoded].chunks_exact(*channels) {
                    out[0].push(frame[0] as f32 * SCALE);
                    out[1].push(frame[*channels - 1] as f32 * SCALE);
                }
            }
            Self::Aac { decoder, .. } => {
                let GenericAudioBufferRef::F32(buffer) = decoder.decode_ref(&aac_packet(packet)).map_err(|e| e.to_string())? else {
                    return Err("unexpected AAC sample format".into());
                };
                let left = buffer.plane(0).ok_or("empty AAC frame")?;
                out[0].extend_from_slice(left);
                out[1].extend_from_slice(buffer.plane(1).unwrap_or(left));
            }
        }
        Ok(())
    }
}

fn valid_rate(rate: u32) -> bool {
    (8_000..=192_000).contains(&rate)
}

fn aac_packet(data: &[u8]) -> PacketRef<'_> {
    PacketRef::new(0, Timestamp::ZERO, Duration::from(1024u64), data)
}
